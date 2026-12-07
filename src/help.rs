//! Help > Instructions & Tips: a scrolling window explaining every part of the app.

use eframe::egui::{self, RichText};

const SECTIONS: &[(&str, &[&str])] = &[
    (
        "Getting started",
        &[
            "Settings > Camera Setup: give each camera a name and its IP address (VISCA over IP, TCP port 5678). Up to 8 cameras.",
            "Click a camera's name to control it. The dot on its button is green when the app is connected to it.",
            "Every camera stays connected, so switching is instant and the window always shows the camera's real settings.",
            "View > Compact / Advanced switches between the controls only and the full window with exposure, colour and the OSD menu.",
        ],
    ),
    (
        "Moving the camera",
        &[
            "Hold an arrow to pan/tilt. Home centres the camera, with auto focus switched on first. Hold Zoom In/Out or Focus In/Out to zoom or focus.",
            "Right mouse button on an arrow, zoom or focus button: move at the right-click speed while held (slow by default; set pan/tilt, zoom and focus separately in App Settings).",
            "Shift + click: one Step (the smallest move; size set in App Settings).",
            "Mouse wheel over the zoom or focus buttons: one Step per notch (can be switched off in App Settings).",
            "Speeds (Control/Speed Options) are remembered. Choosing \"Step\" makes every click a single small step.",
            "Pan/Tilt Speed Lock keeps tilt at the same speed as pan.",
        ],
    ),
    (
        "Focus",
        &[
            "The AUTO FOCUS button shows the camera's real state; click it to switch auto focus on or off.",
            "With auto focus off, focus is locked: zooming won't refocus. Focus In/Out switch auto focus off first.",
            "App Settings > \"Zoom turns AF on\": zooming switches auto focus on (handy for quick reframes).",
        ],
    ),
    (
        "Presets",
        &[
            "Click a preset to go there. It moves at the Preset speed (pan/tilt and zoom), with auto focus on during the move, then sets the focus saved with the preset.",
            "To save: click SET (it turns red), click a preset, type a name and press Enter. Esc or SET again cancels.",
            "Presets remember focus, and exposure too when \"Store exposure settings with each PTZ preset\" is ticked.",
            "Right-click a preset's picture to clear it.",
            "A preset saved from another controller: the first recall uses the camera's own move and the app learns the position; after that it uses the Preset speed. To always use the camera's own moves, untick \"Presets move at the Preset speed\" in App Settings.",
            "Moving, zooming or focusing during a preset move cancels the rest of it, so nothing undoes what you just did.",
        ],
    ),
    (
        "Click-to-frame (wide picture)",
        &[
            "Zoom the camera all the way out and point it at the middle of the room. Click the framing button (next to the picture button at the top), then \"Set\": the app takes a still picture and remembers where the camera was.",
            "Drag a box over the picture: the camera pans, tilts and zooms to show that box, with auto focus on. A plain click centres on that spot without changing the zoom.",
            "The white box on the picture shows where the camera is pointing now.",
            "\"Calibrate\" (once per camera, after Set): the camera makes a few small moves and zooms while the app compares pictures, so boxes land more accurately. It takes about half a minute and returns to where it was.",
            "\"Reset\" forgets the picture and calibration. Each camera has its own.",
        ],
    ),
    (
        "Exposure, colour and white balance",
        &[
            "Pick values from the lists or use Up/Down. Changes are read back from the camera, so what you see is what the camera has.",
            "White balance: choose Color Temperature (K) to set 2500-8000 K by number, or Manual for red/blue gain.",
            "OSD Menu Control: Menu opens or closes the camera's on-screen menu; the arrows move in it, Enter selects, Back goes back.",
        ],
    ),
    (
        "Keyboard shortcuts",
        &[
            "Settings > Keyboard Shortcuts (Macros): pick a key for any camera, preset, move, zoom, focus or auto focus.",
            "Defaults: F1-F9 presets, W/A/S/D move, Q/E zoom.",
            "Hold a movement key to keep moving. Choose whether shortcuts work only while this window is in front or in any program.",
            "Shortcuts never fire while you're typing in a text box.",
        ],
    ),
    (
        "OBS link",
        &[
            "Settings > OBS Link: switch it on, press \"Fill in from this computer's OBS\" (or type OBS's address, port and WebSocket password), then pick the OBS source or scene for each camera.",
            "A camera that's showing in OBS's Program can't be moved: its button turns red with LIVE.",
            "Double-click a live camera's name to allow moving it anyway: its button flashes. Clicking any camera name locks it again.",
            "\"Camera selection follows OBS's Preview\": in Studio Mode, the camera in Preview is selected automatically.",
            "If the app can't reach OBS, nothing is blocked; the status bar says so.",
        ],
    ),
    (
        "Tips",
        &[
            "Drag a window edge to make everything bigger or smaller; the layout always fits without scroll bars.",
            "The picture button at the top shows a still from the selected camera that refreshes every half second.",
            "The status bar shows the camera's connection, its focus state and anything the app needs to tell you.",
            "Settings are saved as you go, in %APPDATA%\\PTZ Control Rust\\config.json.",
        ],
    ),
];

pub fn show(ctx: &egui::Context, open: &mut bool) {
    egui::Window::new("Instructions & Tips")
        .open(open)
        .collapsible(false)
        .resizable(true)
        .default_size([560.0, 560.0])
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (title, lines) in SECTIONS {
                    ui.add_space(6.0);
                    ui.label(RichText::new(*title).strong().size(15.0).color(egui::Color32::from_rgb(0x6a, 0xb4, 0xff)));
                    for l in *lines {
                        ui.horizontal_wrapped(|ui| {
                            ui.label("•");
                            ui.label(*l);
                        });
                    }
                }
            });
        });
}
