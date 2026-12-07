# PTZ Camera Control 2.1.0

**Download:** `ptz-control-2.1.0-windows-x64.exe` below and run it (nothing to install), or the
`.zip` (the same program with the README and license). Your settings, cameras and presets from
2.0.0 carry over. Windows may warn that the program isn't signed: More info > Run anyway.

## New

- **Click-to-frame:** a button next to the picture button opens a wide picture of the selected
  camera in its own window. Zoom the camera all the way out and centre it, click Set, then drag
  a box on the picture: the camera pans, tilts and zooms to show it, with auto focus on (a click
  re-centres). A white box shows where the camera points now. Calibrate (about half a minute)
  makes boxes land more accurately; Reset forgets it; "Lens" sets the camera's full zoom.
- **OBS:** double-click a live camera's name to allow moving it anyway (its button flashes until
  any camera name is clicked). Camera selection can follow OBS's Preview in Studio Mode.
- **Right-click speeds** for pan/tilt, zoom and focus, each set in App Settings.
- **Help > Instructions & Tips** explains every part of the app.

## Better

- Presets: auto focus stays on during the move, and the preset's saved focus is set the moment
  the camera arrives (no pause, and a short, quick focus adjustment).
- Saving a preset always keeps the current focus, also with auto focus on.
- Home switches auto focus on before moving.
- Held moves stop the camera they started, even after switching cameras with a shortcut.
- Zooming no longer stops by itself while the button is held.
- Keyboard shortcuts work reliably, also after a button has the keyboard focus.
- The click-to-frame window moves between monitors with different scaling as smoothly as the
  main window, and its selection box follows the mouse without lag.
- The Window menu was removed (the picture button does the same).

Tested with PT30X-SDI G2 (firmware 6.3.18 and 6.3.32) and PT20X-ZCAM (7.2.82) cameras and
OBS 33 (obs-websocket 5.7).

Public domain (The Unlicense): free to use, copy, change and share for any purpose.
