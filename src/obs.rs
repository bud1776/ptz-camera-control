//! OBS link: knows which OBS sources and scenes are showing in OBS's Program output, so a camera
//! linked to one can't be moved while it's live.
//!
//! Uses obs-websocket 5 (built into OBS 28 and later: Tools > WebSocket Server Settings), plain
//! `ws://host:4455`, with its password challenge (base64(sha256(base64(sha256(password + salt))
//! + challenge))). Every 200 ms it asks `GetSourceActive` for each linked name: `videoActive`
//! is true when that source or scene is showing in Program, also inside another scene or group,
//! and in Studio Mode only Program counts (Preview doesn't). The source and scene lists (for
//! the settings window) are asked every 5 s. Nothing in OBS is ever changed.
//!
//! With "follow Preview" on, it also asks GetCurrentPreviewScene every 200 ms. Outside Studio
//! Mode OBS answers that with an error (there is no Preview): that's simply "no Preview", and
//! nothing is followed. In Studio Mode, the Preview scene's items are walked once a second (and
//! at once when the Preview scene changes), into nested scenes and groups, keeping the names of
//! the items that are switched on, so the app can tell which camera is in Preview.

use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket};

const POLL_EVERY: Duration = Duration::from_millis(200);
const LISTS_EVERY: Duration = Duration::from_secs(5);
const RECONNECT_EVERY: Duration = Duration::from_secs(3);
/// OBS answering nothing for this long counts as lost.
const SILENCE_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObsSettings {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub password: String,
    /// OBS source or scene names to watch (the cameras' links).
    pub names: Vec<String>,
    /// Also watch Preview (Studio Mode) for "camera selection follows Preview".
    pub follow_preview: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ObsState {
    pub connected: bool,
    pub status: String,
    pub sources: Vec<String>,
    pub scenes: Vec<String>,
    /// Per watched name: Some(true) = showing in Program, Some(false) = not, None = OBS has
    /// nothing by that name.
    pub active: HashMap<String, Option<bool>>,
    /// The scene in Program. (Measured on OBS 33: GetSourceActive says false for the Program
    /// scene itself, so a camera linked to a scene is live when it's the Program scene, or
    /// when GetSourceActive says it's shown inside the Program scene.)
    pub program: Option<String>,
    /// Studio Mode: Some(true) when OBS has a Preview, Some(false) when it hasn't, None when not
    /// asked (follow Preview off, or not connected).
    pub studio_mode: Option<bool>,
    /// The scene in Preview (Studio Mode only).
    pub preview: Option<String>,
    /// Everything switched on inside the Preview scene (nested scenes and groups included).
    pub preview_items: Vec<String>,
}

impl ObsState {
    /// Is this source or scene showing in Program?
    pub fn live(&self, name: &str) -> bool {
        self.connected && (self.active.get(name).copied().flatten().unwrap_or(false) || self.program.as_deref() == Some(name))
    }

    /// Is this source or scene in OBS's Preview (Studio Mode)? Always false outside Studio Mode.
    pub fn in_preview(&self, name: &str) -> bool {
        self.connected
            && self.studio_mode == Some(true)
            && (self.preview.as_deref() == Some(name) || self.preview_items.iter().any(|n| n == name))
    }
}

pub struct Obs {
    tx: Sender<ObsSettings>,
    pub state: Arc<Mutex<ObsState>>,
}

impl Obs {
    pub fn start(ctx: &eframe::egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(ObsState { status: "Off".into(), ..Default::default() }));
        let st = state.clone();
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("obs link".into()).spawn(move || run(rx, st, ctx));
        Obs { tx, state }
    }

    /// Check runs only: a link that never connects, showing the given state.
    pub fn detached(state: ObsState) -> Self {
        Obs { tx: mpsc::channel().0, state: Arc::new(Mutex::new(state)) }
    }

    pub fn configure(&self, s: ObsSettings) {
        let _ = self.tx.send(s);
    }

    /// Is this source or scene showing in OBS's Program output right now?
    pub fn is_live(&self, name: &str) -> bool {
        self.state.lock().unwrap().live(name)
    }
}

/// The authentication string obs-websocket 5 asks for.
pub fn auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD;
    let secret = b64.encode(Sha256::digest(format!("{password}{salt}").as_bytes()));
    b64.encode(Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

/// The WebSocket server settings of OBS on this computer (port, and the password if one is
/// required), read from OBS's own settings file, to fill in the form.
pub fn local_obs_settings() -> Option<(u16, String)> {
    // OBS keeps its settings in %APPDATA%\obs-studio (Windows), ~/Library/Application Support/obs-studio
    // (Mac) or ~/.config/obs-studio (Linux).
    let base = if cfg!(target_os = "macos") {
        std::path::PathBuf::from(std::env::var_os("HOME")?).join("Library").join("Application Support")
    } else if cfg!(windows) {
        std::path::PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config")
    };
    let path = base.join("obs-studio").join("plugin_config").join("obs-websocket").join("config.json");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let port = v.get("server_port").and_then(Value::as_u64).unwrap_or(4455) as u16;
    let auth = v.get("auth_required").and_then(Value::as_bool).unwrap_or(false);
    let password = if auth { v.get("server_password").and_then(Value::as_str).unwrap_or("").to_string() } else { String::new() };
    Some((port, password))
}

fn set_status(state: &Arc<Mutex<ObsState>>, ctx: &eframe::egui::Context, connected: bool, status: &str) {
    let mut st = state.lock().unwrap();
    if st.connected != connected || st.status != status {
        st.connected = connected;
        st.status = status.to_string();
        if !connected {
            st.active.clear();
            st.program = None;
            st.studio_mode = None;
            st.preview = None;
            st.preview_items.clear();
        }
        ctx.request_repaint();
    }
}

fn run(rx: Receiver<ObsSettings>, state: Arc<Mutex<ObsState>>, ctx: eframe::egui::Context) {
    let mut cfg = ObsSettings::default();
    loop {
        if !cfg.enabled {
            set_status(&state, &ctx, false, "Off");
            match rx.recv() {
                Ok(c) => cfg = c,
                Err(_) => return,
            }
            continue;
        }
        set_status(&state, &ctx, false, "Connecting…");
        match session(&mut cfg, &rx, &state, &ctx) {
            Ok(()) => continue, // settings changed: start over with the new ones
            Err(e) => set_status(&state, &ctx, false, &e),
        }
        // Wait before trying again, unless the settings change.
        let until = Instant::now() + RECONNECT_EVERY;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match rx.recv_timeout(left) {
                Ok(c) => {
                    let reconnect = c.enabled != cfg.enabled || c.host != cfg.host || c.port != cfg.port || c.password != cfg.password;
                    cfg = c;
                    if reconnect {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn read_json(ws: &mut WebSocket<TcpStream>) -> Result<Option<Value>, String> {
    match ws.read() {
        Ok(Message::Text(t)) => Ok(serde_json::from_str(&t).ok()),
        Ok(Message::Close(f)) => Err(match f {
            Some(f) if u16::from(f.code) == 4009 => "Wrong OBS password".to_string(),
            Some(f) => format!("OBS closed the connection ({})", f.reason),
            None => "OBS closed the connection".to_string(),
        }),
        Ok(_) => Ok(None),
        Err(e) if is_timeout(&e) => Ok(None),
        Err(e) => Err(format!("Lost OBS ({e})")),
    }
}

fn send_json(ws: &mut WebSocket<TcpStream>, v: Value) -> Result<(), String> {
    ws.send(Message::Text(v.to_string())).map_err(|e| format!("Lost OBS ({e})"))
}

fn request(ws: &mut WebSocket<TcpStream>, kind: &str, id: &str, data: Value) -> Result<(), String> {
    send_json(ws, json!({"op": 6, "d": {"requestType": kind, "requestId": id, "requestData": data}}))
}

/// One connection. Returns Ok when the settings changed (reconnect), Err with a status text when
/// the connection failed or was lost.
fn session(cfg: &mut ObsSettings, rx: &Receiver<ObsSettings>, state: &Arc<Mutex<ObsState>>, ctx: &eframe::egui::Context) -> Result<(), String> {
    let host = cfg.host.trim().to_string();
    let addr = (host.as_str(), cfg.port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .ok_or_else(|| format!("Can't find {host}"))?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(|_| format!("Can't reach OBS at {host}:{}", cfg.port))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let (mut ws, _) = tungstenite::client(format!("ws://{host}:{}", cfg.port), stream).map_err(|e| format!("Not an OBS WebSocket server ({e})"))?;

    // Hello -> Identify -> Identified.
    let hello = read_json(&mut ws)?.ok_or("OBS didn't say hello")?;
    if hello["op"] != 0 {
        return Err("OBS didn't say hello".into());
    }
    let mut identify = json!({"rpcVersion": 1, "eventSubscriptions": 0});
    if let Some(a) = hello["d"].get("authentication") {
        if cfg.password.is_empty() {
            return Err("OBS needs a password".into());
        }
        let auth = auth_string(&cfg.password, a["salt"].as_str().unwrap_or(""), a["challenge"].as_str().unwrap_or(""));
        identify["authentication"] = json!(auth);
    }
    send_json(&mut ws, json!({"op": 1, "d": identify}))?;
    let identified = read_json(&mut ws)?.ok_or("OBS didn't answer")?;
    if identified["op"] != 2 {
        return Err("OBS refused the connection".into());
    }
    let version = hello["d"]["obsWebSocketVersion"].as_str().unwrap_or("?").to_string();
    set_status(state, ctx, true, &format!("Connected (obs-websocket {version})"));

    let _ = ws.get_mut().set_read_timeout(Some(Duration::from_millis(30)));
    let mut next_poll = Instant::now();
    let mut next_lists = Instant::now();
    // Walking the Preview scene: generation (ids carry it, so answers from an older walk are
    // ignored), questions still out, names found, scenes and groups already asked.
    let mut walk_gen: u64 = 0;
    let mut walk_pending: usize = 0;
    let mut walk_found: Vec<String> = Vec::new();
    let mut walk_seen: Vec<String> = Vec::new();
    let mut next_walk = Instant::now();
    let mut last_heard = Instant::now();
    loop {
        // New settings: reconnect if the connection itself changed, otherwise just watch the
        // new names.
        while let Ok(c) = rx.try_recv() {
            let reconnect = c.enabled != cfg.enabled || c.host != cfg.host || c.port != cfg.port || c.password != cfg.password;
            *cfg = c;
            if reconnect {
                let _ = ws.close(None);
                return Ok(());
            }
            next_poll = Instant::now();
        }
        let now = Instant::now();
        if now >= next_lists {
            next_lists = now + LISTS_EVERY;
            request(&mut ws, "GetInputList", "inputs", json!({}))?;
            request(&mut ws, "GetSceneList", "scenes", json!({}))?;
        }
        if now >= next_poll {
            next_poll = now + POLL_EVERY;
            let mut names: Vec<&String> = cfg.names.iter().filter(|n| !n.trim().is_empty()).collect();
            names.sort();
            names.dedup();
            request(&mut ws, "GetCurrentProgramScene", "program", json!({}))?;
            if cfg.follow_preview {
                request(&mut ws, "GetCurrentPreviewScene", "preview", json!({}))?;
            } else {
                let mut st = state.lock().unwrap();
                if st.studio_mode.is_some() {
                    st.studio_mode = None;
                    st.preview = None;
                    st.preview_items.clear();
                }
            }
            for n in names {
                request(&mut ws, "GetSourceActive", &format!("active:{n}"), json!({"sourceName": n}))?;
            }
            // Forget names no camera is linked to any more.
            let mut st = state.lock().unwrap();
            st.active.retain(|k, _| cfg.names.contains(k));
        }
        // Read everything that has arrived.
        while let Some(v) = read_json(&mut ws)? {
            last_heard = Instant::now();
            if v["op"] != 7 {
                continue;
            }
            let d = &v["d"];
            let id = d["requestId"].as_str().unwrap_or("");
            let ok = d["requestStatus"]["result"].as_bool().unwrap_or(false);
            let data = &d["responseData"];
            let mut st = state.lock().unwrap();
            if let Some(name) = id.strip_prefix("active:") {
                let val = if ok { Some(data["videoActive"].as_bool().unwrap_or(false)) } else { None };
                if st.active.get(name) != Some(&val) {
                    st.active.insert(name.to_string(), val);
                    ctx.request_repaint();
                }
            } else if id == "preview" {
                // Outside Studio Mode this is an error: no Preview, nothing to follow.
                let name = if ok { data["currentPreviewSceneName"].as_str().or(data["sceneName"].as_str()).map(String::from) } else { None };
                let studio = Some(ok);
                let changed = st.preview != name;
                if st.studio_mode != studio || changed {
                    st.studio_mode = studio;
                    st.preview = name.clone();
                    if name.is_none() {
                        st.preview_items.clear();
                    }
                    ctx.request_repaint();
                }
                if let Some(scene) = name {
                    if changed || (walk_pending == 0 && Instant::now() >= next_walk) {
                        // Walk the Preview scene (again).
                        drop(st);
                        walk_gen += 1;
                        walk_found.clear();
                        walk_seen = vec![scene.clone()];
                        walk_pending = 1;
                        next_walk = Instant::now() + Duration::from_secs(1);
                        request(&mut ws, "GetSceneItemList", &format!("items:{walk_gen}:{scene}"), json!({"sceneName": scene}))?;
                        continue;
                    }
                }
            } else if let Some(rest) = id.strip_prefix("items:") {
                let mut parts = rest.splitn(2, ':');
                let gen: u64 = parts.next().and_then(|g| g.parse().ok()).unwrap_or(0);
                if gen != walk_gen || walk_pending == 0 {
                    continue;
                }
                walk_pending -= 1;
                let mut more: Vec<(String, bool)> = Vec::new();
                if ok {
                    for item in data["sceneItems"].as_array().into_iter().flatten() {
                        if !item["sceneItemEnabled"].as_bool().unwrap_or(true) {
                            continue;
                        }
                        let Some(name) = item["sourceName"].as_str() else { continue };
                        if !walk_found.iter().any(|n| n == name) {
                            walk_found.push(name.to_string());
                        }
                        let group = item["isGroup"].as_bool().unwrap_or(false);
                        let scene = item["sourceType"].as_str() == Some("OBS_SOURCE_TYPE_SCENE");
                        if (group || scene) && !walk_seen.iter().any(|n| n == name) && walk_seen.len() < 64 {
                            walk_seen.push(name.to_string());
                            more.push((name.to_string(), group));
                        }
                    }
                }
                if walk_pending == 0 && more.is_empty() {
                    if st.preview_items != walk_found {
                        st.preview_items = walk_found.clone();
                        ctx.request_repaint();
                    }
                    continue;
                }
                drop(st);
                for (name, group) in more {
                    walk_pending += 1;
                    let kind = if group { "GetGroupSceneItemList" } else { "GetSceneItemList" };
                    request(&mut ws, kind, &format!("items:{walk_gen}:{name}"), json!({"sceneName": name}))?;
                }
                continue;
            } else if id == "program" && ok {
                let name = data["currentProgramSceneName"].as_str().or(data["sceneName"].as_str()).map(String::from);
                if st.program != name {
                    st.program = name;
                    ctx.request_repaint();
                }
            } else if id == "inputs" && ok {
                let mut v: Vec<String> = data["inputs"].as_array().into_iter().flatten().filter_map(|i| i["inputName"].as_str().map(String::from)).collect();
                v.sort_by_key(|s| s.to_lowercase());
                st.sources = v;
            } else if id == "scenes" && ok {
                // OBS lists scenes bottom-up; show them top-down like OBS does.
                let mut v: Vec<String> = data["scenes"].as_array().into_iter().flatten().filter_map(|i| i["sceneName"].as_str().map(String::from)).collect();
                v.reverse();
                st.scenes = v;
            }
        }
        if last_heard.elapsed() > SILENCE_LIMIT {
            return Err("OBS stopped answering".into());
        }
        // Writes are sent at once; the read timeout above paces the loop.
        let _ = ws.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// The example in the obs-websocket 5 protocol description.
    #[test]
    fn auth_matches_protocol_example() {
        assert_eq!(
            auth_string("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="),
            "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="
        );
    }

    /// A pretend OBS: checks the password, answers GetSourceActive from a table that the test
    /// changes, and lists sources and scenes.
    #[test]
    fn watches_sources_in_program() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let live = Arc::new(Mutex::new(HashMap::from([("Cam A".to_string(), true), ("Cam B".to_string(), false)])));
        let live2 = live.clone();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            let (salt, challenge) = ("c2FsdA==", "Y2hhbGxlbmdl");
            ws.send(Message::Text(json!({"op": 0, "d": {"obsWebSocketVersion": "5.5.0", "rpcVersion": 1, "authentication": {"salt": salt, "challenge": challenge}}}).to_string())).unwrap();
            loop {
                let Ok(Message::Text(t)) = ws.read() else { return };
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["op"] == 1 {
                    if v["d"]["authentication"] != auth_string("pw", salt, challenge) {
                        let _ = ws.close(Some(tungstenite::protocol::CloseFrame { code: 4009.into(), reason: "auth".into() }));
                        return;
                    }
                    ws.send(Message::Text(json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}).to_string())).unwrap();
                } else if v["op"] == 6 {
                    let d = &v["d"];
                    let id = d["requestId"].clone();
                    let kind = d["requestType"].as_str().unwrap();
                    let reply = match kind {
                        "GetSourceActive" => match live2.lock().unwrap().get(d["requestData"]["sourceName"].as_str().unwrap()) {
                            Some(a) => json!({"requestType": kind, "requestId": id, "requestStatus": {"result": true, "code": 100}, "responseData": {"videoActive": a, "videoShowing": a}}),
                            None => json!({"requestType": kind, "requestId": id, "requestStatus": {"result": false, "code": 600}}),
                        },
                        "GetInputList" => json!({"requestType": kind, "requestId": id, "requestStatus": {"result": true, "code": 100}, "responseData": {"inputs": [{"inputName": "Cam B"}, {"inputName": "Cam A"}]}}),
                        "GetCurrentProgramScene" => json!({"requestType": kind, "requestId": id, "requestStatus": {"result": true, "code": 100}, "responseData": {"currentProgramSceneName": "Main", "sceneName": "Main"}}),
                        _ => json!({"requestType": kind, "requestId": id, "requestStatus": {"result": true, "code": 100}, "responseData": {"scenes": [{"sceneName": "Wide"}, {"sceneName": "Main"}]}}),
                    };
                    if ws.send(Message::Text(json!({"op": 7, "d": reply}).to_string())).is_err() {
                        return;
                    }
                }
            }
        });
        let ctx = eframe::egui::Context::default();
        let obs = Obs::start(&ctx);
        obs.configure(ObsSettings { enabled: true, host: "127.0.0.1".into(), port, password: "pw".into(), names: vec!["Cam A".into(), "Cam B".into(), "Missing".into()], follow_preview: false });
        let wait = |ok: &dyn Fn() -> bool| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(5) {
                if ok() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        assert!(wait(&|| obs.is_live("Cam A")), "status: {}", obs.state.lock().unwrap().status);
        assert!(!obs.is_live("Cam B"));
        assert!(wait(&|| obs.state.lock().unwrap().active.get("Missing") == Some(&None)));
        assert!(wait(&|| obs.state.lock().unwrap().scenes == vec!["Main".to_string(), "Wide".to_string()]));
        // A scene link: the Program scene is live (OBS doesn't call the scene itself active).
        assert!(wait(&|| obs.is_live("Main")));
        assert!(!obs.is_live("Wide"));
        assert_eq!(obs.state.lock().unwrap().sources, vec!["Cam A".to_string(), "Cam B".to_string()]);
        // Program switches to Cam B.
        {
            let mut l = live.lock().unwrap();
            l.insert("Cam A".into(), false);
            l.insert("Cam B".into(), true);
        }
        assert!(wait(&|| obs.is_live("Cam B") && !obs.is_live("Cam A")));
    }

    /// Against the OBS on this computer (PTZ_OBS_LIVE=1): connect with OBS's own settings, list
    /// scenes and sources and which are in Program. Read-only.
    #[test]
    #[ignore]
    fn live_local_obs() {
        if std::env::var_os("PTZ_OBS_LIVE").is_none() {
            return;
        }
        let (port, password) = local_obs_settings().expect("no OBS settings on this computer");
        let ctx = eframe::egui::Context::default();
        let obs = Obs::start(&ctx);
        let base = ObsSettings { enabled: true, host: "127.0.0.1".into(), port, password, names: vec![], follow_preview: true };
        obs.configure(base.clone());
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(8) && obs.state.lock().unwrap().scenes.is_empty() {
            std::thread::sleep(Duration::from_millis(50));
        }
        let st = obs.state.lock().unwrap().clone();
        println!("status: {}", st.status);
        println!("scenes: {:?}", st.scenes);
        println!("sources: {:?}", st.sources);
        let mut names = st.scenes.clone();
        names.extend(st.sources.clone());
        obs.configure(ObsSettings { names: names.clone(), ..base });
        std::thread::sleep(Duration::from_millis(1500));
        let st = obs.state.lock().unwrap().clone();
        let live: Vec<&String> = names.iter().filter(|n| st.live(n)).collect();
        println!("program scene: {:?}", st.program);
        println!("studio mode: {:?}  preview: {:?}  items in preview: {:?}", st.studio_mode, st.preview, st.preview_items);
        println!("in Program now: {live:?}");
        assert!(st.connected);
    }

    /// "Camera selection follows Preview; nothing may break outside Studio Mode": outside Studio
    /// Mode GetCurrentPreviewScene is an error -> no Preview, nothing in it. In Studio Mode the
    /// Preview scene is walked into nested scenes and groups; switched-off items don't count.
    #[test]
    fn preview_only_in_studio_mode_with_nested_items() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let preview: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let p2 = preview.clone();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            ws.send(Message::Text(json!({"op": 0, "d": {"obsWebSocketVersion": "5.5.0", "rpcVersion": 1}}).to_string())).unwrap();
            let ok = |kind: &str, id: &Value, data: Value| json!({"op": 7, "d": {"requestType": kind, "requestId": id, "requestStatus": {"result": true, "code": 100}, "responseData": data}});
            let item = |name: &str, on: bool, kind: &str, group: bool| json!({"sourceName": name, "sceneItemEnabled": on, "sourceType": kind, "isGroup": group});
            loop {
                let Ok(Message::Text(t)) = ws.read() else { return };
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["op"] == 1 {
                    ws.send(Message::Text(json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}).to_string())).unwrap();
                    continue;
                }
                let d = &v["d"];
                let id = &d["requestId"];
                let kind = d["requestType"].as_str().unwrap();
                let scene = d["requestData"]["sceneName"].as_str().unwrap_or("");
                let reply = match kind {
                    "GetCurrentPreviewScene" => match p2.lock().unwrap().clone() {
                        Some(n) => ok(kind, id, json!({"currentPreviewSceneName": n})),
                        None => json!({"op": 7, "d": {"requestType": kind, "requestId": id, "requestStatus": {"result": false, "code": 506, "comment": "Studio mode is not active."}}}),
                    },
                    "GetSceneItemList" if scene == "Wide" => ok(kind, id, json!({"sceneItems": [
                        item("Cam A", true, "OBS_SOURCE_TYPE_INPUT", false),
                        item("Nested", true, "OBS_SOURCE_TYPE_SCENE", false),
                        item("Cam C", false, "OBS_SOURCE_TYPE_INPUT", false),
                    ]})),
                    "GetSceneItemList" if scene == "Nested" => ok(kind, id, json!({"sceneItems": [item("Grp", true, "OBS_SOURCE_TYPE_SCENE", true), item("Wide", true, "OBS_SOURCE_TYPE_SCENE", false)]})),
                    "GetGroupSceneItemList" => ok(kind, id, json!({"sceneItems": [item("Cam B", true, "OBS_SOURCE_TYPE_INPUT", false)]})),
                    "GetSceneItemList" => ok(kind, id, json!({"sceneItems": []})),
                    "GetSourceActive" => ok(kind, id, json!({"videoActive": false, "videoShowing": false})),
                    "GetCurrentProgramScene" => ok(kind, id, json!({"currentProgramSceneName": "Program"})),
                    "GetInputList" => ok(kind, id, json!({"inputs": []})),
                    _ => ok(kind, id, json!({"scenes": []})),
                };
                if ws.send(Message::Text(reply.to_string())).is_err() {
                    return;
                }
            }
        });
        let ctx = eframe::egui::Context::default();
        let obs = Obs::start(&ctx);
        obs.configure(ObsSettings { enabled: true, host: "127.0.0.1".into(), port, password: String::new(), names: vec!["Cam A".into()], follow_preview: true });
        let wait = |ok: &dyn Fn(&ObsState) -> bool| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(5) {
                if ok(&obs.state.lock().unwrap()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        // Not in Studio Mode: no Preview, still connected, nothing counts as in Preview.
        assert!(wait(&|s| s.connected && s.studio_mode == Some(false)));
        std::thread::sleep(Duration::from_millis(500));
        {
            let s = obs.state.lock().unwrap();
            assert!(s.connected && s.preview.is_none() && !s.in_preview("Cam A") && !s.in_preview("Wide"));
        }
        // Studio Mode on with "Wide" in Preview (a scene that nests a scene with a group, and
        // nests itself back, which must not loop).
        *preview.lock().unwrap() = Some("Wide".into());
        assert!(wait(&|s| s.in_preview("Cam B")), "{:?}", obs.state.lock().unwrap().preview_items);
        {
            let s = obs.state.lock().unwrap();
            assert!(s.in_preview("Wide") && s.in_preview("Cam A") && s.in_preview("Nested"));
            assert!(!s.in_preview("Cam C"), "a switched-off item counted");
        }
        // Studio Mode off again: back to no Preview, still connected.
        *preview.lock().unwrap() = None;
        assert!(wait(&|s| s.studio_mode == Some(false) && !s.in_preview("Cam B") && s.connected));
    }
    #[test]
    fn wrong_password_is_reported() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            ws.send(Message::Text(json!({"op": 0, "d": {"obsWebSocketVersion": "5.5.0", "rpcVersion": 1, "authentication": {"salt": "a", "challenge": "b"}}}).to_string())).unwrap();
            let _ = ws.read();
            let _ = ws.close(Some(tungstenite::protocol::CloseFrame { code: 4009.into(), reason: "Authentication failed.".into() }));
            let _ = ws.flush();
            std::thread::sleep(Duration::from_millis(500));
        });
        let ctx = eframe::egui::Context::default();
        let obs = Obs::start(&ctx);
        obs.configure(ObsSettings { enabled: true, host: "127.0.0.1".into(), port, password: "nope".into(), names: vec![], follow_preview: false });
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) && !obs.state.lock().unwrap().status.contains("password") {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(obs.state.lock().unwrap().status.contains("Wrong OBS password"), "{}", obs.state.lock().unwrap().status);
    }
}
