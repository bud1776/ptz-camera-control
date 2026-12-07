//! One background worker per camera. It keeps a VISCA/TCP connection open, sends the user's
//! commands immediately and keeps a live copy of the camera's settings by asking for them one
//! question at a time (see MECHANICS.md, "New sync design").
//!
//! Every message sent waits in an in-order list until its first answer arrives: an ACK
//! (`90 4y FF`) or error for a command, a reply or error for a question. The camera answers
//! strictly in the order it received them (checked on the PT30X-SDI G2), so every answer is
//! matched to exactly the message that caused it and values can never be mixed up.

use crate::config::{ExposureSnap, PresetPos};
use crate::visca::{self, classify, parse_reply, Field, PacketKind, Value, ALL_FIELDS, FIELD_COUNT};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub const VISCA_PORT: u16 = 5678;
const ANSWER_TIMEOUT: Duration = Duration::from_millis(1000);
const QUIET_AFTER_TIMEOUT: Duration = Duration::from_millis(250);
const ACTIVE_GAP: Duration = Duration::from_millis(40);
const BACKGROUND_GAP: Duration = Duration::from_millis(150);
const RECONNECT_EVERY: Duration = Duration::from_secs(2);
const STEP_MEMORY: Duration = Duration::from_secs(3);
/// Longest wait for a preset move (a slow preset speed over a long way).
const RECALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The readings must stay unchanged this long after moving before the camera counts as arrived.
const RECALL_SETTLE: Duration = Duration::from_millis(600);
/// If nothing changes for this long, the camera was already at the preset.
const RECALL_NO_MOVE: Duration = Duration::from_millis(1500);
const STEP_PT_SPEED: u8 = 5;
/// An app-made preset zoom gives up driving after this long and goes straight to the target.
const ZOOM_GOAL_TIMEOUT: Duration = Duration::from_secs(60);
/// Zoom closer than this to a preset's zoom is finished with one exact zoom command.
const ZOOM_CLOSE: u16 = 64;

const FAST: [Field; 4] = [Field::PanTilt, Field::Zoom, Field::Focus, Field::AutoFocus];
const SLOW: [Field; 13] = [
    Field::AeMode,
    Field::Shutter,
    Field::Iris,
    Field::Bright,
    Field::WhiteBalance,
    Field::Luminance,
    Field::Contrast,
    Field::Hue,
    Field::RedGain,
    Field::BlueGain,
    Field::ColorTemp,
    Field::Flip,
    Field::Mirror,
];

#[derive(Clone, Debug, Default)]
pub struct CamState {
    pub connected: bool,
    pub status: String,
    pub pan: Option<i16>,
    pub tilt: Option<i16>,
    pub zoom: Option<u16>,
    pub focus: Option<u16>,
    pub af: Option<bool>,
    pub ae: Option<u8>,
    pub shutter: Option<u16>,
    pub iris: Option<u16>,
    pub bright: Option<u16>,
    pub wb: Option<u8>,
    pub red_gain: Option<u16>,
    pub blue_gain: Option<u16>,
    pub color_temp: Option<u16>,
    pub luminance: Option<u16>,
    pub contrast: Option<u16>,
    pub hue: Option<u16>,
    pub flip: Option<bool>,
    pub mirror: Option<bool>,
    pub focus_lock: Option<bool>,
    pub unlock_sent: u32,
    pub recalling: bool,
    pub events: Vec<CamEvent>,
}

#[derive(Clone, Debug)]
pub enum CamEvent {
    PresetSaved {
        num: u8,
        focus: Option<u16>,
        exposure: Option<ExposureSnap>,
        /// Where the camera was (None if a reading didn't come).
        pos: Option<PresetPos>,
    },
    /// The camera's own preset move ended here: remember it so later recalls can be made by
    /// the app at the chosen speed.
    PresetLearned { num: u8, pos: PresetPos },
}

#[derive(Clone, Debug)]
pub enum Cmd {
    /// A plain command with nothing to keep in sync.
    Send(Vec<u8>),
    /// A command that sets a known value (shown at once, then confirmed by the camera).
    Set { bytes: Vec<u8>, field: Field, value: Value },
    /// A command that changes a value we can't predict (up/down buttons).
    Touch { bytes: Vec<u8>, field: Field },
    SetAutoFocus(bool),
    PanTiltDrive { pan_speed: u8, tilt_speed: u8, pan_dir: i8, tilt_dir: i8 },
    ZoomDrive { dir: i8, speed: u8 },
    FocusDrive { dir: i8, speed: u8 },
    StepPanTilt { dpan: i32, dtilt: i32 },
    StepZoom(i32),
    StepFocus(i32),
    /// speed: the preset speed, sent first (newer firmware stores it with the preset).
    SavePreset { num: u8, with_exposure: bool, speed: u8 },
    /// 	arget: the preset's stored position; when given, the app makes the move itself
    /// (pan/tilt at speed, zoom at a matching speed) instead of the camera's preset recall.
    RecallPreset { num: u8, speed: u8, focus: Option<u16>, exposure: Option<ExposureSnap>, target: Option<PresetPos> },
    /// Click-to-frame: pan/tilt to a position at `speed` and zoom to a position; `af` switches
    /// auto focus on first.
    FrameTo { pan_tilt: Option<(i16, i16)>, zoom: Option<u16>, speed: u8, af: bool },
    SetActive(bool),
    /// App setting "Zoom turns AF on" is off: AF off also locks focus.
    SetLockWhenAfOff(bool),
    Shutdown,
}

enum Msg {
    Cmd(Cmd),
    Packet(u64, Vec<u8>),
    Closed(u64),
}

pub struct Camera {
    pub address: String,
    pub state: Arc<Mutex<CamState>>,
    tx: Sender<Msg>,
}

impl Camera {
    pub fn spawn(address: &str, active: bool) -> Camera {
        let state = Arc::new(Mutex::new(CamState { status: "Connecting…".into(), ..Default::default() }));
        let (tx, rx) = mpsc::channel();
        let mut w = Worker::new(address.to_string(), state.clone(), rx, tx.clone(), active);
        thread::Builder::new()
            .name(format!("camera {address}"))
            .spawn(move || w.run())
            .expect("spawn camera worker");
        Camera { address: address.to_string(), state, tx }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(Msg::Cmd(c));
    }

    pub fn snapshot(&self) -> CamState {
        let mut s = self.state.lock().unwrap();
        let copy = s.clone();
        s.events.clear();
        copy
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Cmd(Cmd::Shutdown));
    }
}

enum Step {
    PanTilt(i32, i32),
    Zoom(i32),
    Focus(i32),
}

/// Something sent that still waits for its first answer.
enum Waiting {
    Command(Instant),
    Question(Field, Instant),
}

impl Waiting {
    fn sent(&self) -> Instant {
        match self {
            Waiting::Command(t) | Waiting::Question(_, t) => *t,
        }
    }
}

struct SavePending {
    num: u8,
    started: Instant,
    need: Vec<Field>,
    focus: Option<u16>,
    exp: ExposureSnap,
    with_exposure: bool,
    zoom: Option<u16>,
    pt: Option<(i16, i16)>,
}

/// A preset recall in progress. Nothing else is sent to the camera until it has arrived:
/// the PT20X-ZCAM rejects lens commands while it's moving (`90 6y 41`), and its "done"
/// (`90 5y`) comes the moment the command is accepted, not when the move ends. So arrival is
/// judged from the zoom and pan/tilt readings.
struct RecallPending {
    started: Instant,
    focus: Option<u16>,
    exposure: Option<ExposureSnap>,
    /// Last zoom and pan/tilt readings taken during the move.
    last_zoom: Option<u16>,
    last_pt: Option<(i16, i16)>,
    /// The readings changed at least once (the camera really moved).
    moved: bool,
    /// Identical readings in a row.
    stable: u8,
    /// When the last reading changed.
    last_change: Instant,
    num: u8,
    /// The camera made this move itself: remember where it ended.
    learn: bool,
    /// An app-made move's destination: arrival is the moment the readings reach it.
    target: Option<PresetPos>,
    /// Zoom and pan/tilt shown when the recall started (a first reading that differs means the
    /// camera moved, also when it got there before the first reading).
    from_zoom: Option<u16>,
    from_pt: Option<(i16, i16)>,
}

/// An app-made preset zoom: the zoom is driven at the chosen speed and, just before it gets
/// there, stopped and finished with an exact zoom command. (The camera's own preset zoom always
/// runs at one speed, and zoom-to-position has no speed: measured on all three cameras.)
struct ZoomGoal {
    target: u16,
    dir: i8,
    last: Option<(u16, Instant)>,
    /// Zoom units per second, from the readings.
    rate: f32,
    started: Instant,
}

struct Worker {
    address: String,
    state: Arc<Mutex<CamState>>,
    rx: Receiver<Msg>,
    tx: Sender<Msg>,
    stream: Option<TcpStream>,
    gen: u64,
    active: bool,
    next_connect: Instant,
    waiting: VecDeque<Waiting>,
    errors: [u8; FIELD_COUNT],
    dirty_at: [Option<Instant>; FIELD_COUNT],
    priority: VecDeque<Field>,
    fast_i: usize,
    slow_i: usize,
    bg_i: usize,
    fast_since_slow: usize,
    next_poll: Instant,
    first_af_seen: bool,
    pt_target: Option<(i16, i16, Instant)>,
    zoom_target: Option<(u16, Instant)>,
    focus_target: Option<(u16, Instant)>,
    waiting_steps: Vec<(Field, Step)>,
    save: Option<SavePending>,
    recall: Option<RecallPending>,
    zoom_goal: Option<ZoomGoal>,
    /// Commands not sent yet. Measured on the PT20X-ZCAM: a command sent while the previous
    /// one hasn't been accepted (`90 4y FF`) is rejected, so commands go one at a time.
    cmd_queue: VecDeque<(Vec<u8>, u8)>,
    /// The command sent and not yet accepted: bytes, when, retries used.
    cmd_inflight: Option<(Vec<u8>, Instant, u8)>,
    /// Don't send the next command before this (short pause before a retry).
    cmd_not_before: Instant,
    /// Questions that got no answer at all, in a row (zoom-only cameras ignore pan/tilt).
    silent: [u8; FIELD_COUNT],
    /// A question given up on is tried again after this (never given up on for good, so a
    /// short network hiccup can't switch a reading off forever).
    silent_until: [Option<Instant>; FIELD_COUNT],
    /// The last auto-focus change asked for: wanted, when, retried.
    af_request: Option<(bool, Instant, bool)>,
    /// A movement button is held (pan/tilt, zoom or focus drive): readings pause so the camera
    /// gets the commands at once and the move stays smooth.
    moving: bool,
    /// Readings resume after this (shortly after a move stops).
    quiet_until: Instant,
    /// The camera's focus lock as last set by this app (None = not known yet).
    locked: Option<bool>,
    lock_when_af_off: bool,
    /// How long the camera took to answer the last question.
    last_answer: Duration,
}

/// Measured on the PT20X-ZCAM: ocus lock / unlock take 430-500 ms to be accepted.
const CMD_ACCEPT_TIMEOUT: Duration = Duration::from_millis(1500);
/// A command the camera rejects while busy is tried again this many times.
const CMD_RETRIES: u8 = 4;
const SILENT_RECHECK: Duration = Duration::from_secs(60);
const SILENT_TIMEOUT: Duration = Duration::from_millis(300);
const CMD_RETRY_PAUSE: Duration = Duration::from_millis(150);

fn slot(f: Field) -> usize {
    f.index()
}

impl Worker {
    fn new(address: String, state: Arc<Mutex<CamState>>, rx: Receiver<Msg>, tx: Sender<Msg>, active: bool) -> Self {
        let now = Instant::now();
        Worker {
            address,
            state,
            rx,
            tx,
            stream: None,
            gen: 0,
            active,
            next_connect: now,
            waiting: VecDeque::new(),
            errors: [0; FIELD_COUNT],
            dirty_at: [None; FIELD_COUNT],
            priority: VecDeque::new(),
            fast_i: 0,
            slow_i: 0,
            bg_i: 0,
            fast_since_slow: 0,
            next_poll: now,
            first_af_seen: false,
            pt_target: None,
            zoom_target: None,
            focus_target: None,
            waiting_steps: Vec::new(),
            save: None,
            recall: None,
            zoom_goal: None,
            cmd_queue: VecDeque::new(),
            cmd_inflight: None,
            cmd_not_before: now,
            silent: [0; FIELD_COUNT],
            silent_until: [None; FIELD_COUNT],
            af_request: None,
            moving: false,
            quiet_until: now,
            locked: None,
            lock_when_af_off: true,
            last_answer: Duration::from_millis(10),
        }
    }

    fn set_status(&self, s: &str) {
        self.state.lock().unwrap().status = s.to_string();
    }

    fn resolve(&self) -> Option<SocketAddr> {
        let a = self.address.trim();
        let with_port = if a.contains(':') { a.to_string() } else { format!("{a}:{VISCA_PORT}") };
        with_port.to_socket_addrs().ok()?.next()
    }

    fn run(&mut self) {
        loop {
            if self.stream.is_none() {
                if Instant::now() >= self.next_connect {
                    self.try_connect();
                    if self.stream.is_some() {
                        continue;
                    }
                }
                match self.rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(Msg::Cmd(Cmd::Shutdown)) | Err(RecvTimeoutError::Disconnected) => return,
                    Ok(Msg::Cmd(Cmd::SetActive(a))) => self.active = a,
                    _ => {}
                }
                continue;
            }
            let wait = self.next_deadline().saturating_duration_since(Instant::now()).min(Duration::from_millis(100));
            match self.rx.recv_timeout(wait) {
                Ok(Msg::Cmd(Cmd::Shutdown)) | Err(RecvTimeoutError::Disconnected) => {
                    self.disconnect("Closed");
                    return;
                }
                Ok(Msg::Cmd(c)) => self.handle_cmd(c),
                Ok(Msg::Packet(g, p)) if g == self.gen => self.handle_packet(&p),
                Ok(Msg::Closed(g)) if g == self.gen => self.disconnect("Camera closed the connection"),
                _ => {}
            }
            if self.stream.is_some() {
                self.tick();
            }
        }
    }

    fn question_waiting(&self) -> bool {
        self.waiting.iter().any(|w| matches!(w, Waiting::Question(..)))
    }

    fn next_deadline(&self) -> Instant {
        let mut d = match self.waiting.front() {
            Some(w) => w.sent() + self.timeout_for(w),
            None => self.next_poll,
        };
        if let Some((_, sent, _)) = &self.cmd_inflight {
            d = d.min(*sent + CMD_ACCEPT_TIMEOUT);
        } else if !self.cmd_queue.is_empty() {
            d = d.min(self.cmd_not_before);
        }
        d
    }

    fn try_connect(&mut self) {
        let addr = match self.resolve() {
            Some(a) => a,
            None => {
                self.set_status("Bad IP address");
                self.next_connect = Instant::now() + RECONNECT_EVERY;
                return;
            }
        };
        self.set_status("Connecting…");
        match TcpStream::connect_timeout(&addr, Duration::from_secs(2)) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                let reader = match s.try_clone() {
                    Ok(r) => r,
                    Err(_) => {
                        self.next_connect = Instant::now() + RECONNECT_EVERY;
                        return;
                    }
                };
                self.gen += 1;
                let gen = self.gen;
                let tx = self.tx.clone();
                let _ = thread::Builder::new().name("visca reader".into()).spawn(move || read_loop(reader, gen, tx));
                self.stream = Some(s);
                self.waiting.clear();
                self.errors = [0; FIELD_COUNT];
                self.silent = [0; FIELD_COUNT];
                self.silent_until = [None; FIELD_COUNT];
                self.cmd_queue.clear();
                self.cmd_inflight = None;
                self.af_request = None;
                self.first_af_seen = false;
                self.priority = ALL_FIELDS.iter().copied().filter(|f| polled(*f)).collect();
                {
                    let mut st = self.state.lock().unwrap();
                    st.connected = true;
                    st.status = "Connected".into();
                }
                self.next_poll = Instant::now();
            }
            Err(e) => {
                self.set_status(&format!("Can't reach camera ({})", short_err(&e)));
                self.next_connect = Instant::now() + RECONNECT_EVERY;
            }
        }
    }

    fn disconnect(&mut self, why: &str) {
        if let Some(s) = self.stream.take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
        self.waiting.clear();
        self.cmd_queue.clear();
        self.cmd_inflight = None;
        self.recall = None;
        self.zoom_goal = None;
        self.save = None;
        self.waiting_steps.clear();
        {
            let mut st = self.state.lock().unwrap();
            st.connected = false;
            st.recalling = false;
            st.status = why.to_string();
        }
        self.next_connect = Instant::now() + RECONNECT_EVERY;
    }

    fn write_raw(&mut self, bytes: &[u8]) -> bool {
        debug_log("sent", bytes);
        let ok = match self.stream.as_mut() {
            Some(s) => s.write_all(bytes).is_ok(),
            None => return false,
        };
        if !ok {
            self.disconnect("Lost connection");
        }
        ok
    }

    /// Queue a command (anything that isn't a question). Commands go out one at a time.
    fn write(&mut self, bytes: &[u8]) {
        if self.stream.is_none() {
            return;
        }
        // A newer setting of the same kind replaces one still waiting to go out
        // (e.g. a slider dragged quickly), so the queue never lags behind.
        if let Some((last, _)) = self.cmd_queue.back() {
            if last.len() == bytes.len() && last.len() >= 6 && last[..4] == bytes[..4] && is_setting(bytes) {
                self.cmd_queue.pop_back();
            }
        }
        self.cmd_queue.push_back((bytes.to_vec(), 0));
        self.pump();
    }

    /// Send the next queued command if the camera has accepted the previous one.
    fn pump(&mut self) {
        // Measured on the PT20X-ZCAM: a command that arrives while a question is still being
        // answered is rejected, so the line carries one message at a time.
        if self.cmd_inflight.is_some() || self.question_waiting() || Instant::now() < self.cmd_not_before {
            return;
        }
        let Some((bytes, retries)) = self.cmd_queue.pop_front() else { return };
        if self.write_raw(&bytes) {
            self.waiting.push_back(Waiting::Command(Instant::now()));
            self.cmd_inflight = Some((bytes, Instant::now(), retries));
        }
    }

    fn commands_busy(&self) -> bool {
        self.cmd_inflight.is_some() || !self.cmd_queue.is_empty()
    }

    fn ask(&mut self, f: Field) {
        if self.write_raw(&f.inquiry()) {
            self.waiting.push_back(Waiting::Question(f, Instant::now()));
        }
    }

    /// Focus lock (`81 0A 04 68 02/03`). Measured on the PT30X-SDI G2:
    /// * locked = true manual focus: zooming never refocuses, focus buttons and focus-direct
    ///   still work, and "auto focus on" is ignored;
    /// * unlocked with AF off = the camera re-focuses by itself on every zoom;
    /// * unlocked with AF on = normal auto focus.
    /// So "AF OFF" in this app means AF off + locked, and "AF ON" means unlocked + AF on.
    fn set_focus_lock(&mut self, locked: bool) {
        self.write(&visca::focus_lock(locked));
        self.locked = Some(locked);
        let mut st = self.state.lock().unwrap();
        st.unlock_sent += 1;
        st.focus_lock = Some(locked);
    }

    fn mark_dirty(&mut self, f: Field) {
        self.dirty_at[slot(f)] = Some(Instant::now());
        if !self.priority.contains(&f) {
            self.priority.push_back(f);
        }
    }

    fn apply_value(&mut self, f: Field, v: Value) {
        let mut st = self.state.lock().unwrap();
        match (f, v) {
            (Field::PanTilt, Value::PanTilt(p, t)) => {
                st.pan = Some(p);
                st.tilt = Some(t);
            }
            (Field::Zoom, Value::Num(n)) => st.zoom = Some(n),
            (Field::Focus, Value::Num(n)) => st.focus = Some(n),
            (Field::AutoFocus, Value::Flag(b)) => st.af = Some(b),
            (Field::AeMode, Value::Code(c)) => st.ae = Some(c),
            (Field::Shutter, Value::Num(n)) => st.shutter = Some(n),
            (Field::Iris, Value::Num(n)) => st.iris = Some(n),
            (Field::Bright, Value::Num(n)) => st.bright = Some(n),
            (Field::WhiteBalance, Value::Code(c)) => st.wb = Some(c),
            (Field::RedGain, Value::Num(n)) => st.red_gain = Some(n),
            (Field::BlueGain, Value::Num(n)) => st.blue_gain = Some(n),
            (Field::ColorTemp, Value::Num(n)) => st.color_temp = Some(n),
            (Field::Luminance, Value::Num(n)) => st.luminance = Some(n),
            (Field::Contrast, Value::Num(n)) => st.contrast = Some(n),
            (Field::Hue, Value::Num(n)) => st.hue = Some(n),
            (Field::Flip, Value::Flag(b)) => st.flip = Some(b),
            (Field::Mirror, Value::Flag(b)) => st.mirror = Some(b),
            (Field::FocusLock, Value::Flag(b)) => st.focus_lock = Some(b),
            _ => {}
        }
    }

    fn set_af(&mut self, on: bool) {
        self.send_af_commands(on);
        self.af_request = Some((on, Instant::now(), false));
        self.apply_value(Field::AutoFocus, Value::Flag(on));
        self.mark_dirty(Field::AutoFocus);
        self.focus_target = None;
    }

    /// Lock/unlock take the PT20X-ZCAM about half a second and interrupt a zoom, so they are
    /// only sent when the lock state has to change. With "Zoom turns AF on" the camera stays
    /// unlocked when AF is off (its own behaviour then: a zoom refocuses), so AF on/off is a
    /// single quick command. Without it, AF off also locks, so zooming keeps the focus.
    fn send_af_commands(&mut self, on: bool) {
        if on {
            // The camera ignores "auto focus on" while focus is locked.
            if self.locked != Some(false) {
                self.set_focus_lock(false);
            }
            self.write(&visca::auto_focus(true));
        } else {
            self.write(&visca::auto_focus(false));
            if self.lock_when_af_off && self.locked != Some(true) {
                self.set_focus_lock(true);
            }
        }
    }

    fn handle_cmd(&mut self, c: Cmd) {
        match c {
            Cmd::Shutdown => {}
            Cmd::SetLockWhenAfOff(v) => self.lock_when_af_off = v,
            Cmd::SetActive(a) => {
                self.active = a;
                if a {
                    // Freshen everything right away when the user switches to this camera.
                    for f in ALL_FIELDS {
                        if polled(f) && !self.priority.contains(&f) {
                            self.priority.push_back(f);
                        }
                    }
                    self.next_poll = Instant::now();
                }
            }
            Cmd::Send(b) => {
                // Home, the OSD menu (a preset recall) and its arrows move the camera.
                if (b.len() > 3 && b[1] == 0x01 && b[2] == 0x06) || b == visca::osd_menu() {
                    self.person_took_over_lens();
                } else {
                    self.person_took_over_picture();
                }
                self.write(&b)
            }
            Cmd::Set { bytes, field, value } => {
                self.person_took_over_picture();
                self.write(&bytes);
                self.apply_value(field, value);
                self.mark_dirty(field);
            }
            Cmd::Touch { bytes, field } => {
                self.person_took_over_picture();
                self.write(&bytes);
                self.mark_dirty(field);
            }
            Cmd::SetAutoFocus(on) => {
                self.person_took_over_lens();
                self.set_af(on)
            }
            Cmd::FrameTo { pan_tilt, zoom, speed, af } => {
                self.person_took_over_lens();
                self.pt_target = None;
                self.zoom_target = None;
                if af && (self.state.lock().unwrap().af != Some(true) || self.locked != Some(false)) {
                    self.set_af(true);
                }
                let ps = speed.clamp(1, visca::PAN_SPEED_MAX);
                if let Some((p, t)) = pan_tilt {
                    self.write(&visca::pan_tilt_absolute(ps, ps.min(visca::TILT_SPEED_MAX), p, t));
                    self.mark_dirty(Field::PanTilt);
                }
                if let Some(z) = zoom {
                    self.write(&visca::zoom_direct(z));
                    self.mark_dirty(Field::Zoom);
                }
            }
            Cmd::PanTiltDrive { pan_speed, tilt_speed, pan_dir, tilt_dir } => {
                self.person_took_over_lens();
                self.pt_target = None;
                if pan_dir == 0 && tilt_dir == 0 {
                    self.write(&visca::pan_tilt_stop());
                    self.mark_dirty(Field::PanTilt);
                    self.move_stopped();
                } else {
                    self.write(&visca::pan_tilt_drive(pan_speed, tilt_speed, pan_dir, tilt_dir));
                    self.moving = true;
                }
            }
            Cmd::ZoomDrive { dir, speed } => {
                self.person_took_over_lens();
                self.zoom_target = None;
                self.write(&visca::zoom_drive(dir, speed));
                if dir == 0 {
                    self.mark_dirty(Field::Zoom);
                    self.move_stopped();
                } else {
                    self.moving = true;
                }
            }
            Cmd::FocusDrive { dir, speed } => {
                self.person_took_over_lens();
                self.focus_target = None;
                if dir != 0 {
                    self.ensure_manual_focus();
                }
                self.write(&visca::focus_drive(dir, speed));
                if dir == 0 {
                    self.mark_dirty(Field::Focus);
                    self.move_stopped();
                } else {
                    self.moving = true;
                }
            }
            Cmd::StepPanTilt { dpan, dtilt } => {
                self.person_took_over_lens();
                match self.pt_target {
                    Some((p, t, when)) if when.elapsed() < STEP_MEMORY => self.do_step_pt(p, t, dpan, dtilt),
                    _ => self.wait_for(Field::PanTilt, Step::PanTilt(dpan, dtilt)),
                }
            }
            Cmd::StepZoom(d) => {
                self.person_took_over_lens();
                match self.zoom_target {
                    Some((z, when)) if when.elapsed() < STEP_MEMORY => self.do_step_zoom(z, d),
                    _ => self.wait_for(Field::Zoom, Step::Zoom(d)),
                }
            }
            Cmd::StepFocus(d) => {
                self.person_took_over_lens();
                self.ensure_manual_focus();
                match self.focus_target {
                    Some((f, when)) if when.elapsed() < STEP_MEMORY => self.do_step_focus(f, d),
                    _ => self.wait_for(Field::Focus, Step::Focus(d)),
                }
            }
            Cmd::SavePreset { num, with_exposure, speed } => {
                // Measured on the side camera (firmware 6.3.32): the preset speed is stored with
                // the preset when it's saved, and a speed sent at recall is ignored. So the
                // chosen speed goes out first (older firmware simply uses it for the next recall).
                self.write(&visca::preset_speed(speed));
                self.write(&visca::preset_set(num));
                // Focus, and where the camera is (for app-made preset moves).
                let mut need = vec![Field::Focus, Field::Zoom];
                if !self.has_no_pan_tilt() {
                    need.push(Field::PanTilt);
                }
                if with_exposure {
                    need.extend([Field::AeMode, Field::Shutter, Field::Iris, Field::Bright, Field::WhiteBalance]);
                }
                for f in &need {
                    self.mark_dirty(*f);
                }
                self.save = Some(SavePending { num, started: Instant::now(), need, focus: None, exp: ExposureSnap::default(), with_exposure, zoom: None, pt: None });
            }
            Cmd::RecallPreset { num, speed, focus, exposure, target } => {
                self.end_zoom_goal();
                let (from_zoom, from_pt) = {
                    let st = self.state.lock().unwrap();
                    (st.zoom, st.pan.zip(st.tilt))
                };
                self.pt_target = None;
                self.zoom_target = None;
                self.focus_target = None;
                // An earlier AF button press must not be re-sent over the preset's AF off, and
                // single-click steps still waiting for a reading are for the old view.
                self.af_request = None;
                self.waiting_steps.clear();
                // Like the original app: the recall goes out (almost) alone, so the camera starts
                // moving at once: the preset speed, a quick "AF off" so the
                // lens doesn't hunt on the way (the slow focus lock, if wanted, comes after).
                // The preset speed goes out before every recall (requested): remembering what
                // was last sent missed a speed the camera had rejected while busy, a camera
                // restart, or a change from its web page, so the speed "sometimes didn't take".
                // Like every command, the recall waits until the camera has accepted it.
                if target.is_none() {
                    self.write(&visca::preset_speed(speed));
                }
                // AF on during the move (requested): the lens keeps focusing on the way, so at the
                // end the saved focus is only a short lens move away (with AF off the lens sat at
                // the previous shot's focus and had the whole way to go, slowly). Unlock first
                // if needed: a locked camera ignores AF on.
                if focus.is_some() && (self.state.lock().unwrap().af != Some(true) || self.locked != Some(false)) {
                    self.send_af_commands(true);
                    self.apply_value(Field::AutoFocus, Value::Flag(true));
                    self.mark_dirty(Field::AutoFocus);
                }
                match target {
                    None => self.write(&visca::preset_recall(num)),
                    Some(pos) => self.start_app_preset_move(pos, speed),
                }
                // Only readings asked after the recall count towards "arrived".
                self.dirty_at[slot(Field::Zoom)] = Some(Instant::now());
                self.dirty_at[slot(Field::PanTilt)] = Some(Instant::now());
                // Nothing more is sent until the camera has arrived (see RecallPending); the
                // saved focus and exposure are applied then.
                self.recall = Some(RecallPending {
                    started: Instant::now(),
                    focus,
                    exposure,
                    last_zoom: None,
                    last_pt: None,
                    moved: false,
                    stable: 0,
                    last_change: Instant::now(),
                    num,
                    learn: target.is_none(),
                    target,
                    from_zoom,
                    from_pt,
                });
                self.state.lock().unwrap().recalling = true;
            }
        }
    }

    /// A zoom-only camera (the PT20X-ZCAM never answers the pan/tilt question).
    fn has_no_pan_tilt(&self) -> bool {
        self.silent[slot(Field::PanTilt)] >= 2 || self.errors[slot(Field::PanTilt)] >= 3
    }

    /// The app makes a preset move itself: pan/tilt to the stored position at the preset speed
    /// (measured on the side camera: 300 pan units take 0.8 s at 24, 1.3 s at 12, 5 s at 4,
    /// 12 s at 1), and the zoom driven at a matching speed, finished exactly (see ZoomGoal).
    fn start_app_preset_move(&mut self, pos: PresetPos, speed: u8) {
        let ps = speed.clamp(1, visca::PAN_SPEED_MAX);
        if let Some((p, t)) = pos.pan_tilt {
            self.write(&visca::pan_tilt_absolute(ps, ps.min(visca::TILT_SPEED_MAX), p, t));
        }
        let cur = self.state.lock().unwrap().zoom;
        match cur {
            Some(z) if z.abs_diff(pos.zoom) > ZOOM_CLOSE => {
                let dir = if pos.zoom > z { 1 } else { -1 };
                self.write(&visca::zoom_drive(dir, preset_zoom_speed(ps)));
                self.zoom_goal = Some(ZoomGoal { target: pos.zoom, dir, last: None, rate: 0.0, started: Instant::now() });
            }
            _ => self.write(&visca::zoom_direct(pos.zoom)),
        }
    }

    /// Stop an app-made preset zoom that's still being driven (the person took over, or the
    /// recall ended another way).
    fn end_zoom_goal(&mut self) {
        if self.zoom_goal.take().is_some() {
            self.write(&visca::zoom_drive(0, 0));
        }
    }

    /// A fresh zoom reading during an app-made preset zoom: stop just before the target (allowing
    /// for the time until the next reading and for the lens to stop), then go exactly there.
    fn zoom_goal_reading(&mut self, z: u16) {
        let gap = if self.active { ACTIVE_GAP.max(self.last_answer) } else { BACKGROUND_GAP.max(self.last_answer * 2) };
        let lookahead = (gap + self.last_answer).as_secs_f32() + 0.12;
        let Some(g) = self.zoom_goal.as_mut() else { return };
        let now = Instant::now();
        if let Some((lz, lt)) = g.last {
            let dt = now.duration_since(lt).as_secs_f32();
            if dt > 0.005 {
                let r = (z as f32 - lz as f32).abs() / dt;
                g.rate = if g.rate > 0.0 { 0.5 * g.rate + 0.5 * r } else { r };
            }
        }
        g.last = Some((z, now));
        let remaining = (g.target as f32 - z as f32) * g.dir as f32;
        if remaining <= g.rate * lookahead || g.started.elapsed() >= ZOOM_GOAL_TIMEOUT {
            let target = g.target;
            self.zoom_goal = None;
            self.write(&visca::zoom_drive(0, 0));
            self.write(&visca::zoom_direct(target));
            // Readings from before the exact zoom don't count towards "arrived".
            self.dirty_at[slot(Field::Zoom)] = Some(Instant::now());
        }
    }

    fn ensure_manual_focus(&mut self) {
        let af = self.state.lock().unwrap().af;
        if af != Some(false) {
            self.set_af(false);
        }
    }

    fn wait_for(&mut self, f: Field, s: Step) {
        // A paused reading is asked again right away when a step needs it.
        self.silent_until[slot(f)] = None;
        self.waiting_steps.push((f, s));
        self.dirty_at[slot(f)] = Some(Instant::now());
        self.priority.retain(|x| *x != f);
        self.priority.push_front(f);
    }

    fn do_step_pt(&mut self, p: i16, t: i16, dp: i32, dt: i32) {
        let np = (p as i32 + dp).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        let nt = (t as i32 + dt).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.write(&visca::pan_tilt_absolute(STEP_PT_SPEED, STEP_PT_SPEED, np, nt));
        self.pt_target = Some((np, nt, Instant::now()));
        self.apply_value(Field::PanTilt, Value::PanTilt(np, nt));
        self.mark_dirty(Field::PanTilt);
    }

    fn do_step_zoom(&mut self, z: u16, d: i32) {
        let nz = (z as i32 + d).clamp(0, u16::MAX as i32) as u16;
        self.write(&visca::zoom_direct(nz));
        self.zoom_target = Some((nz, Instant::now()));
        self.apply_value(Field::Zoom, Value::Num(nz));
        self.mark_dirty(Field::Zoom);
    }

    fn do_step_focus(&mut self, f: u16, d: i32) {
        let nf = (f as i32 + d).clamp(0, u16::MAX as i32) as u16;
        self.write(&visca::focus_direct(nf));
        self.focus_target = Some((nf, Instant::now()));
        self.apply_value(Field::Focus, Value::Num(nf));
        self.mark_dirty(Field::Focus);
    }

    /// Remove the oldest waiting question (and anything older that never got an answer).
    fn take_question(&mut self) -> Option<(Field, Instant)> {
        let mut dropped_command = false;
        let mut found = None;
        while let Some(w) = self.waiting.pop_front() {
            match w {
                Waiting::Question(f, t) => {
                    found = Some((f, t));
                    break;
                }
                // An older command whose "accepted" never came: the camera is past it.
                Waiting::Command(_) => dropped_command = true,
            }
        }
        if dropped_command && self.cmd_inflight.is_some() {
            self.cmd_inflight = None;
            self.pump();
        }
        found
    }

    fn handle_packet(&mut self, p: &[u8]) {
        debug_log("got ", p);
        match classify(p) {
            PacketKind::Ack => {
                // First answer to the oldest command still waiting: it was accepted, so the
                // next command can go.
                if let Some(i) = self.waiting.iter().position(|w| matches!(w, Waiting::Command(_))) {
                    self.waiting.remove(i);
                }
                self.cmd_inflight = None;
                self.pump();
            }
            PacketKind::Reply => {
                let Some((f, sent)) = self.take_question() else { return };
                self.last_answer = sent.elapsed();
                self.after_answer();
                self.silent[slot(f)] = 0;
                self.silent_until[slot(f)] = None;
                let Some(v) = parse_reply(f, p) else { return };
                self.errors[slot(f)] = 0;
                let stale = matches!(self.dirty_at[slot(f)], Some(d) if d > sent);
                let apply = self.on_fresh_reading(f, v, stale);
                if stale {
                    if !self.priority.contains(&f) {
                        self.priority.push_front(f);
                    }
                    return;
                }
                if !apply {
                    return;
                }
                self.dirty_at[slot(f)] = None;
                self.apply_value(f, v);
            }
            PacketKind::Error => {
                // An error is the answer to whatever is oldest in line.
                match self.waiting.pop_front() {
                    Some(Waiting::Question(f, _)) => {
                        let e = &mut self.errors[slot(f)];
                        *e = e.saturating_add(1);
                        self.silent[slot(f)] = 0;
                        self.after_answer();
                    }
                    Some(Waiting::Command(_)) => {
                        // Rejected. "Not executable now" (41) / "buffer full" (03) mean the
                        // camera is busy (e.g. still moving): try again a few times after a
                        // pause. Anything else (02, not supported) gets one more try.
                        let busy = p.len() >= 4 && matches!(p[2], 0x41 | 0x03);
                        let limit = if busy { CMD_RETRIES } else { 1 };
                        if let Some((bytes, _, retries)) = self.cmd_inflight.take() {
                            if retries < limit {
                                self.cmd_queue.push_front((bytes, retries + 1));
                                self.cmd_not_before = Instant::now() + CMD_RETRY_PAUSE;
                            }
                        }
                        self.pump();
                    }
                    None => {}
                }
            }
            PacketKind::Completion => {
                // "Finished" is not used for anything: the PT20X-ZCAM sends it the moment a
                // command is accepted (measured), so it says nothing about a move ending.
            }
            PacketKind::Other => {}
        }
    }

    /// A held movement button was let go: readings resume shortly after.
    fn move_stopped(&mut self) {
        self.moving = false;
        self.quiet_until = Instant::now() + Duration::from_millis(250);
    }

    fn after_answer(&mut self) {
        // Leave the camera at least as much idle time as it needed to answer, so a slow camera
        // (the PT20X-ZCAM takes ~80 ms per answer) is never kept busy with questions and
        // button commands go through at once. The original app asked only every 500 ms.
        let gap = if self.active { ACTIVE_GAP.max(self.last_answer) } else { BACKGROUND_GAP.max(self.last_answer * 2) };
        self.next_poll = Instant::now() + gap;
        // A command waiting for the question to be answered can go now.
        self.pump();
    }

    /// Readings used by steps, preset saving and recall detection.
    /// Returns false when the reading should not be shown (a retried AF change).
    fn on_fresh_reading(&mut self, f: Field, v: Value, stale: bool) -> bool {
        if !stale {
            let mut i = 0;
            while i < self.waiting_steps.len() {
                if self.waiting_steps[i].0 == f {
                    let (_, s) = self.waiting_steps.remove(i);
                    match (s, v) {
                        (Step::PanTilt(dp, dt), Value::PanTilt(p, t)) => {
                            let (bp, bt) = match self.pt_target {
                                Some((tp, tt, w)) if w.elapsed() < STEP_MEMORY => (tp, tt),
                                _ => (p, t),
                            };
                            self.do_step_pt(bp, bt, dp, dt)
                        }
                        (Step::Zoom(d), Value::Num(z)) => {
                            let b = match self.zoom_target {
                                Some((tz, w)) if w.elapsed() < STEP_MEMORY => tz,
                                _ => z,
                            };
                            self.do_step_zoom(b, d)
                        }
                        (Step::Focus(d), Value::Num(fv)) => {
                            let b = match self.focus_target {
                                Some((tf, w)) if w.elapsed() < STEP_MEMORY => tf,
                                _ => fv,
                            };
                            self.do_step_focus(b, d)
                        }
                        _ => {}
                    }
                } else {
                    i += 1;
                }
            }
            if let Some(sv) = self.save.as_mut() {
                if sv.need.contains(&f) {
                    sv.need.retain(|x| *x != f);
                    match (f, v) {
                        (Field::Focus, Value::Num(n)) => sv.focus = Some(n),
                        (Field::Zoom, Value::Num(n)) => sv.zoom = Some(n),
                        (Field::PanTilt, Value::PanTilt(p, t)) => sv.pt = Some((p, t)),
                        (Field::AeMode, Value::Code(c)) => sv.exp.ae = c,
                        (Field::Shutter, Value::Num(n)) => sv.exp.shutter = n,
                        (Field::Iris, Value::Num(n)) => sv.exp.iris = n,
                        (Field::Bright, Value::Num(n)) => sv.exp.bright = n,
                        (Field::WhiteBalance, Value::Code(c)) => sv.exp.wb = c,
                        _ => {}
                    }
                    if sv.need.is_empty() {
                        self.finish_save();
                    }
                }
            }
            if let (Field::AutoFocus, Value::Flag(reading)) = (f, v) {
                let first = !self.first_af_seen;
                self.first_af_seen = true;
                // Our own recent request that the camera didn't take (it was busy): send it
                // once more and keep showing what was asked for, instead of flipping back.
                if let Some((want, at, retried)) = self.af_request {
                    if at.elapsed() < Duration::from_secs(3) {
                        if reading != want {
                            if !retried {
                                self.af_request = Some((want, Instant::now(), true));
                                // Maybe the lock isn't what this app last set (the web page
                                // or another controller changed it): send it again this time.
                                self.locked = None;
                                self.send_af_commands(want);
                                self.mark_dirty(Field::AutoFocus);
                                return false;
                            }
                        } else {
                            self.af_request = None;
                        }
                        // Retried and still different: show what the camera really says.
                        if reading != want {
                            self.af_request = None;
                        }
                        return true;
                    }
                    self.af_request = None;
                }
                // AF on means the camera isn't locked (it ignores AF on while locked).
                if reading {
                    self.locked = Some(false);
                }
                let shown = self.state.lock().unwrap().af;
                // AF off but maybe unlocked (then any zoom would refocus): lock it, so "AUTO
                // FOCUS: OFF" really means off. Done on connect and whenever something else
                // (the web page, another app) switched AF off.
                // (Only when "Zoom turns AF on" is off; with it on, unlocked is what's wanted.)
                if !reading && (first || shown == Some(true)) && self.lock_when_af_off {
                    self.set_focus_lock(true);
                }
            }
        }
        if let (false, Field::Zoom, Value::Num(z)) = (stale, f, v) {
            self.zoom_goal_reading(z);
        }
        // Preset recall: has the camera arrived? (readings asked after the recall was sent)
        if !stale {
            if let Some(r) = self.recall.as_mut() {
                let changed = match (f, v) {
                    (Field::Zoom, Value::Num(z)) => {
                        let c = match r.last_zoom {
                            Some(l) => l != z,
                            None => r.from_zoom.is_some_and(|fz| fz != z),
                        };
                        r.last_zoom = Some(z);
                        Some(c)
                    }
                    (Field::PanTilt, Value::PanTilt(p, t)) => {
                        let c = match r.last_pt {
                            Some(l) => l != (p, t),
                            None => r.from_pt.is_some_and(|fp| fp != (p, t)),
                        };
                        r.last_pt = Some((p, t));
                        Some(c)
                    }
                    _ => None,
                };
                if let Some(c) = changed {
                    if c {
                        r.moved = true;
                        r.stable = 0;
                        r.last_change = Instant::now();
                    } else {
                        r.stable = r.stable.saturating_add(1);
                    }
                    let quiet = r.last_change.elapsed();
                    // Moved and then held still, or never moved at all (already there).
                    // An app-made move is there the moment zoom and pan/tilt read the target
                    // (no waiting for the readings to hold still: that was the pause before the
                    // focus). A camera's own preset move: readings unchanged for a while.
                    let at_target = r.target.is_some_and(|t| {
                        r.last_zoom.is_some_and(|z| z.abs_diff(t.zoom) <= 16)
                            && match t.pan_tilt {
                                None => true,
                                Some((p, tt)) => r.last_pt.is_some_and(|(lp, lt)| (lp as i32 - p as i32).abs() <= 2 && (lt as i32 - tt as i32).abs() <= 2),
                            }
                    });
                    let arrived = self.zoom_goal.is_none()
                        && (at_target
                            || (r.moved && r.stable >= 3 && quiet >= RECALL_SETTLE)
                            || (!r.moved && r.stable >= 3 && r.started.elapsed() >= RECALL_NO_MOVE));
                    if arrived {
                        // The camera's own preset move: remember where it ended, so the next
                        // recall can be made by the app at the chosen speed. (Only after a real
                        // move: an empty preset slot doesn't move the camera.)
                        let (learn, moved, num, zoom, pt) = (r.learn, r.moved, r.num, r.last_zoom, r.last_pt);
                        if learn && moved {
                            if let Some(zoom) = zoom {
                                if pt.is_some() || self.has_no_pan_tilt() {
                                    let pos = PresetPos { pan_tilt: pt, zoom };
                                    self.state.lock().unwrap().events.push(CamEvent::PresetLearned { num, pos });
                                }
                            }
                        }
                        self.finish_recall();
                    }
                }
            }
        }
        true
    }

    fn finish_save(&mut self) {
        if let Some(sv) = self.save.take() {
            let exposure = if sv.with_exposure { Some(sv.exp) } else { None };
            let pos = match (sv.zoom, sv.pt) {
                (Some(zoom), pt) if pt.is_some() || self.has_no_pan_tilt() => Some(PresetPos { pan_tilt: pt, zoom }),
                _ => None,
            };
            // The focus is always saved, also with auto focus on (requested): the reading asked
            // after the save, or, if that didn't come in time (camera busy), the last one.
            let focus = sv.focus.or(self.state.lock().unwrap().focus);
            self.state.lock().unwrap().events.push(CamEvent::PresetSaved { num: sv.num, focus, exposure, pos });
        }
    }

    fn finish_recall(&mut self) {
        self.end_zoom_goal();
        let Some(r) = self.recall.take() else { return };
        if let Some(f) = r.focus {
            // The stored focus wins over whatever the camera's preset restored.
            // Measured on the PT20X-ZCAM: an unlocked camera re-focuses by itself after the
            // preset's zoom stops, and unlocking also makes it re-focus. So the saved focus only
            // holds when locked: AF off, lock, then the saved focus, and it stays locked (the
            // next "Zoom turns AF on" zoom unlocks first).
            // AF off and the saved focus straight away (the lens is already close, AF was on
            // during the move), then the lock (slow on the PT20X: ~0.5 s) and the focus once more
            // so it holds whatever the camera did meanwhile.
            self.af_request = None;
            self.write(&visca::auto_focus(false));
            self.write(&visca::focus_direct(f));
            if self.locked != Some(true) {
                self.set_focus_lock(true);
                self.write(&visca::focus_direct(f));
            }
            self.apply_value(Field::AutoFocus, Value::Flag(false));
            self.apply_value(Field::Focus, Value::Num(f));
            self.mark_dirty(Field::AutoFocus);
            self.mark_dirty(Field::Focus);
        }
        if let Some(e) = r.exposure {
            self.write(&visca::ae_mode(e.ae));
            self.write(&visca::shutter_direct(e.shutter));
            self.write(&visca::iris_direct(e.iris));
            self.write(&visca::bright_direct(e.bright));
            self.write(&visca::wb_mode(e.wb));
            for f in [Field::AeMode, Field::Shutter, Field::Iris, Field::Bright, Field::WhiteBalance] {
                self.mark_dirty(f);
            }
        }
        self.state.lock().unwrap().recalling = false;
    }

    /// The person moved the camera, zoomed, focused or switched AF while a preset recall was
    /// still waiting for the camera to arrive: the person has taken over, so the preset's saved
    /// focus is dropped (applying it later undid their zoom/AF: "after the zoom AF turned off
    /// and focus went back to the preset's"). Saved exposure doesn't touch the lens, so it is
    /// applied now. Nothing the app does later may override what the person just did.
    fn person_took_over_lens(&mut self) {
        if let Some(r) = self.recall.as_mut() {
            r.focus = None;
            r.learn = false;
            self.finish_recall();
        }
    }

    /// The person changed a picture setting during a preset move: the preset's saved exposure
    /// mustn't overwrite it when the camera arrives.
    fn person_took_over_picture(&mut self) {
        if let Some(r) = self.recall.as_mut() {
            r.exposure = None;
        }
    }

    fn supported(&self, f: Field) -> bool {
        polled(f)
            && self.errors[slot(f)] < 3
            && self.silent_until[slot(f)].is_none_or(|t| Instant::now() >= t)
    }

    /// How long to wait for an answer: short for a question that went unanswered before, so
    /// re-checking it never holds up the buttons for long.
    fn timeout_for(&self, w: &Waiting) -> Duration {
        match w {
            Waiting::Question(f, _) if self.silent[slot(*f)] > 0 => SILENT_TIMEOUT,
            _ => ANSWER_TIMEOUT,
        }
    }

    fn next_field(&mut self) -> Option<Field> {
        // During a preset move only the zoom and pan/tilt are read, to see when it arrives.
        if self.recall.is_some() {
            // While the app drives a preset zoom, the zoom is read two times out of three.
            let order: &[Field] = if self.zoom_goal.is_some() { &[Field::Zoom, Field::Zoom, Field::PanTilt] } else { &[Field::Zoom, Field::PanTilt] };
            for _ in 0..order.len() {
                let f = order[self.fast_i % order.len()];
                self.fast_i += 1;
                if self.supported(f) {
                    return Some(f);
                }
            }
        }
        while let Some(f) = self.priority.pop_front() {
            if self.supported(f) {
                return Some(f);
            }
        }
        for _ in 0..40 {
            let f = if self.active {
                if self.fast_since_slow >= 2 {
                    self.fast_since_slow = 0;
                    let f = SLOW[self.slow_i % SLOW.len()];
                    self.slow_i += 1;
                    f
                } else {
                    self.fast_since_slow += 1;
                    let f = FAST[self.fast_i % FAST.len()];
                    self.fast_i += 1;
                    f
                }
            } else {
                let f = ALL_FIELDS[self.bg_i % ALL_FIELDS.len()];
                self.bg_i += 1;
                f
            };
            if self.supported(f) {
                return Some(f);
            }
        }
        None
    }

    fn tick(&mut self) {
        let now = Instant::now();
        // Anything that never got an answer is dropped, then the line goes quiet for a
        // moment so a very late answer can't be mistaken for the next one.
        let mut timed_out = false;
        while let Some(w) = self.waiting.front() {
            if now >= w.sent() + self.timeout_for(w) {
                if let Some(Waiting::Question(f, _)) = self.waiting.pop_front() {
                    // A question that gets no answer twice in a row (a zoom-only camera ignores
                    // pan/tilt) is paused for a minute, then tried again briefly. Only the
                    // reading is paused: movement commands are always sent.
                    let s = &mut self.silent[slot(f)];
                    *s = s.saturating_add(1);
                    if *s >= 2 {
                        self.silent_until[slot(f)] = Some(now + SILENT_RECHECK);
                    }
                    // A single-click step waiting for this reading can't happen: drop it.
                    self.waiting_steps.retain(|(wf, _)| *wf != f);
                }
                timed_out = true;
            } else {
                break;
            }
        }
        if timed_out {
            self.next_poll = now + QUIET_AFTER_TIMEOUT;
        }
        // A command the camera never accepted: give up on it and go on with the next.
        if let Some((_, sent, _)) = &self.cmd_inflight {
            if now >= *sent + CMD_ACCEPT_TIMEOUT {
                self.cmd_inflight = None;
            }
        }
        self.pump();
        if let Some(g) = &self.zoom_goal {
            if g.started.elapsed() >= ZOOM_GOAL_TIMEOUT {
                let target = g.target;
                self.zoom_goal = None;
                self.write(&visca::zoom_drive(0, 0));
                self.write(&visca::zoom_direct(target));
            }
        }
        if let Some(r) = &self.recall {
            if r.started.elapsed() >= RECALL_TIMEOUT {
                self.finish_recall();
            }
        }
        if let Some(sv) = &self.save {
            if sv.started.elapsed() >= Duration::from_secs(3) {
                self.finish_save();
            }
        }
        // Questions wait until every queued command has been accepted, so an answer always
        // reflects the commands already sent.
        // While a movement button is held (and just after), readings pause so movement
        // commands go out at once and the camera isn't interrupted mid-move.
        let quiet = self.moving || Instant::now() < self.quiet_until;
        if !quiet && !self.question_waiting() && !self.commands_busy() && Instant::now() >= self.next_poll && self.stream.is_some() {
            if let Some(f) = self.next_field() {
                self.ask(f);
            }
        }
    }
}

/// Commands that set a value (safe to replace with a newer one of the same kind before it is
/// sent). Movement drives and stops are never merged.
fn is_setting(b: &[u8]) -> bool {
    b.len() >= 5 && b[1] == 0x01 && b[2] == 0x04 && matches!(b[3], 0x4A | 0x4B | 0x4D | 0xA1 | 0xA2 | 0x4F | 0x43 | 0x44 | 0x20 | 0x48 | 0x47)
}

/// With PTZ_DEBUG set, print every message to the console (for testing against a camera).
fn debug_log(dir: &str, bytes: &[u8]) {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("PTZ_DEBUG").is_some()) {
        let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02X}")).collect();
        eprintln!("{:?} {dir} {}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() % 100000).unwrap_or(0), hex.join(" "));
    }
}

/// The PT30X-SDI G2 doesn't answer the focus-lock question (syntax error), so it isn't asked.
fn polled(f: Field) -> bool {
    f != Field::FocusLock
}

fn read_loop(mut s: TcpStream, gen: u64, tx: Sender<Msg>) {
    let mut buf = [0u8; 1024];
    let mut cur: Vec<u8> = Vec::with_capacity(32);
    loop {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => {
                let _ = tx.send(Msg::Closed(gen));
                return;
            }
            Ok(n) => {
                for &b in &buf[..n] {
                    if cur.is_empty() && b != 0x90 {
                        continue;
                    }
                    cur.push(b);
                    if b == 0xFF {
                        if tx.send(Msg::Packet(gen, std::mem::take(&mut cur))).is_err() {
                            return;
                        }
                    } else if cur.len() > 32 {
                        cur.clear();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// A pretend camera that behaves like the PT30X-SDI G2 as measured: answers in order;
    /// locked = AF on is ignored and zoom never refocuses; unlocked with AF off = every zoom
    /// refocuses; the focus-lock question is a syntax error; unknown commands get an error.
    #[derive(Default)]
    struct Fake {
        af: bool,
        locked: bool,
        focus: u16,
        zoom: u16,
        pan: i16,
        tilt: i16,
        shutter: u8,
        focus_moving: i8,
        /// Zoom-only camera: never answers the pan/tilt question.
        zoom_only: bool,
        /// Stops answering the focus question (a busy camera).
        silent_focus: bool,
        /// Rejects a command that arrives together with another one (PT20X-ZCAM, measured).
        strict: bool,
        /// PT20X-ZCAM timing (measured): lock/unlock accepted after 500 ms, other commands
        /// rejected meanwhile; a preset move takes 1 s, lens commands are rejected during it,
        /// and the camera's own preset focus is applied at the end.
        slow: bool,
        busy_until: Option<Instant>,
        zmove: Option<(Instant, Instant, u16, u16)>,
        /// Zoom drives move the zoom over time (speed p = p x 700 units/s) instead of one jump.
        continuous_zoom: bool,
        /// A running zoom drive: since, from, units per second (signed).
        zdrive: Option<(Instant, u16, f32)>,
        got: Vec<Vec<u8>>,
    }

    fn nib(v: u16) -> [u8; 4] {
        [(v >> 12) as u8 & 15, (v >> 8) as u8 & 15, (v >> 4) as u8 & 15, v as u8 & 15]
    }
    fn unnib(b: &[u8]) -> u16 {
        ((b[0] as u16) << 12) | ((b[1] as u16) << 8) | ((b[2] as u16) << 4) | b[3] as u16
    }

    fn fake_camera() -> (String, Arc<Mutex<Fake>>) {
        fake_camera_opts(false, false)
    }

    fn fake_camera_opts(zoom_only: bool, strict: bool) -> (String, Arc<Mutex<Fake>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let fake = Arc::new(Mutex::new(Fake { af: true, focus: 0x0262, zoom: 0x100, pan: 10, tilt: -5, shutter: 1, zoom_only, strict, ..Default::default() }));
        let f2 = fake.clone();
        thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = [0u8; 256];
            let mut cur = Vec::new();
            loop {
                let n = match s.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                let mut cmds_in_chunk = 0;
                for &b in &buf[..n] {
                    cur.push(b);
                    if b != 0xFF {
                        continue;
                    }
                    let p = std::mem::take(&mut cur);
                    let mut f = f2.lock().unwrap();
                    let now = Instant::now();
                    if let Some((t0, t1, from, to)) = f.zmove {
                        if now >= t1 {
                            f.zoom = to;
                            f.focus = 0x0300;
                            f.zmove = None;
                        } else {
                            let k = (now - t0).as_secs_f32() / (t1 - t0).as_secs_f32();
                            f.zoom = (from as f32 + (to as f32 - from as f32) * k) as u16;
                        }
                    }
                    if let Some((t0, from, rate)) = f.zdrive {
                        f.zoom = (from as f32 + rate * (now - t0).as_secs_f32()).clamp(0.0, 16384.0) as u16;
                    }
                    if f.focus_moving != 0 {
                        f.focus = (f.focus as i32 + f.focus_moving as i32 * 4).clamp(0, 0xFFFF) as u16;
                    }
                    f.got.push(p.clone());
                    let mut out: Vec<u8> = Vec::new();
                    let small = |v: u8| [0x90, 0x50, 0, 0, v >> 4, v & 15, 0xFF];
                    if p[1] == 0x09 {
                        let flag = |b: bool| if b { 2 } else { 3 };
                        match (p[2], p[3]) {
                            (0x06, 0x12) if f.zoom_only => {}
                            (0x04, 0x48) if f.silent_focus => {}
                            (0x06, 0x12) => {
                                out.extend([0x90, 0x50]);
                                out.extend(nib(f.pan as u16));
                                out.extend(nib(f.tilt as u16));
                                out.push(0xFF)
                            }
                            (0x04, 0x47) => { out.extend([0x90, 0x50]); out.extend(nib(f.zoom)); out.push(0xFF) }
                            (0x04, 0x48) => { out.extend([0x90, 0x50]); out.extend(nib(f.focus)); out.push(0xFF) }
                            (0x04, 0x38) => out.extend([0x90, 0x50, flag(f.af), 0xFF]),
                            (0x04, 0x68) => out.extend([0x90, 0x60, 0x02, 0xFF]),
                            (0x04, 0x39) => out.extend([0x90, 0x50, 0x03, 0xFF]),
                            (0x04, 0x35) => out.extend([0x90, 0x50, 0x01, 0xFF]),
                            (0x04, 0x20) => out.extend([0x90, 0x50, 0x28, 0xFF]),
                            (0x04, 0x66) | (0x04, 0x61) => out.extend([0x90, 0x50, 0x03, 0xFF]),
                            (0x04, 0x4A) => out.extend(small(f.shutter)),
                            (0x04, 0x4B) => out.extend(small(2)),
                            (0x04, 0x4D) => out.extend(small(3)),
                            (0x04, 0xA1) => out.extend(small(4)),
                            (0x04, 0xA2) => out.extend(small(5)),
                            (0x04, 0x4F) => out.extend(small(6)),
                            (0x04, 0x43) => out.extend(small(0xE2)),
                            (0x04, 0x44) => out.extend(small(0xBC)),
                            _ => out.extend([0x90, 0x60, 0x02, 0xFF]),
                        }
                    } else if p[1] == 0x0A && p[2] == 0x11 {
                        out.extend([0x90, 0x60, 0x02, 0xFF]); // unsupported command
                    } else if f.slow && f.busy_until.is_some_and(|b| now < b) {
                        out.extend([0x90, 0x61, 0x41, 0xFF]); // still busy with the last command
                    } else if f.slow && f.zmove.is_some() && p[1] == 0x01 && p[2] == 0x04 && matches!(p[3], 0x07 | 0x08 | 0x47 | 0x48) {
                        out.extend([0x90, 0x61, 0x41, 0xFF]); // lens busy with the preset move
                    } else if f.slow && p[1] == 0x0A && p[2] == 0x04 && p[3] == 0x68 {
                        f.locked = p[4] == 2;
                        if f.locked {
                            f.af = false;
                        }
                        f.busy_until = Some(now + Duration::from_millis(500));
                        let mut s2 = s.try_clone().unwrap();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(500));
                            let _ = s2.write_all(&[0x90, 0x41, 0xFF, 0x90, 0x51, 0xFF]);
                        });
                    } else if f.slow && p[1] == 0x01 && p[2] == 0x04 && p[3] == 0x3F && p[4] == 2 {
                        let from = f.zoom;
                        f.zmove = Some((now, now + Duration::from_millis(1000), from, 0x2000));
                        // Measured: "done" comes straight away, not at the end of the move.
                        out.extend([0x90, 0x41, 0xFF, 0x90, 0x51, 0xFF]);
                    } else if f.strict && {
                        cmds_in_chunk += 1;
                        cmds_in_chunk > 1
                    } {
                        // Arrived while the previous command was still being taken: rejected.
                        out.extend([0x90, 0x60, 0x02, 0xFF]);
                    } else {
                        out.extend([0x90, 0x41, 0xFF]);
                        match (p[1], p[2], p[3]) {
                            (0x01, 0x04, 0x4A) => f.shutter = (p[6] << 4) | p[7],
                            (0x01, 0x04, 0x08) => {
                                f.focus_moving = match p[4] & 0xF0 {
                                    0x20 => 1,
                                    0x30 => -1,
                                    _ => 0,
                                }
                            }
                            (0x01, 0x04, 0x38) => {
                                if !(f.locked && p[4] == 2) {
                                    f.af = p[4] == 2;
                                }
                            }
                            (0x0A, 0x04, 0x68) => {
                                f.locked = p[4] == 2;
                                if f.locked {
                                    f.af = false;
                                }
                            }
                            (0x01, 0x04, 0x07) if f.continuous_zoom => {
                                let sp = (p[4] & 0x0F) as f32 * 700.0;
                                f.zdrive = match p[4] & 0xF0 {
                                    0x20 => Some((now, f.zoom, sp)),
                                    0x30 => Some((now, f.zoom, -sp)),
                                    _ => None,
                                };
                            }
                            (0x01, 0x04, 0x47) => {
                                f.zdrive = None;
                                f.zoom = unnib(&p[4..8]);
                            }
                            (0x01, 0x04, 0x07) if p[4] != 0 => {
                                f.zoom = f.zoom.wrapping_add(0x100);
                                if !f.locked {
                                    f.focus = 0x0480; // measured: unlocked zoom refocuses
                                }
                            }
                            (0x01, 0x04, 0x48) => f.focus = unnib(&p[4..8]),
                            (0x01, 0x04, 0x3F) if p[4] == 2 => {
                                f.pan = 500;
                                f.tilt = 200;
                                f.focus = 0x0300; // the camera's own preset focus
                            }
                            (0x01, 0x06, 0x02) => {
                                f.pan = unnib(&p[6..10]) as i16;
                                f.tilt = unnib(&p[10..14]) as i16;
                            }
                            _ => {}
                        }
                        out.extend([0x90, 0x51, 0xFF]);
                    }
                    drop(f);
                    if s.write_all(&out).is_err() {
                        return;
                    }
                }
            }
        });
        (addr, fake)
    }

    fn wait(mut ok: impl FnMut() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) {
            if ok() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn values_ok(s: &CamState) -> bool {
        s.shutter.map_or(true, |v| v == 1)
            && s.iris.map_or(true, |v| v == 2)
            && s.bright.map_or(true, |v| v == 3)
            && s.luminance.map_or(true, |v| v == 4)
            && s.contrast.map_or(true, |v| v == 5)
            && s.hue.map_or(true, |v| v == 6)
            && s.red_gain.map_or(true, |v| v == 0xE2)
            && s.blue_gain.map_or(true, |v| v == 0xBC)
    }

    /// Against a real camera (set PTZ_LIVE=ip). Only sends "auto focus on", which is a no-op
    /// for a camera already in auto focus; prints every value change it sees.
    #[test]
    #[ignore]
    fn live_camera_values_stay_steady() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        assert!(wait(|| cam.state.lock().unwrap().hue.is_some()));
        thread::sleep(Duration::from_millis(2500));
        let first = cam.state.lock().unwrap().clone();
        println!("start: {first:?}");
        let mut changes = 0;
        let t = Instant::now();
        let mut last = first.clone();
        while t.elapsed() < Duration::from_secs(6) {
            if t.elapsed().as_millis() % 300 < 12 {
                cam.send(Cmd::SetAutoFocus(true));
            }
            let s = cam.state.lock().unwrap().clone();
            for (name, a, b) in [
                ("shutter", last.shutter, s.shutter),
                ("iris", last.iris, s.iris),
                ("bright", last.bright, s.bright),
                ("lum", last.luminance, s.luminance),
                ("contrast", last.contrast, s.contrast),
                ("hue", last.hue, s.hue),
                ("rgain", last.red_gain, s.red_gain),
                ("bgain", last.blue_gain, s.blue_gain),
                ("ctemp", last.color_temp, s.color_temp),
            ] {
                if a != b {
                    println!("{name}: {a:?} -> {b:?}");
                    changes += 1;
                }
            }
            last = s;
            thread::sleep(Duration::from_millis(10));
        }
        println!("end: af={:?} focus={:?} changes={changes}", last.af, last.focus);
        assert_eq!(changes, 0);
        assert_eq!(last.af, Some(true));
    }

    /// Against a real camera (PTZ_LIVE=ip): AF off through the app, watch for 3 s, AF back on.
    #[test]
    #[ignore]
    fn live_af_toggle() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        assert!(wait(|| cam.state.lock().unwrap().af.is_some()));
        thread::sleep(Duration::from_millis(1500));
        let before = cam.state.lock().unwrap().af;
        println!("before: af={before:?}");
        cam.send(Cmd::SetAutoFocus(false));
        let t = Instant::now();
        let mut last = None;
        while t.elapsed() < Duration::from_secs(3) {
            let af = cam.state.lock().unwrap().af;
            if af != last {
                println!("{:>5} ms af={af:?}", t.elapsed().as_millis());
                last = af;
            }
            thread::sleep(Duration::from_millis(10));
        }
        // Leave the camera the way it was found.
        cam.send(Cmd::SetAutoFocus(before != Some(false)));
        thread::sleep(Duration::from_millis(1500));
        println!("restored: af={:?}", cam.state.lock().unwrap().af);
    }

    /// Against a real camera (PTZ_LIVE=ip): AF button off, zoom in and back, focus must not move.
    /// Leaves zoom, AF and (unlocked) focus lock as found.
    #[test]
    #[ignore]
    fn live_af_off_then_zoom() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.af.is_some() && s.zoom.is_some() && s.focus.is_some()
        }));
        thread::sleep(Duration::from_millis(1000));
        let (af0, zoom0) = {
            let s = cam.state.lock().unwrap();
            (s.af, s.zoom.unwrap())
        };
        cam.send(Cmd::SetAutoFocus(false));
        thread::sleep(Duration::from_millis(1000));
        let f1 = cam.state.lock().unwrap().focus;
        println!("AF off: af={:?} focus={f1:?} zoom={zoom0}", cam.state.lock().unwrap().af);
        cam.send(Cmd::ZoomDrive { dir: 1, speed: 3 });
        thread::sleep(Duration::from_millis(500));
        cam.send(Cmd::ZoomDrive { dir: 0, speed: 0 });
        thread::sleep(Duration::from_millis(1500));
        let s = cam.state.lock().unwrap().clone();
        println!("after zoom in: af={:?} focus={:?} zoom={:?}", s.af, s.focus, s.zoom);
        cam.send(Cmd::Send(visca::zoom_direct(zoom0)));
        thread::sleep(Duration::from_millis(1500));
        // Back to how it was found.
        cam.send(Cmd::Send(visca::focus_lock(false)));
        if af0 == Some(true) {
            cam.send(Cmd::SetAutoFocus(true));
        }
        thread::sleep(Duration::from_millis(800));
        let e = cam.state.lock().unwrap().clone();
        println!("restored: af={:?} focus={:?} zoom={:?}", e.af, e.focus, e.zoom);
        assert_eq!(s.focus, f1, "focus moved while zooming with AF off");
        assert_ne!(s.zoom, Some(zoom0), "zoom didn't move");
    }

    /// Against a real camera (PTZ_LIVE=ip): AF on, short focus move + release, AF off,
    /// focus put back. Prints what the app sees.
    #[test]
    #[ignore]
    fn live_af_and_focus_buttons() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.af.is_some() && s.focus.is_some() && s.shutter.is_some()
        }));
        thread::sleep(Duration::from_millis(1500));
        let s0 = cam.state.lock().unwrap().clone();
        println!("start: af={:?} focus={:?} shutter={:?} ae={:?} wb={:?}", s0.af, s0.focus, s0.shutter, s0.ae, s0.wb);
        let watch = |label: &str, ms: u64| {
            let t = Instant::now();
            let mut last = (None, None, None);
            while t.elapsed() < Duration::from_millis(ms) {
                let s = cam.state.lock().unwrap().clone();
                let now = (s.af, s.focus, s.shutter);
                if now != last {
                    println!("{label} {:>5}ms af={:?} focus={:?} shutter={:?}", t.elapsed().as_millis(), s.af, s.focus, s.shutter);
                    last = now;
                }
                thread::sleep(Duration::from_millis(10));
            }
        };
        cam.send(Cmd::SetAutoFocus(true));
        watch("AF on", 2500);
        cam.send(Cmd::FocusDrive { dir: 1, speed: 2 });
        thread::sleep(Duration::from_millis(300));
        cam.send(Cmd::FocusDrive { dir: 0, speed: 0 });
        watch("focus far+release", 2500);
        cam.send(Cmd::SetAutoFocus(false));
        if let Some(f) = s0.focus {
            cam.send(Cmd::Send(visca::focus_direct(f)));
        }
        watch("AF off + focus back", 2500);
        if s0.af == Some(true) {
            cam.send(Cmd::SetAutoFocus(true));
            thread::sleep(Duration::from_millis(800));
        }
    }

    /// Like the PT20X-ZCAM: zoom-only (pan/tilt question ignored) and commands sent back to
    /// back get rejected. AF, focus stop and exposure must all still work.
    #[test]
    fn zoom_only_strict_camera_works() {
        let (addr, fake) = fake_camera_opts(true, true);
        {
            let mut f = fake.lock().unwrap();
            f.af = false;
            f.locked = true;
        }
        let cam = Camera::spawn(&addr, true);
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.af == Some(false) && s.shutter == Some(1) && s.hue == Some(6)
        }));

        // AF on (unlock + AF on, two commands) really turns AF on and the window agrees.
        cam.send(Cmd::SetAutoFocus(true));
        assert!(wait(|| fake.lock().unwrap().af));
        thread::sleep(Duration::from_millis(1500));
        assert!(fake.lock().unwrap().af, "camera AF went off again");
        assert_eq!(cam.state.lock().unwrap().af, Some(true), "window shows AF off");

        // Focus button press + release: focus moves, then stops.
        cam.send(Cmd::FocusDrive { dir: 1, speed: 2 });
        thread::sleep(Duration::from_millis(200));
        cam.send(Cmd::FocusDrive { dir: 0, speed: 0 });
        assert!(wait(|| fake.lock().unwrap().focus_moving == 0));
        assert!(!fake.lock().unwrap().af, "focus button should switch AF off");
        let f1 = fake.lock().unwrap().focus;
        thread::sleep(Duration::from_millis(600));
        assert_eq!(fake.lock().unwrap().focus, f1, "focus kept moving after release");

        // Exposure change sticks.
        cam.send(Cmd::Set { bytes: visca::shutter_direct(5), field: Field::Shutter, value: Value::Num(5) });
        assert!(wait(|| fake.lock().unwrap().shutter == 5));
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(cam.state.lock().unwrap().shutter, Some(5));

        // The unanswered pan/tilt question is given up, so readings stay quick.
        let n0 = fake.lock().unwrap().got.iter().filter(|g| g[..4] == [0x81, 0x09, 0x06, 0x12]).count();
        thread::sleep(Duration::from_millis(2000));
        let n1 = fake.lock().unwrap().got.iter().filter(|g| g[..4] == [0x81, 0x09, 0x06, 0x12]).count();
        assert_eq!(n0, n1, "still asking the pan/tilt question");

        // Pan/tilt buttons still send their commands even though the reading is paused.
        let before = fake.lock().unwrap().got.len();
        cam.send(Cmd::PanTiltDrive { pan_speed: 3, tilt_speed: 3, pan_dir: 1, tilt_dir: 0 });
        cam.send(Cmd::PanTiltDrive { pan_speed: 1, tilt_speed: 1, pan_dir: 0, tilt_dir: 0 });
        assert!(wait(|| {
            let f = fake.lock().unwrap();
            let got = &f.got[before..];
            got.contains(&visca::pan_tilt_drive(3, 3, 1, 0)) && got.contains(&visca::pan_tilt_stop())
        }));
        // A step click re-checks the paused reading briefly, then the camera stays usable.
        cam.send(Cmd::StepPanTilt { dpan: 1, dtilt: 0 });
        thread::sleep(Duration::from_millis(600));
        cam.send(Cmd::Set { bytes: visca::shutter_direct(7), field: Field::Shutter, value: Value::Num(7) });
        assert!(wait(|| fake.lock().unwrap().shutter == 7));
    }

    /// Against a real camera (PTZ_LIVE=ip): recall preset 1 with a saved focus of 0x0300, check
    /// the zoom moved and the focus was applied with AF off, then put zoom and AF back.
    #[test]
    #[ignore]
    fn live_recall_preset() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.af.is_some() && s.zoom.is_some() && s.focus.is_some()
        }));
        thread::sleep(Duration::from_millis(1000));
        cam.send(Cmd::SetLockWhenAfOff(false));
        let s0 = cam.state.lock().unwrap().clone();
        println!("before: af={:?} zoom={:?} focus={:?}", s0.af, s0.zoom, s0.focus);
        let t = Instant::now();
        let num: u8 = std::env::var("PTZ_PRESET").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
        cam.send(Cmd::RecallPreset { num, speed: 12, focus: Some(0x0300), exposure: None, target: None });
        // When does the zoom start moving?
        let mut started = None;
        while t.elapsed() < Duration::from_secs(4) && started.is_none() {
            let z = cam.state.lock().unwrap().zoom;
            if z != s0.zoom {
                started = Some(t.elapsed().as_millis());
            }
            thread::sleep(Duration::from_millis(5));
        }
        println!("zoom started moving after {started:?} ms (first reading that changed)");
        assert!(wait(|| !cam.state.lock().unwrap().recalling) || !cam.state.lock().unwrap().recalling);
        println!("arrived after {} ms", t.elapsed().as_millis());
        thread::sleep(Duration::from_millis(4000));
        let s1 = cam.state.lock().unwrap().clone();
        println!("after recall: af={:?} zoom={:?} focus={:?}", s1.af, s1.zoom, s1.focus);
        // Put it back the way it was.
        cam.send(Cmd::Send(visca::zoom_direct(s0.zoom.unwrap())));
        thread::sleep(Duration::from_millis(2500));
        if s0.af == Some(true) {
            cam.send(Cmd::SetAutoFocus(true));
        } else if let Some(f) = s0.focus {
            cam.send(Cmd::Send(visca::focus_direct(f)));
        }
        thread::sleep(Duration::from_millis(2000));
        let s2 = cam.state.lock().unwrap().clone();
        println!("restored: af={:?} zoom={:?} focus={:?}", s2.af, s2.zoom, s2.focus);
        assert_ne!(s1.zoom, s0.zoom, "zoom didn't move to the preset");
        assert_eq!(s1.focus, Some(0x0300), "saved focus not applied");
        assert_eq!(s1.af, Some(false));
    }

    /// Against a real camera (PTZ_LIVE=ip): AF off, then hold Zoom In for 1.2 s the way the app
    /// does with "Zoom turns AF on" (AF on, then zoom). Prints the zoom readings; zoom and AF
    /// are put back afterwards.
    #[test]
    #[ignore]
    fn live_zoom_hold() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        cam.send(Cmd::SetLockWhenAfOff(false));
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.af.is_some() && s.zoom.is_some()
        }));
        thread::sleep(Duration::from_millis(800));
        let s0 = cam.state.lock().unwrap().clone();
        cam.send(Cmd::SetAutoFocus(false));
        thread::sleep(Duration::from_millis(1500));
        // Readings pause while a button is held, so read the zoom directly in between.
        let t = Instant::now();
        cam.send(Cmd::SetAutoFocus(true));
        cam.send(Cmd::ZoomDrive { dir: 1, speed: 2 });
        thread::sleep(Duration::from_millis(1200));
        cam.send(Cmd::ZoomDrive { dir: 0, speed: 0 });
        thread::sleep(Duration::from_millis(800));
        let s1 = cam.state.lock().unwrap().clone();
        println!("held 1.2 s: zoom {:?} -> {:?}, af={:?} ({} ms)", s0.zoom, s1.zoom, s1.af, t.elapsed().as_millis());
        cam.send(Cmd::Send(visca::zoom_direct(s0.zoom.unwrap())));
        thread::sleep(Duration::from_millis(2500));
        cam.send(Cmd::SetAutoFocus(s0.af == Some(true)));
        thread::sleep(Duration::from_millis(1500));
        let s2 = cam.state.lock().unwrap().clone();
        println!("restored: af={:?} zoom={:?}", s2.af, s2.zoom);
    }

    /// Against a real camera (PTZ_LIVE=ip, PTZ_PRESET=n): learn preset n from the camera's own
    /// recall, then make app-made moves to it from a spot 900 pan units away at speed 3 and 24,
    /// timing them. Focus/AF aren't touched; position, zoom and focus are put back afterwards.
    #[test]
    #[ignore]
    fn live_app_preset_move() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let num: u8 = std::env::var("PTZ_PRESET").ok().and_then(|s| s.parse().ok()).unwrap_or(4);
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        cam.send(Cmd::SetLockWhenAfOff(false));
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.zoom.is_some() && s.focus.is_some()
        }));
        thread::sleep(Duration::from_millis(1500));
        let s0 = cam.state.lock().unwrap().clone();
        println!("start pan {:?} tilt {:?} zoom {:?} focus {:?}", s0.pan, s0.tilt, s0.zoom, s0.focus);
        let until_done = |label: &str| {
            let t = Instant::now();
            thread::sleep(Duration::from_millis(300));
            while cam.state.lock().unwrap().recalling && t.elapsed() < Duration::from_secs(40) {
                thread::sleep(Duration::from_millis(20));
            }
            let s = cam.state.lock().unwrap().clone();
            println!("{label}: {} ms -> pan {:?} tilt {:?} zoom {:?}", t.elapsed().as_millis(), s.pan, s.tilt, s.zoom);
        };
        cam.send(Cmd::RecallPreset { num, speed: 24, focus: None, exposure: None, target: None });
        until_done("camera's own recall");
        let pos = cam.state.lock().unwrap().events.iter().find_map(|e| match e {
            CamEvent::PresetLearned { pos, .. } => Some(*pos),
            _ => None,
        });
        println!("learned {pos:?}");
        let pos = pos.expect("position not learned");
        for speed in [3u8, 24] {
            if let (Some(p), Some(t)) = (s0.pan, s0.tilt) {
                cam.send(Cmd::Send(visca::pan_tilt_absolute(24, 20, p.saturating_add(900), t)));
            }
            cam.send(Cmd::Send(visca::zoom_direct(s0.zoom.unwrap())));
            thread::sleep(Duration::from_millis(5000));
            cam.send(Cmd::RecallPreset { num, speed, focus: None, exposure: None, target: Some(pos) });
            until_done(&format!("app-made move at speed {speed}"));
            let s = cam.state.lock().unwrap().clone();
            println!("  zoom off by {}", (s.zoom.unwrap() as i32 - pos.zoom as i32).abs());
        }
        if let (Some(p), Some(t)) = (s0.pan, s0.tilt) {
            cam.send(Cmd::Send(visca::pan_tilt_absolute(24, 20, p, t)));
        }
        cam.send(Cmd::Send(visca::zoom_direct(s0.zoom.unwrap())));
        thread::sleep(Duration::from_millis(5000));
        cam.send(Cmd::Send(visca::focus_direct(s0.focus.unwrap())));
        thread::sleep(Duration::from_millis(1500));
        let s = cam.state.lock().unwrap().clone();
        println!("restored pan {:?} tilt {:?} zoom {:?} focus {:?}", s.pan, s.tilt, s.zoom, s.focus);
    }
    /// Against a real camera (PTZ_LIVE=ip): AF on, save spare preset 60, and see which focus
    /// the save reports; preset 60 is deleted and AF/focus put back afterwards.
    #[test]
    #[ignore]
    fn live_save_with_af_on() {
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let cam = Camera::spawn(ip.to_str().unwrap(), true);
        cam.send(Cmd::SetLockWhenAfOff(false));
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.af.is_some() && s.focus.is_some() && s.zoom.is_some()
        }));
        thread::sleep(Duration::from_millis(1500));
        let s0 = cam.state.lock().unwrap().clone();
        println!("start af {:?} focus {:?}", s0.af, s0.focus);
        cam.send(Cmd::SetAutoFocus(true));
        thread::sleep(Duration::from_millis(3000));
        let before = cam.state.lock().unwrap().focus;
        let t = Instant::now();
        cam.send(Cmd::SavePreset { num: 60, with_exposure: false, speed: 12 });
        let mut saved = None;
        while t.elapsed() < Duration::from_secs(6) && saved.is_none() {
            saved = cam.state.lock().unwrap().events.iter().find_map(|e| match e {
                CamEvent::PresetSaved { num: 60, focus, .. } => Some(*focus),
                _ => None,
            });
            thread::sleep(Duration::from_millis(20));
        }
        println!("AF on: focus shown {before:?}, saved {saved:?} after {} ms", t.elapsed().as_millis());
        cam.send(Cmd::Send(vec![0x81, 0x01, 0x04, 0x3F, 0x00, 60, 0xFF]));
        thread::sleep(Duration::from_millis(800));
        cam.send(Cmd::SetAutoFocus(s0.af == Some(true)));
        thread::sleep(Duration::from_millis(1500));
        if s0.af != Some(true) {
            cam.send(Cmd::Send(visca::focus_direct(s0.focus.unwrap())));
            thread::sleep(Duration::from_millis(1500));
        }
        let s = cam.state.lock().unwrap().clone();
        println!("restored af {:?} focus {:?}", s.af, s.focus);
        assert!(matches!(saved, Some(Some(_))), "no focus saved");
    }
    /// Raw probe against a real camera (PTZ_LIVE=ip, PTZ_PROBE=a|b|c): AF off, then a 2.5 s
    /// zoom in while the zoom is read every ~120 ms, to see whether something stops it.
    /// a = AF on right before the zoom (unlocked), b = unlock + AF on right before the zoom,
    /// c = zoom only (AF stays off). Zoom, AF and lock are put back afterwards.
    #[test]
    #[ignore]
    fn live_zoom_af_probe() {
        use std::io::Read;
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let mode = std::env::var("PTZ_PROBE").unwrap_or_else(|_| "a".into());
        let mut s = TcpStream::connect((ip.to_str().unwrap(), 5678)).unwrap();
        s.set_nodelay(true).unwrap();
        let mut r = s.try_clone().unwrap();
        let t0 = Instant::now();
        let (tx, rx) = std::sync::mpsc::channel::<(u128, Vec<u8>)>();
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut b = [0u8; 64];
            while let Ok(n) = r.read(&mut b) {
                if n == 0 {
                    break;
                }
                for &x in &b[..n] {
                    buf.push(x);
                    if x == 0xFF {
                        let _ = tx.send((t0.elapsed().as_millis(), std::mem::take(&mut buf)));
                    }
                }
            }
        });
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ");
        // Send and wait for the first answer (ACK, reply or error), printing everything.
        let xfer = |s: &mut TcpStream, cmd: &[u8], label: &str| -> Vec<u8> {
            s.write_all(cmd).unwrap();
            let sent = t0.elapsed().as_millis();
            let mut first = Vec::new();
            let end = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < end {
                match rx.recv_timeout(Duration::from_millis(20)) {
                    Ok((t, p)) => {
                        if !matches!(classify(&p), PacketKind::Completion) || first.is_empty() {
                            println!("{t:>6} {label:<10} {} -> {}", hex(cmd), hex(&p));
                        }
                        if !matches!(classify(&p), PacketKind::Completion) {
                            first = p;
                            break;
                        }
                    }
                    Err(_) => {}
                }
            }
            if first.is_empty() {
                println!("{sent:>6} {label:<10} {} -> (no answer)", hex(cmd));
            }
            thread::sleep(Duration::from_millis(30));
            while let Ok((t, p)) = rx.try_recv() {
                println!("{t:>6}   late       {}", hex(&p));
            }
            first
        };
        let zoom_of = |p: &[u8]| -> Option<u16> {
            (p.len() == 7 && p[1] == 0x50).then(|| ((p[2] as u16) << 12) | ((p[3] as u16) << 8) | ((p[4] as u16) << 4) | p[5] as u16)
        };
        let z0 = zoom_of(&xfer(&mut s, &Field::Zoom.inquiry(), "zoom?")).expect("zoom");
        let af0 = xfer(&mut s, &Field::AutoFocus.inquiry(), "af?");
        let start = if z0 > 0x2000 { 0x1000 } else { z0 };
        xfer(&mut s, &visca::zoom_direct(start), "zoom-to");
        thread::sleep(Duration::from_millis(2500));
        xfer(&mut s, &visca::focus_lock(false), "unlock");
        thread::sleep(Duration::from_millis(600));
        xfer(&mut s, &visca::auto_focus(false), "af off");
        if mode == "b" || mode == "c" {
            thread::sleep(Duration::from_millis(600));
            xfer(&mut s, &visca::focus_lock(true), "lock");
        }
        thread::sleep(Duration::from_millis(1500));
        println!("--- press ({mode}) ---");
        if mode == "b" {
            xfer(&mut s, &visca::focus_lock(false), "unlock");
        }
        if mode == "a" || mode == "b" {
            xfer(&mut s, &visca::auto_focus(true), "af on");
        }
        xfer(&mut s, &visca::zoom_drive(1, 2), "zoom tele");
        let held = Instant::now();
        let mut last = None;
        let mut stalls = 0;
        while held.elapsed() < Duration::from_millis(2500) {
            thread::sleep(Duration::from_millis(90));
            if let Some(z) = zoom_of(&xfer(&mut s, &Field::Zoom.inquiry(), "zoom?")) {
                if last == Some(z) {
                    stalls += 1;
                }
                last = Some(z);
            }
        }
        xfer(&mut s, &visca::zoom_drive(0, 0), "zoom stop");
        println!("--- released; readings unchanged while held: {stalls} ---");
        thread::sleep(Duration::from_millis(500));
        xfer(&mut s, &Field::Zoom.inquiry(), "zoom?");
        xfer(&mut s, &Field::AutoFocus.inquiry(), "af?");
        // Put it back.
        xfer(&mut s, &visca::zoom_direct(z0), "restore z");
        thread::sleep(Duration::from_millis(2500));
        xfer(&mut s, &visca::focus_lock(false), "unlock");
        thread::sleep(Duration::from_millis(600));
        let af_was_on = af0.len() >= 4 && af0[2] == 0x02;
        xfer(&mut s, &visca::auto_focus(af_was_on), "restore af");
        thread::sleep(Duration::from_millis(600));
        xfer(&mut s, &Field::AutoFocus.inquiry(), "af?");
    }

    /// PT20X-ZCAM preset recall (the "fixed camera recalls focus but not zoom" report): slow
    /// lock, lens busy during the move, "done" sent at once. The zoom must arrive and the saved
    /// focus must be set afterwards, with AF off.
    #[test]
    fn slow_zoom_only_camera_recalls_zoom_and_focus() {
        let (addr, fake) = fake_camera_opts(true, true);
        {
            let mut f = fake.lock().unwrap();
            f.slow = true;
            f.af = true;
            f.zoom = 0x3577;
        }
        let cam = Camera::spawn(&addr, true);
        assert!(wait(|| cam.state.lock().unwrap().zoom == Some(0x3577)));
        cam.send(Cmd::RecallPreset { num: 1, speed: 12, focus: Some(0x0143), exposure: None, target: None });
        let t = Instant::now();
        let mut ok = false;
        while t.elapsed() < Duration::from_secs(8) {
            {
                let f = fake.lock().unwrap();
                if f.zoom == 0x2000 && f.focus == 0x0143 && !f.af && f.zmove.is_none() {
                    ok = true;
                }
            }
            if ok && !cam.state.lock().unwrap().recalling {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let f = fake.lock().unwrap();
        assert!(f.got.contains(&visca::preset_recall(1)), "recall never sent");
        assert_eq!(f.zoom, 0x2000, "zoom didn't reach the preset");
        assert_eq!(f.focus, 0x0143, "saved focus not applied after the move");
        assert!(!f.af, "AF should be off after recall");
        drop(f);
        assert!(!cam.state.lock().unwrap().recalling);
    }

    /// The report: "after calling preset 2 I zoomed all the way out; a second after letting go,
    /// AF turned off and focus went back to preset 2's". Zooming before the recall counted as
    /// arrived must cancel the preset's saved focus: nothing may undo the person's zoom/AF later.
    #[test]
    fn zoom_right_after_recall_is_not_undone() {
        let (addr, fake) = fake_camera_opts(true, true);
        {
            let mut f = fake.lock().unwrap();
            f.slow = true;
            f.af = true;
            f.zoom = 0x3577;
        }
        let cam = Camera::spawn(&addr, true);
        cam.send(Cmd::SetLockWhenAfOff(false));
        assert!(wait(|| cam.state.lock().unwrap().zoom == Some(0x3577)));
        cam.send(Cmd::RecallPreset { num: 2, speed: 12, focus: Some(0x0143), exposure: None, target: None });
        // The camera's preset move takes 1 s; the person zooms just after it ends, before the
        // app has seen the zoom hold still (600 ms).
        thread::sleep(Duration::from_millis(1100));
        assert!(cam.state.lock().unwrap().recalling, "test needs the recall still pending");
        cam.send(Cmd::SetAutoFocus(true)); // "Zoom turns AF on"
        cam.send(Cmd::ZoomDrive { dir: 1, speed: 7 });
        thread::sleep(Duration::from_millis(900));
        cam.send(Cmd::ZoomDrive { dir: 0, speed: 0 });
        // Well past when the old code applied the saved focus.
        thread::sleep(Duration::from_millis(3000));
        assert!(!cam.state.lock().unwrap().recalling, "the zoom should end the recall");
        let f = fake.lock().unwrap();
        assert!(f.af, "AF was switched off after the person's zoom");
        assert_ne!(f.focus, 0x0143, "the preset's focus was applied after the person's zoom");
        assert!(!f.got.contains(&visca::focus_direct(0x0143)), "saved focus sent after the zoom");
        drop(f);
        assert_eq!(cam.state.lock().unwrap().af, Some(true));
    }

    /// "The preset speed sometimes doesn't take": the speed goes out before every recall, also
    /// when it hasn't changed, and right before the recall.
    #[test]
    fn preset_speed_sent_before_every_recall() {
        let (addr, fake) = fake_camera();
        let cam = Camera::spawn(&addr, true);
        assert!(wait(|| cam.state.lock().unwrap().zoom.is_some()));
        for _ in 0..2 {
            cam.send(Cmd::RecallPreset { num: 4, speed: 24, focus: None, exposure: None, target: None });
            thread::sleep(Duration::from_millis(400));
            cam.send(Cmd::ZoomDrive { dir: 1, speed: 2 }); // ends the recall
            cam.send(Cmd::ZoomDrive { dir: 0, speed: 0 });
            thread::sleep(Duration::from_millis(300));
        }
        let f = fake.lock().unwrap();
        let speed = visca::preset_speed(24);
        let recall = visca::preset_recall(4);
        let sent: Vec<&Vec<u8>> = f.got.iter().filter(|p| **p == speed || **p == recall).collect();
        assert_eq!(sent, vec![&speed, &recall, &speed, &recall]);
    }

    /// "The side camera doesn't change speed" / "the zoom speed doesn't change when calling a
    /// preset": with a stored position the app makes the move itself: pan/tilt at the preset
    /// speed, the zoom driven at a matching speed and finished exactly; the camera's own preset
    /// recall isn't used. Then the saved focus.
    #[test]
    fn app_made_preset_move_uses_speed_for_pan_tilt_and_zoom() {
        let (addr, fake) = fake_camera();
        {
            let mut f = fake.lock().unwrap();
            f.continuous_zoom = true;
            f.zoom = 0x0100;
        }
        let cam = Camera::spawn(&addr, true);
        cam.send(Cmd::SetLockWhenAfOff(false));
        assert!(wait(|| cam.state.lock().unwrap().zoom == Some(0x0100) && cam.state.lock().unwrap().pan.is_some()));
        let target = PresetPos { pan_tilt: Some((300, 50)), zoom: 0x2400 };
        cam.send(Cmd::RecallPreset { num: 5, speed: 6, focus: Some(0x0155), exposure: None, target: Some(target) });
        assert!(wait(|| cam.state.lock().unwrap().recalling));
        let t = Instant::now();
        let mut done = false;
        while t.elapsed() < Duration::from_secs(12) {
            if !cam.state.lock().unwrap().recalling {
                done = true;
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(done, "the preset move never finished");
        let f = fake.lock().unwrap();
        assert!(!f.got.contains(&visca::preset_recall(5)), "the camera's own recall was used");
        assert!(f.got.contains(&visca::pan_tilt_absolute(6, 6, 300, 50)), "pan/tilt not sent at the preset speed");
        // AF on before the move (requested), AF off and the saved focus after it.
        let af_on = f.got.iter().position(|p| *p == visca::auto_focus(true)).expect("AF not switched on before the move");
        let pt_at = f.got.iter().position(|p| *p == visca::pan_tilt_absolute(6, 6, 300, 50)).unwrap();
        assert!(af_on < pt_at, "AF on came after the move started");
        assert!(!f.af, "AF should be off after the move");
        assert!(f.got.contains(&visca::zoom_drive(1, 2)), "zoom not driven at the matching speed (6 -> 2)");
        let stop_at = f.got.iter().position(|p| *p == visca::zoom_drive(0, 0)).expect("zoom never stopped");
        let direct_at = f.got.iter().position(|p| *p == visca::zoom_direct(0x2400)).expect("no exact zoom at the end");
        assert!(stop_at < direct_at);
        assert_eq!((f.pan, f.tilt, f.zoom), (300, 50, 0x2400));
        assert_eq!(f.focus, 0x0155, "saved focus not applied after the move");
        assert!(f.zdrive.is_none());
    }

    /// A preset recalled the camera's way (position not known yet) is learned where it ends,
    /// and saving one reads its position (and sends the preset speed first).
    #[test]
    fn preset_positions_are_learned_and_saved() {
        let (addr, fake) = fake_camera();
        let cam = Camera::spawn(&addr, true);
        assert!(wait(|| cam.state.lock().unwrap().pan == Some(10)));
        cam.send(Cmd::RecallPreset { num: 2, speed: 12, focus: None, exposure: None, target: None });
        assert!(wait(|| cam.state.lock().unwrap().events.iter().any(|e| matches!(e, CamEvent::PresetLearned { num: 2, pos } if pos.pan_tilt == Some((500, 200))))));
        cam.state.lock().unwrap().events.clear();
        cam.send(Cmd::SavePreset { num: 3, with_exposure: false, speed: 20 });
        assert!(wait(|| cam.state.lock().unwrap().events.iter().any(|e| matches!(e, CamEvent::PresetSaved { num: 3, pos: Some(pos), .. } if pos.pan_tilt == Some((500, 200))))));
        let f = fake.lock().unwrap();
        let speed_at = f.got.iter().rposition(|p| *p == visca::preset_speed(20)).expect("speed not sent before saving");
        let set_at = f.got.iter().rposition(|p| *p == visca::preset_set(3)).unwrap();
        assert!(speed_at < set_at);
    }

    /// "Even if AF is on when I save a preset, make sure the current focus is saved": with AF on
    /// the focus reading is saved; and if the camera doesn't answer the focus question in time,
    /// the last focus reading is saved instead of none.
    #[test]
    fn preset_save_always_keeps_a_focus() {
        let (addr, fake) = fake_camera();
        let cam = Camera::spawn(&addr, true);
        cam.send(Cmd::SetLockWhenAfOff(false));
        assert!(wait(|| cam.state.lock().unwrap().focus == Some(0x0262) && cam.state.lock().unwrap().af == Some(true)));
        cam.send(Cmd::SavePreset { num: 5, with_exposure: false, speed: 12 });
        assert!(wait(|| cam.state.lock().unwrap().events.iter().any(|e| matches!(e, CamEvent::PresetSaved { num: 5, focus: Some(0x0262), .. }))));
        // The camera stops answering the focus question: the save still keeps the last focus.
        fake.lock().unwrap().silent_focus = true;
        cam.state.lock().unwrap().events.clear();
        cam.send(Cmd::SavePreset { num: 6, with_exposure: false, speed: 12 });
        assert!(wait(|| cam.state.lock().unwrap().events.iter().any(|e| matches!(e, CamEvent::PresetSaved { num: 6, focus: Some(0x0262), .. }))));
    }

    #[test]
    fn af_stays_off_values_never_mix_and_presets_keep_focus() {
        let (addr, fake) = fake_camera();
        let cam = Camera::spawn(&addr, true);
        assert!(wait(|| {
            let s = cam.state.lock().unwrap();
            s.af == Some(true) && s.focus == Some(0x0262) && s.pan == Some(10) && s.hue == Some(6) && s.color_temp == Some(0x28)
        }));

        // AF off = AF off + locked, and zooming then leaves the focus alone.
        cam.send(Cmd::SetAutoFocus(false));
        assert!(wait(|| {
            let f = fake.lock().unwrap();
            !f.af && f.locked
        }));
        thread::sleep(Duration::from_millis(500));
        assert_eq!(cam.state.lock().unwrap().af, Some(false));
        cam.send(Cmd::ZoomDrive { dir: 1, speed: 3 });
        cam.send(Cmd::ZoomDrive { dir: 0, speed: 0 });
        thread::sleep(Duration::from_millis(300));
        assert_eq!(fake.lock().unwrap().focus, 0x0262, "zoom must not refocus when AF is off");
        assert!(!fake.lock().unwrap().af);

        // Manual focus buttons keep AF off too.
        cam.send(Cmd::FocusDrive { dir: -1, speed: 2 });
        cam.send(Cmd::FocusDrive { dir: 0, speed: 0 });
        thread::sleep(Duration::from_millis(300));
        assert!(!fake.lock().unwrap().af);

        // Something else (e.g. the web page) unlocks while AF is off, then AF goes off again:
        // the app locks again by itself.
        {
            let mut f = fake.lock().unwrap();
            f.locked = false;
            f.af = true;
        }
        assert!(wait(|| cam.state.lock().unwrap().af == Some(true)));
        fake.lock().unwrap().af = false;
        assert!(wait(|| fake.lock().unwrap().locked));

        // AF on: focus-lock-off is sent first, then AF on.
        let before = fake.lock().unwrap().got.len();
        cam.send(Cmd::SetAutoFocus(true));
        assert!(wait(|| fake.lock().unwrap().af));
        let got = fake.lock().unwrap().got[before..].to_vec();
        let ul = got.iter().position(|g| *g == visca::focus_lock(false)).expect("unlock sent");
        let on = got.iter().position(|g| *g == visca::auto_focus(true)).expect("af on sent");
        assert!(ul < on);

        // Rapid clicks and rejected commands never mix up the values shown.
        for i in 0..20 {
            cam.send(Cmd::SetAutoFocus(i % 2 == 0));
            cam.send(Cmd::Send(visca::motion_sync(true))); // camera answers with an error
            thread::sleep(Duration::from_millis(15));
            assert!(values_ok(&cam.state.lock().unwrap()), "values mixed up");
        }
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1500) {
            assert!(values_ok(&cam.state.lock().unwrap()), "values mixed up");
            thread::sleep(Duration::from_millis(10));
        }

        // Saving a preset captures the current focus.
        let cur_focus = fake.lock().unwrap().focus;
        cam.send(Cmd::SavePreset { num: 3, with_exposure: false, speed: 12 });
        assert!(wait(|| {
            let mut s = cam.state.lock().unwrap();
            let hit = s.events.iter().any(|e| matches!(e, CamEvent::PresetSaved { num: 3, focus: Some(f), .. } if *f == cur_focus));
            if hit {
                s.events.clear();
            }
            hit
        }));

        // Recall: AF ends up off and the stored focus wins over the camera's own.
        fake.lock().unwrap().af = true;
        cam.send(Cmd::RecallPreset { num: 3, speed: 12, focus: Some(0x0262), exposure: None, target: None });
        assert!(wait(|| {
            let f = fake.lock().unwrap();
            f.pan == 500 && f.focus == 0x0262 && !f.af
        }));
        assert!(wait(|| !cam.state.lock().unwrap().recalling));
        thread::sleep(Duration::from_millis(500));
        assert!(!fake.lock().unwrap().af);

        // Single-click steps move by exactly one count and add up.
        cam.send(Cmd::StepFocus(-1));
        cam.send(Cmd::StepFocus(-1));
        assert!(wait(|| fake.lock().unwrap().focus == 0x0260));
        cam.send(Cmd::StepPanTilt { dpan: 1, dtilt: 0 });
        assert!(wait(|| fake.lock().unwrap().pan == 501));
        cam.send(Cmd::StepPanTilt { dpan: 0, dtilt: -1 });
        assert!(wait(|| fake.lock().unwrap().tilt == 199));
        assert!(values_ok(&cam.state.lock().unwrap()));
    }
}

fn short_err(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "timed out",
        std::io::ErrorKind::ConnectionRefused => "refused",
        _ => "network error",
    }
}

/// Zoom drive speed (1-7) for an app-made preset move at preset speed 1-24 (24 -> 7, 12 -> 4,
/// 1 -> 1). Measured on the side camera: zoom speed 7 ~5400 units/s, 4 ~3300, 2 ~1800.
fn preset_zoom_speed(preset_speed: u8) -> u8 {
    (((preset_speed as u32) * 7 + 12) / 24).clamp(1, visca::ZOOM_SPEED_MAX as u32) as u8
}