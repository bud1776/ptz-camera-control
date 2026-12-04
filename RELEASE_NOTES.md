# PTZ Camera Control 2.0.0

First release of the Rust rewrite of the PTZOptics Control App (1.4.1) for Windows.

**Download:** `ptz-control-2.0.0-windows-x64.exe` below and run it (nothing to install), or the
`.zip` (the same program with the README and license). Then add your cameras in
Settings > Camera Setup. Windows may warn that the program isn't signed: More info > Run anyway.

## Highlights

- Camera settings stay in sync with the camera all the time, for every camera at once;
  switching cameras is instant.
- Speeds are remembered; a Step speed moves the smallest amount per click (right-click = speed 1,
  Shift + click = one step, mouse wheel over zoom/focus = steps).
- One auto focus button showing the real state, with an option to turn AF on when zooming.
- Presets: one SET button, names typed in place, saved focus and optional exposure; presets move
  at your Preset speed for pan/tilt and zoom on every camera and firmware.
- White balance by colour temperature (2500–8000 K) or red/blue gain.
- OSD menu arrow pad.
- Keyboard shortcuts for cameras, presets, moves, zoom, focus and AF (window-only or any program).
- OBS link: cameras live in OBS's Program can't be moved (red LIVE indicator); camera selection
  can follow OBS's Preview in Studio Mode.
- Scales to any window size and across monitors with different scaling.

## Fixes compared with the original app

- Lock focus / exposure no longer lag or show wrong values; answers are never mixed up.
- Camera state isn't lost when switching cameras.
- Brightness uses the correct "direct" command.
- Commands are sent one at a time and retried when the camera is busy, so slower cameras
  (PT20X-ZCAM) don't drop presets or moves.

Tested with PT30X-SDI G2 (firmware 6.3.18 and 6.3.32) and PT20X-ZCAM (7.2.82) cameras and
OBS 33 (obs-websocket 5.7).

Public domain (The Unlicense): free to use, copy, change and share for any purpose.
