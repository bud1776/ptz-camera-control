//! Settings saved between runs (speeds, cameras, presets, view choices).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const CAMERA_SLOTS: usize = 8;
pub const PRESET_SLOTS: usize = 9;

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct CameraCfg {
    pub name: String,
    pub ip: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq)]
pub struct ExposureSnap {
    pub ae: u8,
    pub shutter: u16,
    pub iris: u16,
    pub bright: u16,
    pub wb: u8,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct PresetCfg {
    pub name: String,
    #[serde(default)]
    pub saved: bool,
    #[serde(default)]
    pub focus: Option<u16>,
    #[serde(default)]
    pub exposure: Option<ExposureSnap>,
    /// Where the camera is at this preset (read when saved, or learned at the first recall),
    /// so the app can make the move itself at the chosen speed.
    #[serde(default)]
    pub pos: Option<PresetPos>,
}

/// Click-to-frame reference for one camera: where it was when its wide picture was taken, and
/// what calibration measured (None = estimated). See framing.rs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct FrameRef {
    pub pan_tilt: Option<(i16, i16)>,
    pub zoom: u16,
    /// Pan / tilt units across the whole picture width / height (signed).
    pub pan_span: Option<f32>,
    pub tilt_span: Option<f32>,
    /// Measured zoom curve: (zoom position, magnification vs. zoomed all the way out).
    #[serde(default)]
    pub zoom_curve: Option<Vec<(u16, f32)>>,
    /// The lens's magnification at full zoom (30x when not set; the PT20X has 20x).
    #[serde(default)]
    pub full_zoom: Option<f32>,
    #[serde(default)]
    pub calibrated: bool,
}

/// A preset's position: pan/tilt (None on a zoom-only camera) and zoom.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct PresetPos {
    pub pan_tilt: Option<(i16, i16)>,
    pub zoom: u16,
}

/// One keyboard shortcut: a Windows virtual-key code plus modifiers, and the action it runs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MacroBinding {
    pub action: String,
    pub vk: u32,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub alt: bool,
}

/// Every action a shortcut can run: (id, label).
pub fn macro_actions() -> Vec<(String, String)> {
    let mut v = Vec::new();
    for i in 1..=CAMERA_SLOTS {
        v.push((format!("cam{i}"), format!("Select camera {i}")));
    }
    for i in 1..=PRESET_SLOTS {
        v.push((format!("preset{i}"), format!("Recall preset {i}")));
    }
    for (id, label) in [
        ("up", "Move up"),
        ("down", "Move down"),
        ("left", "Move left"),
        ("right", "Move right"),
        ("upleft", "Move up-left"),
        ("upright", "Move up-right"),
        ("downleft", "Move down-left"),
        ("downright", "Move down-right"),
        ("home", "Home position"),
        ("zoomin", "Zoom in"),
        ("zoomout", "Zoom out"),
        ("focusin", "Focus in"),
        ("focusout", "Focus out"),
        ("af", "Auto focus on/off"),
    ] {
        v.push((id.to_string(), label.to_string()));
    }
    v
}

/// The original app's hot keys (`0x140008d60`): F1–F9 recall presets 1–9, W/A/S/D move,
/// Q/E zoom (which of Q/E is in/out is estimated).
pub fn default_macros() -> Vec<MacroBinding> {
    let mut v = Vec::new();
    let key = |action: &str, vk: u32| MacroBinding { action: action.into(), vk, ctrl: false, shift: false, alt: false };
    for i in 0..PRESET_SLOTS as u32 {
        v.push(key(&format!("preset{}", i + 1), 0x70 + i)); // VK_F1..VK_F9
    }
    v.push(key("up", 'W' as u32));
    v.push(key("left", 'A' as u32));
    v.push(key("down", 'S' as u32));
    v.push(key("right", 'D' as u32));
    v.push(key("zoomout", 'Q' as u32));
    v.push(key("zoomin", 'E' as u32));
    v
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Config {
    pub cameras: Vec<CameraCfg>,
    pub presets: Vec<Vec<PresetCfg>>,
    pub active: usize,
    /// 0 = single-click step mode, otherwise the VISCA speed.
    pub pan_speed: u8,
    pub tilt_speed: u8,
    pub zoom_speed: u8,
    pub focus_speed: u8,
    pub preset_speed: u8,
    /// Speeds used while the right mouse button holds a button (App Settings).
    pub right_click_pan_tilt_speed: u8,
    pub right_click_zoom_speed: u8,
    pub right_click_focus_speed: u8,
    pub pan_tilt_lock: bool,
    pub step_pan: i32,
    pub step_tilt: i32,
    pub step_zoom: i32,
    pub step_focus: i32,
    pub reverse_pan_steps: bool,
    pub reverse_tilt_steps: bool,
    pub reverse_focus_steps: bool,
    pub always_advanced: bool,
    /// Zoom In/Out switches auto focus on first.
    pub af_on_zoom: bool,
    /// Presets put back their stored exposure settings.
    pub recall_exposure: bool,
    /// Presets are moved by the app (pan/tilt and zoom at the Preset speed) instead of the
    /// camera's own preset move (whose zoom speed is fixed, and whose speed newer firmware
    /// takes from when the preset was saved).
    pub app_preset_moves: bool,
    /// Keyboard macros (shortcut keys).
    pub macros_enabled: bool,
    /// Work even when another program is in front.
    pub macros_global: bool,
    pub macros: Vec<MacroBinding>,
    /// Mouse wheel over the zoom / focus buttons steps zoom / focus.
    pub wheel_zoom: bool,
    pub wheel_focus: bool,
    /// UI size relative to 100 % at the monitor's own scaling (follows window resizing).
    pub ui_scale: f32,
    /// Last measured layout heights (points), so the window opens at the right size.
    pub design_h_advanced: f32,
    pub design_h_compact: f32,
    pub advanced_view: bool,
    pub store_exposure: bool,
    pub show_preview: bool,
    /// OBS link: a camera whose linked OBS source or scene is showing in Program can't be moved.
    pub obs_enabled: bool,
    pub obs_host: String,
    pub obs_port: u16,
    /// The OBS WebSocket server password (OBS keeps it as plain text too).
    pub obs_password: String,
    /// Per camera slot: the OBS source or scene name it's linked to (empty = none).
    pub obs_links: Vec<String>,
    /// The selected camera follows OBS's Preview (Studio Mode).
    pub obs_follow_preview: bool,
    /// Per camera slot: its click-to-frame picture's reference (None = not set).
    pub frames: Vec<Option<FrameRef>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            cameras: (1..=CAMERA_SLOTS)
                .map(|i| CameraCfg { name: format!("Camera{i}"), ip: String::new() })
                .collect(),
            presets: vec![vec![PresetCfg::default(); PRESET_SLOTS]; CAMERA_SLOTS],
            active: 0,
            pan_speed: 5,
            tilt_speed: 5,
            zoom_speed: 5,
            focus_speed: 5,
            preset_speed: 12,
            right_click_pan_tilt_speed: 1,
            right_click_zoom_speed: 1,
            right_click_focus_speed: 1,
            pan_tilt_lock: false,
            step_pan: 1,
            step_tilt: 1,
            step_zoom: 1,
            step_focus: 1,
            reverse_pan_steps: false,
            reverse_tilt_steps: false,
            reverse_focus_steps: false,
            always_advanced: false,
            af_on_zoom: true,
            recall_exposure: true,
            app_preset_moves: true,
            macros_enabled: true,
            macros_global: false,
            macros: default_macros(),
            wheel_zoom: true,
            wheel_focus: true,
            ui_scale: 1.0,
            design_h_advanced: 0.0,
            design_h_compact: 0.0,
            advanced_view: true,
            store_exposure: false,
            show_preview: false,
            obs_enabled: false,
            obs_host: "127.0.0.1".into(),
            obs_port: 4455,
            obs_password: String::new(),
            obs_links: vec![String::new(); CAMERA_SLOTS],
            obs_follow_preview: false,
            frames: vec![None; CAMERA_SLOTS],
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        // Windows: %APPDATA%; Mac: ~/Library/Application Support; elsewhere: ~/.config.
        let base = if cfg!(target_os = "macos") {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library").join("Application Support"))
        } else if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        };
        base.unwrap_or_else(std::env::temp_dir).join("PTZ Control Rust").join("config.json")
    }

    pub fn thumb_path(cam: usize, preset: usize) -> PathBuf {
        Self::path()
            .with_file_name("thumbs")
            .join(format!("camera{}_preset{}.png", cam + 1, preset + 1))
    }

    /// The click-to-frame picture of a camera slot.
    pub fn frame_path(cam: usize) -> PathBuf {
        Self::path().with_file_name("frames").join(format!("camera{}.jpg", cam + 1))
    }

    pub fn load() -> Config {
        let mut c: Config = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        c.normalize();
        c
    }

    pub fn normalize(&mut self) {
        while self.cameras.len() < CAMERA_SLOTS {
            let i = self.cameras.len() + 1;
            self.cameras.push(CameraCfg { name: format!("Camera{i}"), ip: String::new() });
        }
        self.cameras.truncate(CAMERA_SLOTS);
        // A fresh install starts with no cameras: Settings > Camera Setup.
        self.obs_links.resize(CAMERA_SLOTS, String::new());
        self.frames.resize(CAMERA_SLOTS, None);
        if self.obs_port == 0 {
            self.obs_port = 4455;
        }
        self.presets.resize(CAMERA_SLOTS, vec![PresetCfg::default(); PRESET_SLOTS]);
        for p in &mut self.presets {
            p.resize(PRESET_SLOTS, PresetCfg::default());
        }
        self.active = self.active.min(CAMERA_SLOTS - 1);
        self.pan_speed = self.pan_speed.min(crate::visca::PAN_SPEED_MAX);
        self.tilt_speed = self.tilt_speed.min(crate::visca::TILT_SPEED_MAX);
        self.zoom_speed = self.zoom_speed.min(crate::visca::ZOOM_SPEED_MAX);
        self.focus_speed = self.focus_speed.min(crate::visca::FOCUS_SPEED_MAX);
        self.preset_speed = self.preset_speed.clamp(1, 24);
        for s in [&mut self.step_pan, &mut self.step_tilt, &mut self.step_zoom, &mut self.step_focus] {
            *s = (*s).clamp(1, 4096);
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap_or_default())?;
        std::fs::rename(&tmp, &path)
    }
}
