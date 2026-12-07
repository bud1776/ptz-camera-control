# PTZ camera control – mechanics sheet

Everything here was read from the original `PTZOptics.exe` (Qt 5 app, v1.4.1) with the
decompiler, unless marked **estimated** or **changed (requested)**. Addresses are in the
original program.

## Transport

| Rule | Value | Source |
|---|---|---|
| Protocol | VISCA over TCP | `0x140038110` (QTcpSocket connectToHost) |
| Port | 5678 (0x162e) | `0x140038110` |
| Camera address byte | 0x81 (replies start 0x90) | every builder, e.g. `0x140037d60` |
| Original poll timer | 500 ms, one inquiry per tick, ~12-step cycle | `0x1400394b0`, `0x14003a230` |
| Snapshot picture | `http://<ip>/snapshot.jpg` | `0x140038550` |
| Device info | `http://<ip>/cgi-bin/param.cgi?get_device_conf` | `0x1400394b0` |

### Original sync bugs (why settings looked wrong / slow)
* Replies are matched to "the last inquiry type sent" (`0x140037880`, field `+0xd0`). Any packet
  not starting `90 6x` – including command ACK `90 4y FF` and completion `90 5y FF` – is parsed
  as the inquiry answer, so pressing a button while an inquiry is pending corrupts that value.
* The packet buffer is one global shared by every camera (`0x1400df004` / `0x1400e02b0`).
* One inquiry per 500 ms means a full refresh takes ~6 s.
* On disconnect the queue is cleared (`0x140039670`), so every camera switch starts from zero.
* "Bright" combo sends `81 01 04 0D 00 00 0p 0q FF` (`0x140037ef0`), which is the up/down
  opcode, not Bright Direct (`4D`). **Changed:** this app sends `4D`.

### New sync design (this app)
* Every configured camera keeps its own connection and state all the time; switching is instant.
* Exactly one inquiry outstanding at a time; each reply is checked against the expected
  length and `90 50` header. 3-byte packets (`90 4y FF` ACK, `90 5y FF` completion) are never
  taken as inquiry data. `90 6y ..` error = that inquiry is unsupported (skipped after 3).
* Selected camera: position/zoom/focus/AF refreshed about every 0.3 s, all other settings
  about every 1.5 s. Background cameras: one inquiry every 150 ms. **estimated timings**
* After any change the app re-asks that value at once and ignores answers to questions asked
  before the change.

## Commands (all end `FF`)

| Action | Bytes | Source |
|---|---|---|
| Pan/tilt drive | `81 01 06 01 VV WW XX YY` XX: 01 left 02 right 03 stop; YY: 01 up 02 down 03 stop | `0x140037c20`..`0x14003abe0` |
| Pan speed | 1–24 (0x18), default 5 | `0x140037100` |
| Tilt speed | 1–20 (0x14), default 5 | `0x140037100` |
| Home | `81 01 06 04` | `0x1400391e0` |
| Zoom tele / wide / stop | `81 01 04 07 2p` / `3p` / `00`, p = speed 1–7 (default 5) | `0x14003acc0`, `0x14003ad10`, `0x14003ac80` |
| Focus far / near / stop | `81 01 04 08 2p` / `3p` / `00`, p = 1–7 (default 5) | `0x140038750`, `0x140038700`, `0x14003aba0` |
| Auto focus on / off | `81 01 04 38 02` / `03` | `0x140037ea0` |
| Focus lock on / off | `81 0A 04 68 02` / `03` | `0x14003a830` |
| Preset reset / set / recall | `81 01 04 3F 00/01/02 pp` | `0x1400380a0`, `0x14003a9b0`, `0x14003a470` |
| Preset recall speed | `81 01 06 01 pp`, pp = (speed mod 24) + 1 | `0x14003a650` |
| AE mode | `81 01 04 39 pp`: Auto 00, Manual 03, Shutter pri 0A, Iris pri 0B, Bright 0D | `0x14003a5e0`, `0x140001070` |
| Shutter direct | `81 01 04 4A 00 00 0p 0q`, value = list index + 1 | `0x140037fd0` |
| Iris direct | `81 01 04 4B 00 00 0p 0q`, value = list index | `0x140037f60` |
| Bright direct | `81 01 04 4D 00 00 0p 0q` (changed from original `0D`) | `0x140037ef0` |
| Shutter up/down/reset | `81 01 04 0A 02/03/00` | `0x14003a5a0` |
| Iris up/down/reset | `81 01 04 0B 02/03/00` | `0x14003a560` |
| Bright up/down/reset | `81 01 04 0D 02/03/00` | `0x140039100`, `0x14003a4e0`, `0x14003a520` |
| White balance mode | `81 01 04 35 pp`: Auto 0, Indoor 1, Outdoor 2, OnePush 3, Manual 5 | `0x14003ab40`, `0x140001450` |
| One push trigger | `81 01 04 10 05` | `0x14003a970` |
| Image flip / mirror | `81 01 04 66 02/03` / `81 01 04 61 02/03` | `0x140039060`, `0x1400390b0` |
| Luminance / contrast / hue | `81 01 04 A1/A2/4F 00 00 0p 0q` | `0x14003a8d0`, `0x14003a6c0`, `0x14003a880` |
| OSD/PTZ menu | `81 01 04 3F 02 5F` (recall preset 95) | `0x14003a430`, called from `0x14000de30` |
| OSD enter / back | `81 01 06 06 05` / `81 01 06 06 04` (which is which: **estimated** from slot order `0x14000de10` / `0x14000ddf0`) | `0x14003a3f0`, `0x14003a3b0` |
| Motion sync on / off | `81 0A 11 13 02` / `03` | `0x14003a920` |
| Preset numbers | buttons 1–9 = camera presets 1–9 (F1–F9 hotkeys: key − 0x100002F) | `0x140008d60` |
| Ranges luminance/contrast/hue | 0–14 **estimated** (public PTZOptics VISCA list) | – |
| Pan/tilt absolute (used for steps) | `81 01 06 02 VV WW 0Y0Y0Y0Y 0Z0Z0Z0Z` | standard VISCA, same nibble format as `0x14003a710` |
| Zoom / focus direct (used for steps, presets) | `81 01 04 47 0p0q0r0s` / `81 01 04 48 0p0q0r0s` | standard VISCA, inquiries `0x140038f90`, `0x140038bd0` |

## Inquiries

`81 09 04 47` zoom, `48` focus, `38` AF mode, `39` AE mode, `4A` shutter, `4B` iris, `4D` bright,
`4F` hue, `A1` luminance, `A2` contrast, `35` WB, `81 09 06 12` pan/tilt
(`0x140038f90`..`0x1400389f0`, all queue + send). Added: `66` flip, `61` mirror, `68` focus
lock (**estimated** – if the camera answers with an error it is simply not asked again).

## Lists

* Shutter: 1/30, 1/60, 1/90, 1/100, 1/125, 1/180, 1/250, 1/350, 1/500, 1/725, 1/1000,
  1/1500, 1/2000, 1/3000, 1/4000, 1/6000, 1/10000 (`0x140001280`)
* Iris: Close, F11.0, F9.6, F8.0, F6.8, F5.6, F4.8, F4.0, F3.4, F2.8, F2.4, F2.0, F1.8 (`0x140001110`)
* Bright: 0–23 **estimated** (list not found as text).

## Settings file
Original: `ptzoptics-controller/settings.ini` with per-camera `pan_speed`, `tilt_speed`,
`zoom_speed`, `focus_speed` (default 5, `0x140032640`), `pantilt_lock`, preset titles
`custompresettitle`, exposure per preset `_shutterspeed`, `_iris`, `_brightness`, `_wbmode`.
**Changed (requested):** speeds are global and saved the moment they change, so they stay after
a restart. Stored in `%APPDATA%\PTZ Control Rust\config.json`.

## Measured on the person's PT30X-SDI G2 cameras (172.16.166.55 / .56)
* Answers come strictly in the order messages were sent; commands get `90 4y FF` then `90 5y FF`.
  The app now keeps one in-order list of everything sent and matches each first answer to it.
* Focus lock (`81 0A 04 68 02` lock / `03` unlock, same as the web page's "AutoFocus: Lock/Unlock"):
  - locked: true manual focus. Zoom works and never refocuses (focus stayed 808 while zoom
    went 14618 → 15179); focus near/far and focus-direct work; `38 02` (AF on) is ignored.
  - unlocked + AF off (`38 03`): AF reads 03, but every zoom refocuses by itself
    (focus 0x325 → 0x480 on zoom-in).
  - unlocked + AF on: normal auto focus.
  So the app's AF button sends: ON = `68 03` then `38 02`; OFF = `38 03` then `68 02`. It also
  locks a camera found in manual focus (on connect, or when AF goes off from elsewhere), and
  presets recall with AF off + lock. (An earlier reading that "unlock turns AF on" was wrong.)
* The focus-lock question `81 09 04 68` / `81 09 0A 04 68` gets a syntax error, so it isn't asked.
* Ranges confirmed by the person: luminance/contrast/hue 0–14, brightness 0–17, colour temperature
  2500–8000 K; OSD Enter (`06 06 05`) and Back (`06 06 04`) work as labelled; 1-count steps move
  the camera visibly.
* Focus near (`81 01 04 08 3p`) lowers the focus number (0x262 → 0x246): Focus In step = −1.
* OSD arrows: one click sends pan/tilt drive at speed 1 plus stop (the camera reads these as
  menu moves while its menu is open; with the menu closed it is a tiny camera move).
* White balance by number: mode `81 01 04 35 20` = colour temperature, value
  `81 01 04 20 0p 0q` 0x00–0x37 (camera clamps above 0x37), read back with `81 09 04 20` as
  `90 50 pq FF`; shown as 2500–8000 K in 100 K steps (Kelvin mapping **estimated**, Sony scale).
  Manual mode (`35 05`) red/blue gain `81 01 04 43/44 00 00 0p 0q`, 0–255, read with `81 09 04 43/44`.

## Requested changes
## Measured on the PT20X-ZCAM (172.16.166.57, SOC v7.2.82, zoom-only)
* Never answers the pan/tilt question `81 09 06 12` (no reply at all). A question that gets no
  answer twice in a row is paused for 60 s, then re-checked with a 300 ms wait (and re-checked at
  once when a Step click needs it). Only the reading is paused: pan/tilt movement commands are
  always sent. All of this is learned per connection, so every camera slot behaves the same.
* Rejects a command (`90 60 02 FF`) that arrives before the previous command was accepted, or
  while a question is still being answered (seen with "unlock" + "AF on" sent together, and
  "AF off" sent during a question). So the app now carries one message at a time on every
  camera: each command waits for `90 4y FF`, questions wait for queued commands, and a rejected
  command is retried once after 80 ms.
* `focus lock` / `unlock` take 430–500 ms to be accepted; anything sent meanwhile is rejected
  (`90 61 41`). The app now waits up to 1.5 s for "accepted" and retries a busy rejection up to
  4 times, 150 ms apart (with the old 0.4 s wait the preset recall was sent too early and
  dropped: "recalls the focus but not the zoom").
* Its "done" (`90 5y FF`) arrives the moment a lens command is accepted, not when the move ends.
  A focus command during a zoom/preset move is rejected (`90 61 41`), the move continues.
* Preset recall: AF off + lock, recall, then nothing else is sent until the camera has arrived,
  judged from zoom and pan/tilt readings (changed, then unchanged for 600 ms; or no change for
  1.5 s = already there; 30 s cap). Then AF off + lock + saved focus (+ exposure). Live test on
  .57: zoom 13687 → 8533, saved focus 0x0300 applied, AF off; camera restored afterwards.
* Round 10 (closer to the original app and to VISCA practice: one command at a time, each after
  the previous one is accepted; few questions): 
  - Preset recall goes out at once (preset speed, a quick AF off first);
    measured on .57: recall sent 78 ms after the click, zoom moving at the first reading, arrived
    ~1.9 s. At arrival: AF off, focus lock (an unlocked camera re-focuses after the zoom, and
    unlocking re-focuses too), then the saved focus — reached 768 as stored.
  - The focus lock is tracked and only sent when it must change (it takes ~0.5 s and pauses a
    running zoom). With "Zoom turns AF on", AF off leaves the camera unlocked, so AF on before a
    zoom is one quick command (~85 ms); right after a preset (locked) the first zoom unlocks first.
  - Questions leave the camera idle at least as long as it took to answer (adaptive gap).
  - "Recall stored exposure settings with presets" setting.
  - Keyboard shortcuts (macros): every camera, preset, movement,
    zoom, focus and AF action; "only when this window is active" or "always"; held keys keep
    moving; defaults = the original app's F1–F9, W/A/S/D, Q/E (`0x140008d60`).
* Shortcut keys are read from Windows' keyboard state every 8 ms on a background thread (each
  press and release, any program in front; a tap shorter than that is caught by the "pressed
  since last read" bit). Report "the macros aren't doing anything": the low-level keyboard hook
  used before was installed but never called (measured: F2/W reached the window, the hook saw
  nothing). Also, "don't run while typing" checked whether any widget had the keyboard focus, so
  after Tab or an arrow key focused a button every shortcut was ignored; now only a focused text
  or number box blocks them. Measured after the fix: F2 = preset 2, W = up, also after Tab.
* Preset speed (`81 01 06 01 pp`, 1-24) is sent before every recall (requested). It used to be
  sent only when it changed, so a speed the camera rejected while busy, a camera restart or a
  change from the web page left the camera on another speed ("the speed sometimes doesn't take").
  Measured: all three cameras accept it at once (`90 4y` within 40 ms). Test
  `preset_speed_sent_before_every_recall`.
* A held movement (button or shortcut) remembers which camera it was sent to, and letting go
  stops that camera, even if another camera was selected meanwhile (report: selecting another
  camera with a shortcut while moving, then letting go, left the first camera moving).
* **Preset speed per camera firmware (measured).** Main camera (SOC v6.3.18): the speed sent
  before a recall is used. Side camera (SOC v6.3.32): the speed is stored with the preset when
  it's saved; the speed sent at recall is ignored (preset 4, 900 pan units: ~11.1 s at speed 1
  and at 24; a spare test preset saved at 24 took 1.35 s and saved at 1 took 37 s, whatever was
  sent at recall; the test preset was deleted). Fixed camera (PT20X-ZCAM): zoom only. On every
  camera the preset's zoom runs at one fixed speed (side camera: 21 -> 14102 in ~3.8 s at any
  preset speed). Motion Sync (`81 0A 11 13 02/03`) is accepted but changed neither (its
  question `81 09 0A 11 13` is a syntax error, so its earlier state is unknown; left Off after
  the test). Zoom-to-position with a speed (`81 01 7E 01 4A 0p ..`) is a syntax error on the
  fixed camera.
* **App-made preset moves** (App Settings "Presets move at the Preset speed, zoom included", on
  by default): once a preset's position is known, the app moves there itself: pan/tilt absolute
  at the preset speed (measured: 300 units in 0.8 s at 24, 1.3 s at 12, 5 s at 4, 12 s at 1)
  and the zoom driven at speed round(preset x 7 / 24) (zoom speed 7 ~5400 units/s, 4 ~3300,
  2 ~1800), read 2 of every 3 questions, stopped just before the target (rate x time to the
  next reading + 120 ms) and finished with an exact zoom-to-position. Then the saved focus and
  exposure as before. Positions are read when a preset is saved in this app (the preset speed
  is sent first, so newer firmware stores it too) or learned where the camera's own recall
  ends (only after a real move). Live, side camera preset 4 from 900 units away: 21.7 s at
  speed 3, 3.5 s at speed 24, zoom within 3 units; fixed camera: 3.4 s / 1.6 s, exact. Tests
  `app_made_preset_move_uses_speed_for_pan_tilt_and_zoom`, `preset_positions_are_learned_and_saved`.
  A preset re-saved from another controller isn't seen; turning the setting off uses the
  camera's own preset moves.
* **OBS link** (requested; Settings > OBS Link…, off until switched on): obs-websocket 5 (built
  into OBS 28+), `ws://host:4455`, password challenge base64(sha256(base64(sha256(password +
  salt)) + challenge)) (matches the protocol's published example; test). Every 200 ms:
  `GetCurrentProgramScene` and `GetSourceActive` for each linked name; every 5 s the input and
  scene lists for the link dropdowns. A camera is live when its linked source is `videoActive`
  (showing in Program, also nested; Studio Mode Preview doesn't count) or its linked scene is
  the Program scene (measured on the person's OBS 33.0.3 / obs-websocket 5.7.6:
  `GetSourceActive` says false for the Program scene itself; "Side Camera" scene and its
  "Side SDI" source both read live). While live, everything that moves the camera is dropped
  before it's sent (drives, steps, AF, presets, Home, OSD menu/arrows); stops, exposure and
  colour go through. Indicators: the camera's button turns red with "LIVE", the status bar says
  "LIVE in OBS – moving blocked" (flashes "not moved" when something was refused), and shows
  OBS's connection state; nothing is blocked while OBS can't be reached. "Fill in from this
  computer's OBS" reads port and password from OBS's `plugin_config/obs-websocket/config.json`.
  Nothing in OBS is changed. Tests `watches_sources_in_program`, `wrong_password_is_reported`,
  `auth_matches_protocol_example`, `only_movement_is_blocked`; live read-only test `live_local_obs`.
* **Preset focus (requested: "AF on before the move, then the preset's focus after")**: when a
  preset has a saved focus, AF goes on (unlocking first if locked) before the move, so the lens
  keeps focusing on the way; on arrival: AF off, the saved focus at once, then the lock and the
  focus once more. App-made moves count as arrived the moment zoom and pan/tilt read the target
  (no 0.6 s wait). Live on the fixed camera: unlock, AF on, recall; arrived 1.9 s; AF off and
  focus-direct ~80 ms later, lock, focus again; ended at the saved focus 768 with AF off.
* **Help > Instructions & Tips**: a scrolling window describing every part of the app.
* **Click-to-frame** (requested; button next to the picture button, opens its own window, per
  camera): "Set" takes the camera's `/snapshot.jpg` (1920x1080, ~0.4 s on all three cameras)
  and stores pan/tilt/zoom (`%APPDATA%\PTZ Control Rust\frames\camera<n>.jpg`, `frames` in
  config.json). Dragging a box: pan = ref + u x pan_span, tilt = ref + v x tilt_span (u, v =
  box centre from picture centre as fractions), zoom so the box fills the view (the side that
  fills first), AF on, pan/tilt at the Preset speed. A click only re-centres. The white box
  shows where the camera points now. "Reset" forgets it; "Lens: 30x" = full optical zoom.
  - Estimates before calibration: 60.7 x 34.1 deg view zoomed out, 14.4 units/deg, zoom curve
    ln(mag) = ln(30) x pos^1.6.
  - "Calibrate": pans ~1/5 picture, tilts ~1/5, zooms to +3000/+7000/+11000/+14000, a picture
    each time, back to the reference. Pictures are compared by their edges (square-root
    brightness, gradient, 3x3 blur, normalised) with correlation: plain brightness failed in the
    person's dark room (lit stage only). Shift: best correlation over +-45 %; zoom: best scale
    1-12x about the centre (zoom measured to be centred: fixed point within ~20 px of centre).
  - Zoom curve = measured points joined by straight lines in ln(mag), ending at the lens's
    full zoom: the side camera measured 1.39x @3000, 2.28-2.52x @7000, 4.3-4.6x @11000 (30x at
    16384), which no simple formula fits (a power law gave 9.6x at full zoom).
  - Live on the side camera (zoomed out reference, calibrated): pan span 901-907 units
    (estimate 874), tilt span -552 (estimate -491); boxes 25 % and 30 % of the picture landed
    within 2-3 % of the view in position and 2-11 % in zoom; a 10 % box (~10x) within ~15 % of
    that tight view. Camera put back each time. Tests `measures_shift_and_zoom_from_pictures`,
    `lens_curve_and_box_targets`; live `live_framing_calibration`.
* **Click-to-frame window across monitors** (report: "same problem the main window had: doesn't
  resize properly and gets stuck at the transition"): the pop-up gets the main window's cure.
  winpos::track_popup finds it (this app's visible window titled "Click-to-frame…"), subclasses
  it: WM_DPICHANGED -> apply Windows' suggested rectangle, not passed to the window library;
  WM_GETMINMAXINFO -> 480 x 340 at that monitor's scaling (the library's own minimum size was
  dropped, as for the main window). Its contents are drawn in one layer scaled by
  monitor scaling x the main window's size preference / the library's (stale) scale, with the
  clip rectangle set to the scaled window. Check run (PTZ_SAMPLE_FRAME + PTZ_TEST_POPUP_DPI):
  simulated move from the person's 200 % screen to 100 %: 2026 x 1391 -> 1013 x 695, content
  scale 1.00 -> 0.50, everything fits (captured). Test `pointer_lands_in_scaled_layer`: a press
  maps to the right point of the scaled layout.
* **Click-to-frame selection box** (report: stutters; the box starts further into the drag unless
  the mouse is held still first): the box now runs from the exact press position to the
  current / release position, read from the mouse button events themselves (before: the UI
  library's "drag started", decided only after the mouse had moved a few pixels, a frame or
  more later). A release within 4 px of the press is a click (re-centre). vsync is off: the
  pop-up is drawn with the main window, and with vsync every frame waited for two screen
  refreshes. While a box is drawn, redraws are capped at ~120/s. Check run with simulated mouse
  drags on the pop-up (PTZ_TEST_FRAME_LOG): a slow drag (0.5 s pause after the press) and a fast
  one (moving at once) both gave box 0.2988,0.4846 - 0.6006,0.8977. Idle CPU unchanged (18.8 %
  of one core without vsync, 20.8 % with).
* **Apple Silicon Mac app** (requested): the code compiles for `aarch64-apple-darwin` (checked
  here with `cargo check --tests`; linking needs Apple's SDK, so the app is built on a Mac).
  `packaging/macos/bundle.sh` makes `PTZ Camera Control.app` (Info.plist with the local-network
  permission text macOS 15 asks for, ad-hoc signed, macOS 11+) and
  `ptz-control-<ver>-macos-apple-silicon.zip`; `.github/workflows/macos.yml` runs it on GitHub's
  macos-14 (Apple Silicon) machines on every published release and attaches the zip. Mac
  differences: settings in `~/Library/Application Support/PTZ Control Rust/`; OBS's settings
  read from `~/Library/Application Support/obs-studio/`; keyboard shortcuts from the window's own
  key presses (window in front only; Cmd counts as Ctrl), saved as the same key codes as on
  Windows; the Windows-only window handling (monitor scaling messages) isn't used.
* **Linux .deb and AppImage** (requested): Linux builds turn on the window library's X11 and
  Wayland support (needed: it refused to compile for Linux without one); the code compiles for
  `x86_64-unknown-linux-gnu` (checked here with `cargo check --tests`; no Linux/WSL on this PC
  to link and package). `packaging/linux/build.sh` builds `ptz-control-<ver>-linux-amd64.deb`
  (cargo-deb, `[package.metadata.deb]` in Cargo.toml: program, menu entry, icon, README;
  depends on libgl1 and libxkbcommon0) and `ptz-control-<ver>-linux-x86_64.AppImage`
  (appimagetool). `.github/workflows/linux.yml` runs it on GitHub's ubuntu-22.04 machines on
  every published release and attaches both. Settings in `~/.config/PTZ Control Rust/`; OBS's
  settings read from `~/.config/obs-studio/`; keyboard shortcuts while the window is in front.
  App icon: `packaging/linux/ptz-control.png` (256 x 256, drawn for this).
* **Saving a preset always keeps a focus** (requested: also with AF on): the focus read after
  the save is stored whatever the AF state; if it doesn't arrive within 3 s (busy camera), the
  last focus reading is stored instead of none. Live with AF on, spare preset 60 (deleted after,
  AF and focus restored): fixed camera saved 1691 (shown 1693), side camera 1220 (shown 1220).
  Test `preset_save_always_keeps_a_focus`.
* **Home** (button and shortcut): auto focus on first when it isn't (unlocking if needed), then
  `81 01 06 04` (requested). Blocked like any move while live in OBS.
* **Right-click speeds** (App Settings, requested): pan/tilt 1-24 (tilt capped at 20), zoom 1-7,
  focus 1-7, each set separately; default 1 (the earlier fixed speed).
* The **Window** menu was removed (its "Preview picture" duplicated the picture button).
* **Unlocking a live camera** (requested): double-clicking a live camera's name lets it move
  while live. Its button then flashes bright/dark red (twice a second) with an "UNLOCKED" tag,
  and the status bar says "LIVE in OBS – UNLOCKED, moves go out" in orange. It locks again when
  any camera name is clicked (also the selected one), when the selection changes on its own
  (OBS Preview following, shortcut), or when the camera stops being live.
* **Camera selection follows OBS's Preview** (OBS Link window, off by default): every 200 ms
  `GetCurrentPreviewScene`. Outside Studio Mode OBS answers it with an error (code 506): that
  means "no Preview", the selection is left alone and blocking keeps working (test
  `preview_only_in_studio_mode_with_nested_items`, which also turns Studio Mode off and on).
  In Studio Mode the Preview scene is walked once a second and at once when it changes
  (`GetSceneItemList`, `GetGroupSceneItemList` for groups, into nested scenes, each scene
  once, switched-off items skipped). The camera in Preview = a camera linked to the Preview
  scene or to anything switched on inside it (the selected camera if several are, else the
  first). The app selects it only when that camera changes, so a camera picked by hand isn't
  undone while Preview stays the same. Live read-only check on the person's OBS (Studio Mode
  on): Preview "Side Camera" with "Side SDI" in it, Program "Main camera".
* Arrival of a preset move also counts a first reading that differs from where the camera was
  when the recall started (a camera that gets there before the first reading).
* While a movement button is held, readings pause (and 250 ms after release) so the drive goes
  out at once and isn't interrupted. Zoom with "Zoom turns AF on" sends AF on (unlocking first
  only when locked), then the zoom; measured on the PT30X-SDI G2 and PT20X-ZCAM, a zoom held
  2.5 s right after AF on (or unlock + AF on) never stalls.
* A pressed movement button (arrows, zoom, focus) stays held until the mouse button is really
  released (also checked against Windows' own mouse state). The UI library's own "held" state
  was lost when anything above the button changed while it was held, which sent the camera a
  stop mid-hold ("zoom occasionally stops"); test `held_button_survives_changes_around_it`.
* Same focus-lock behaviour as the PT30X: AF on is ignored while locked; it was found locked.
* An AF change the camera didn't take is re-sent once (within 3 s) instead of being read as
  "someone else switched AF off".
* Arrows: right mouse button = move at speed 1 while held; Shift + click = one Step.
* Zoom / focus buttons: same mouse rules (right button = speed 1 while held, Shift + click =
  one Step). Mouse wheel over the zoom pair: one notch = one Step (up = zoom in); over the
  focus pair: one notch = one Step (up = Focus In). Each can be switched off in App Settings.
* Window and scaling (Windows): the app handles WM_DPICHANGED itself and simply applies the
  rectangle Windows suggests (the window library's own handling kept the old logical size and
  nudged the window, which bounced it back, shrank it, or left it giant). The whole UI is drawn
  to fit the window: pixels per design point = min(window px / design size); resizing the window
  scales everything, the window keeps the layout's shape while resizing (WM_SIZING), and can't go
  below 60 % of 100 % at the monitor's scaling (WM_GETMINMAXINFO). No scroll areas. The layout
  height is measured each frame and the window follows it at the same scale (view switch,
  preview). The scale is remembered per monitor scaling in `ui_scale`. A backstop moves the
  window back if its title bar is on no screen. Tested: simulated WM_DPICHANGED 200 % → 100 %
  (window took the suggested half size, UI refitted), resize to 70 %, window thrown off-screen.

* **Zoom turns AF on** (App Settings, on by default): pressing Zoom In/Out first sends
  AF on (unlock + `38 02`) when AF isn't already on. Off: focus stays locked while zooming.
* Drop-down lists open when the mouse button goes down; letting go over an option picks it.
* **No lock-focus button.** The single AF button handles the lock: ON unlocks then turns AF on;
  OFF turns AF off then locks (see the measured behaviour above).
* **One AF button** showing ON/OFF from the camera's real state. Pressing focus in/out switches
  AF off first.
* **Step speed** (value 0 = "Step" on each speed slider): each click moves pan/tilt, zoom or focus
  by the step size (default 1 count = smallest) using an absolute move from a fresh position
  reading; repeated clicks add up from the last target. Step sizes are editable in settings.
* **Presets** store the focus position (and exposure when "store exposure" is ticked).
  Recall: see "Round 10" above (recall at once, saved focus + lock when the camera has arrived).
* **The person always wins over a pending recall.** Report: "after preset 2 I zoomed all the way
  out; a second after letting go AF turned off and focus went back to preset 2's". The app was
  still waiting to see the camera arrive (zoom unchanged for 600 ms) when the zoom started, and
  applied the saved focus when the zoom stopped. Now any move, zoom, focus, step, AF press, Home
  or OSD-menu command cancels the pending saved focus (saved exposure is applied at once); a
  picture setting changed meanwhile cancels the pending saved exposure. A recall also drops an
  earlier AF button re-send and waiting single-click steps. Test `zoom_right_after_recall_is_not_undone`
  (fails with the old code: saved focus sent after the zoom).

## Compared with VISCA practice
* Python `visca_over_ip` (github.com/misterhay/VISCA-IP-Controller, `camera.py`): Sony VISCA over
  IP (UDP 52381, 8-byte header with sequence number). Each command is sent alone and the call
  returns at the first `90 4y` (accepted) or `90 5y` (done); `90 6y` is an error, and a busy
  `41` is retried (its power command retries 4 times). Inquiries return the `90 50 ..` reply.
  This app does the same over the PTZOptics TCP port 5678 the original uses: one message at a
  time, next command after `90 4y`, busy `41` retried up to 4 times, 1.5 s wait for accepted.
* Its colour-temperature command (`04 43 00 20 pp`) is really the red-gain command; this app uses
  `04 20 0p 0q`, which the person verified on the camera.
* The original app never sends anything later on its own; this app's only delayed actions are
  the preset's saved focus/exposure at arrival, a single re-send of an AF press the camera didn't
  take, and single-click steps waiting for a reading — each now cancelled by anything newer the
  person does.
* **One Set button**; red frame around presets while active; clicking a preset turns it into a
  text box with the old name; Enter saves, Esc (anywhere) or Set again leaves set mode.
* **Always open in advanced view** setting; otherwise the last view is reopened.
* Preset buttons show a small picture grabbed from `/snapshot.jpg` when the preset is saved
  (the original also downloaded `snapshot_<n>.jpg`, `0x140039a40`). Right-click clears one.
* Step directions: pan right = +, tilt up = +, focus nearer = + (VISCA convention,
  **estimated** for this camera); each has a "reverse direction" switch in App Settings.

## Left out of this version
Web server for OBS/vMix, USB (UVC) cameras, Xbox/hotkeys, bounding boxes, and the Low
Light / Sports Day / Sports Night scene buttons (their camera commands were not decoded).
