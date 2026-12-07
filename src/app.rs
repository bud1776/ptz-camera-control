//! The window: camera picker, movement pad, focus, presets, speeds and the advanced panel.
//! Layout follows the original: control column on the left, speed options and picture
//! settings on the right (advanced view).

use crate::camera::{CamEvent, CamState, Camera, Cmd};
use crate::config::{CameraCfg, Config, MacroBinding, CAMERA_SLOTS, PRESET_SLOTS};
use crate::dropdown::dropdown;
use crate::winpos;
use crate::preview::{self, Preview};
use crate::visca::{self, Field, Value};
use eframe::egui::{
    self, Align2, Color32, FontId, Key, Margin, Rect, Response, RichText, Sense, Shape, Stroke,
    TextureHandle, Ui, Vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

const BG: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
const GROUP_BORDER: Color32 = Color32::from_rgb(0x1f, 0x1f, 0x1f);
const BTN: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);
const BTN_HOVER: Color32 = Color32::from_rgb(0xa6, 0xa6, 0xa6);
const BTN_DOWN: Color32 = Color32::from_rgb(0x47, 0x47, 0x47);
const BTN_OFF: Color32 = Color32::from_rgb(0x4a, 0x4a, 0x4a);
const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x80, 0xd6);
const AF_ON: Color32 = Color32::from_rgb(0x2e, 0x9e, 0x4f);
const SET_RED: Color32 = Color32::from_rgb(0xd0, 0x2b, 0x2b);
const DIM: Color32 = Color32::from_rgb(0xb0, 0xb0, 0xb0);
const GOOD: Color32 = Color32::from_rgb(0x4c, 0xd9, 0x64);
const BAD: Color32 = Color32::from_rgb(0xe0, 0x4a, 0x4a);
/// A camera that's live in OBS (moving it is blocked).
const LIVE_RED: Color32 = Color32::from_rgb(0xa8, 0x1e, 0x1e);
const LIVE_RED_BRIGHT: Color32 = Color32::from_rgb(0xff, 0x55, 0x55);
/// The darker half of an unlocked live camera's flashing.
const LIVE_RED_DIM: Color32 = Color32::from_rgb(0x5a, 0x12, 0x12);

const LEFT_WIDTH: f32 = 400.0;
/// Width of the label column in the Exposure box.
const LABEL_W: f32 = 112.0;
/// How far the preset buttons sit inside the Control box (frame line + inner margin).
const PRESET_INSET: f32 = 7.0;

/// Width the layout is designed for, in points (the height is measured from the content).
pub fn design_width(advanced: bool) -> f32 {
    if advanced {
        830.0
    } else {
        430.0
    }
}

/// First guess of the content height before it has been measured.
pub fn design_height_guess(cfg: &Config, advanced: bool) -> f32 {
    let h = if advanced { cfg.design_h_advanced } else { cfg.design_h_compact };
    if h > 100.0 {
        h
    } else if advanced {
        800.0
    } else {
        1000.0
    }
}

#[derive(Clone, Copy)]
enum Icon {
    Arrow(f32, f32),
    Home,
    Magnifier(bool),
    Sign(bool),
    Monitor,
    /// Click-to-frame: corner brackets with a box inside.
    Frame,
    Label(&'static str),
}

/// Work the click-to-frame window is doing in the background.
enum FrameJob {
    /// Taking the wide picture: the camera's pose when "Set" was clicked.
    Capture { slot: usize, pan_tilt: Option<(i16, i16)>, zoom: u16, rx: std::sync::mpsc::Receiver<Result<image::DynamicImage, String>> },
    Calibrate(crate::framing::Calibration),
}

pub struct PtzApp {
    cfg: Config,
    cams: Vec<Option<Camera>>,
    preview: Option<Preview>,
    preview_tex: Option<TextureHandle>,
    preview_seq: u64,
    thumbs: HashMap<(usize, usize), (u64, Option<TextureHandle>)>,
    holds: HashMap<&'static str, bool>,
    /// Arrow buttons currently driving the camera (they send "stop" when let go).
    /// (button id -> the camera slot it was sent to, so the stop goes to that camera)
    driving: HashMap<&'static str, usize>,
    set_mode: bool,
    editing: Option<(usize, String, bool)>,
    show_camera_setup: bool,
    camera_edit: Vec<CameraCfg>,
    show_app_settings: bool,
    show_about: bool,
    show_help: bool,
    /// Click-to-frame window (its own OS window) and its state.
    show_frame: bool,
    frame_tex: Option<(usize, u64, TextureHandle)>,
    frame_version: u64,
    frame_drag: Option<(f32, f32)>,
    frame_job: Option<FrameJob>,
    frame_status: String,
    popup_test_frames: u32,
    /// When the app started (check runs wait a moment of real time before the screenshot).
    started: std::time::Instant,
    popup_test_log: String,
    /// Check runs only: the click-to-frame picture to show instead of the saved one.
    frame_image_override: Option<PathBuf>,
    message: Option<String>,
    screenshot: Option<PathBuf>,
    frames: u32,
    shot_requested: bool,
    advanced: bool,
    /// Screen pixels per design point: the whole UI is drawn at this scale, chosen so the
    /// layout exactly fills the window (no scroll bars, everything always visible).
    ui_ppp: f32,
    /// The design size the window was last fitted to.
    design: Vec2,
    /// Window client size in pixels seen last frame.
    last_px: Vec2,
    /// Lowest point reached by the content this frame (points).
    content_bottom: f32,
    /// Wheel notches not yet used, per button group.
    wheel_acc: HashMap<&'static str, f32>,
    /// Keyboard shortcut presses and releases (from the keyboard hook).
    key_rx: Option<std::sync::mpsc::Receiver<crate::hotkeys::KeyEvent>>,
    /// Shortcut keys being held: key -> action.
    keys_held: HashMap<u32, String>,
    /// Shortcut actions currently driving a camera (they stop it when let go).
    /// (action -> the camera slot it was sent to)
    macro_driving: HashMap<String, usize>,
    show_macros: bool,
    /// The action waiting for a key to be pressed in the shortcuts window.
    capture: Option<String>,
    /// OBS link (None in a check run).
    obs: Option<crate::obs::Obs>,
    show_obs: bool,
    /// The camera last picked because it was in OBS's Preview (selection only follows changes,
    /// so choosing another camera by hand isn't undone while Preview stays the same).
    last_preview_pick: Option<usize>,
    /// A live camera unlocked by double-clicking its name: it may be moved while live in OBS.
    /// Ends when any camera name is clicked, the selection changes on its own (OBS Preview,
    /// shortcut), or the camera stops being live.
    live_unlocked: Option<usize>,
    /// A movement was refused because the camera is live in OBS: (camera slot, when).
    blocked_at: std::cell::Cell<Option<(usize, std::time::Instant)>>,
}

impl PtzApp {
    pub fn new(cc: &eframe::CreationContext<'_>, cfg: Config, screenshot: Option<PathBuf>) -> Self {
        style(&cc.egui_ctx);
        let advanced = cfg.always_advanced || cfg.advanced_view;
        let check_run = screenshot.is_some();
        let mut app = PtzApp {
            cfg,
            cams: (0..CAMERA_SLOTS).map(|_| None).collect(),
            preview: if check_run { None } else { Some(Preview::start()) },
            preview_tex: None,
            preview_seq: 0,
            thumbs: HashMap::new(),
            holds: HashMap::new(),
            driving: Default::default(),
            set_mode: false,
            editing: None,
            show_camera_setup: false,
            camera_edit: Vec::new(),
            show_app_settings: false,
            show_about: false,
            show_help: false,
            show_frame: false,
            frame_tex: None,
            frame_version: 0,
            frame_drag: None,
            frame_job: None,
            frame_status: String::new(),
            popup_test_frames: 0,
            started: std::time::Instant::now(),
            popup_test_log: String::new(),
            frame_image_override: None,
            message: None,
            screenshot,
            frames: 0,
            shot_requested: false,
            advanced,
            ui_ppp: 0.0,
            design: Vec2::ZERO,
            last_px: Vec2::ZERO,
            content_bottom: 0.0,
            wheel_acc: HashMap::new(),
            key_rx: if check_run { None } else { Some(crate::hotkeys::start(&cc.egui_ctx)) },
            keys_held: HashMap::new(),
            macro_driving: Default::default(),
            show_macros: false,
            capture: None,
            obs: if check_run { None } else { Some(crate::obs::Obs::start(&cc.egui_ctx)) },
            show_obs: false,
            last_preview_pick: None,
            live_unlocked: None,
            blocked_at: std::cell::Cell::new(None),
        };
        app.configure_obs();
        // Start at the remembered size: design points × saved scale × this monitor's scaling.
        let native = cc.egui_ctx.native_pixels_per_point().unwrap_or(1.0);
        app.ui_ppp = app.cfg.ui_scale.clamp(winpos::MIN_SCALE, 4.0) * native;
        app.design = Vec2::new(design_width(advanced), design_height_guess(&app.cfg, advanced));
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // A check run never touches the network; a normal start connects every camera.
        if !check_run {
            app.sync_workers();
        }
        if app.sample_view() {
            // Sample data for checking the look of a populated window (never saved).
            for (i, n) in ["Main Cam", "Side Cam", "Fixed Cam"].iter().enumerate() {
                app.cfg.cameras[i].name = n.to_string();
                app.cfg.cameras[i].ip = format!("192.168.1.{}", 80 + i);
            }
            for (i, n) in ["Stage wide", "Half Chapel", "", "Stage with screens", "Pulpit Medium", "Pulpit", "Full Chapel", "Stage - tight", "Full Stage"]
                .iter()
                .enumerate()
            {
                app.cfg.presets[0][i].name = n.to_string();
                app.cfg.presets[0][i].saved = !n.is_empty();
                app.cfg.presets[0][i].focus = Some(0x1200);
            }
            app.cfg.active = 0;
            app.cfg.pan_speed = 0;
            if std::env::var_os("PTZ_SAMPLE_MACROS").is_some() {
                app.show_macros = true;
                app.cfg.macros = crate::config::default_macros();
            }
            if let Some(pic) = std::env::var_os("PTZ_SAMPLE_FRAME") {
                // Click-to-frame window with a given picture, as if Set (not calibrated).
                app.show_frame = true;
                app.frame_image_override = Some(PathBuf::from(pic));
                app.cfg.frames[0] = Some(crate::config::FrameRef { pan_tilt: Some((-120, 35)), zoom: 0, ..Default::default() });
            }
            if std::env::var_os("PTZ_SAMPLE_SETTINGS").is_some() {
                app.show_app_settings = true;
            }
            if std::env::var_os("PTZ_SAMPLE_HELP").is_some() {
                app.show_help = true;
            }
            if std::env::var_os("PTZ_SAMPLE_OBS").is_some() {
                // Main Cam live in OBS, Side Cam linked to a scene that isn't.
                app.cfg.obs_enabled = true;
                app.cfg.obs_links[0] = "Main Cam SDI".into();
                app.cfg.obs_links[1] = "Side Camera".into();
                app.obs = Some(crate::obs::Obs::detached(crate::obs::ObsState {
                    connected: true,
                    status: "Connected (obs-websocket 5.7.6)".into(),
                    sources: vec!["Main Cam SDI".into(), "Side SDI".into()],
                    scenes: vec!["Main camera".into(), "Side Camera".into()],
                    active: [("Main Cam SDI".to_string(), Some(true)), ("Side Camera".to_string(), Some(false))].into_iter().collect(),
                    program: Some("Main camera".into()),
                    studio_mode: Some(true),
                    preview: Some("Side Camera".into()),
                    preview_items: vec!["Side SDI".into()],
                }));
                app.cfg.obs_follow_preview = true;
                app.show_obs = true;
                if std::env::var_os("PTZ_SAMPLE_UNLOCK").is_some() {
                    // Main Cam live but unlocked by a double-click; Preview not followed.
                    app.cfg.obs_follow_preview = false;
                    app.show_obs = false;
                    app.live_unlocked = Some(0);
                }
            }            if std::env::var_os("PTZ_SAMPLE_SET").is_some() {
                app.set_mode = true;
                app.editing = Some((1, "Half Chapel".into(), false));
            }
        }
        app
    }

    /// Screenshot runs with PTZ_SAMPLE set show sample cameras and presets.
    fn sample_view(&self) -> bool {
        self.screenshot.is_some() && std::env::var_os("PTZ_SAMPLE").is_some()
    }

    fn save_cfg(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        if let Err(e) = self.cfg.save() {
            self.message = Some(format!("Couldn't save settings: {e}"));
        }
    }

    fn sync_workers(&mut self) {
        for i in 0..CAMERA_SLOTS {
            let ip = self.cfg.cameras[i].ip.trim().to_string();
            let keep = matches!(&self.cams[i], Some(c) if c.address == ip);
            if !keep {
                self.cams[i] = if ip.is_empty() { None } else { Some(Camera::spawn(&ip, i == self.cfg.active)) };
                if let Some(c) = &self.cams[i] {
                    c.send(Cmd::SetLockWhenAfOff(!self.cfg.af_on_zoom));
                }
            }
        }
    }

    /// Tell every camera whether AF off should also lock focus (when "Zoom turns AF on" is off).
    fn send_lock_setting(&self) {
        for c in self.cams.iter().flatten() {
            c.send(Cmd::SetLockWhenAfOff(!self.cfg.af_on_zoom));
        }
    }

    fn send(&self, c: Cmd) {
        self.send_to(self.cfg.active, c);
    }

    fn send_to(&self, slot: usize, c: Cmd) {
        // OBS link: a camera that's live in OBS's Program isn't moved. Stops always go through,
        // so a move already under way (started before it went live) still ends when let go.
        if moves_camera(&c) && self.live_in_obs(slot).is_some() && self.live_unlocked != Some(slot) {
            self.blocked_at.set(Some((slot, std::time::Instant::now())));
            return;
        }
        if let Some(Some(cam)) = self.cams.get(slot) {
            cam.send(c);
        }
    }

    /// The OBS source or scene this camera is linked to, when it's showing in OBS's Program.
    fn live_in_obs(&self, slot: usize) -> Option<&str> {
        if !self.cfg.obs_enabled {
            return None;
        }
        let name = self.cfg.obs_links.get(slot)?.as_str();
        if name.trim().is_empty() {
            return None;
        }
        self.obs.as_ref().filter(|o| o.is_live(name)).map(|_| name)
    }

    /// The camera in OBS's Preview: the cameras whose linked source or scene is in the Preview
    /// scene; the selected one if it's among them, otherwise the first. None outside Studio Mode
    /// or when no linked camera is in Preview.
    fn camera_in_preview(&self) -> Option<usize> {
        if !self.cfg.obs_enabled || !self.cfg.obs_follow_preview {
            return None;
        }
        let st = self.obs.as_ref()?.state.lock().unwrap();
        let hits: Vec<usize> = (0..CAMERA_SLOTS)
            .filter(|&i| {
                let link = self.cfg.obs_links[i].trim();
                !link.is_empty() && !self.cfg.cameras[i].ip.trim().is_empty() && st.in_preview(link)
            })
            .collect();
        if hits.contains(&self.cfg.active) {
            Some(self.cfg.active)
        } else {
            hits.first().copied()
        }
    }

    /// "Camera selection follows OBS's Preview": when the camera in Preview changes, select it.
    fn follow_obs_preview(&mut self) {
        let pick = self.camera_in_preview();
        if pick != self.last_preview_pick {
            self.last_preview_pick = pick;
            if let Some(i) = pick {
                self.select_camera(i);
            }
        }
    }

    /// Hand the current OBS settings to the OBS link.
    fn configure_obs(&self) {
        if let Some(o) = &self.obs {
            o.configure(crate::obs::ObsSettings {
                enabled: self.cfg.obs_enabled,
                host: self.cfg.obs_host.clone(),
                port: self.cfg.obs_port,
                password: self.cfg.obs_password.clone(),
                names: self.cfg.obs_links.iter().filter(|n| !n.trim().is_empty()).cloned().collect(),
                follow_preview: self.cfg.obs_follow_preview,
            });
        }
    }

    fn select_camera(&mut self, i: usize) {
        if i == self.cfg.active {
            return;
        }
        // Switching cameras (by hand, shortcut or OBS Preview) locks an unlocked live camera.
        self.live_unlocked = None;
        if let Some(c) = &self.cams[self.cfg.active] {
            c.send(Cmd::SetActive(false));
        }
        self.cfg.active = i;
        if let Some(c) = &self.cams[i] {
            c.send(Cmd::SetActive(true));
        }
        self.exit_set_mode();
        self.preview_tex = None;
        self.save_cfg();
    }

    fn set_view(&mut self, _ctx: &egui::Context, advanced: bool) {
        self.advanced = advanced;
        self.cfg.advanced_view = advanced;
        self.design.y = design_height_guess(&self.cfg, advanced);
        self.save_cfg();
        // The window is refitted to the new layout at the same scale in `fit_window`.
    }

    /// Fit the whole UI to the window. The UI scale (pixels per design point) follows the
    /// window when the person resizes it, or when Windows rescales it on another monitor; when
    /// the layout itself changes size (view switch, preview), the window follows the layout at
    /// the same scale. Runs at the start of every frame.
    fn fit_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let ppp = ctx.pixels_per_point();
        let screen = ctx.input(|i| i.screen_rect());
        let px = Vec2::new((screen.width() * ppp).round(), (screen.height() * ppp).round());
        let wanted_design = Vec2::new(design_width(self.advanced), self.design.y);
        let design_changed = (wanted_design - self.design).abs().max_elem() > 0.5;
        let busy = winpos::mouse_button_down();
        if design_changed {
            self.design = wanted_design;
            winpos::set_design(self.design.x, self.design.y);
            let target = self.design * self.ui_ppp;
            winpos::set_client_size(frame, target.x.round() as i32, target.y.round() as i32);
        } else if (px - self.last_px).abs().max_elem() > 1.5 && px.x > 50.0 && px.y > 50.0 && self.last_px != Vec2::ZERO {
            // The person resized the window, or Windows rescaled it for another monitor.
            self.ui_ppp = (px.x / self.design.x).min(px.y / self.design.y);
        } else if self.last_px == Vec2::ZERO && px.x > 50.0 {
            self.ui_ppp = (px.x / self.design.x).min(px.y / self.design.y);
            winpos::set_design(self.design.x, self.design.y);
        }
        self.last_px = px;
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let zoom = self.ui_ppp / native;
        if (ctx.zoom_factor() - zoom).abs() > 0.0005 {
            ctx.set_zoom_factor(zoom);
        }
        // Remember the scale relative to the monitor's own scaling for the next start.
        if !busy && self.screenshot.is_none() {
            let mon = winpos::monitor_scale().unwrap_or(native);
            let scale = (self.ui_ppp / mon * 100.0).round() / 100.0;
            if (scale - self.cfg.ui_scale).abs() >= 0.01 && self.frames % 30 == 0 {
                self.cfg.ui_scale = scale;
                self.save_cfg();
            }
        }
    }

    /// After drawing: the height the layout really needs. When it changes (view switch,
    /// preview on/off, first start) the window is refitted next frame.
    fn measure_layout(&mut self, bottom_panel_h: f32) {
        let needed = (self.content_bottom + 8.0 + bottom_panel_h).ceil();
        if needed > 100.0 && (needed - self.design.y).abs() > 1.0 {
            self.design.y = needed;
            // Force a refit at the same scale.
            self.design.x = -1.0;
            if self.advanced {
                self.cfg.design_h_advanced = needed;
            } else {
                self.cfg.design_h_compact = needed;
            }
        }
    }

    /// A movement button: (pressed now, let go now). Once pressed, it stays held until the
    /// mouse button is really released, wherever the pointer goes. (The UI library's own "held"
    /// state could drop mid-hold: after a small mouse wobble or a moment of holding it keeps
    /// only its drag tracking, which a redraw or a resize of the window can lose, and the camera
    /// then got a stop while the person was still holding the button.)
    fn hold(&mut self, id: &'static str, resp: &Response) -> (bool, bool) {
        let was = self.holds.get(id).copied().unwrap_or(false);
        let down = if was {
            // Windows' own mouse state as well, so a release the window never heard about
            // (another window took over) can't leave the camera moving.
            resp.ctx.input(|i| i.pointer.any_down()) && (!cfg!(windows) || winpos::mouse_button_down())
        } else {
            resp.is_pointer_button_down_on()
        };
        let prev = self.holds.insert(id, down).unwrap_or(false);
        (down && !prev, !down && prev)
    }

    /// Handle shortcut key presses/releases since the last frame.
    fn handle_keys(&mut self, ctx: &egui::Context, st: &CamState) {
        let Some(rx) = &self.key_rx else { return };
        let mut events: Vec<_> = rx.try_iter().collect();
        if !cfg!(windows) {
            // Mac (and others): no system-wide keyboard reader, so the window's own key presses
            // are used (shortcuts work while this window is in front), as Windows key codes so
            // saved shortcuts mean the same keys on both.
            events.extend(ctx.input(|i| {
                i.raw
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Key { key, pressed, repeat: false, modifiers, .. } => vk_of(*key).map(|vk| crate::hotkeys::KeyEvent { vk, down: *pressed, ctrl: modifiers.ctrl || modifiers.mac_cmd, shift: modifiers.shift, alt: modifiers.alt }),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            }));
        }
        for ev in events {
            if crate::hotkeys::is_modifier(ev.vk) {
                continue;
            }
            // Assigning a key in the shortcuts window.
            if let Some(action) = self.capture.clone() {
                if ev.down && winpos::is_foreground() {
                    self.capture = None;
                    if ev.vk != 0x1B {
                        // One key combination runs one action: take it from any other action.
                        let b = MacroBinding { action: action.clone(), vk: ev.vk, ctrl: ev.ctrl, shift: ev.shift, alt: ev.alt };
                        self.cfg.macros.retain(|m| m.action != action && !(m.vk == b.vk && m.ctrl == b.ctrl && m.shift == b.shift && m.alt == b.alt));
                        self.cfg.macros.push(b);
                        self.save_cfg();
                    }
                }
                continue;
            }
            if !ev.down {
                if let Some(action) = self.keys_held.remove(&ev.vk) {
                    self.run_macro(&action, false, st);
                }
                continue;
            }
            if self.keys_held.contains_key(&ev.vk) {
                continue; // key repeat while held
            }
            if !self.cfg.macros_enabled || self.show_macros {
                continue;
            }
            let front = winpos::is_foreground();
            if !self.cfg.macros_global && !front {
                continue;
            }
            // Typing in a text box (preset name, camera setup) is never a shortcut.
            // (Only a text box counts: a button that took the keyboard focus, e.g. after Tab or an
            // arrow key, used to block every shortcut.)
            if front && (typing_in_text_box(ctx) || self.editing.is_some()) {
                continue;
            }
            let found = self
                .cfg
                .macros
                .iter()
                .find(|m| m.vk == ev.vk && m.ctrl == ev.ctrl && m.shift == ev.shift && m.alt == ev.alt)
                .map(|m| m.action.clone());
            if let Some(action) = found {
                self.keys_held.insert(ev.vk, action.clone());
                self.run_macro(&action, true, st);
            }
        }
    }

    /// Run a shortcut action: `down` = key pressed, otherwise released.
    fn run_macro(&mut self, action: &str, down: bool, st: &CamState) {
        // Letting go of a moving shortcut stops the camera it started, even if another camera
        // was selected meanwhile (before, the stop went to the newly selected camera and the
        // first one kept moving).
        if !down {
            if let Some(cam) = self.macro_driving.remove(action) {
                self.send_to(cam, stop_for(action));
            }
            return;
        }
        let has_cam = self.cams[self.cfg.active].is_some();
        if let Some(n) = action.strip_prefix("cam").and_then(|n| n.parse::<usize>().ok()) {
            if down && (1..=CAMERA_SLOTS).contains(&n) && !self.cfg.cameras[n - 1].ip.trim().is_empty() {
                self.select_camera(n - 1);
            }
            return;
        }
        if !has_cam {
            return;
        }
        if let Some(n) = action.strip_prefix("preset").and_then(|n| n.parse::<usize>().ok()) {
            if down && (1..=PRESET_SLOTS).contains(&n) && !self.set_mode {
                self.recall_preset(n - 1);
            }
            return;
        }
        let dir = match action {
            "up" => Some((0, 1)),
            "down" => Some((0, -1)),
            "left" => Some((-1, 0)),
            "right" => Some((1, 0)),
            "upleft" => Some((-1, 1)),
            "upright" => Some((1, 1)),
            "downleft" => Some((-1, -1)),
            "downright" => Some((1, -1)),
            _ => None,
        };
        if let Some((dx, dy)) = dir {
            let pan_step = self.cfg.pan_speed == 0;
            let tilt_step = if self.cfg.pan_tilt_lock { pan_step } else { self.cfg.tilt_speed == 0 };
            if down {
                if (dx != 0 && pan_step) || (dy != 0 && tilt_step) {
                    let sp = if self.cfg.reverse_pan_steps { -1 } else { 1 };
                    let stt = if self.cfg.reverse_tilt_steps { -1 } else { 1 };
                    self.send(Cmd::StepPanTilt { dpan: dx * self.cfg.step_pan * sp, dtilt: dy * self.cfg.step_tilt * stt });
                } else {
                    let ps = self.cfg.pan_speed.max(1);
                    let ts = if self.cfg.pan_tilt_lock { ps.min(visca::TILT_SPEED_MAX) } else { self.cfg.tilt_speed.max(1) };
                    self.send(Cmd::PanTiltDrive { pan_speed: ps, tilt_speed: ts, pan_dir: dx as i8, tilt_dir: dy as i8 });
                    self.macro_driving.insert(action.to_string(), self.cfg.active);
                }
            }
            return;
        }
        match action {
            "home" if down => self.go_home(st),
            "af" if down => self.send(Cmd::SetAutoFocus(st.af != Some(true))),
            "zoomin" | "zoomout" => {
                let d: i8 = if action == "zoomin" { 1 } else { -1 };
                if down {
                    if self.cfg.af_on_zoom && st.af != Some(true) {
                        self.send(Cmd::SetAutoFocus(true));
                    }
                    if self.cfg.zoom_speed == 0 {
                        self.send(Cmd::StepZoom(d as i32 * self.cfg.step_zoom));
                    } else {
                        self.send(Cmd::ZoomDrive { dir: d, speed: self.cfg.zoom_speed });
                        self.macro_driving.insert(action.to_string(), self.cfg.active);
                    }
                }
            }
            "focusin" | "focusout" => {
                // Focus In = nearer = lower focus number (measured).
                let d: i8 = if action == "focusin" { -1 } else { 1 };
                if down {
                    if self.cfg.focus_speed == 0 {
                        let rev = if self.cfg.reverse_focus_steps { -1 } else { 1 };
                        self.send(Cmd::StepFocus(d as i32 * rev * self.cfg.step_focus));
                    } else {
                        self.send(Cmd::FocusDrive { dir: d, speed: self.cfg.focus_speed });
                        self.macro_driving.insert(action.to_string(), self.cfg.active);
                    }
                }
            }
            _ => {}
        }
    }

    /// Home: auto focus on first (requested), then the move, so the lens focuses on the way.
    fn go_home(&mut self, st: &CamState) {
        if st.af != Some(true) {
            self.send(Cmd::SetAutoFocus(true));
        }
        self.send(Cmd::Send(visca::home()));
    }

    /// Point a camera at a box drawn on its click-to-frame picture (corners as fractions).
    fn frame_to(&mut self, slot: usize, a: (f32, f32), b: (f32, f32)) {
        if let (Some(_), Ok(log)) = (&self.screenshot, std::env::var("PTZ_TEST_FRAME_LOG")) {
            // Check runs only: the box the app used.
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
                let _ = writeln!(f, "box {:.4} {:.4} {:.4} {:.4}", a.0, a.1, b.0, b.1);
            }
        }
        let Some(r) = self.cfg.frames.get(slot).cloned().flatten() else { return };
        let m = crate::framing::Model::of(&r, self.cfg.reverse_pan_steps, self.cfg.reverse_tilt_steps);
        let (pan_tilt, zoom) = crate::framing::target_for_box(&r, &m, a, b);
        if self.live_in_obs(slot).is_some() && self.live_unlocked != Some(slot) {
            self.frame_status = "Live in OBS – not moved (double-click its name to allow).".into();
        }
        self.send_to(slot, Cmd::FrameTo { pan_tilt, zoom, speed: self.cfg.preset_speed, af: true });
    }

    /// Background work of the click-to-frame window: taking the picture, calibrating.
    fn tick_frame_job(&mut self, states: &[Option<CamState>]) {
        let Some(job) = self.frame_job.take() else { return };
        match job {
            FrameJob::Capture { slot, pan_tilt, zoom, rx } => match rx.try_recv() {
                Ok(Ok(img)) => {
                    let path = Config::frame_path(slot);
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    match img.to_rgb8().save_with_format(&path, image::ImageFormat::Jpeg) {
                        Ok(()) => {
                            // A new picture means a new reference: earlier calibration no longer fits.
                            self.cfg.frames[slot] = Some(crate::config::FrameRef { pan_tilt, zoom, ..Default::default() });
                            self.frame_version += 1;
                            self.save_cfg();
                            self.frame_status = "Picture set. Drag a box on it to frame the camera; Calibrate makes it more accurate.".into();
                        }
                        Err(e) => self.frame_status = format!("Couldn't save the picture: {e}"),
                    }
                }
                Ok(Err(e)) => self.frame_status = format!("Couldn't get the camera's picture ({e})."),
                Err(std::sync::mpsc::TryRecvError::Empty) => self.frame_job = Some(FrameJob::Capture { slot, pan_tilt, zoom, rx }),
                Err(_) => self.frame_status = "Couldn't get the camera's picture.".into(),
            },
            FrameJob::Calibrate(mut cal) => {
                let slot = cal.slot;
                let (Some(st), Some(Some(cam))) = (states.get(slot).cloned().flatten(), self.cams.get(slot)) else {
                    self.frame_status = "Calibration stopped: the camera isn't connected.".into();
                    return;
                };
                let address = cam.address.clone();
                match cal.tick(&st, &address) {
                    crate::framing::CalAction::Nothing => {
                        self.frame_status = cal.status.clone();
                        self.frame_job = Some(FrameJob::Calibrate(cal));
                    }
                    crate::framing::CalAction::Move(c) => {
                        self.send_to(slot, c);
                        self.frame_status = cal.status.clone();
                        self.frame_job = Some(FrameJob::Calibrate(cal));
                    }
                    crate::framing::CalAction::Done(r, msg) => {
                        self.cfg.frames[slot] = Some(r);
                        self.save_cfg();
                        self.frame_status = msg;
                    }
                    crate::framing::CalAction::Failed(msg) => {
                        // Back to where the picture was taken.
                        if let Some(r) = self.cfg.frames[slot].clone() {
                            self.send_to(slot, Cmd::FrameTo { pan_tilt: r.pan_tilt, zoom: Some(r.zoom), speed: 24, af: false });
                        }
                        self.frame_status = msg;
                    }
                }
            }
        }
    }

    /// The click-to-frame window (its own window): the selected camera's wide picture, Set /
    /// Calibrate / Reset, and dragging a box to point the camera.
    fn ui_framing_window(&mut self, ctx: &egui::Context, states: &[Option<CamState>]) {
        if !self.show_frame {
            return;
        }
        let slot = self.cfg.active;
        let name = self.cfg.cameras[slot].name.clone();
        let builder = egui::ViewportBuilder::default().with_title(format!("Click-to-frame – {name}")).with_inner_size([1000.0, 660.0]);
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("click-to-frame"), builder, |ctx, _class| {
            let st = states.get(slot).cloned().flatten();
            let reference = self.cfg.frames.get(slot).cloned().flatten();
            let busy = self.frame_job.is_some();
            // Same handling as the main window: when the window moves to a monitor with other
            // scaling it takes the size Windows suggests (winpos::track_popup, also the minimum
            // size, 480 x 340 at 100 %), and the contents are drawn at that monitor's scaling
            // (and the main window's size preference) here, not by the window library.
            let mon = crate::winpos::track_popup("Click-to-frame", 480, 340).unwrap_or_else(|| ctx.pixels_per_point());
            let scale = (mon * self.cfg.ui_scale.clamp(winpos::MIN_SCALE, 4.0) / ctx.pixels_per_point()).clamp(0.25, 8.0);
            let full = Rect::from_min_size(egui::Pos2::ZERO, ctx.screen_rect().size() / scale);
            let area = egui::Area::new(egui::Id::new("click-to-frame-area")).fixed_pos(egui::Pos2::ZERO).order(egui::Order::Background).show(ctx, |ui| {
                // Drawing is limited to the whole (scaled) window, not the unscaled screen size.
                ui.set_clip_rect(full);
                ui.set_min_size(full.size());
                ui.set_max_size(full.size());
                ui.painter().rect_filled(full, 0.0, ui.visuals().panel_fill);
                let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(full.shrink(8.0)).layout(egui::Layout::top_down(egui::Align::Min)));
            inner.vertical(|ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).strong().size(15.0));
                    ui.separator();
                    let connected = st.as_ref().is_some_and(|s| s.connected && s.zoom.is_some());
                    let set = ui
                        .add_enabled(connected && !busy, egui::Button::new(if reference.is_some() { "Set again (take picture)" } else { "Set (take picture)" }))
                        .on_hover_text("Zoom the camera all the way out and centre it first.\nThe app takes a still picture and remembers where the camera is.");
                    if set.clicked() {
                        if let (Some(s), Some(Some(cam))) = (&st, self.cams.get(slot)) {
                            let (tx, rx) = std::sync::mpsc::channel();
                            let addr = cam.address.clone();
                            std::thread::spawn(move || {
                                let _ = tx.send(crate::preview::snapshot(&addr));
                            });
                            self.frame_job = Some(FrameJob::Capture { slot, pan_tilt: s.pan.zip(s.tilt), zoom: s.zoom.unwrap_or(0), rx });
                            self.frame_status = "Taking the picture…".into();
                        }
                    }
                    let cal = ui
                        .add_enabled(reference.is_some() && connected && !busy, egui::Button::new("Calibrate"))
                        .on_hover_text("The camera pans, tilts and zooms a little while the app compares pictures, so boxes land\nmore accurately. About half a minute; it goes back to the picture's view afterwards.");
                    if cal.clicked() {
                        if let Some(r) = &reference {
                            if self.live_in_obs(slot).is_some() && self.live_unlocked != Some(slot) {
                                self.frame_status = "This camera is live in OBS: calibrating would move it. Double-click its name to allow.".into();
                            } else {
                                let m = crate::framing::Model::of(r, self.cfg.reverse_pan_steps, self.cfg.reverse_tilt_steps);
                                self.frame_job = Some(FrameJob::Calibrate(crate::framing::Calibration::start(slot, r, &m)));
                            }
                        }
                    }
                    if busy && ui.button("Stop").clicked() {
                        self.frame_job = None;
                        self.frame_status = "Stopped.".into();
                    }
                    if ui.add_enabled(reference.is_some() && !busy, egui::Button::new("Reset")).on_hover_text("Forget this camera's picture and calibration.").clicked() {
                        self.cfg.frames[slot] = None;
                        let _ = std::fs::remove_file(Config::frame_path(slot));
                        self.frame_version += 1;
                        self.save_cfg();
                        self.frame_status = "Reset.".into();
                    }
                    ui.separator();
                    let cal_text = match &reference {
                        Some(r) if r.calibrated => RichText::new("calibrated").color(GOOD),
                        Some(_) => RichText::new("not calibrated (estimates)").color(Color32::from_rgb(0xff, 0xd2, 0x7f)),
                        None => RichText::new("no picture yet").color(DIM),
                    };
                    ui.label(cal_text);
                    if let Some(Some(r)) = self.cfg.frames.get_mut(slot) {
                        ui.separator();
                        let mut full = r.full_zoom.unwrap_or(crate::framing::DEFAULT_FULL_ZOOM);
                        ui.label("Lens:");
                        let changed = ui
                            .add(egui::DragValue::new(&mut full).range(2.0..=60.0).speed(0.2).suffix("x"))
                            .on_hover_text("The camera's optical zoom at full zoom: 30x for a PT30X, 20x for a PT20X, 12x for a PT12X.\nUsed for zoom levels beyond what calibration measured.")
                            .changed();
                        if changed {
                            r.full_zoom = Some(full);
                            self.save_cfg();
                        }
                    }
                });
                let hint = if reference.is_none() {
                    "Zoom this camera all the way out and centre it, then click Set."
                } else {
                    "Drag a box to frame it (auto focus on). Click to centre on a spot. White box = where the camera points now."
                };
                ui.label(RichText::new(if self.frame_status.is_empty() { hint } else { self.frame_status.as_str() }).color(DIM));
                ui.add_space(4.0);
            });
            inner.separator();
            inner.scope(|ui| {
                let Some(r) = reference.clone() else {
                    ui.centered_and_justified(|ui| ui.label(RichText::new("No picture for this camera yet.").color(DIM)));
                    return;
                };
                // The picture (loaded once per camera and version).
                let need = !matches!(&self.frame_tex, Some((s, v, _)) if *s == slot && *v == self.frame_version);
                if need {
                    let file = self.frame_image_override.clone().unwrap_or_else(|| Config::frame_path(slot));
                    self.frame_tex = image::open(file).ok().map(|img| {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let ci = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        (slot, self.frame_version, ctx.load_texture("click-to-frame", ci, egui::TextureOptions::LINEAR))
                    });
                }
                let Some((_, _, tex)) = &self.frame_tex else {
                    ui.label("The picture file is missing: click Set again.");
                    return;
                };
                let tex = tex.clone();
                let avail = ui.available_size();
                let aspect = tex.aspect_ratio();
                let size = if avail.x / avail.y > aspect { Vec2::new(avail.y * aspect, avail.y) } else { Vec2::new(avail.x, avail.x / aspect) };
                let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
                let p = ui.painter_at(rect);
                p.image(tex.id(), rect, Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)), Color32::WHITE);
                let to_frac = |pos: egui::Pos2| (((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0), ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0));
                let to_px = |f: (f32, f32)| egui::Pos2::new(rect.left() + f.0 * rect.width(), rect.top() + f.1 * rect.height());
                let m = crate::framing::Model::of(&r, self.cfg.reverse_pan_steps, self.cfg.reverse_tilt_steps);
                // Where the camera points now.
                if let Some(s) = &st {
                    if let Some((a, b)) = crate::framing::current_box(&r, &m, s) {
                        p.rect_stroke(Rect::from_two_pos(to_px(a), to_px(b)), 0.0, Stroke::new(2.0_f32, Color32::WHITE), egui::StrokeKind::Middle);
                    }
                }
                // Drawing a box: from exactly where the button went down to where it is now (or
                // where it was let go), taken from the mouse events themselves. (Before, the box
                // started where the mouse was once the UI library had decided it was a drag, a
                // few pixels and frames later: "the box starts further into the movement".)
                // Pointer positions are window points; the contents are drawn scaled by `scale`.
                let _ = resp;
                let to_layer = |q: egui::Pos2| egui::Pos2::new(q.x / scale, q.y / scale);
                let (press, release, latest, down) = ui.ctx().input(|i| {
                    let (mut press, mut release) = (None, None);
                    for e in &i.raw.events {
                        if let egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } = e {
                            if *pressed {
                                press = Some(*pos);
                            } else {
                                release = Some(*pos);
                            }
                        }
                    }
                    (press, release, i.pointer.latest_pos(), i.pointer.primary_down())
                });
                if let Some(p0) = press.map(to_layer) {
                    if rect.contains(p0) {
                        self.frame_drag = Some(to_frac(p0));
                    }
                }
                if let Some(a) = self.frame_drag {
                    let end = release.or(if down { None } else { latest });
                    if let Some(r0) = end.map(to_layer) {
                        // Let go: a box, or (barely moved) a click that re-centres.
                        self.frame_drag = None;
                        let b = to_frac(r0);
                        let moved = ((a.0 - b.0) * rect.width()).abs().max(((a.1 - b.1) * rect.height()).abs());
                        if moved < 4.0 {
                            self.frame_to(slot, a, a);
                        } else {
                            self.frame_to(slot, a, b);
                        }
                    } else if let Some(c) = latest.map(to_layer) {
                        let c = to_px(to_frac(c));
                        p.rect_stroke(Rect::from_two_pos(to_px(a), c), 0.0, Stroke::new(2.0_f32, Color32::from_rgb(0xff, 0xd2, 0x3f)), egui::StrokeKind::Middle);
                        // Keep drawing while the button is held (about 120 times a second).
                        ui.ctx().request_repaint_after(Duration::from_millis(8));
                    }
                }
                ui.ctx().request_repaint_after(Duration::from_millis(150));
            });
            });
            ctx.set_transform_layer(area.response.layer_id, egui::emath::TSTransform::from_scaling(scale));
            if self.screenshot.is_some() {
                // Check runs only: PTZ_TEST_POPUP_DPI=<file> simulates a move to a 200 % monitor
                // and writes the pop-up's size and content scale before and after;
                // PTZ_SAMPLE_FRAME_SHOT=<png> saves a picture of the pop-up.
                self.popup_test_frames += 1;
                let n = self.popup_test_frames;
                ctx.request_repaint();
                if let Ok(out) = std::env::var("PTZ_TEST_POPUP_DPI") {
                    if n == 40 {
                        self.popup_test_log = format!("before {:?} scale {scale:.2}\n", crate::winpos::popup_rect());
                        // To 100 % from this monitor's scaling (the person's is 200 %: half the size).
                        crate::winpos::test_popup_dpi_change(96, 96.0 / (mon * 96.0));
                    }
                    if n == 80 {
                        self.popup_test_log += &format!("after {:?} scale {scale:.2}\n", crate::winpos::popup_rect());
                        let _ = std::fs::write(out, &self.popup_test_log);
                    }
                }
                if n == 110 && std::env::var_os("PTZ_SAMPLE_FRAME_SHOT").is_some() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                }
                let shot = ctx.input(|i| i.raw.events.iter().chain(i.events.iter()).find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                }));
                if let (Some(img), Ok(path)) = (shot, std::env::var("PTZ_SAMPLE_FRAME_SHOT")) {
                    let [w, h] = img.size;
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|px| px.to_srgba_unmultiplied()).collect();
                    let _ = image::save_buffer(&path, &rgba, w as u32, h as u32, image::ExtendedColorType::Rgba8);
                }
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                self.show_frame = false;
            }
        });
    }

    /// Settings > OBS Link…: connection, and which OBS source or scene each camera is.
    fn ui_obs_window(&mut self, ctx: &egui::Context) {
        if !self.show_obs {
            return;
        }
        let mut open = true;
        let mut changed = false;
        let obs_state = self.obs.as_ref().map(|o| o.state.lock().unwrap().clone()).unwrap_or_else(|| crate::obs::ObsState { status: "Off (check run)".into(), ..Default::default() });
        let (status, connected, sources, scenes, active) =
            (obs_state.status.clone(), obs_state.connected, obs_state.sources.clone(), obs_state.scenes.clone(), obs_state.active.clone());
        egui::Window::new("OBS Link").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
            changed |= ui
                .checkbox(&mut self.cfg.obs_enabled, "Block moving a camera while it's live in OBS")
                .on_hover_text("A camera counts as live when its OBS source or scene is showing in OBS's Program output\n(also inside another scene or group). In Studio Mode, Preview doesn't count.")
                .changed();
            ui.add_space(4.0);
            ui.add_enabled_ui(self.cfg.obs_enabled, |ui| {
                ui.label(RichText::new("OBS WebSocket server (in OBS: Tools > WebSocket Server Settings)").color(DIM));
                egui::Grid::new("obs_conn").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Address");
                    let mut host_changed = false;
                    ui.horizontal(|ui| {
                        host_changed |= ui.add(egui::TextEdit::singleline(&mut self.cfg.obs_host).desired_width(150.0)).lost_focus();
                        ui.label("Port");
                        host_changed |= ui.add(egui::DragValue::new(&mut self.cfg.obs_port).range(1..=65535)).changed();
                    });
                    changed |= host_changed;
                    ui.end_row();
                    ui.label("Password");
                    ui.horizontal(|ui| {
                        changed |= ui.add(egui::TextEdit::singleline(&mut self.cfg.obs_password).password(true).desired_width(150.0)).lost_focus();
                        if ui
                            .button("Fill in from this computer's OBS")
                            .on_hover_text("Reads the port and password from OBS's own settings on this computer.")
                            .clicked()
                        {
                            match crate::obs::local_obs_settings() {
                                Some((port, pw)) => {
                                    self.cfg.obs_host = "127.0.0.1".into();
                                    self.cfg.obs_port = port;
                                    self.cfg.obs_password = pw;
                                    changed = true;
                                }
                                None => self.message = Some("OBS's WebSocket settings weren't found on this computer.".into()),
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Status");
                    ui.label(RichText::new(&status).color(if connected { GOOD } else { Color32::from_rgb(0xff, 0xd2, 0x7f) }));
                    ui.end_row();
                });
                ui.add_space(2.0);
                changed |= ui
                    .checkbox(&mut self.cfg.obs_follow_preview, "Camera selection follows OBS's Preview (Studio Mode)")
                    .on_hover_text(
                        "When the scene in OBS's Preview shows a linked camera, that camera is selected here.\n\
                         It only switches when Preview changes, so you can still pick another camera by hand.\n\
                         Outside Studio Mode OBS has no Preview, and the selection is left alone.",
                    )
                    .changed();
                if self.cfg.obs_follow_preview {
                    let line = match (obs_state.connected, obs_state.studio_mode, &obs_state.preview) {
                        (false, _, _) => RichText::new("Preview: OBS not connected").color(DIM),
                        (true, Some(false), _) => RichText::new("Preview: OBS isn't in Studio Mode – the selection is left alone").color(DIM),
                        (true, Some(true), Some(scene)) => {
                            let cam = self.camera_in_preview().map(|i| self.cfg.cameras[i].name.clone());
                            match cam {
                                Some(c) => RichText::new(format!("Preview: \"{scene}\" – {c} is selected")).color(GOOD),
                                None => RichText::new(format!("Preview: \"{scene}\" (no linked camera in it)")).color(DIM),
                            }
                        }
                        _ => RichText::new("Preview: …").color(DIM),
                    };
                    ui.label(line.size(12.0));
                }
                ui.separator();
                ui.label(RichText::new("Camera ↔ OBS source or scene").strong());
                let mut options: Vec<(String, String)> = vec![(String::new(), "(not linked)".to_string())];
                options.extend(scenes.iter().map(|n| (n.clone(), format!("Scene: {n}"))));
                options.extend(sources.iter().map(|n| (n.clone(), n.clone())));
                egui::Grid::new("obs_links").num_columns(3).spacing([10.0, 6.0]).show(ui, |ui| {
                    for i in 0..CAMERA_SLOTS {
                        if self.cfg.cameras[i].ip.trim().is_empty() {
                            continue;
                        }
                        ui.label(&self.cfg.cameras[i].name);
                        let cur = self.cfg.obs_links[i].clone();
                        let mut opts = options.clone();
                        if !cur.is_empty() && !opts.iter().any(|(v, _)| *v == cur) {
                            // Linked to a name OBS doesn't list (yet, or OBS isn't connected).
                            opts.push((cur.clone(), format!("{cur} (not in OBS)")));
                        }
                        let shown = opts.iter().find(|(v, _)| *v == cur).map(|(_, l)| l.clone()).unwrap_or_default();
                        if let Some(v) = crate::dropdown::dropdown(ui, &format!("obs_link_{i}"), 230.0, &shown, &opts, Some(&cur)) {
                            self.cfg.obs_links[i] = v;
                            changed = true;
                        }
                        let now = if cur.is_empty() {
                            RichText::new("–").color(DIM)
                        } else {
                            match active.get(&cur) {
                                _ if obs_state.live(&cur) => RichText::new("LIVE – blocked").strong().color(LIVE_RED_BRIGHT),
                                Some(Some(_)) => RichText::new("not live").color(DIM),
                                Some(None) => RichText::new("not found in OBS").color(Color32::from_rgb(0xff, 0xd2, 0x7f)),
                                None => RichText::new("…").color(DIM),
                            }
                        };
                        ui.label(now);
                        ui.end_row();
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "While a camera is live, its arrows, zoom, focus, auto focus, presets, Home and the OSD menu do nothing \
                         (letting go of a move that started before still stops it). Exposure and colour still work. \
                         If the app can't reach OBS, nothing is blocked; the status bar says so.",
                    )
                    .color(DIM)
                    .size(11.5),
                );
            });
        });
        if changed {
            self.save_cfg();
            self.configure_obs();
        }
        if !open {
            self.show_obs = false;
        }
    }

    fn ui_macros_window(&mut self, ctx: &egui::Context) {
        if !self.show_macros {
            return;
        }
        let mut open = true;
        let mut changed = false;
        egui::Window::new("Keyboard Shortcuts (Macros)")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .pivot(Align2::CENTER_CENTER)
            .default_pos(ctx.screen_rect().center())
            .show(ctx, |ui| {
            changed |= ui.checkbox(&mut self.cfg.macros_enabled, "Use keyboard shortcuts").changed();
            if cfg!(windows) {
                ui.horizontal(|ui| {
                    changed |= ui.radio_value(&mut self.cfg.macros_global, false, "Only when this window is active").changed();
                    changed |= ui
                        .radio_value(&mut self.cfg.macros_global, true, "Always, even when another program is in front")
                        .changed();
                });
            } else {
                // macOS only lets an app read keys typed into its own windows.
                ui.label(RichText::new("Shortcuts work while this window is in front (Cmd counts as Ctrl).").color(DIM));
            }
            ui.label(
                RichText::new("Click Set, then press the key (with Ctrl/Alt/Shift if you like). Esc cancels. Movement keys move while held.")
                    .size(11.5)
                    .color(DIM),
            );
            ui.add_space(4.0);
            let actions = crate::config::macro_actions();
            let half = (actions.len() + 1) / 2;
            ui.columns(2, |cols| {
                for (k, chunk) in actions.chunks(half).enumerate() {
                    egui::Grid::new(("macros", k)).num_columns(3).spacing([8.0, 4.0]).show(&mut cols[k], |ui| {
                        for (id, label) in chunk {
                            ui.label(label);
                            let current = self.cfg.macros.iter().find(|m| &m.action == id).cloned();
                            let text = if self.capture.as_deref() == Some(id.as_str()) {
                                RichText::new("Press a key…").color(Color32::from_rgb(0xff, 0xd2, 0x7f))
                            } else {
                                match &current {
                                    Some(m) => RichText::new(crate::hotkeys::describe(m.vk, m.ctrl, m.shift, m.alt)),
                                    None => RichText::new("–").color(DIM),
                                }
                            };
                            ui.label(text);
                            ui.horizontal(|ui| {
                                if ui.small_button("Set").clicked() {
                                    self.capture = Some(id.clone());
                                }
                                if current.is_some() && ui.small_button("Clear").clicked() {
                                    self.cfg.macros.retain(|m| &m.action != id);
                                    changed = true;
                                }
                            });
                            ui.end_row();
                        }
                    });
                }
            });
            ui.add_space(4.0);
            if ui.button("Reset to the original app's keys (F1–F9, W/A/S/D, Q/E)").clicked() {
                self.cfg.macros = crate::config::default_macros();
                changed = true;
            }
        });
        if changed {
            self.save_cfg();
        }
        if !open {
            self.show_macros = false;
            self.capture = None;
        }
    }

    /// Whole mouse-wheel notches turned while the pointer is over either button (up = +).
    fn wheel_notches(&mut self, ui: &Ui, key: &'static str, a: &Response, b: &Response) -> i32 {
        if !(a.contains_pointer() || b.contains_pointer()) {
            self.wheel_acc.remove(key);
            return 0;
        }
        let delta: f32 = ui.input(|i| {
            i.raw
                .events
                .iter()
                .map(|e| match e {
                    egui::Event::MouseWheel { unit, delta, .. } => match unit {
                        egui::MouseWheelUnit::Line => delta.y,
                        egui::MouseWheelUnit::Point => delta.y / 50.0,
                        egui::MouseWheelUnit::Page => delta.y * 3.0,
                    },
                    _ => 0.0,
                })
                .sum()
        });
        let acc = self.wheel_acc.entry(key).or_insert(0.0);
        *acc += delta;
        let whole = acc.trunc();
        *acc -= whole;
        whole as i32
    }

    fn exit_set_mode(&mut self) {
        self.set_mode = false;
        self.editing = None;
    }

    fn thumb(&mut self, ctx: &egui::Context, cam: usize, i: usize) -> Option<TextureHandle> {
        let ver = preview::THUMB_VERSION.load(Ordering::SeqCst);
        if let Some((v, t)) = self.thumbs.get(&(cam, i)) {
            if *v == ver {
                return t.clone();
            }
        }
        let tex = image::open(Config::thumb_path(cam, i)).ok().map(|img| {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
            ctx.load_texture(format!("thumb_{cam}_{i}_{ver}"), ci, egui::TextureOptions::LINEAR)
        });
        self.thumbs.insert((cam, i), (ver, tex.clone()));
        tex
    }

    // ---------------------------------------------------------------- left column

    fn ui_header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(RichText::new("PTZ CAMERA CONTROL").size(20.0).strong().color(Color32::from_rgb(0x7f, 0xb6, 0xf0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let on = self.cfg.show_preview;
                let r = pad_button(ui, Vec2::new(40.0, 30.0), Icon::Monitor, "Preview picture (advanced view)", true, on);
                if r.clicked() {
                    self.cfg.show_preview = !on;
                    if self.cfg.show_preview && !self.advanced {
                        let ctx = ui.ctx().clone();
                        self.set_view(&ctx, true);
                    }
                    self.save_cfg();
                }
                let has_cam = self.cams[self.cfg.active].is_some();
                let r = pad_button(
                    ui,
                    Vec2::new(40.0, 30.0),
                    Icon::Frame,
                    "Click-to-frame: a wide picture of this camera's view where dragging a box points the camera there (opens its own window)",
                    has_cam || self.show_frame,
                    self.show_frame,
                );
                if r.clicked() {
                    self.show_frame = !self.show_frame;
                }
            });
        });
    }

    fn ui_cameras(&mut self, ui: &mut Ui, states: &[Option<CamState>]) {
        group(ui, "SELECT CAMERA", |ui| {
            let w = (ui.available_width() - 3.0 * 6.0) / 4.0;
            for row in 0..2 {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for col in 0..4 {
                        let i = row * 4 + col;
                        let configured = !self.cfg.cameras[i].ip.trim().is_empty();
                        let selected = i == self.cfg.active && configured;
                        let connected = states[i].as_ref().map_or(false, |s| s.connected);
                        let live = if configured { self.live_in_obs(i).map(str::to_string) } else { None };
                        let unlocked = live.is_some() && self.live_unlocked == Some(i);
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(w, 30.0), if configured { Sense::click() } else { Sense::hover() });
                        let fill = if unlocked {
                            // Live but unlocked by a double-click: flashes so it's never forgotten.
                            let t = ui.input(|inp| inp.time);
                            ui.ctx().request_repaint_after(Duration::from_millis(50));
                            if (t * 2.0).fract() < 0.5 { LIVE_RED_BRIGHT } else { LIVE_RED_DIM }
                        } else if live.is_some() {
                            // Live in OBS: moving it is blocked.
                            LIVE_RED
                        } else if selected {
                            ACCENT
                        } else if !configured {
                            BTN_OFF
                        } else if resp.hovered() {
                            BTN_HOVER
                        } else {
                            BTN
                        };
                        let p = ui.painter();
                        p.rect_filled(rect, 3.0, fill);
                        if selected {
                            p.rect_stroke(rect, 3.0, Stroke::new(2.0_f32, Color32::WHITE), egui::StrokeKind::Inside);
                        }
                        let name = &self.cfg.cameras[i].name;
                        let label = if name.trim().is_empty() { format!("Camera{}", i + 1) } else { name.clone() };
                        p.text(
                            // (a little lower when the LIVE / UNLOCKED tag is shown above it)
                            rect.center() + Vec2::new(if configured { 4.0 } else { 0.0 }, if live.is_some() { 3.0 } else { 0.0 }),
                            Align2::CENTER_CENTER,
                            elide(&label, w - 18.0),
                            FontId::proportional(12.5),
                            if configured { Color32::WHITE } else { Color32::from_gray(0x9a) },
                        );
                        if configured {
                            p.circle_filled(rect.left_center() + Vec2::new(8.0, 0.0), 3.5, if connected { GOOD } else { BAD });
                        }
                        if live.is_some() {
                            p.text(rect.right_top() + Vec2::new(-4.0, 2.0), Align2::RIGHT_TOP, if unlocked { "UNLOCKED" } else { "LIVE" }, FontId::proportional(8.5), Color32::WHITE);
                        }
                        let resp = resp.on_hover_text(if let (Some(src), true) = (&live, unlocked) {
                            format!("LIVE in OBS (\"{src}\" is in Program) – UNLOCKED: it can be moved.\nClick any camera name to lock it again.\n{} ({})", self.cfg.cameras[i].ip, if connected { "connected" } else { "not connected" })
                        } else if let Some(src) = &live {
                            format!("LIVE in OBS (\"{src}\" is in Program) – moving this camera is blocked.\nDouble-click to allow moving it anyway (until any camera name is clicked).\n{} ({})", self.cfg.cameras[i].ip, if connected { "connected" } else { "not connected" })
                        } else if configured {
                            format!("{} ({})", self.cfg.cameras[i].ip, if connected { "connected" } else { "not connected" })
                        } else {
                            "Not set up – use Settings > Camera Setup".to_string()
                        });
                        if resp.clicked() && configured {
                            // Any click on a camera name (also the selected one) locks again...
                            self.live_unlocked = None;
                            self.select_camera(i);
                        }
                        // ...and a double-click on a live camera unlocks it. (The second click of
                        // a double-click also counts as a click, so this comes after.)
                        if resp.double_clicked() && configured && live.is_some() {
                            self.live_unlocked = Some(i);
                        }
                    }
                });
            }
        });
    }

    fn ui_control(&mut self, ui: &mut Ui, st: &CamState, has_cam: bool) {
        group(ui, "CONTROL", |ui| {
            let b = 50.0;
            let gap = 6.0;
            let pad_w = 3.0 * b + 2.0 * gap;
            let pan_step = self.cfg.pan_speed == 0;
            let tilt_step = if self.cfg.pan_tilt_lock { pan_step } else { self.cfg.tilt_speed == 0 };
            let pad: [[(i8, i8, &'static str, &'static str); 3]; 3] = [
                [(-1, 1, "ul", "Move Up Left"), (0, 1, "u", "Move Up"), (1, 1, "ur", "Move Up Right")],
                [(-1, 0, "l", "Move Left"), (0, 0, "home", "Move Home"), (1, 0, "r", "Move Right")],
                [(-1, -1, "dl", "Move Down Left"), (0, -1, "d", "Move Down"), (1, -1, "dr", "Move Down Right")],
            ];
            let indent = ((ui.available_width() - pad_w) / 2.0).max(0.0);
            for row in pad {
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    ui.spacing_mut().item_spacing.x = gap;
                    for (dx, dy, id, tip) in row {
                        if dx == 0 && dy == 0 {
                            if pad_button(ui, Vec2::splat(b), Icon::Home, tip, has_cam, false).clicked() {
                                self.go_home(st);
                            }
                            continue;
                        }
                        let held = self.holds.get(id).copied().unwrap_or(false);
                        let r = move_button(ui, id, held, Vec2::splat(b), Icon::Arrow(dx as f32, -(dy as f32)), tip, has_cam);
                        let (pressed, released) = self.hold(id, &r);
                        // Right mouse button: move at the right-click speed (App Settings) while held.
                        // Shift + click: one Step, whatever speed is chosen.
                        let (shift, right) = ui.input(|i| {
                            (
                                i.modifiers.shift,
                                i.pointer.button_down(egui::PointerButton::Secondary)
                                    && !i.pointer.button_down(egui::PointerButton::Primary),
                            )
                        });
                        let step = !right && (shift || (dx != 0 && pan_step) || (dy != 0 && tilt_step));
                        if pressed {
                            if step {
                                let sp = if self.cfg.reverse_pan_steps { -1 } else { 1 };
                                let stt = if self.cfg.reverse_tilt_steps { -1 } else { 1 };
                                self.send(Cmd::StepPanTilt {
                                    dpan: dx as i32 * self.cfg.step_pan * sp,
                                    dtilt: dy as i32 * self.cfg.step_tilt * stt,
                                });
                            } else {
                                let (ps, ts) = if right {
                                    let r = self.cfg.right_click_pan_tilt_speed.clamp(1, visca::PAN_SPEED_MAX);
                                    (r, r.min(visca::TILT_SPEED_MAX))
                                } else {
                                    let ps = self.cfg.pan_speed.max(1);
                                    let ts = if self.cfg.pan_tilt_lock { ps.min(visca::TILT_SPEED_MAX) } else { self.cfg.tilt_speed.max(1) };
                                    (ps, ts)
                                };
                                self.send(Cmd::PanTiltDrive { pan_speed: ps, tilt_speed: ts, pan_dir: dx, tilt_dir: dy });
                                self.driving.insert(id, self.cfg.active);
                            }
                        } else if released {
                            if let Some(cam) = self.driving.remove(id) {
                                self.send_to(cam, Cmd::PanTiltDrive { pan_speed: 1, tilt_speed: 1, pan_dir: 0, tilt_dir: 0 });
                            }
                        }
                    }
                });
                ui.add_space(gap - ui.spacing().item_spacing.y);
            }
            ui.add_space(8.0);

            // Zoom in / out, focus near / far.
            let total = ui.available_width();
            let bw = ((total - 3.0 * 14.0) / 4.0).min(56.0);
            let row_w = 4.0 * bw + 3.0 * 14.0;
            let indent = ((total - row_w) / 2.0).max(0.0);
            let held = |k: &str| self.holds.get(k).copied().unwrap_or(false);
            let (h_zin, h_zout, h_fnear, h_ffar) = (held("zin"), held("zout"), held("fnear"), held("ffar"));
            let rs = ui
                .horizontal(|ui| {
                    ui.add_space(indent);
                    ui.spacing_mut().item_spacing.x = 14.0;
                    [
                        move_button(ui, "zin", h_zin, Vec2::new(bw, 46.0), Icon::Magnifier(true), "Zoom In", has_cam),
                        move_button(ui, "zout", h_zout, Vec2::new(bw, 46.0), Icon::Magnifier(false), "Zoom Out", has_cam),
                        move_button(ui, "fnear", h_fnear, Vec2::new(bw, 46.0), Icon::Sign(true), "Focus In (nearer)", has_cam),
                        move_button(ui, "ffar", h_ffar, Vec2::new(bw, 46.0), Icon::Sign(false), "Focus Out (farther)", has_cam),
                    ]
                })
                .inner;
            ui.horizontal(|ui| {
                ui.add_space(indent);
                ui.spacing_mut().item_spacing.x = 14.0;
                for t in ["Zoom In", "Zoom Out", "Focus In", "Focus Out"] {
                    let (r, _) = ui.allocate_exact_size(Vec2::new(bw, 14.0), Sense::hover());
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, t, FontId::proportional(10.5), DIM);
                }
            });
            let [zin, zout, fin, fout] = rs;
            // Same mouse rules as the arrows: right button = right-click speed while held, Shift + click =
            // one Step; the mouse wheel over a pair of buttons steps (one notch = one Step).
            let (shift, right) = ui.input(|i| {
                (
                    i.modifiers.shift,
                    i.pointer.button_down(egui::PointerButton::Secondary) && !i.pointer.button_down(egui::PointerButton::Primary),
                )
            });
            let zoom_wheel = if self.cfg.wheel_zoom && has_cam { self.wheel_notches(ui, "zoom", &zin, &zout) } else { 0 };
            let focus_wheel = if self.cfg.wheel_focus && has_cam { self.wheel_notches(ui, "focus", &fin, &fout) } else { 0 };
            let zoom_af = |app: &mut Self| {
                if app.cfg.af_on_zoom && st.af != Some(true) {
                    // App setting "Zoom turns AF on" (on by default).
                    app.send(Cmd::SetAutoFocus(true));
                }
            };
            if zoom_wheel != 0 {
                zoom_af(self);
                // Wheel up = zoom in.
                for _ in 0..zoom_wheel.unsigned_abs() {
                    self.send(Cmd::StepZoom(zoom_wheel.signum() * self.cfg.step_zoom));
                }
            }
            for (r, dir, id) in [(zin, 1i8, "zin"), (zout, -1i8, "zout")] {
                let (pressed, released) = self.hold(id, &r);
                if pressed {
                    // AF on first: with "Zoom turns AF on" the camera is left unlocked, so this is
                    // one quick command (sending it during the zoom paused the zoom).
                    zoom_af(self);
                    if !right && (shift || self.cfg.zoom_speed == 0) {
                        self.send(Cmd::StepZoom(dir as i32 * self.cfg.step_zoom));
                    } else {
                        let speed = if right { self.cfg.right_click_zoom_speed.clamp(1, visca::ZOOM_SPEED_MAX) } else { self.cfg.zoom_speed };
                        self.send(Cmd::ZoomDrive { dir, speed });
                        self.driving.insert(id, self.cfg.active);
                    }
                } else if released {
                    if let Some(cam) = self.driving.remove(id) {
                        self.send_to(cam, Cmd::ZoomDrive { dir: 0, speed: 0 });
                    }
                }
            }
            // Measured on the PT30X-SDI G2: focusing nearer (Focus In) lowers the focus number.
            let rev = if self.cfg.reverse_focus_steps { -1 } else { 1 };
            if focus_wheel != 0 {
                // Wheel up = Focus In.
                for _ in 0..focus_wheel.unsigned_abs() {
                    self.send(Cmd::StepFocus(-focus_wheel.signum() * rev * self.cfg.step_focus));
                }
            }
            for (r, dir, id) in [(fin, -1i8, "fnear"), (fout, 1i8, "ffar")] {
                let (pressed, released) = self.hold(id, &r);
                if pressed {
                    if !right && (shift || self.cfg.focus_speed == 0) {
                        self.send(Cmd::StepFocus(dir as i32 * rev * self.cfg.step_focus));
                    } else {
                        let speed = if right { self.cfg.right_click_focus_speed.clamp(1, visca::FOCUS_SPEED_MAX) } else { self.cfg.focus_speed };
                        self.send(Cmd::FocusDrive { dir, speed });
                        self.driving.insert(id, self.cfg.active);
                    }
                } else if released {
                    if let Some(cam) = self.driving.remove(id) {
                        self.send_to(cam, Cmd::FocusDrive { dir: 0, speed: 0 });
                    }
                }
            }
            ui.add_space(8.0);

            // SET + AUTO FOCUS row (replaces Set/Recall radios and the focus checkboxes),
            // inset so its outer edges line up with the preset buttons below.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add_space(PRESET_INSET);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(110.0, 34.0), if has_cam { Sense::click() } else { Sense::hover() });
                let fill = if self.set_mode {
                    SET_RED
                } else if !has_cam {
                    BTN_OFF
                } else if resp.hovered() {
                    BTN_HOVER
                } else {
                    BTN
                };
                let p = ui.painter();
                p.rect_filled(rect, 4.0, fill);
                if self.set_mode {
                    p.rect_stroke(rect, 4.0, Stroke::new(2.0_f32, Color32::WHITE), egui::StrokeKind::Inside);
                }
                p.text(rect.center(), Align2::CENTER_CENTER, "SET", FontId::proportional(15.0), Color32::WHITE);
                let resp = resp.on_hover_text("Turn on, then click a preset to save the current view and focus there.\nClick again or press Esc to leave.");
                if resp.clicked() && has_cam {
                    if self.set_mode {
                        self.exit_set_mode();
                    } else {
                        self.set_mode = true;
                    }
                }

                let (label, fill) = match st.af {
                    Some(true) => ("AUTO FOCUS: ON", AF_ON),
                    Some(false) => ("AUTO FOCUS: OFF", Color32::from_gray(0x5a)),
                    None => ("AUTO FOCUS: ?", Color32::from_gray(0x5a)),
                };
                let w = ui.available_width() - PRESET_INSET;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 34.0), if has_cam { Sense::click() } else { Sense::hover() });
                let fill = if !has_cam {
                    BTN_OFF
                } else if resp.is_pointer_button_down_on() {
                    BTN_DOWN
                } else {
                    fill
                };
                let p = ui.painter();
                p.rect_filled(rect, 4.0, fill);
                if st.af == Some(true) {
                    p.rect_stroke(rect, 4.0, Stroke::new(2.0_f32, Color32::from_rgb(0x9b, 0xf0, 0xb4)), egui::StrokeKind::Inside);
                }
                p.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(14.0), Color32::WHITE);
                let resp = resp.on_hover_text("Click to turn auto focus on or off.\nOFF also locks focus, so zooming won't refocus.");
                if resp.clicked() && has_cam {
                    self.send(Cmd::SetAutoFocus(st.af != Some(true)));
                }
            });
            // A line of fixed height, so the layout (and window) never changes size.
            let hint_w = ui.available_width();
            ui.allocate_ui_with_layout(Vec2::new(hint_w, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_size(Vec2::new(hint_w, 18.0));
                if self.set_mode {
                    ui.label(
                        RichText::new(if self.editing.is_some() {
                            "Type a name – Enter saves, Esc cancels"
                        } else {
                            "Click a preset to save it (Esc or SET again to cancel)"
                        })
                        .size(12.0)
                        .color(Color32::from_rgb(0xff, 0x9a, 0x9a)),
                    );
                } else if st.recalling {
                    ui.label(RichText::new("Moving to preset…").size(12.0).color(DIM));
                }
            });
            ui.add_space(2.0);
            self.ui_preset_grid(ui, has_cam);
            if ui.checkbox(&mut self.cfg.store_exposure, "Store exposure settings with each PTZ preset").changed() {
                self.save_cfg();
            }
            let fmt_i = |v: Option<i16>| v.map_or("–".to_string(), |x| x.to_string());
            let fmt_u = |v: Option<u16>| v.map_or("–".to_string(), |x| x.to_string());
            ui.label(
                RichText::new(format!(
                    "Pan {}   Tilt {}   Zoom {}   Focus {}",
                    fmt_i(st.pan),
                    fmt_i(st.tilt),
                    fmt_u(st.zoom),
                    fmt_u(st.focus)
                ))
                .color(DIM)
                .size(11.5),
            );
        });
    }

    fn ui_preset_grid(&mut self, ui: &mut Ui, has_cam: bool) {
        let active = self.cfg.active;
        let stroke = if self.set_mode { Stroke::new(3.0_f32, SET_RED) } else { Stroke::new(3.0_f32, Color32::TRANSPARENT) };
        egui::Frame::default().stroke(stroke).inner_margin(Margin::same(4)).show(ui, |ui| {
            let gap = 6.0;
            let cw = (ui.available_width() - 2.0 * gap) / 3.0;
            let ch = 54.0;
            for row in 0..3 {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for col in 0..3 {
                        self.preset_cell(ui, row * 3 + col, active, Vec2::new(cw, ch), has_cam);
                    }
                });
                if row < 2 {
                    ui.add_space(gap - ui.spacing().item_spacing.y);
                }
            }
        });
    }

    fn preset_cell(&mut self, ui: &mut Ui, i: usize, cam: usize, size: Vec2, has_cam: bool) {
        let editing_here = matches!(&self.editing, Some((e, _, _)) if *e == i);
        if editing_here {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect_filled(rect, 4.0, Color32::from_gray(0x22));
            ui.painter().rect_stroke(rect, 4.0, Stroke::new(2.0_f32, SET_RED), egui::StrokeKind::Inside);
            ui.painter().text(
                rect.left_top() + Vec2::new(6.0, 4.0),
                Align2::LEFT_TOP,
                format!("Preset {}", i + 1),
                FontId::proportional(11.0),
                Color32::from_rgb(0xff, 0x9a, 0x9a),
            );
            let id = egui::Id::new(("preset_edit", i));
            let edit_rect = Rect::from_min_max(rect.left_top() + Vec2::new(5.0, 20.0), rect.right_bottom() - Vec2::new(5.0, 5.0));
            let (_, text, focused_once) = self.editing.as_mut().unwrap();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(edit_rect));
            let r = child.add(
                egui::TextEdit::singleline(text)
                    .id(id)
                    .hint_text("Preset name")
                    .desired_width(edit_rect.width())
                    .font(FontId::proportional(13.0)),
            );
            if !*focused_once {
                r.request_focus();
                *focused_once = true;
            } else if !r.has_focus() && !r.lost_focus() {
                // Keep typing here until Enter or Esc.
                r.request_focus();
            }
            if r.lost_focus() && ui.input(|inp| inp.key_pressed(Key::Enter)) {
                let name = text.trim().to_string();
                self.save_preset(i, cam, name);
            }
            return;
        }
        let thumb = self.thumb(ui.ctx(), cam, i);
        let preset = self.cfg.presets[cam][i].clone();
        let (rect, resp) = ui.allocate_exact_size(size, if has_cam { Sense::click() } else { Sense::hover() });
        let fill = if resp.is_pointer_button_down_on() {
            BTN_DOWN
        } else if resp.hovered() && has_cam {
            BTN_HOVER
        } else if has_cam {
            BTN
        } else {
            BTN_OFF
        };
        let p = ui.painter();
        p.rect_filled(rect, 3.0, fill);
        let name = preset.name.trim().to_string();
        if let Some(tex) = &thumb {
            // Picture taken when the preset was saved, in a 16:9 box in the middle.
            let ih = size.y - 8.0;
            let iw = (ih * 16.0 / 9.0).min(size.x - 8.0);
            let img = Rect::from_center_size(rect.center(), Vec2::new(iw, ih));
            p.image(tex.id(), img, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
            if !name.is_empty() {
                let band = Rect::from_min_max(egui::pos2(img.left(), img.center().y - 9.0), egui::pos2(img.right(), img.center().y + 9.0));
                p.rect_filled(band, 0.0, Color32::from_black_alpha(140));
            }
        }
        let label = if name.is_empty() { format!("{}", i + 1) } else { name.clone() };
        p.text(rect.center(), Align2::CENTER_CENTER, elide(&label, size.x - 8.0), FontId::proportional(12.5), Color32::WHITE);
        if preset.saved && preset.focus.is_some() {
            p.circle_filled(rect.right_top() + Vec2::new(-7.0, 7.0), 3.0, Color32::from_rgb(0x9b, 0xf0, 0xb4));
        }
        if !name.is_empty() || thumb.is_some() {
            p.text(rect.left_top() + Vec2::new(4.0, 2.0), Align2::LEFT_TOP, format!("{}", i + 1), FontId::proportional(10.0), Color32::from_gray(0xe0));
        }
        let tip = if self.set_mode {
            format!("Save the current view (and focus) as preset {}", i + 1)
        } else if preset.saved && preset.focus.is_some() {
            format!("Go to preset {} with its saved focus (auto focus off)", i + 1)
        } else {
            format!("Go to preset {}", i + 1)
        };
        let resp = resp.on_hover_text(tip);
        if has_cam {
            resp.context_menu(|ui| {
                if ui.button("Clear this preset's name and picture").clicked() {
                    self.cfg.presets[cam][i] = Default::default();
                    let _ = std::fs::remove_file(Config::thumb_path(cam, i));
                    self.thumbs.remove(&(cam, i));
                    self.save_cfg();
                    ui.close_menu();
                }
            });
        }
        if resp.clicked() && has_cam {
            if self.set_mode {
                self.editing = Some((i, preset.name.clone(), false));
            } else {
                self.recall_preset(i);
            }
        }
    }

    /// Recall preset `i` (0-based) on the selected camera, with its saved focus and, if the
    /// setting allows, its saved exposure.
    fn recall_preset(&mut self, i: usize) {
        let preset = &self.cfg.presets[self.cfg.active][i];
        let focus = if preset.saved { preset.focus } else { None };
        let exposure = if preset.saved && self.cfg.recall_exposure { preset.exposure } else { None };
        // With "Presets move at the Preset speed" the app makes the move itself once it knows
        // the preset's position (read when saved here, or learned at its first recall).
        let target = if self.cfg.app_preset_moves { preset.pos } else { None };
        self.send(Cmd::RecallPreset { num: (i + 1) as u8, speed: self.cfg.preset_speed, focus, exposure, target });
    }

    fn save_preset(&mut self, i: usize, cam: usize, name: String) {
        let connected = self.cams[cam].as_ref().map_or(false, |c| c.state.lock().unwrap().connected);
        if !connected {
            self.message = Some("Camera isn't connected – preset not saved.".into());
            self.exit_set_mode();
            return;
        }
        self.send(Cmd::SavePreset { num: (i + 1) as u8, with_exposure: self.cfg.store_exposure, speed: self.cfg.preset_speed });
        if let Some(c) = &self.cams[cam] {
            preview::save_thumbnail(c.address.clone(), Config::thumb_path(cam, i));
        }
        let p = &mut self.cfg.presets[cam][i];
        p.name = name;
        p.saved = true;
        if !self.cfg.store_exposure {
            p.exposure = None;
        }
        self.message = Some(format!("Saved preset {}.", i + 1));
        self.exit_set_mode();
        self.save_cfg();
    }

    // ---------------------------------------------------------------- right column

    fn ui_speeds(&mut self, ui: &mut Ui, has_cam: bool) {
        group(ui, "CONTROL/SPEED OPTIONS", |ui| {
            let mut changed = false;
            egui::Grid::new("speeds").num_columns(5).spacing([6.0, 8.0]).show(ui, |ui| {
                ui.label("Pan");
                changed |= speed_combo(ui, "pan_speed", &mut self.cfg.pan_speed, 0, visca::PAN_SPEED_MAX);
                ui.label("Tilt");
                if self.cfg.pan_tilt_lock {
                    self.cfg.tilt_speed = self.cfg.pan_speed.min(visca::TILT_SPEED_MAX);
                    ui.add_enabled_ui(false, |ui| speed_combo(ui, "tilt_speed", &mut self.cfg.tilt_speed, 0, visca::TILT_SPEED_MAX));
                } else {
                    changed |= speed_combo(ui, "tilt_speed", &mut self.cfg.tilt_speed, 0, visca::TILT_SPEED_MAX);
                }
                changed |= ui.checkbox(&mut self.cfg.pan_tilt_lock, "Pan/Tilt Speed Lock").changed();
                ui.end_row();

                ui.label("Focus");
                changed |= speed_combo(ui, "focus_speed", &mut self.cfg.focus_speed, 0, visca::FOCUS_SPEED_MAX);
                ui.label("Zoom");
                changed |= speed_combo(ui, "zoom_speed", &mut self.cfg.zoom_speed, 0, visca::ZOOM_SPEED_MAX);
                if ui.add_enabled(has_cam, egui::Button::new("Motion Sync On")).clicked() {
                    self.send(Cmd::Send(visca::motion_sync(true)));
                }
                ui.end_row();

                ui.label("Preset");
                changed |= speed_combo(ui, "preset_speed", &mut self.cfg.preset_speed, 1, 24);
                ui.label("");
                ui.label("");
                if ui.add_enabled(has_cam, egui::Button::new("Motion Sync Off")).clicked() {
                    self.send(Cmd::Send(visca::motion_sync(false)));
                }
                ui.end_row();
            });
            if changed {
                self.save_cfg();
            }
        });
    }

    fn ui_preview(&mut self, ui: &mut Ui) {
        group(ui, "PREVIEW", |ui| {
            let w = ui.available_width();
            let size = Vec2::new(w, w * 9.0 / 16.0);
            if let Some(tex) = &self.preview_tex {
                ui.add(egui::Image::new(tex).fit_to_exact_size(size));
            } else {
                let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter().rect_filled(rect, 2.0, Color32::from_gray(0x1a));
                let err = self
                    .preview
                    .as_ref()
                    .and_then(|p| p.shared.lock().unwrap().error.clone())
                    .unwrap_or_else(|| "Waiting for picture…".into());
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, err, FontId::proportional(13.0), DIM);
            }
        });
    }

    fn ui_advanced(&mut self, ui: &mut Ui, st: &CamState, has_cam: bool) {
        ui.add_enabled_ui(has_cam, |ui| {
            group(ui, "EXPOSURE", |ui| {
                let ae = st.ae;
                let manual = ae == Some(0x03);
                let unknown = ae.is_none();
                let shutter_on = unknown || manual || ae == Some(0x0A);
                let iris_on = unknown || manual || ae == Some(0x0B);
                let bright_on = unknown || ae == Some(0x0D);
                // One label column; boxes and buttons start at the same left edge.
                let gap = 6.0;
                let bw = 70.0;
                let row_label = |ui: &mut Ui, text: &str| -> Response {
                    ui.allocate_ui_with_layout(Vec2::new(LABEL_W, 24.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(text)
                    })
                    .inner
                };

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    row_label(ui, "Modes:");
                    let cur = visca::AE_MODES
                        .iter()
                        .find(|(_, c)| Some(*c) == ae)
                        .map(|(n, _)| n.to_string())
                        .unwrap_or_else(|| ae.map_or("…".into(), |c| format!("Code {c:02X}")));
                    let opts: Vec<(u8, String)> = visca::AE_MODES.iter().map(|(n, c)| (*c, n.to_string())).collect();
                    if let Some(code) = dropdown(ui, "ae_mode", 2.0 * bw + gap, &cur, &opts, ae.as_ref()) {
                        self.send(Cmd::Set { bytes: visca::ae_mode(code), field: Field::AeMode, value: Value::Code(code) });
                    }
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    row_label(ui, "Shutter Speed:");
                    self.step_buttons(ui, shutter_on, 0x0A, Field::Shutter, "Up", "Down");
                    ui.add_enabled_ui(shutter_on, |ui| {
                        let text = st.shutter.map_or("…".into(), |v| {
                            visca::SHUTTER_LIST.get((v as usize).wrapping_sub(1)).map_or(format!("value {v}"), |s| s.to_string())
                        });
                        let opts: Vec<(u16, String)> =
                            visca::SHUTTER_LIST.iter().enumerate().map(|(i, n)| ((i + 1) as u16, n.to_string())).collect();
                        if let Some(v) = dropdown(ui, "shutter", 92.0, &text, &opts, st.shutter.as_ref()) {
                            self.send(Cmd::Set { bytes: visca::shutter_direct(v), field: Field::Shutter, value: Value::Num(v) });
                        }
                    });
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    row_label(ui, "Iris:");
                    self.step_buttons(ui, iris_on, 0x0B, Field::Iris, "Brighter", "Darker");
                    ui.add_enabled_ui(iris_on, |ui| {
                        let text = st.iris.map_or("…".into(), |v| visca::IRIS_LIST.get(v as usize).map_or(format!("value {v}"), |s| s.to_string()));
                        let opts: Vec<(u16, String)> = visca::IRIS_LIST.iter().enumerate().map(|(i, n)| (i as u16, n.to_string())).collect();
                        if let Some(v) = dropdown(ui, "iris", 92.0, &text, &opts, st.iris.as_ref()) {
                            self.send(Cmd::Set { bytes: visca::iris_direct(v), field: Field::Iris, value: Value::Num(v) });
                        }
                    });
                });

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    row_label(ui, "Brightness:").on_hover_text(
                        "Used in the \"Brightness\" exposure mode: one overall exposure level (0–17).\n\
                         The camera chooses iris, shutter and gain itself to reach it.",
                    );
                    self.step_buttons(ui, bright_on, 0x0D, Field::Bright, "Up", "Down");
                    ui.add_enabled_ui(bright_on, |ui| {
                        let text = st.bright.map_or("…".into(), |v| v.to_string());
                        let top = visca::BRIGHT_MAX.max(st.bright.unwrap_or(0));
                        let opts: Vec<(u16, String)> = (0..=top).map(|v| (v, v.to_string())).collect();
                        if let Some(v) = dropdown(ui, "bright", 92.0, &text, &opts, st.bright.as_ref()) {
                            self.send(Cmd::Set { bytes: visca::bright_direct(v), field: Field::Bright, value: Value::Num(v) });
                        }
                    });
                });
            });
            group(ui, "IMAGE/COLOR", |ui| {
                ui.columns(3, |cols| {
                    for (k, (label, val, field, build)) in [
                        ("Luminance:", st.luminance, Field::Luminance, visca::luminance_direct as fn(u16) -> Vec<u8>),
                        ("Contrast:", st.contrast, Field::Contrast, visca::contrast_direct as fn(u16) -> Vec<u8>),
                        ("Hue:", st.hue, Field::Hue, visca::hue_direct as fn(u16) -> Vec<u8>),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let ui = &mut cols[k];
                        ui.label(label);
                        let top = visca::IMAGE_MAX.max(val.unwrap_or(0));
                        let mut v = val.unwrap_or(7).min(top);
                        ui.spacing_mut().slider_width = (ui.available_width() - 52.0).max(40.0);
                        let r = ui.add_enabled(val.is_some(), egui::Slider::new(&mut v, 0..=top));
                        if r.changed() {
                            self.send(Cmd::Set { bytes: build(v), field, value: Value::Num(v) });
                        }
                    }
                });
            });

            group(ui, "WHITE BALANCE", |ui| {
                ui.horizontal(|ui| {
                    let cur = visca::WB_MODES
                        .iter()
                        .find(|(_, c)| Some(*c) == st.wb)
                        .map(|(n, _)| n.to_string())
                        .unwrap_or_else(|| st.wb.map_or("…".into(), |c| format!("Code {c:02X}")));
                    let opts: Vec<(u8, String)> = visca::WB_MODES.iter().map(|(n, c)| (*c, n.to_string())).collect();
                    if let Some(code) = dropdown(ui, "wb", 190.0, &cur, &opts, st.wb.as_ref()) {
                        self.send(Cmd::Set { bytes: visca::wb_mode(code), field: Field::WhiteBalance, value: Value::Code(code) });
                    }
                    let w = (ui.available_width() - 2.0).max(60.0);
                    if ui
                        .add_enabled(st.wb == Some(0x03), egui::Button::new("OnePushTrigger").min_size(Vec2::new(w, 0.0)))
                        .clicked()
                    {
                        self.send(Cmd::Send(visca::wb_one_push()));
                    }
                });
                // White balance by number, in a box of fixed height so the window never changes
                // size when the mode changes.
                let wb_w = ui.available_width();
                ui.allocate_ui_with_layout(Vec2::new(wb_w, 66.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_size(Vec2::new(wb_w, 66.0));
                match st.wb {
                    Some(visca::WB_COLOR_TEMP) => {
                        ui.horizontal(|ui| {
                            ui.label("Color temperature:");
                            let cur = st.color_temp.unwrap_or(40).min(visca::COLOR_TEMP_MAX);
                            let mut v = cur;
                            ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(60.0);
                            let r = ui.add(
                                egui::Slider::new(&mut v, 0..=visca::COLOR_TEMP_MAX)
                                    .custom_formatter(|n, _| format!("{} K", visca::color_temp_kelvin(n.round() as u16)))
                                    .custom_parser(|s| {
                                        let k: f64 = s.trim().trim_end_matches(['K', 'k']).trim().parse().ok()?;
                                        Some(((k - 2500.0) / 100.0).round().clamp(0.0, visca::COLOR_TEMP_MAX as f64))
                                    }),
                            );
                            if r.changed() && v != cur {
                                self.send(Cmd::Set { bytes: visca::wb_color_temp(v), field: Field::ColorTemp, value: Value::Num(v) });
                            }
                        });
                        ui.label(RichText::new("2500 K (warm) to 8000 K (cool) in 100 K steps – drag or type a number.").size(11.0).color(DIM));
                    }
                    Some(visca::WB_MANUAL) => {
                        egui::Grid::new("wb_gains").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
                            for (label, val, field, build) in [
                                ("Red gain:", st.red_gain, Field::RedGain, visca::wb_red_gain as fn(u16) -> Vec<u8>),
                                ("Blue gain:", st.blue_gain, Field::BlueGain, visca::wb_blue_gain as fn(u16) -> Vec<u8>),
                            ] {
                                ui.label(label);
                                let cur = val.unwrap_or(128).min(255);
                                let mut v = cur;
                                ui.spacing_mut().slider_width = 220.0;
                                let r = ui.add_enabled(val.is_some(), egui::Slider::new(&mut v, 0..=255));
                                if r.changed() && v != cur {
                                    self.send(Cmd::Set { bytes: build(v), field, value: Value::Num(v) });
                                }
                                ui.end_row();
                            }
                        });
                        ui.label(RichText::new("0–255 – drag or type a number.").size(11.0).color(DIM));
                    }
                    _ => {}
                }
                });
            });

            group(ui, "OSD MENU CONTROL", |ui| {
                // Small menu pad: arrows step through the camera's on-screen menu (the camera
                // reads pan/tilt moves as menu moves while its menu is open). Each click sends a
                // single short move and stop, so one click = one menu step.
                let bw = 64.0;
                let bh = 30.0;
                let gap = 6.0;
                let pad_w = 3.0 * bw + 2.0 * gap;
                let indent = ((ui.available_width() - pad_w) / 2.0).max(0.0);
                #[derive(Clone, Copy)]
                enum Osd {
                    None,
                    Arrow(i8, i8),
                    Enter,
                    Back,
                    Menu,
                }
                let rows = [
                    [Osd::None, Osd::Arrow(0, 1), Osd::None],
                    [Osd::Arrow(-1, 0), Osd::Enter, Osd::Arrow(1, 0)],
                    [Osd::Back, Osd::Arrow(0, -1), Osd::Menu],
                ];
                for row in rows {
                    ui.horizontal(|ui| {
                        ui.add_space(indent);
                        ui.spacing_mut().item_spacing.x = gap;
                        for b in row {
                            let size = Vec2::new(bw, bh);
                            let (icon, tip) = match b {
                                Osd::None => {
                                    ui.allocate_exact_size(size, Sense::hover());
                                    continue;
                                }
                                Osd::Arrow(dx, dy) => (Icon::Arrow(dx as f32, -(dy as f32)), "Menu: move"),
                                Osd::Enter => (Icon::Label("Enter"), "Menu: enter / select"),
                                Osd::Back => (Icon::Label("Back"), "Menu: back"),
                                Osd::Menu => (Icon::Label("Menu"), "Open or close the camera's on-screen menu (OSD/PTZ Menu)"),
                            };
                            if pad_button(ui, size, icon, tip, has_cam, false).clicked() {
                                match b {
                                    Osd::Arrow(dx, dy) => {
                                        self.send(Cmd::Send(visca::pan_tilt_drive(1, 1, dx, dy)));
                                        self.send(Cmd::Send(visca::pan_tilt_stop()));
                                    }
                                    Osd::Enter => self.send(Cmd::Send(visca::osd_enter())),
                                    Osd::Back => self.send(Cmd::Send(visca::osd_back())),
                                    Osd::Menu => self.send(Cmd::Send(visca::osd_menu())),
                                    Osd::None => {}
                                }
                            }
                        }
                    });
                    ui.add_space(gap - ui.spacing().item_spacing.y);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(40.0);
                    let mut flip = st.flip.unwrap_or(false);
                    if ui.add_enabled(st.flip.is_some(), egui::Checkbox::new(&mut flip, "Image Flip")).changed() {
                        self.send(Cmd::Set { bytes: visca::flip(flip), field: Field::Flip, value: Value::Flag(flip) });
                    }
                    ui.add_space(40.0);
                    let mut mirror = st.mirror.unwrap_or(false);
                    if ui.add_enabled(st.mirror.is_some(), egui::Checkbox::new(&mut mirror, "Image Mirror")).changed() {
                        self.send(Cmd::Set { bytes: visca::mirror(mirror), field: Field::Mirror, value: Value::Flag(mirror) });
                    }
                });
            });
        });
    }

    fn step_buttons(&mut self, ui: &mut Ui, enabled: bool, op: u8, field: Field, up: &str, down: &str) {
        let w = 70.0;
        if ui.add_enabled(enabled, egui::Button::new(up).min_size(Vec2::new(w, 24.0))).clicked() {
            self.send(Cmd::Touch { bytes: visca::exposure_step(op, true), field });
        }
        if ui.add_enabled(enabled, egui::Button::new(down).min_size(Vec2::new(w, 24.0))).clicked() {
            self.send(Cmd::Touch { bytes: visca::exposure_step(op, false), field });
        }
    }

    // ---------------------------------------------------------------- windows

    fn ui_windows(&mut self, ctx: &egui::Context) {
        if self.show_camera_setup {
            let mut open = true;
            let mut save = false;
            let mut cancel = false;
            egui::Window::new("Camera Setup").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label(RichText::new("Enter each camera's IP address (VISCA over IP, TCP port 5678).").color(DIM));
                ui.add_space(6.0);
                egui::Grid::new("cams").num_columns(3).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("");
                    ui.label("Camera Name");
                    ui.label("IP Address");
                    ui.end_row();
                    for (i, c) in self.camera_edit.iter_mut().enumerate() {
                        ui.label(format!("{}", i + 1));
                        ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(140.0));
                        ui.add(egui::TextEdit::singleline(&mut c.ip).desired_width(150.0).hint_text("e.g. 192.168.1.88"));
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    save = ui.button("Save").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
            if save {
                self.cfg.cameras = self.camera_edit.clone();
                if self.cfg.cameras[self.cfg.active].ip.trim().is_empty() {
                    if let Some(i) = self.cfg.cameras.iter().position(|c| !c.ip.trim().is_empty()) {
                        self.cfg.active = i;
                    }
                }
                self.sync_workers();
                for (i, c) in self.cams.iter().enumerate() {
                    if let Some(c) = c {
                        c.send(Cmd::SetActive(i == self.cfg.active));
                    }
                }
                self.save_cfg();
            }
            if save || cancel || !open {
                self.show_camera_setup = false;
            }
        }

        if self.show_app_settings {
            let mut open = true;
            let mut changed = false;
            egui::Window::new("App Settings").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                changed |= ui.checkbox(&mut self.cfg.always_advanced, "Always open in Advanced View").changed();
                changed |= ui.checkbox(&mut self.cfg.store_exposure, "Store exposure settings with each PTZ preset").changed();
                changed |= ui
                    .checkbox(&mut self.cfg.recall_exposure, "Recall stored exposure settings with presets")
                    .on_hover_text("When off, presets move the camera and set focus but leave exposure as it is.")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.cfg.app_preset_moves, "Presets move at the Preset speed, zoom included")
                    .on_hover_text(
                        "The app moves the camera to each preset itself: pan/tilt at the Preset speed and the zoom at a\n\
                         matching speed. (The camera's own preset move zooms at one fixed speed, and some firmware ignores\n\
                         the Preset speed.) A preset's position is read when you save it here, or learned the first time\n\
                         it's recalled. Turn off to use the camera's own preset moves, e.g. if presets are re-saved\n\
                         from another controller.",
                    )
                    .changed();
                changed |= ui
                    .checkbox(&mut self.cfg.wheel_zoom, "Mouse wheel over Zoom buttons steps zoom")
                    .on_hover_text("Each wheel click = one smallest zoom step. Up = zoom in, down = zoom out.")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.cfg.wheel_focus, "Mouse wheel over Focus buttons steps focus")
                    .on_hover_text("Each wheel click = one smallest focus step. Up = Focus In, down = Focus Out.")
                    .changed();
                changed |= ui
                    .checkbox(&mut self.cfg.af_on_zoom, "Zoom turns AF on")
                    .on_hover_text("When on, pressing Zoom In or Zoom Out switches auto focus on first.\nWhen off, focus stays where it is while you zoom.")
                    .changed();
                ui.separator();
                ui.label(RichText::new("Right-click speed – used while the right mouse button holds an arrow, zoom or focus button").strong());
                egui::Grid::new("right_click_speeds").num_columns(6).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Pan/Tilt");
                    changed |= ui
                        .add(egui::DragValue::new(&mut self.cfg.right_click_pan_tilt_speed).range(1..=visca::PAN_SPEED_MAX))
                        .on_hover_text("1 (slowest) to 24. Tilt goes up to 20, its fastest.")
                        .changed();
                    ui.label("Zoom");
                    changed |= ui.add(egui::DragValue::new(&mut self.cfg.right_click_zoom_speed).range(1..=visca::ZOOM_SPEED_MAX)).on_hover_text("1 (slowest) to 7.").changed();
                    ui.label("Focus");
                    changed |= ui.add(egui::DragValue::new(&mut self.cfg.right_click_focus_speed).range(1..=visca::FOCUS_SPEED_MAX)).on_hover_text("1 (slowest) to 7.").changed();
                    ui.end_row();
                });
                ui.separator();
                ui.label(RichText::new("Step speed – how far one click moves (1 = smallest possible)").strong());
                egui::Grid::new("steps").num_columns(3).spacing([8.0, 6.0]).show(ui, |ui| {
                    ui.label("Pan");
                    changed |= ui.add(egui::DragValue::new(&mut self.cfg.step_pan).range(1..=4096)).changed();
                    changed |= ui.checkbox(&mut self.cfg.reverse_pan_steps, "reverse direction").changed();
                    ui.end_row();
                    ui.label("Tilt");
                    changed |= ui.add(egui::DragValue::new(&mut self.cfg.step_tilt).range(1..=4096)).changed();
                    changed |= ui.checkbox(&mut self.cfg.reverse_tilt_steps, "reverse direction").changed();
                    ui.end_row();
                    ui.label("Zoom");
                    changed |= ui.add(egui::DragValue::new(&mut self.cfg.step_zoom).range(1..=4096)).changed();
                    ui.label("");
                    ui.end_row();
                    ui.label("Focus");
                    changed |= ui.add(egui::DragValue::new(&mut self.cfg.step_focus).range(1..=4096)).changed();
                    changed |= ui.checkbox(&mut self.cfg.reverse_focus_steps, "reverse direction").changed();
                    ui.end_row();
                });
                ui.separator();
                ui.label(
                    RichText::new(
                        "Auto focus button: ON = focus lock off + auto focus on. OFF = auto focus off + focus lock on, \
                         because on these cameras an unlocked camera re-focuses by itself on every zoom. The app also \
                         locks a camera it finds in manual focus, and presets recall their focus with AF off and locked.",
                    )
                    .color(DIM)
                    .size(12.0),
                );
            });
            if changed {
                self.save_cfg();
                self.send_lock_setting();
            }
            if !open {
                self.show_app_settings = false;
            }
        }

        if self.show_help {
            let mut open = true;
            crate::help::show(ctx, &mut open);
            self.show_help = open;
        }
        if self.show_about {
            let mut open = true;
            egui::Window::new("About").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                ui.label(RichText::new(format!("PTZ Camera Control {}", env!("CARGO_PKG_VERSION"))).strong().size(16.0));
                ui.label("Controls PTZ cameras over the network using VISCA (TCP port 5678).");
                ui.label("Settings are stored in:");
                ui.label(RichText::new(Config::path().display().to_string()).color(DIM).size(12.0));
            });
            if !open {
                self.show_about = false;
            }
        }
    }

    fn handle_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        self.frames += 1;
        ctx.request_repaint();
        // (Later when the click-to-frame window is being checked, so it gets its turn first.)
        let at = if std::env::var_os("PTZ_SAMPLE_FRAME").is_some() { 200 } else { 120 };
        // Also at least a moment of real time (frames come fast without vsync); longer when a
        // check needs it (PTZ_TEST_HOLD_MS).
        let hold = std::env::var("PTZ_TEST_HOLD_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1500u64);
        if self.frames >= at && self.started.elapsed() >= Duration::from_millis(hold) && !self.shot_requested {
            self.shot_requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let image = ctx.input(|i| {
            i.raw.events.iter().chain(i.events.iter()).find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = image {
            let [w, h] = img.size;
            let mut rgba = Vec::with_capacity(w * h * 4);
            for px in &img.pixels {
                rgba.extend_from_slice(&px.to_srgba_unmultiplied());
            }
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = image::save_buffer(&path, &rgba, w as u32, h as u32, image::ExtendedColorType::Rgba8);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.frames > 600 && self.started.elapsed() > Duration::from_millis(hold + 20000) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn sample_state() -> CamState {
        CamState {
            connected: true,
            status: "Connected (sample)".into(),
            pan: Some(-120),
            tilt: Some(35),
            zoom: Some(4210),
            focus: Some(4608),
            af: Some(false),
            ae: Some(0x03),
            shutter: Some(1),
            iris: Some(7),
            bright: Some(0),
            wb: Some(visca::WB_COLOR_TEMP),
            color_temp: Some(40),
            luminance: Some(7),
            contrast: Some(8),
            hue: Some(7),
            flip: Some(false),
            mirror: Some(false),
            focus_lock: Some(true),
            ..Default::default()
        }
    }
}

impl eframe::App for PtzApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.handle_screenshot(ctx);
        let test_dpi = self.screenshot.is_some() && std::env::var_os("PTZ_TEST_DPI").is_some();
        if self.screenshot.is_none() || test_dpi || std::env::var_os("PTZ_TEST_POPUP_DPI").is_some() {
            // Take over monitor-scaling changes and resize limits from the window library.
            winpos::install(frame);
        }
        if test_dpi {
            // Check runs only: pretend the window was dragged onto a monitor at half the
            // scaling (e.g. 200 % -> 100 %): Windows suggests a window half the size.
            if self.frames == 40 {
                winpos::test_dpi_change(frame, 96, 0.5);
            }
        }
        self.fit_window(ctx, frame);
        self.content_bottom = 0.0;
        // A backstop: if the window ever ends up with its title bar on no screen, put it back.
        if self.screenshot.is_none() {
            self.frames = self.frames.wrapping_add(1);
            if self.frames % 10 == 0 {
                crate::winpos::keep_on_screen(frame);
            }
        } else if let Some(f) = std::env::var("PTZ_TEST_RESIZE").ok().and_then(|s| s.parse::<f32>().ok()) {
            // Check runs only: resize the window like a person would, to check the UI scales.
            if self.frames == 40 {
                let target = self.design * self.ui_ppp * f;
                winpos::set_client_size(frame, target.x.round() as i32, target.y.round() as i32);
            }
        } else if std::env::var_os("PTZ_TEST_OFFSCREEN").is_some() {
            // Check runs only: throw the window off every screen, then let it recover.
            if self.frames == 20 {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(-9000.0, -9000.0)));
            }
            if self.frames > 40 && self.frames % 10 == 0 {
                crate::winpos::keep_on_screen(frame);
            }
            if self.frames == 115 {
                if let Some(path) = &self.screenshot {
                    let r = ctx.input(|i| i.viewport().outer_rect);
                    let _ = std::fs::write(path.with_extension("txt"), format!("{r:?}"));
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(50));

        // Esc always leaves set mode, also while typing a preset name.
        if self.set_mode && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.exit_set_mode();
        }

        // Gather camera states and finished preset saves.
        let mut states: Vec<Option<CamState>> = Vec::with_capacity(CAMERA_SLOTS);
        let mut save_needed = false;
        for (i, c) in self.cams.iter().enumerate() {
            let s = c.as_ref().map(|c| c.snapshot());
            if let Some(st) = &s {
                for ev in &st.events {
                    match ev {
                        CamEvent::PresetSaved { num, focus, exposure, pos } => {
                            let idx = (*num as usize).saturating_sub(1);
                            if idx < PRESET_SLOTS {
                                let p = &mut self.cfg.presets[i][idx];
                                p.saved = true;
                                p.focus = *focus;
                                if exposure.is_some() {
                                    p.exposure = *exposure;
                                }
                                // A position reading that didn't come: the next recall uses
                                // the camera's own preset and learns it then.
                                p.pos = *pos;
                                save_needed = true;
                            }
                        }
                        CamEvent::PresetLearned { num, pos } => {
                            let idx = (*num as usize).saturating_sub(1);
                            if idx < PRESET_SLOTS {
                                self.cfg.presets[i][idx].pos = Some(*pos);
                                save_needed = true;
                            }
                        }
                    }
                }
            }
            states.push(s);
        }
        if save_needed {
            self.save_cfg();
        }
        let active = self.cfg.active;
        let sample = self.sample_view();
        let has_cam = self.cams[active].is_some() || sample;
        let st = if sample {
            Self::sample_state()
        } else {
            states[active].clone().unwrap_or_else(|| CamState {
                status: if self.screenshot.is_some() { "Check run (no network)".into() } else { "No camera set up".into() },
                ..Default::default()
            })
        };
        if sample {
            for s in states.iter_mut().take(3) {
                *s = Some(st.clone());
            }
        }

        // OBS Preview decides the selected camera (when that's switched on).
        self.follow_obs_preview();
        // An unlocked live camera that's no longer live goes back to normal (locked next time).
        if let Some(i) = self.live_unlocked {
            if self.live_in_obs(i).is_none() {
                self.live_unlocked = None;
            }
        }
        // Keyboard shortcuts (macros).
        self.handle_keys(ctx, &st);

        // Preview picture
        if let Some(pv) = &self.preview {
            let addr = self.cams[active].as_ref().map(|c| c.address.clone());
            pv.configure(addr, self.cfg.show_preview && self.advanced);
            let frame = {
                let s = pv.shared.lock().unwrap();
                if s.seq != self.preview_seq {
                    self.preview_seq = s.seq;
                    s.frame.clone()
                } else {
                    None
                }
            };
            if let Some((w, h, rgba)) = frame {
                let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                match &mut self.preview_tex {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => self.preview_tex = Some(ctx.load_texture("preview", img, egui::TextureOptions::LINEAR)),
                }
            }
        }

        egui::TopBottomPanel::top("menu").show(ctx, |ui| {
            egui::menu::bar(ui, |ui| {
                ui.menu_button("Settings", |ui| {
                    if ui.button("Camera Setup…").clicked() {
                        self.camera_edit = self.cfg.cameras.clone();
                        self.show_camera_setup = true;
                        ui.close_menu();
                    }
                    if ui.button("App Settings…").clicked() {
                        self.show_app_settings = true;
                        ui.close_menu();
                    }
                    if ui.button("Keyboard Shortcuts (Macros)…").clicked() {
                        self.show_macros = true;
                        ui.close_menu();
                    }
                    if ui.button("OBS Link…").clicked() {
                        self.show_obs = true;
                        ui.close_menu();
                    }
                });
                ui.menu_button("View", |ui| {
                    if ui.radio(!self.advanced, "Compact View").clicked() {
                        self.set_view(ctx, false);
                        ui.close_menu();
                    }
                    if ui.radio(self.advanced, "Advanced View").clicked() {
                        self.set_view(ctx, true);
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.checkbox(&mut self.cfg.always_advanced, "Always open in Advanced View").changed() {
                        self.save_cfg();
                    }
                });

                ui.menu_button("Help", |ui| {
                    if ui.button("Instructions & Tips…").clicked() {
                        self.show_help = true;
                        ui.close_menu();
                    }
                    if ui.button("About").clicked() {
                        self.show_about = true;
                        ui.close_menu();
                    }
                });
            });
        });

        let bottom_h = egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let name = self.cfg.cameras[active].name.clone();
                let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 5.0, if st.connected { GOOD } else { BAD });
                ui.label(RichText::new(format!("{name}: {}", st.status)).size(12.0));
                ui.separator();
                let lock = match (st.af, st.focus_lock) {
                    (Some(false), Some(true)) => RichText::new("Focus: manual (locked – zoom won't refocus)").color(DIM),
                    (Some(true), _) => RichText::new("Focus: auto").color(DIM),
                    _ => RichText::new("Focus: –").color(DIM),
                };
                ui.label(lock.size(12.0));
                if self.cfg.obs_enabled {
                    ui.separator();
                    let flash = matches!(self.blocked_at.get(), Some((slot, t)) if slot == active && t.elapsed() < Duration::from_millis(2500));
                    if self.live_in_obs(active).is_some() && self.live_unlocked == Some(active) {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, Color32::from_rgb(0xff, 0xa0, 0x30));
                        ui.label(RichText::new("LIVE in OBS – UNLOCKED, moves go out").size(12.0).strong().color(Color32::from_rgb(0xff, 0xa0, 0x30)))
                            .on_hover_text("Unlocked by double-clicking the camera name. Click any camera name to lock it again.");
                    } else if self.live_in_obs(active).is_some() {
                        let text = if flash { "LIVE in OBS – not moved" } else { "LIVE in OBS – moving blocked (double-click its name to allow)" };
                        let (r, _) = ui.allocate_exact_size(Vec2::new(12.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, LIVE_RED_BRIGHT);
                        ui.label(RichText::new(text).size(12.0).strong().color(if flash { Color32::WHITE } else { LIVE_RED_BRIGHT }));
                    } else if let Some(o) = &self.obs {
                        let st = o.state.lock().unwrap();
                        if !st.connected {
                            ui.label(RichText::new(format!("OBS: {}", st.status)).size(12.0).color(Color32::from_rgb(0xff, 0xd2, 0x7f)))
                                .on_hover_text("Moving cameras isn't blocked while the app can't see OBS. Settings > OBS Link…");
                        } else {
                            ui.label(RichText::new("OBS: linked").size(12.0).color(DIM));
                        }
                    }
                    if flash {
                        ctx.request_repaint_after(Duration::from_millis(200));
                    }
                }
                if let Some(m) = &self.message {
                    ui.separator();
                    ui.label(RichText::new(m).size(12.0).color(Color32::from_rgb(0xff, 0xd2, 0x7f)));
                }
            });
        })
        .response
        .rect
        .height();

        // No scroll areas: the window is always fitted to the whole layout (see fit_window).
        if self.advanced {
            // Each column's content is measured in its own box (a panel itself always fills
            // the window, so measuring the panel would feed the window size back into itself).
            egui::SidePanel::left("left").exact_width(LEFT_WIDTH).resizable(false).show(ctx, |ui| {
                let r = ui.vertical(|ui| {
                    self.ui_header(ui);
                    self.ui_cameras(ui, &states);
                    self.ui_control(ui, &st, has_cam);
                });
                self.content_bottom = self.content_bottom.max(r.response.rect.bottom());
            });
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = ui.vertical(|ui| {
                    self.ui_speeds(ui, has_cam);
                    if self.cfg.show_preview {
                        self.ui_preview(ui);
                    }
                    self.ui_advanced(ui, &st, has_cam);
                });
                self.content_bottom = self.content_bottom.max(r.response.rect.bottom());
            });
        } else {
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = ui.vertical(|ui| {
                    self.ui_header(ui);
                    self.ui_cameras(ui, &states);
                    self.ui_control(ui, &st, has_cam);
                    self.ui_speeds(ui, has_cam);
                });
                self.content_bottom = self.content_bottom.max(r.response.rect.bottom());
            });
        }
        self.measure_layout(bottom_h);
        self.ui_macros_window(ctx);
        self.ui_obs_window(ctx);
        self.tick_frame_job(&states);
        self.ui_framing_window(ctx, &states);
        self.ui_windows(ctx);
    }
}

// -------------------------------------------------------------------- helpers

fn style(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = Color32::from_rgb(0x3a, 0x3a, 0x3a);
    v.extreme_bg_color = Color32::from_rgb(0x11, 0x11, 0x11);
    v.override_text_color = Some(Color32::WHITE);
    v.widgets.inactive.weak_bg_fill = BTN;
    v.widgets.inactive.bg_fill = Color32::from_gray(0x55);
    v.widgets.hovered.weak_bg_fill = BTN_HOVER;
    v.widgets.hovered.bg_fill = BTN_HOVER;
    v.widgets.active.weak_bg_fill = BTN_DOWN;
    v.widgets.active.bg_fill = BTN_DOWN;
    v.selection.bg_fill = ACCENT;
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.button_padding = Vec2::new(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
    });
}

fn group(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(4.0);
    egui::Frame::default()
        .stroke(Stroke::new(2.0_f32, GROUP_BORDER))
        .inner_margin(Margin::same(8))
        .corner_radius(5)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(12.5));
            ui.add_space(2.0);
            add(ui);
        });
}

fn speed_combo(ui: &mut Ui, id: &str, v: &mut u8, min: u8, max: u8) -> bool {
    let text = if *v == 0 { "Step".to_string() } else { v.to_string() };
    let mut opts: Vec<(u8, String)> = Vec::new();
    if min == 0 {
        opts.push((0, "Step (single clicks, smallest move)".to_string()));
    }
    opts.extend((min.max(1)..=max).map(|s| (s, s.to_string())));
    match dropdown(ui, id, 72.0, &text, &opts, Some(&*v)) {
        Some(s) if s != *v => {
            *v = s;
            true
        }
        _ => false,
    }
}

fn pad_button(ui: &mut Ui, size: Vec2, icon: Icon, tip: &str, enabled: bool, lit: bool) -> Response {
    pad_button_keyed(ui, None, false, size, icon, tip, enabled, lit)
}

/// A movement button (arrows, zoom, focus) with a fixed identity `key`, so the press survives
/// anything else in the window appearing or changing while it's held; `held` keeps it drawn
/// pressed until the mouse button is let go.
fn move_button(ui: &mut Ui, key: &str, held: bool, size: Vec2, icon: Icon, tip: &str, enabled: bool) -> Response {
    pad_button_keyed(ui, Some(key), held, size, icon, tip, enabled, false)
}

#[allow(clippy::too_many_arguments)]
fn pad_button_keyed(ui: &mut Ui, key: Option<&str>, held: bool, size: Vec2, icon: Icon, tip: &str, enabled: bool, lit: bool) -> Response {
    let sense = if enabled { Sense::click_and_drag() } else { Sense::hover() };
    let (rect, resp) = match key {
        Some(k) => {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            (rect, ui.interact(rect, egui::Id::new(("move button", k)), sense))
        }
        None => ui.allocate_exact_size(size, sense),
    };
    let down = enabled && (held || resp.is_pointer_button_down_on());
    let fill = if !enabled {
        BTN_OFF
    } else if down {
        BTN_DOWN
    } else if lit {
        ACCENT
    } else if resp.hovered() {
        BTN_HOVER
    } else {
        BTN
    };
    let col = if enabled { Color32::WHITE } else { Color32::from_gray(0x8a) };
    let p = ui.painter();
    p.rect_filled(rect, 4.0, fill);
    let c = rect.center();
    let s = size.min_elem() * 0.2;
    match icon {
        Icon::Arrow(dx, dy) => {
            let d = Vec2::new(dx, dy).normalized();
            let perp = Vec2::new(-d.y, d.x);
            // Shaft plus a pointed head so diagonals read clearly.
            p.line_segment([c - d * s * 1.3, c + d * s * 0.2], Stroke::new(s * 0.45, col));
            let tip_pt = c + d * s * 1.4;
            let b1 = c + perp * s * 0.95;
            let b2 = c - perp * s * 0.95;
            p.add(Shape::convex_polygon(vec![tip_pt, b2, b1], col, Stroke::NONE));
        }
        Icon::Home => {
            let roof = vec![c + Vec2::new(0.0, -s * 1.2), c + Vec2::new(s * 1.2, -s * 0.1), c + Vec2::new(-s * 1.2, -s * 0.1)];
            p.add(Shape::convex_polygon(roof, col, Stroke::NONE));
            p.rect_filled(Rect::from_min_max(c + Vec2::new(-s * 0.8, -s * 0.1), c + Vec2::new(s * 0.8, s * 1.1)), 0.0, col);
        }
        Icon::Magnifier(plus) => {
            let r = s * 0.95;
            let lc = c + Vec2::new(-s * 0.25, -s * 0.25);
            p.circle_stroke(lc, r, Stroke::new(s * 0.28, col));
            let dir = Vec2::new(1.0, 1.0).normalized();
            p.line_segment([lc + dir * r, lc + dir * (r + s * 0.9)], Stroke::new(s * 0.4, col));
            p.line_segment([lc - Vec2::new(r * 0.5, 0.0), lc + Vec2::new(r * 0.5, 0.0)], Stroke::new(s * 0.22, col));
            if plus {
                p.line_segment([lc - Vec2::new(0.0, r * 0.5), lc + Vec2::new(0.0, r * 0.5)], Stroke::new(s * 0.22, col));
            }
        }
        Icon::Sign(plus) => {
            let l = s * 1.1;
            p.line_segment([c - Vec2::new(l, 0.0), c + Vec2::new(l, 0.0)], Stroke::new(s * 0.45, col));
            if plus {
                p.line_segment([c - Vec2::new(0.0, l), c + Vec2::new(0.0, l)], Stroke::new(s * 0.45, col));
            }
        }
        Icon::Monitor => {
            let scr = Rect::from_center_size(c + Vec2::new(0.0, -s * 0.3), Vec2::new(s * 3.2, s * 2.0));
            p.rect_stroke(scr, 1.0, Stroke::new(1.6_f32, col), egui::StrokeKind::Inside);
            p.line_segment([c + Vec2::new(0.0, s * 0.7), c + Vec2::new(0.0, s * 1.1)], Stroke::new(1.6_f32, col));
            p.line_segment([c + Vec2::new(-s * 0.8, s * 1.15), c + Vec2::new(s * 0.8, s * 1.15)], Stroke::new(1.6_f32, col));
        }
        Icon::Frame => {
            let r = Rect::from_center_size(c, Vec2::new(s * 3.4, s * 2.3));
            let k = s * 0.8;
            let st = Stroke::new(1.6_f32, col);
            for (corner, dx, dy) in [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.left_bottom(), 1.0, -1.0), (r.right_bottom(), -1.0, -1.0)] {
                p.line_segment([corner, corner + Vec2::new(k * dx, 0.0)], st);
                p.line_segment([corner, corner + Vec2::new(0.0, k * dy)], st);
            }
            let inner = Rect::from_center_size(c + Vec2::new(s * 0.35, -s * 0.15), Vec2::new(s * 1.3, s * 0.85));
            p.rect_stroke(inner, 0.0, Stroke::new(1.3_f32, col), egui::StrokeKind::Inside);
        }
        Icon::Label(t) => {
            p.text(c, Align2::CENTER_CENTER, t, FontId::proportional(13.0), col);
        }
    }
    resp.on_hover_text(tip)
}

fn elide(s: &str, max_w: f32) -> String {
    let max_chars = ((max_w / 6.8) as usize).max(4);
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars - 1).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod hold_tests {
    use eframe::egui::{self, Sense, Vec2};

    /// Simulated frames: press a click-and-drag button, then keep holding while the mouse wobbles
    /// a little / time passes / something appears above it. Reports whether the UI library still
    /// says the button is held.
    fn run(wobble: f32, secs: f64, shift_ids: bool, keyed: bool) -> bool {
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let mut still_down = true;
        let pos = egui::Pos2::new(60.0, 60.0);
        for frame in 0..40 {
            let mut events = vec![];
            if frame == 1 {
                events.push(egui::Event::PointerMoved(pos));
            }
            if frame == 2 {
                events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
            }
            if frame > 2 {
                let p = pos + Vec2::new(wobble * (frame as f32 / 40.0), 0.0);
                events.push(egui::Event::PointerMoved(p));
            }
            t += secs / 40.0;
            let input = egui::RawInput { time: Some(t), events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(400.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if shift_ids && frame > 10 {
                        ui.label("something new above");
                    }
                    let resp = if keyed {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(80.0), Sense::hover());
                        ui.interact(r, egui::Id::new(("move button", "zin")), Sense::click_and_drag())
                    } else {
                        ui.allocate_exact_size(Vec2::splat(80.0), Sense::click_and_drag()).1
                    };
                    if frame > 3 {
                        still_down &= resp.is_pointer_button_down_on();
                    }
                });
            });
        }
        still_down
    }

    /// The "zoom stops while held" report: something above the button changing while it's held
    /// made the UI library forget the press (measured here); a button with a fixed identity
    /// keeps it, through wobbles and long holds too.
    #[test]
    fn held_button_survives_changes_around_it() {
        assert!(!run(0.0, 0.5, true, false), "expected: an unkeyed button loses the press when the layout above changes");
        for (wobble, secs, shift) in [(0.0, 0.5, false), (0.0, 3.0, false), (10.0, 3.0, false), (10.0, 3.0, true), (0.0, 0.5, true)] {
            assert!(run(wobble, secs, shift, true), "keyed button lost the press (wobble {wobble}, {secs} s, layout change {shift})");
        }
    }
}

/// A text box (or a number box being typed into) has the keyboard.
fn typing_in_text_box(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused()).is_some_and(|id| egui::text_edit::TextEditState::load(ctx, id).is_some())
}
/// The stop command for a held movement (shortcut action or button id).
fn stop_for(action: &str) -> Cmd {
    match action {
        "zoomin" | "zoomout" | "zin" | "zout" => Cmd::ZoomDrive { dir: 0, speed: 0 },
        "focusin" | "focusout" | "fnear" | "ffar" => Cmd::FocusDrive { dir: 0, speed: 0 },
        _ => Cmd::PanTiltDrive { pan_speed: 1, tilt_speed: 1, pan_dir: 0, tilt_dir: 0 },
    }
}
/// Commands that move the camera (blocked while it's live in OBS). Stops never count; picture
/// settings (exposure, colour) aren't movement. Home, the OSD menu (a preset recall) and its
/// arrows do move it.
fn moves_camera(c: &Cmd) -> bool {
    match c {
        Cmd::PanTiltDrive { pan_dir, tilt_dir, .. } => *pan_dir != 0 || *tilt_dir != 0,
        Cmd::ZoomDrive { dir, .. } | Cmd::FocusDrive { dir, .. } => *dir != 0,
        Cmd::StepPanTilt { .. } | Cmd::StepZoom(_) | Cmd::StepFocus(_) | Cmd::RecallPreset { .. } | Cmd::SetAutoFocus(_) | Cmd::FrameTo { .. } => true,
        Cmd::Send(b) => {
            let stop = *b == visca::pan_tilt_stop();
            !stop && ((b.len() > 3 && b[1] == 0x01 && b[2] == 0x06) || *b == visca::osd_menu())
        }
        _ => false,
    }
}
#[cfg(test)]
mod obs_block_tests {
    use super::*;

    /// While live in OBS: every move is refused, every stop and picture setting goes through.
    #[test]
    fn only_movement_is_blocked() {
        for c in [
            Cmd::PanTiltDrive { pan_speed: 5, tilt_speed: 5, pan_dir: 1, tilt_dir: 0 },
            Cmd::ZoomDrive { dir: -1, speed: 3 },
            Cmd::FocusDrive { dir: 1, speed: 3 },
            Cmd::StepZoom(1),
            Cmd::StepPanTilt { dpan: 1, dtilt: 0 },
            Cmd::StepFocus(-1),
            Cmd::SetAutoFocus(true),
            Cmd::RecallPreset { num: 1, speed: 12, focus: None, exposure: None, target: None },
            Cmd::Send(visca::home()),
            Cmd::Send(visca::osd_menu()),
            Cmd::Send(visca::pan_tilt_drive(1, 1, 1, 0)),
        ] {
            assert!(moves_camera(&c), "should be blocked: {c:?}");
        }
        for c in [
            Cmd::PanTiltDrive { pan_speed: 1, tilt_speed: 1, pan_dir: 0, tilt_dir: 0 },
            Cmd::ZoomDrive { dir: 0, speed: 0 },
            Cmd::FocusDrive { dir: 0, speed: 0 },
            Cmd::Send(visca::pan_tilt_stop()),
            Cmd::Set { bytes: visca::shutter_direct(3), field: Field::Shutter, value: Value::Num(3) },
            Cmd::SavePreset { num: 1, with_exposure: false, speed: 12 },
            Cmd::Send(visca::wb_one_push()),
        ] {
            assert!(!moves_camera(&c), "should go through: {c:?}");
        }
    }
}
#[cfg(test)]
mod scaled_popup_tests {
    use eframe::egui::{self, emath::TSTransform, Pos2, Rect, Sense, Vec2};

    /// The click-to-frame window draws its contents in a layer scaled to its monitor. A press at
    /// a screen point must come back as the matching point in the (unscaled) layout, so a box
    /// dragged on the picture is where it looks.
    #[test]
    fn pointer_lands_in_scaled_layer() {
        let ctx = egui::Context::default();
        let scale = 0.5f32;
        let mut seen = None;
        for frame in 0..6 {
            let mut events = vec![];
            // Screen point (100, 60) = layout point (200, 120) at half scale.
            let pos = Pos2::new(100.0, 60.0);
            if frame >= 3 {
                events.push(egui::Event::PointerMoved(pos));
            }
            if frame == 4 {
                events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() });
            }
            let input = egui::RawInput { events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 300.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                let full = Rect::from_min_size(Pos2::ZERO, ctx.screen_rect().size() / scale);
                let area = egui::Area::new(egui::Id::new("a")).fixed_pos(Pos2::ZERO).order(egui::Order::Background).show(ctx, |ui| {
                    ui.set_clip_rect(full);
                    let (_r, resp) = ui.allocate_exact_size(full.size(), Sense::click_and_drag());
                    if resp.is_pointer_button_down_on() {
                        seen = resp.interact_pointer_pos();
                    }
                });
                ctx.set_transform_layer(area.response.layer_id, TSTransform::from_scaling(scale));
            });
        }
        let p = seen.expect("press not seen on the scaled layer");
        assert!((p.x - 200.0).abs() < 0.5 && (p.y - 120.0).abs() < 0.5, "{p:?}");
    }
}
/// The Windows key code for a key (keyboard shortcuts are saved as Windows key codes).
#[cfg_attr(windows, allow(dead_code))]
fn vk_of(k: egui::Key) -> Option<u32> {
    use egui::Key::*;
    let letters = [A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z];
    if let Some(i) = letters.iter().position(|x| *x == k) {
        return Some(0x41 + i as u32);
    }
    let digits = [Num0, Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9];
    if let Some(i) = digits.iter().position(|x| *x == k) {
        return Some(0x30 + i as u32);
    }
    let fkeys = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24];
    if let Some(i) = fkeys.iter().position(|x| *x == k) {
        return Some(0x70 + i as u32);
    }
    Some(match k {
        ArrowLeft => 0x25,
        ArrowUp => 0x26,
        ArrowRight => 0x27,
        ArrowDown => 0x28,
        Space => 0x20,
        Enter => 0x0D,
        Tab => 0x09,
        Backspace => 0x08,
        Escape => 0x1B,
        Home => 0x24,
        End => 0x23,
        PageUp => 0x21,
        PageDown => 0x22,
        Insert => 0x2D,
        Delete => 0x2E,
        Semicolon => 0xBA,
        Equals | Plus => 0xBB,
        Comma => 0xBC,
        Minus => 0xBD,
        Period => 0xBE,
        Slash => 0xBF,
        Backtick => 0xC0,
        OpenBracket => 0xDB,
        Backslash => 0xDC,
        CloseBracket => 0xDD,
        Quote => 0xDE,
        _ => return None,
    })
}