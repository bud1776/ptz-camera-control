# PTZ Camera Control

A fast Windows, Mac (Apple Silicon) and Linux controller for PTZOptics (and other VISCA-over-IP) PTZ cameras, written in Rust.
It does everything the PTZOptics Control App 1.4.1 does, with the camera's settings kept in sync
live and a long list of fixes and additions.

Not affiliated with or endorsed by PTZOptics. "PTZOptics" is used only to say which cameras and
app this works with.

## Download

From the [Releases](../../releases) page:

- **Windows:** `ptz-control-<version>-windows-x64.exe` – just run it (or the `.zip`, the same
  program plus README and license). Windows may say the program isn't signed: More info > Run
  anyway. Settings: `%APPDATA%\PTZ Control Rust\config.json`.
- **Mac (Apple Silicon, macOS 11 or later):** `ptz-control-<version>-macos-apple-silicon.zip` –
  unzip and drag **PTZ Camera Control** to Applications. It isn't signed by Apple, so the first
  time right-click it > Open > Open (or System Settings > Privacy & Security > Open Anyway), and
  allow it to find devices on your local network when asked. Settings:
  `~/Library/Application Support/PTZ Control Rust/config.json`. On the Mac, keyboard shortcuts
  work while the window is in front (Cmd counts as Ctrl).
- **Linux (x86_64):** `ptz-control-<version>-linux-amd64.deb` for Debian, Ubuntu, Mint and
  similar (open it with your software installer, then find PTZ Camera Control in your app menu),
  or `ptz-control-<version>-linux-x86_64.AppImage` for any distribution (make it executable and
  run it). Works on X11 and Wayland. Settings: `~/.config/PTZ Control Rust/config.json`.
  Keyboard shortcuts work while the window is in front.

Set up your cameras in **Settings > Camera Setup** (name and IP address; VISCA over TCP port 5678).

## Features

- **Live sync** – every camera keeps its own connection; pan/tilt, zoom, focus, auto focus,
  exposure, white balance and image settings are read back from the camera all the time, so
  switching cameras is instant and the window always shows what the camera really has.
- **Pan/tilt, zoom and focus** with speed settings that are remembered, plus a **Step** speed
  (each click moves the smallest amount). Right mouse button = move at the right-click speed (set in App Settings), Shift + click =
  one step, mouse wheel over zoom/focus = steps.
- **One auto focus button** that shows the camera's real state; "Zoom turns AF on" option.
- **Presets 1–9** with picture thumbnails: one **SET** button (red frame while active), type the
  name right in the preset, Enter saves, Esc cancels. Presets remember focus (and optionally
  exposure), and the app moves to them at the **Preset speed for pan/tilt and zoom** on every
  camera and firmware.
- **White balance by number** (colour temperature 2500–8000 K, or red/blue gain).
- **OSD menu** arrow pad with Enter, Back and Menu.
- **Keyboard shortcuts** for every camera, preset, move, zoom, focus and auto focus; only while
  the window is active, or in any program.
- **OBS link** (OBS 28+ WebSocket): a camera whose OBS source or scene is in Program can't be
  moved (red "LIVE" on its button), and camera selection can follow OBS's Preview in Studio Mode.
- Fully scalable window that works across monitors with different scaling; compact and
  advanced views.

See [MECHANICS.md](MECHANICS.md) for every camera command used and the behaviour measured on
real PT30X-SDI G2 and PT20X-ZCAM cameras.

## Building from source

Needs [Rust](https://rustup.rs) (stable). On Windows:

```
cargo build --release
```

The program is `target\release\ptz-control.exe`. `cargo test --release` runs the tests (they
use simulated cameras and a simulated OBS; tests marked "ignored" talk to real hardware).

With the GNU (MinGW) Rust toolchain you may need binutils' `dlltool`; point Cargo at it in a
local `.cargo/config.toml`:

```toml
[target.x86_64-pc-windows-gnu]
rustflags = ["-C", "dlltool=C:/path/to/dlltool.exe"]
```

On an Apple Silicon Mac, `bash packaging/macos/bundle.sh` builds `dist/PTZ Camera Control.app` and
its zip. On x86_64 Linux, `bash packaging/linux/build.sh` builds the .deb and AppImage. GitHub
builds both on its own Mac and Linux machines and attaches them to every release
(`.github/workflows/macos.yml`, `.github/workflows/linux.yml`).

`ptz-control.exe --screenshot out.png` draws the window once, saves a picture and exits
(used for automated checks; no network).

## License

Public domain ([The Unlicense](LICENSE)): use, copy, change, sell or share it for any purpose,
with or without credit. No warranty.
