//! A simple refreshing still picture from the selected camera's `/snapshot.jpg`.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Default)]
pub struct Shared {
    pub address: Option<String>,
    pub enabled: bool,
    pub frame: Option<(usize, usize, Vec<u8>)>,
    pub seq: u64,
    pub error: Option<String>,
}

pub struct Preview {
    pub shared: Arc<Mutex<Shared>>,
}

impl Preview {
    pub fn start() -> Preview {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let s2 = shared.clone();
        let _ = thread::Builder::new().name("preview".into()).spawn(move || run(s2));
        Preview { shared }
    }

    pub fn configure(&self, address: Option<String>, enabled: bool) {
        let mut s = self.shared.lock().unwrap();
        if s.address != address {
            s.frame = None;
            s.error = None;
        }
        s.address = address;
        s.enabled = enabled;
    }
}

fn run(shared: Arc<Mutex<Shared>>) {
    loop {
        let (addr, enabled) = {
            let s = shared.lock().unwrap();
            (s.address.clone(), s.enabled)
        };
        match (addr, enabled) {
            (Some(a), true) if !a.trim().is_empty() => {
                let result = fetch(&a).and_then(|bytes| {
                    image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                        .map_err(|e| format!("picture error: {e}"))
                });
                let mut s = shared.lock().unwrap();
                if s.address.as_deref() == Some(a.as_str()) {
                    match result {
                        Ok(img) => {
                            let rgba = img.to_rgba8();
                            let (w, h) = rgba.dimensions();
                            s.frame = Some((w as usize, h as usize, rgba.into_raw()));
                            s.seq += 1;
                            s.error = None;
                        }
                        Err(e) => s.error = Some(e),
                    }
                }
                drop(s);
                thread::sleep(Duration::from_millis(400));
            }
            _ => thread::sleep(Duration::from_millis(300)),
        }
    }
}

/// Bumped whenever a preset thumbnail file is written, so the window reloads it.
pub static THUMB_VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Grab the camera's picture in the background and keep a small copy for a preset button.
pub fn save_thumbnail(address: String, path: std::path::PathBuf) {
    let _ = thread::Builder::new().name("thumbnail".into()).spawn(move || {
        let Ok(bytes) = fetch(&address) else { return };
        let Ok(img) = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) else { return };
        let small = img.thumbnail(256, 144);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if small.save_with_format(&path, image::ImageFormat::Png).is_ok() {
            THUMB_VERSION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
}

/// The camera's current still picture (`/snapshot.jpg`), decoded.
pub fn snapshot(address: &str) -> Result<image::DynamicImage, String> {
    let bytes = fetch(address)?;
    image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).map_err(|e| format!("picture error: {e}"))
}

fn fetch(address: &str) -> Result<Vec<u8>, String> {
    let host = address.trim().split(':').next().unwrap_or("").to_string();
    let sock = format!("{host}:80")
        .to_socket_addrs()
        .map_err(|_| "bad address".to_string())?
        .next()
        .ok_or("bad address")?;
    let mut s = TcpStream::connect_timeout(&sock, Duration::from_secs(2)).map_err(|_| "no picture".to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let req = format!("GET /snapshot.jpg HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|_| "no picture".to_string())?;
    let mut data = Vec::new();
    s.read_to_end(&mut data).map_err(|_| "no picture".to_string())?;
    let split = data.windows(4).position(|w| w == b"\r\n\r\n").ok_or("bad reply")?;
    let head = String::from_utf8_lossy(&data[..split]).to_string();
    if !head.starts_with("HTTP/1.") || !head.split_whitespace().nth(1).map_or(false, |c| c == "200") {
        return Err("camera refused the picture".into());
    }
    Ok(data[split + 4..].to_vec())
}
