#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod camera;
mod config;
mod dropdown;
mod framing;
mod help;
mod hotkeys;
mod obs;
mod preview;
mod visca;
mod winpos;

use eframe::egui;
use std::path::PathBuf;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let screenshot = args
        .iter()
        .position(|a| a == "--screenshot")
        .and_then(|i| args.get(i + 1))
        .map(PathBuf::from);

    let cfg = config::Config::load();
    let advanced = cfg.always_advanced || cfg.advanced_view;

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("PTZ Camera Control")
        .with_inner_size([
            app::design_width(advanced) * cfg.ui_scale.clamp(winpos::MIN_SCALE, 4.0),
            app::design_height_guess(&cfg, advanced) * cfg.ui_scale.clamp(winpos::MIN_SCALE, 4.0),
        ]);
    // No minimum window size: the window library stores it in screen pixels of the monitor the
    // app starts on and never updates it, which fought Windows' own resizing when the window
    // was dragged to a monitor with different scaling (wrong size, window jumping off-screen).
    if screenshot.is_some() {
        // Don't steal focus from whatever the person is doing; stay behind other windows.
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    // No waiting for the screen's refresh: the click-to-frame window is drawn together with the
    // main window, and with vsync each frame waited for two refreshes (half the frame rate and
    // a stuttering selection box). The app only draws when something changes, so this doesn't
    // make it busy.
    // (PTZ_VSYNC=1 turns it back on, for comparing.)
    let vsync = std::env::var_os("PTZ_VSYNC").is_some();
    let options = eframe::NativeOptions { viewport, vsync, ..Default::default() };
    eframe::run_native(
        "PTZ Camera Control",
        options,
        Box::new(move |cc| Ok(Box::new(app::PtzApp::new(cc, cfg, screenshot)))),
    )
}
