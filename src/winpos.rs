//! Window behaviour on Windows across monitors with different scaling (100 % / 125 % / 200 %).
//!
//! * Scale changes (WM_DPICHANGED) are handled here instead of by the window library: the window
//!   simply takes the size and position Windows suggests for the new monitor (the standard way,
//!   made for dragging between monitors). The window library's own handling resized the window
//!   from its old size and nudged it, which made it bounce back, shrink, or stay giant.
//! * The whole UI is drawn to fit the window (see `app.rs`), so the window's pixel size alone
//!   decides how big everything looks. While resizing, the window keeps the UI's shape
//!   (WM_SIZING) and can't get smaller than a readable minimum (WM_GETMINMAXINFO).
//! * A backstop puts the window back on a screen if its title bar ends up on none.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The UI's size in design points (what the layout needs at 100 %).
static DESIGN_W: AtomicU32 = AtomicU32::new(0);
static DESIGN_H: AtomicU32 = AtomicU32::new(0);
/// The monitor scaling the window is on now, in DPI (96 = 100 %).
static DPI: AtomicU32 = AtomicU32::new(96);
static INSTALLED: AtomicBool = AtomicBool::new(false);
static HWND_VALUE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Smallest UI scale the window may be resized to, relative to 100 % at the monitor's scaling.
pub const MIN_SCALE: f32 = 0.6;

pub fn set_design(w: f32, h: f32) {
    DESIGN_W.store(w.to_bits(), Ordering::Relaxed);
    DESIGN_H.store(h.to_bits(), Ordering::Relaxed);
}

fn design() -> (f32, f32) {
    (f32::from_bits(DESIGN_W.load(Ordering::Relaxed)), f32::from_bits(DESIGN_H.load(Ordering::Relaxed)))
}

/// The real scaling of the monitor the window is on (1.0 = 100 %), or None before it's known.
pub fn monitor_scale() -> Option<f32> {
    if INSTALLED.load(Ordering::Relaxed) {
        Some(DPI.load(Ordering::Relaxed) as f32 / 96.0)
    } else {
        None
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        MONITOR_DEFAULTTONULL,
    };
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, IsIconic, IsZoomed, SetWindowPos, MINMAXINFO, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER, WMSZ_BOTTOMLEFT, WMSZ_BOTTOMRIGHT, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP,
        WMSZ_TOPLEFT, WMSZ_TOPRIGHT, WM_DPICHANGED, WM_GETMINMAXINFO, WM_SIZING,
    };

    fn hwnd_of(frame: &eframe::Frame) -> Option<HWND> {
        let handle = frame.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(w) => Some(w.hwnd.get() as HWND),
            _ => None,
        }
    }

    /// Size of the window frame (borders + title bar) around the client area, in pixels.
    unsafe fn frame_extra(hwnd: HWND) -> (i32, i32) {
        let mut wr: RECT = std::mem::zeroed();
        let mut cr: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut wr);
        GetClientRect(hwnd, &mut cr);
        ((wr.right - wr.left) - (cr.right - cr.left), (wr.bottom - wr.top) - (cr.bottom - cr.top))
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match msg {
            WM_DPICHANGED => {
                DPI.store((wparam & 0xFFFF) as u32, Ordering::Relaxed);
                let r = *(lparam as *const RECT);
                SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                return 0;
            }
            WM_GETMINMAXINFO => {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                let (dw, dh) = design();
                if dw > 0.0 && dh > 0.0 {
                    let s = DPI.load(Ordering::Relaxed) as f32 / 96.0 * MIN_SCALE;
                    let (ex, ey) = frame_extra(hwnd);
                    let mmi = &mut *(lparam as *mut MINMAXINFO);
                    mmi.ptMinTrackSize.x = (dw * s) as i32 + ex;
                    mmi.ptMinTrackSize.y = (dh * s) as i32 + ey;
                }
                return res;
            }
            WM_SIZING => {
                // Keep the UI's shape while the person drags a window edge or corner.
                let (dw, dh) = design();
                if dw > 0.0 && dh > 0.0 {
                    let ratio = dw / dh;
                    let (ex, ey) = frame_extra(hwnd);
                    let r = &mut *(lparam as *mut RECT);
                    let cw = (r.right - r.left - ex).max(1) as f32;
                    let ch = (r.bottom - r.top - ey).max(1) as f32;
                    let edge = wparam as u32;
                    if edge == WMSZ_TOP || edge == 6 {
                        // top or bottom edge: follow the height
                        r.right = r.left + (ch * ratio) as i32 + ex;
                    } else {
                        let new_h = (cw / ratio) as i32 + ey;
                        if edge == WMSZ_TOPLEFT || edge == WMSZ_TOPRIGHT {
                            r.top = r.bottom - new_h;
                        } else if edge == WMSZ_LEFT || edge == WMSZ_RIGHT || edge == WMSZ_BOTTOMLEFT || edge == WMSZ_BOTTOMRIGHT {
                            r.bottom = r.top + new_h;
                        }
                    }
                    return 1;
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    pub fn install(frame: &eframe::Frame) {
        if INSTALLED.load(Ordering::Relaxed) {
            return;
        }
        let Some(hwnd) = hwnd_of(frame) else { return };
        unsafe {
            let dpi = GetDpiForWindow(hwnd);
            if dpi > 0 {
                DPI.store(dpi, Ordering::Relaxed);
            }
            HWND_VALUE.store(hwnd as usize, Ordering::Relaxed);
            if SetWindowSubclass(hwnd, Some(subclass_proc), 0x5054_5A31, 0) != 0 {
                INSTALLED.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Resize the client area to exactly `w` x `h` pixels, keeping the top-left corner.
    pub fn set_client_size(frame: &eframe::Frame, w: i32, h: i32) {
        let Some(hwnd) = hwnd_of(frame) else { return };
        unsafe {
            if IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
                return;
            }
            let (ex, ey) = frame_extra(hwnd);
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, w + ex, h + ey, SWP_NOZORDER | SWP_NOACTIVATE | 0x0002 /* SWP_NOMOVE */);
        }
    }

    /// Check runs only: send the window the message Windows sends when it lands on a monitor
    /// with `dpi` scaling, with a suggested rect `factor` times the current size.
    pub fn test_dpi_change(frame: &eframe::Frame, dpi: u32, factor: f32) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
        let Some(hwnd) = hwnd_of(frame) else { return };
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(hwnd, &mut r);
            let w = ((r.right - r.left) as f32 * factor) as i32;
            let h = ((r.bottom - r.top) as f32 * factor) as i32;
            let suggested = RECT { left: r.left, top: r.top, right: r.left + w, bottom: r.top + h };
            SendMessageW(hwnd, WM_DPICHANGED, (dpi | (dpi << 16)) as usize, &suggested as *const RECT as isize);
        }
    }

    /// This app's window is the one in front (receiving the keyboard).
    pub fn is_foreground() -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        let h = HWND_VALUE.load(Ordering::Relaxed);
        h != 0 && unsafe { GetForegroundWindow() as usize == h }
    }

    pub fn mouse_button_down() -> bool {
        unsafe { (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 || (GetAsyncKeyState(0x02) as u16 & 0x8000) != 0 }
    }

    pub fn keep_on_screen(frame: &eframe::Frame) {
        let Some(hwnd) = hwnd_of(frame) else { return };
        unsafe {
            // A mouse button held: the person may be dragging; leave it alone.
            if mouse_button_down() || IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 {
                return;
            }
            let mut r: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut r) == 0 {
                return;
            }
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi: MONITORINFO = std::mem::zeroed();
            mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(mon, &mut mi) == 0 {
                return;
            }
            let wa = mi.rcWork;
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let (ww, wh) = (wa.right - wa.left, wa.bottom - wa.top);
            // The middle of the title bar, where the window is grabbed to move it.
            let grab = POINT { x: (r.left + r.right) / 2, y: r.top + 12 };
            if !MonitorFromPoint(grab, MONITOR_DEFAULTTONULL).is_null() {
                return;
            }
            let nx = r.left.clamp(wa.left, (wa.right - w.min(ww)).max(wa.left));
            let ny = r.top.clamp(wa.top, (wa.bottom - h.min(wh)).max(wa.top));
            SetWindowPos(hwnd, std::ptr::null_mut(), nx, ny, 0, 0, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE);
        }
    }
}

#[cfg(windows)]
pub use imp::{install, is_foreground, keep_on_screen, mouse_button_down, set_client_size, test_dpi_change};

#[cfg(not(windows))]
pub fn is_foreground() -> bool {
    true
}

#[cfg(not(windows))]
pub fn test_dpi_change(_frame: &eframe::Frame, _dpi: u32, _factor: f32) {}

#[cfg(not(windows))]
pub fn install(_frame: &eframe::Frame) {}
#[cfg(not(windows))]
pub fn keep_on_screen(_frame: &eframe::Frame) {}
#[cfg(not(windows))]
pub fn mouse_button_down() -> bool {
    false
}
#[cfg(not(windows))]
pub fn set_client_size(_frame: &eframe::Frame, _w: i32, _h: i32) {}
