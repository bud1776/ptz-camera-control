//! Keyboard shortcuts ("macros"). Windows' keyboard state is read every few milliseconds, so
//! every key press and release is seen, also when another program is in front, and a shortcut
//! can be held down to keep the camera moving. The app decides per press whether it applies
//! (enabled, "only when this window is active", not while typing in a text box). Keys are never swallowed: other
//! programs still get them.

use std::sync::mpsc::{self, Receiver};

#[derive(Clone, Copy, Debug)]
pub struct KeyEvent {
    pub vk: u32,
    pub down: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Modifier keys (Shift, Ctrl, Alt, Windows) are never shortcuts on their own.
pub fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
}

/// A readable name for a key and its modifiers, e.g. "Ctrl+F3".
pub fn describe(vk: u32, ctrl: bool, shift: bool, alt: bool) -> String {
    let mut s = String::new();
    if ctrl {
        s.push_str("Ctrl+");
    }
    if alt {
        s.push_str("Alt+");
    }
    if shift {
        s.push_str("Shift+");
    }
    let name = match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_string()).unwrap_or_default(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x6A => "Num *".into(),
        0x6B => "Num +".into(),
        0x6D => "Num -".into(),
        0x6E => "Num .".into(),
        0x6F => "Num /".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "Page Up".into(),
        0x22 => "Page Down".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("Key {vk:#04X}"),
    };
    s.push_str(&name);
    s
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::time::Duration;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    /// How often the keyboard is read. Short enough that a quick tap is seen (and Windows'
    /// "pressed since last asked" bit catches anything shorter).
    const EVERY: Duration = Duration::from_millis(8);

    /// Keys are read straight from Windows' keyboard state on a background thread, for the
    /// whole system (so "work in any program" can work), and each press and release is passed
    /// on. (A low-level keyboard hook was used before; on the person's computer it was installed
    /// but never called, so no shortcut ever ran.)
    pub fn start(ctx: &eframe::egui::Context) -> Receiver<KeyEvent> {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("keyboard shortcuts".into()).spawn(move || {
            let mut down = [false; 256];
            // Keys already held when the app starts don't count as presses.
            for (vk, d) in down.iter_mut().enumerate() {
                *d = unsafe { GetAsyncKeyState(vk as i32) } as u16 & 0x8000 != 0;
            }
            loop {
                std::thread::sleep(EVERY);
                let state = |vk: i32| unsafe { GetAsyncKeyState(vk) } as u16;
                let ctrl = state(0x11) & 0x8000 != 0;
                let shift = state(0x10) & 0x8000 != 0;
                let alt = state(0x12) & 0x8000 != 0;
                let mut any = false;
                // 0x01-0x06 are mouse buttons, never shortcuts.
                for vk in 0x08..=0xFEu32 {
                    let s = state(vk as i32);
                    let now = s & 0x8000 != 0;
                    let tapped = s & 1 != 0;
                    let was = down[vk as usize];
                    let mut send = |d: bool| {
                        any = true;
                        tx.send(KeyEvent { vk, down: d, ctrl, shift, alt }).is_ok()
                    };
                    if now && !was {
                        if !send(true) {
                            return;
                        }
                    } else if !now && was {
                        if !send(false) {
                            return;
                        }
                    } else if !now && !was && tapped {
                        // Pressed and let go between two reads.
                        if !send(true) || !send(false) {
                            return;
                        }
                    }
                    down[vk as usize] = now;
                }
                if any {
                    ctx.request_repaint();
                }
            }
        });
        rx
    }
}
#[cfg(windows)]
pub use imp::start;

#[cfg(not(windows))]
pub fn start(_ctx: &eframe::egui::Context) -> Receiver<KeyEvent> {
    mpsc::channel().1
}
