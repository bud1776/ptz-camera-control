# PTZ Camera Control 2.2.0

Now for **Windows, Mac (Apple Silicon) and Linux**.

## Downloads

- **Windows:** `ptz-control-2.2.0-windows-x64.exe` – just run it (or the `.zip`: the same program
  with the README and license). Windows may say the program isn't signed: More info > Run anyway.
- **Mac (Apple Silicon, macOS 11 or later):** `ptz-control-2.2.0-macos-apple-silicon.zip` – unzip
  and drag PTZ Camera Control to Applications. It isn't signed by Apple: the first time,
  right-click it > Open > Open (or System Settings > Privacy & Security > Open Anyway), and allow
  it to find devices on your local network.
- **Linux (x86_64):** `ptz-control-2.2.0-linux-amd64.deb` for Debian, Ubuntu, Mint and similar
  (open it with your software installer), or `ptz-control-2.2.0-linux-x86_64.AppImage` for any
  distribution (make it executable and run it). X11 and Wayland.

The Mac and Linux files are built by GitHub a few minutes after this release appears.

## New

- Mac and Linux versions. On Mac and Linux, keyboard shortcuts work while the window is in front
  (on the Mac, Cmd counts as Ctrl); settings live in the usual place for each system
  (Help > About shows where), and "Fill in from this computer's OBS" finds OBS's settings there.
- Help > About shows the version.

Settings, cameras and presets from earlier versions carry over on Windows.

Tested with PT30X-SDI G2 (firmware 6.3.18 and 6.3.32) and PT20X-ZCAM (7.2.82) cameras and
OBS 33 (obs-websocket 5.7) on Windows. The Mac and Linux versions are new and haven't been tried
with cameras yet.

Public domain (The Unlicense): free to use, copy, change and share for any purpose.
