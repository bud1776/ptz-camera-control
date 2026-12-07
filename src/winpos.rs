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
#[cfg_attr(not(windows), allow(dead_code))]
static HWND_VALUE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Smallest UI scale the window may be resized to, relative to 100 % at the monitor's scaling.
pub const MIN_SCALE: f32 = 0.6;

pub fn set_design(w: f32, h: f32) {
    DESIGN_W.store(w.to_bits(), Ordering::Relaxed);
    DESIGN_H.store(h.to_bits(), Ordering::Relaxed);
}

#[cfg_attr(not(windows), allow(dead_code))]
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

    // ---- pop-up windows (click-to-frame) -----------------------------------------------------
    // The same cure as the main window: the window library's own handling of a scale change
    // made the window bounce or stick at the monitor edge, so the pop-up takes the rectangle
    // Windows suggests, and its contents are scaled to the monitor by the app (see app.rs).

    static POPUP_HWND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static POPUP_DPI: AtomicU32 = AtomicU32::new(96);
    /// The pop-up's smallest size at 100 % (points).
    static POPUP_MIN: AtomicU32 = AtomicU32::new(0);

    unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        match msg {
            WM_DPICHANGED => {
                POPUP_DPI.store((wparam & 0xFFFF) as u32, Ordering::Relaxed);
                let r = *(lparam as *const RECT);
                SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                return 0;
            }
            WM_GETMINMAXINFO => {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                let packed = POPUP_MIN.load(Ordering::Relaxed);
                let (mw, mh) = ((packed >> 16) as f32, (packed & 0xFFFF) as f32);
                if mw > 0.0 {
                    let s = POPUP_DPI.load(Ordering::Relaxed) as f32 / 96.0;
                    let (ex, ey) = frame_extra(hwnd);
                    let mmi = &mut *(lparam as *mut MINMAXINFO);
                    mmi.ptMinTrackSize.x = (mw * s) as i32 + ex;
                    mmi.ptMinTrackSize.y = (mh * s) as i32 + ey;
                }
                return res;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> windows_sys::Win32::Foundation::BOOL {
        (*(lparam as *mut Vec<HWND>)).push(hwnd);
        1
    }

    /// Find this app's pop-up window whose title starts with `title_prefix`, take over its
    /// monitor changes and minimum size (`min_w` x `min_h` points at 100 %), and return the
    /// scaling of the monitor it's on (1.0 = 100 %).
    pub fn track_popup(title_prefix: &str, min_w: u16, min_h: u16) -> Option<f32> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
        let main = HWND_VALUE.load(Ordering::Relaxed);
        if main == 0 {
            return None;
        }
        POPUP_MIN.store(((min_w as u32) << 16) | min_h as u32, Ordering::Relaxed);
        unsafe {
            let thread = GetWindowThreadProcessId(main as HWND, std::ptr::null_mut());
            let mut wins: Vec<HWND> = Vec::new();
            EnumThreadWindows(thread, Some(collect), &mut wins as *mut Vec<HWND> as LPARAM);
            let want: Vec<u16> = title_prefix.encode_utf16().collect();
            let found = wins.into_iter().find(|&h| {
                if h as usize == main || IsWindowVisible(h) == 0 {
                    return false;
                }
                let mut buf = [0u16; 256];
                let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
                buf[..n].starts_with(&want)
            })?;
            if POPUP_HWND.load(Ordering::Relaxed) != found as usize {
                // A new pop-up window (it's made again each time it's opened).
                let dpi = GetDpiForWindow(found);
                POPUP_DPI.store(if dpi > 0 { dpi } else { 96 }, Ordering::Relaxed);
                SetWindowSubclass(found, Some(popup_proc), 0x5054_5A32, 0);
                POPUP_HWND.store(found as usize, Ordering::Relaxed);
            }
        }
        Some(POPUP_DPI.load(Ordering::Relaxed) as f32 / 96.0)
    }

    /// Check runs only: send the pop-up the message Windows sends on a monitor with `dpi`.
    pub fn test_popup_dpi_change(dpi: u32, factor: f32) {
        use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;
        let h = POPUP_HWND.load(Ordering::Relaxed) as HWND;
        if h.is_null() {
            return;
        }
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            let w = ((r.right - r.left) as f32 * factor) as i32;
            let hh = ((r.bottom - r.top) as f32 * factor) as i32;
            let suggested = RECT { left: r.left, top: r.top, right: r.left + w, bottom: r.top + hh };
            SendMessageW(h, WM_DPICHANGED, (dpi | (dpi << 16)) as usize, &suggested as *const RECT as isize);
        }
    }

    /// The pop-up's window rectangle in pixels (check runs only).
    pub fn popup_rect() -> Option<(i32, i32, i32, i32)> {
        let h = POPUP_HWND.load(Ordering::Relaxed) as HWND;
        if h.is_null() {
            return None;
        }
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetWindowRect(h, &mut r);
            Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
        }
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
pub use imp::{install, is_foreground, keep_on_screen, mouse_button_down, popup_rect, set_client_size, test_dpi_change, test_popup_dpi_change, track_popup};

#[cfg(not(windows))]
pub fn track_popup(_title_prefix: &str, _min_w: u16, _min_h: u16) -> Option<f32> {
    None
}
#[cfg(not(windows))]
pub fn test_popup_dpi_change(_dpi: u32, _factor: f32) {}
#[cfg(not(windows))]
pub fn popup_rect() -> Option<(i32, i32, i32, i32)> {
    None
}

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
