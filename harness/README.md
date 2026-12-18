# Deterministic pixel harness

This standalone crate and script set captures reference pixels from the GTK
reference renderer and compares them with the Rust implementation. It is not part of the root Cargo
workspace.

The comparison rule is exact. Two images must have the same dimensions and the
same raw RGBA bytes. Zero differing pixels is the only pass. There are no
tolerances, masks or perceptual thresholds.

## Layout

| Path | Purpose |
| --- | --- |
| `Cargo.toml` | Standalone crate with its own `[workspace]`; builds `pixdiff`. |
| `src/bin/pixdiff.rs` | Raw pixel diff tool and diff image writer. |
| `manifest/schema.json` | JSON Schema for the deterministic scenario manifest. |
| `manifest/generate.py` | Builds `manifest/scenarios.json` from the state matrix tables. |
| `manifest/scenarios.json` | 525 pinned scenarios with expected image paths and status. |
| `capture/capture-v1.sh` | Isolated reference capture pipeline for every captured scenario. |
| `capture/snapshot-window.ts` | Shared GTK window snapshot helper with Cairo raw-buffer export. |
| `capture/frame-driver.ts` | Manual frame clock for deterministic v1 animation captures: queues JS widget tick callbacks and pins `GLib.get_monotonic_time`. |
| `capture/render-v1-dock-pill.ts` | Renders the v1 dock paint primitives to a transparent Cairo image. |
| `capture/render-v1-card.ts` | Renders a v1 files card header through a GTK snapshot. |
| `capture/render-v1-promptd.ts` | Renders promptd dialogs and polkit password prompts. |
| `capture/render-v1-notifications.ts` | Renders notification popup cards and the control centre. |
| `capture/render-v1-clipboard.ts` | Renders clipboard picker states from fixture history. |
| `capture/render-v1-keyboard.ts` | Renders on-screen keyboard layouts. |
| `capture/render-v1-launcher.ts` | Renders launcher query, unit, URL and emoji states. |
| `capture/render-v1-portal.ts` | Renders the portal file chooser states. |
| `capture/render-v1-notes.ts` | Renders the notes window states. |
| `capture/render-v1-files.ts` | Renders the files browser window states. |
| `capture/render-v1-annotate.ts` | Renders the annotate editor states. |
| `capture/render-v1-media.ts` | Renders the media viewer states. |
| `capture/render-v1-greeter.ts` | Renders the greeter login and lock card states. |
| `capture/render-v1-dock.ts` | Renders dock applet icons, panels and row states from manifest values and fixed samples. |
| `capture/render-v1-menu.ts` | Renders dock wifi, bluetooth and screengrab menu states in the shared menu shell. |
| `capture/compare-gsk.sh` | Compares `Gsk.CairoRenderer` with `Gsk.GLRenderer` in a nested compositor. |
| `fixtures/` | Pinned configs, fontconfig, font hashes, GTK settings, generated desktop entries, portal and files listings, media images, Hyprland monitor fixture and generated test data. |
| `expected/v1/` | Committed reference captures for the captured scenarios. |
| `tests/smoke.sh` | End-to-end smoke test for capture, zero-diff pass and failure reporting. |
| `tests/make-synthetic.py` | Builds a mutated image and a cropped image for the smoke failure checks. |

## Dependencies

- `cargo` and `rustc`
- `gjs`, `ags` 3.1, `gtk4-broadwayd` and `timeout`
- `python3` with Pillow and Cairo for capture conversion and the smoke test
- `unshare` with user and mount namespaces for the isolated portal, files and greeter fixtures
- `Hyprland`, `hyprctl` and `grim` for `compare-gsk.sh`
- JetBrainsMono Nerd Font at `/usr/share/fonts/TTF/`, checked by
  `fixtures/fonts/fonts.sha256`

The reference tree path is never recorded in this repository. Pass it with
`--v1-root DIR` or `TINSHELL_V1_ROOT`. The reference tree is read only. Generated
bundles, XDG directories, `HOME`, caches and font caches stay inside a temporary
directory that is removed on exit.

## Pixel diff tool

Build and run:

```bash
cargo build --manifest-path harness/Cargo.toml --bin pixdiff
harness/target/debug/pixdiff EXPECTED ACTUAL --diff /tmp/out.diff.png
```

When rendering the workspace binaries directly outside the capture pipeline,
set `FONTCONFIG_FILE=harness/fixtures/fonts/fonts.conf` and an isolated
`XDG_CACHE_HOME`. Without the pinned fontconfig, emoji keys can fall back to
the system colour font and differ from the committed reference.

`--diff` defaults to `<actual>.diff.png`. The tool decodes PNG, PPM, BMP, GIF or
JPEG to straight RGBA8 and compares every byte.

- Exit 0: prints `PASS differing_pixels=0 total_pixels=N dimensions=WxH`.
- Exit 1: prints `FAIL differing_pixels=N total_pixels=N bbox=x,y,w,h max_channel_delta=D diff_image=PATH`
  and writes a diff PNG. Differing pixels are magenta; equal pixels are a dimmed
  copy of the expected image.
- Exit 2: usage, decode or dimension mismatch. A dimension mismatch prints the
  two sizes and writes a side-by-side image.

Unit tests cover identical images, one changed pixel, alpha-only differences and
the bounding box calculation:

```bash
cargo test --manifest-path harness/Cargo.toml
```

## Scenario manifest

`manifest/schema.json` pins the accepted structure. `manifest/scenarios.json`
holds the state matrix. `defaults` pins theme tokens and hashes, config
fixtures, font files and hashes, fontconfig settings, display scale and output
size, fixed clock, animation base, GTK environment, compositor blur and
wallpaper, synthetic notification and clipboard data, and the base state.
Each scenario overrides only the fields it varies.

Scenarios cover the dock pill across all 12 positions, overflow and move
states, every applet and its reading states, panels, menus, clock modes and
transient readouts, launcher modes, notifications, clipboard, keyboard, all
promptd kinds and error states, polkit, the portal chooser, notes, files,
annotate, media, greeter login, lock, preview and strip, and sampled animation
phases. Every scenario names its expected PNG under `harness/expected/v1/`.
`expected.status` is `captured` when the image exists with a matching sha256
and dimensions, otherwise `scaffold`.

Regenerate after editing the tables:

```bash
python3 harness/manifest/generate.py
```

The manifest holds 525 scenarios. 366 are captured and 159 remain scaffold
entries. Captured scenarios cover the dock pill and clock renders, the files
card, promptd dialogs and error states, polkit prompts, notification popups and
the notification centre, clipboard picker states, keyboard layouts, launcher
states, portal chooser states, note windows, files browser windows, annotate
editor states, media viewer and audio transport states, greeter login and lock
cards, every dock applet icon and open panel, dock applet value variants and
dock row positions, overflow reveal and move states, the dock clock mode and
overflow states, dock menu states, promptd hover and focus states, clipboard
and notification list scroll states, dock applet hover and pressed states,
lockSession, power and keyboard dock variants, the media progress-zero and
performance temperature variants, dock clock transient volume, brightness and
battery readouts, keyboard shift, caps, hover and pressed states, clipboard row
hover, portal row hover and scrolled states, applet volume, brightness and
battery readout variants, launcher keyboard navigation, scroll and row hover,
and notification popup entrance frames, applet panel opening and closing
frames, dock panel opening and closing frames, dock overflow reveal and
auto/hide collapse frames, and dock menu fade frames. Every captured image is
committed under `harness/expected/v1/` at scale 2.

## Reference capture

```bash
harness/capture/capture-v1.sh \
  --v1-root "$TINSHELL_V1_ROOT" \
  --out /tmp/capture-out \
  dock-pill card promptd-askpass-default notifications-popup-normal \
  clipboard-history keyboard-standard-none launcher-results-apps portal-listing
```

Without scenario names it captures `dock-pill` and `card`. Render scripts are
bundled from the reference tree with `ags bundle --gtk 4 -r "$V1_ROOT"`. Every
captured scenario in the manifest is accepted as an argument.

- `dock-pill` imports `@common/applets/backdrop`, `@common/applets/shared/draw-utils`
  and the pinned dock config, then paints a three-applet strip (volume 72,
  brightness 60, workspace 3) to a transparent ARGB32 surface at scale 2. The
  paint functions are the reference tree's own functions.
- `card` builds the old `createCardHeader` controls and the old `cardAppCss`
  stylesheet for the files card, maps a fixed 320x165 window on
  `gtk4-broadwayd`, and renders `Gtk.WidgetPaintable` through
  `Gsk.CairoRenderer`.
- `clock-*` renders the slice clock scenarios with the old dock paint functions.
- `promptd-*` and `polkit-*` mount the old `Prompt` component under `createRoot`
  and drive its control interface with fixed payloads. Typed, empty-choice and
  long scroll fixtures set the entry text and command-list adjustment; error
  states set the entry error class and warning note on the rendered widgets.
  Hover states send a motion enter to the primary action glyph's controller and
  focus states call `grab_focus` on the entry.
- `notifications-*` renders the old `NotificationCard` for popup states and the
  old `Centre` component for the centre states, with fixture history seeded into
  the notification state and a fixed clock. Popup image and action-hover states,
  centre action-row, image, DND-off, restored, grouped-app, row-hover,
  row-selected and scrolled states use the same fixtures. The scrolled state
  repeats the generated samples with distinct ids so the history exceeds the
  centre height cap. Entrance frames set a fixed monotonic clock to the sampled
  phase so the card's own tick callback paints that frame opacity; the zero
  frame has no render node and is recorded as a zeroed transparent premultiplied
  frame. The `notification-popup-in-*` alias rows record the same entrance
  frames.
- `clipboard-*` writes generated history entries, pinned ids and the fixture image
  into the isolated data directory, then mounts the old `Picker` component and
  drives its control interface. The selected-row state sends the old entry key
  controller a Down key event; the row-hover state sets `PRELIGHT` on the first
  row; the scrolled state repeats the generated text samples with distinct ids
  so the list exceeds the card height cap.
- `keyboard-*` mounts the old `Main` component and selects the standard or thumbs
  layout. Monitor width comes from the pinned `hyprctl` fixture stub. Modifier
  states emit the old shift or caps key gesture; hover sets `PRELIGHT` on the
  `a` key; pressed emits the `a` key gesture without release. The scratch `PATH`
  carries a no-op `ydotool` stub so key gestures never send synthetic input.
- `launcher-*` mounts the old `Launcher` component with generated desktop entries
  in the isolated data directory and sets the entry query text. The calculator
  state runs the pinned `qalc` query; emoji recents record generated glyph uses
  through the old recency store. Keyboard-navigation, scroll-results and
  row-hover write extra generated term desktop entries into the isolated data
  directory before indexing; keyboard navigation emits two Down keys on the
  entry key controller, scroll results sets the result scroller adjustment to
  240, and row-hover sets `PRELIGHT` on the second result row.
- `portal-*` builds the old chooser window through `createChooserWindow` with the
  pinned fixture folder. The chooser runs inside a private mount namespace with a
  fixed 64 MiB tmpfs at `/tmp/tinshell-harness-portal`, so the breadcrumb path
  and free-space status text are deterministic. Selected, path-edit and
  cancel-hover states drive the old listing model, path bar and button state.
  Row-hover sets `PRELIGHT` on the first listing row; the scrolled state uses the
  larger generated fixture folder and scrolls the listing adjustment to 200.
- `notes-*` mounts the old note window factory with generated text in an
  isolated XDG tree. Large, small and scrolled note states use the old config
  and scroll adjustment.
- `files-*` mounts the old browser window over a generated listing on a private
  64 MiB tmpfs at `/tmp/tinshell-harness-files` with fixed mtimes. Preview,
  hidden, selected, hover, path-edit, error and scrolled states use the old
  window controls and state stores.
- `annotate-*` mounts the old editor window over the generated sample image in
  the isolated data directory. Tool states select the old header button and
  emit the canvas drag or click signal for a fixed fixture stroke.
- `media-*` mounts the old viewer window over the generated still fixture in
  the isolated data directory. Zoom states call the old zoom command. The audio
  state copies the generated silent WAV fixture, opens it in transport mode,
  and pauses at the start so the time readout is fixed.
- `greeter-*` mounts the old `LoginCard` widget in a fixed 1440x900 window.
  The greeter config directory, session list, passwd user name and last-user
  state file are generated fixtures inside a private mount namespace. The clock
  labels are pinned to the fixed manifest time.
- `applet-*` mounts one reference applet module on the shared dock surface over a
  plain GTK window with fixed backend samples taken from the scenario manifest
  values. Panel states open through the shared surface router press path;
  hover states route an enter and motion at the applet centre, and pressed
  states route a press. Panel opening frames install the frame driver before
  the press and pump the tick source at the manifest phase; panel closing frames
  open the panel at full height, route enter and leave, advance the leave grace
  timer, then pump the close animation at the manifest phase. Battery,
  performance, media, volume, screengrab, wifi and bluetooth value variants feed
  the matching backend readings; the playing media redraw tick is stopped after
  settle so the fixed frame renders deterministically. Readout variants set the
  applet render ring fill to 0 so the value text replaces the ring. LockSession,
  power and keyboard variant rows select the matching resting, hover, pressed
  or open panel state.
- `dock-menu-*` mounts the old wifi, bluetooth and screengrab menu functions
  against fixed backend samples and captures the visible menu window's content.
  The shared menu shell renders at 560x296; the screengrab capture overlay
  renders its own 142x40 pill. Row-hover states send a motion enter to the first
  row's controller, and the wifi password-entry state presses the first network
  row so the old connect fallback opens the inline password entry. Clock and
  date are pinned so the settings example filename is deterministic. The menu
  fade frames install the frame driver before the menu opens and pump the
  shared window opacity fade at the manifest phase; those frames snapshot the
  toplevel window so the window opacity is included.
- `dock-pill-*`, `dock-overflow-*`, `dock-clock-*` and `dock-move-*` mount all
  twelve old applet modules, the overflow applet and the reference dock row
  coordinator with fixed backend samples. Reveal, move and clock states drive
  the old row and surface routing. The clock is pinned to the fixed manifest
  time through a fixed Date constructor, and clock mode and overflow states
  apply the scenario clock settings to the isolated dock config store. The
  transient volume, brightness and battery readouts update the pinned backend
  sinks after mount and pin `timing.fadeAnim` to 0 so the settled readout paints
  without a frame-clock fade; the battery transient pins the charge to 65 and
  switches the supply status to charging. Reveal frames install the frame driver
  before the overflow hover opens the panel and pump the reveal animation at the
  manifest phase. Auto and hide collapse frames reveal to settle, close the
  panel, advance the overflow idle timer, and pump the collapse animation at the
  manifest phase. `dock-panel-open-*` and `dock-panel-close-*` render the volume
  applet panel opening and closing at the manifest phase.

`capture-v1.sh` exports the reference tree as `TINSHELL_HOME` so each app config store
reads its schema and defaults from the read-only tree. Each scenario resets its
isolated XDG directories, copies the config fixtures, desktop entries and
settings, and starts its own `gtk4-broadwayd` on display `:90`; the daemon is
killed by exact pid after the render.

Pinned capture inputs:

- `fixtures/fonts/fonts.conf`: JetBrainsMono Nerd Font first and mono fallback,
  antialias on, hinting on, hintstyle hintslight, autohint off, lcdfilter
  lcddefault, rgba none, embeddedbitmap on, font cache under `XDG_CACHE_HOME`.
- `fixtures/gtk-4.0/settings.ini`: dark theme, animations off, cursor blink
  off, Noto Sans 10, dpi 172032; copied into the temporary `XDG_CONFIG_HOME`.
- `fixtures/config/<app>.json`: copies of the v1 shipped defaults for every app.
- `fixtures/state/dock.json`: fixed dock state.
- `fixtures/applications/*.desktop`: generated fixture desktop entries copied into
  `XDG_DATA_HOME/applications`; `XDG_DATA_DIRS` contains only symlinks to the
  system `fonts`, `glib-2.0`, `glycin-loaders`, `icons`, `locale`, `mime` and
  `themes` directories, with no system `applications` directory.
- `fixtures/hyprland/monitors.json` and `activewindow.json`: pinned answers from
  the `hyprctl` stub placed first on `PATH`.
- `fixtures/portal/listing/` and `fixtures/portal/listing-large/`: generated
  files and folders; the capture script copies them into the private tmpfs and
  sets fixed 2026-01-01T12:00:00Z mtimes. The larger folder backs the scrolled
  portal capture.
- `fixtures/files/listing/`, `fixtures/files/empty/`: generated directory
  entries, image, subfolder and hidden file used by the files browser captures.
- `fixtures/annotate/sample.png`: generated pattern image copied into the
  isolated data directory before opening the annotate editor.
- `fixtures/media/still.png`, `fixtures/media/animated.gif` and
  `fixtures/media/audio.wav`: generated still, animation and silent audio
  fixtures copied into the isolated data directory.
- Greeter fixtures: the old greeter config trio, two generated session desktop
  entries and a generated passwd entry named `fixture-user` live in private
  tmpfs mounts; the state file path is isolated under the scratch directory.
- `fixtures/notifications/samples.json` and `fixtures/clipboard/samples.json`:
  generated notification and clipboard fixtures, with a fixed clock of
  2026-01-01T12:00:00Z.
- `GTK_THEME=adw-gtk3-dark`, `TZ=UTC`, `LANG=LC_ALL=C.UTF-8`,
  `GSETTINGS_BACKEND=memory`, `GSETTINGS_SCHEMA_DIR=/usr/share/glib-2.0/schemas`,
  and no session bus, `DISPLAY` or Wayland display.
- `gtk4-broadwayd` maps one 1024x768 display. The keyboard and greeter windows
  pin their widths to the manifest geometry; note, files, annotate, media and
  dock windows size from their old components. Captured geometry rows record
  the rendered logical size.

The pinned fontconfig output was checked against the machine's default
fontconfig for the dock pill capture: zero differing pixels.

Generated fixtures are committed. Regenerate them with:

```bash
python3 harness/fixtures/generate.py
```

## Smoke test

```bash
harness/tests/smoke.sh --v1-root "$TINSHELL_V1_ROOT"
```

The smoke test checks the manifest, rebuilds `pixdiff`, captures one reference
scenario from every capture family into isolated temporary directories, compares
each capture against its committed image, then checks two failure paths:

1. A copy of the dock pill with three pixels changed at `(10,20)`, `(11,20)`
   and `(30,40)` must fail with exit 1, `differing_pixels=3`,
   `bbox=10,20,21,21`, and a written diff PNG.
2. A 227x279 crop must fail with exit 2 and a dimension mismatch line.

Last run result:

```text
manifest: 525 scenarios, 366 captured
PASS differing_pixels=0 total_pixels=63840 dimensions=228x280
PASS differing_pixels=0 total_pixels=211200 dimensions=640x330
PASS differing_pixels=0 total_pixels=136864 dimensions=728x188
PASS differing_pixels=0 total_pixels=183920 dimensions=836x220
PASS differing_pixels=0 total_pixels=223200 dimensions=720x310
PASS differing_pixels=0 total_pixels=832480 dimensions=968x860
PASS differing_pixels=0 total_pixels=376000 dimensions=1000x376
PASS differing_pixels=0 total_pixels=1324800 dimensions=2880x460
PASS differing_pixels=0 total_pixels=477888 dimensions=912x524
PASS differing_pixels=0 total_pixels=1058400 dimensions=1260x840
PASS differing_pixels=0 total_pixels=1058400 dimensions=1260x840
PASS differing_pixels=0 total_pixels=250000 dimensions=500x500
PASS differing_pixels=0 total_pixels=967200 dimensions=1240x780
PASS differing_pixels=0 total_pixels=1134000 dimensions=1260x900
PASS differing_pixels=0 total_pixels=1018400 dimensions=1340x760
PASS differing_pixels=0 total_pixels=5184000 dimensions=2880x1800
PASS differing_pixels=0 total_pixels=19040 dimensions=68x280
PASS differing_pixels=0 total_pixels=153440 dimensions=548x280
PASS differing_pixels=0 total_pixels=287840 dimensions=1028x280
PASS differing_pixels=0 total_pixels=663040 dimensions=1120x592
PASS differing_pixels=0 total_pixels=19040 dimensions=68x280
PASS differing_pixels=0 total_pixels=287840 dimensions=1028x280
PASS differing_pixels=0 total_pixels=663040 dimensions=1120x592
FAIL differing_pixels=3 total_pixels=63840 bbox=10,20,21,21 max_channel_delta=255 diff_image=.../mutated.diff.png
FAIL dimension_mismatch expected=228x280 actual=227x279
SMOKE PASS
```

## GL renderer comparison

```bash
harness/capture/compare-gsk.sh \
  --v1-root "$TINSHELL_V1_ROOT" \
  --out /tmp/gsk-out \
  --runtime-dir /tmp/gsk-runtime
```

This script opens a private nested Hyprland compositor inside the current
Wayland session. A nested compositor window appears on the parent display for
the duration of the run, so send a heads-up notification before running it when
the desktop is in use. Everything else stays isolated: config, HOME, caches,
runtime and generated bundle are temporary, and the compositor and renderer
processes are killed by exact pid on exit. The optional `--runtime-dir` must be
absent or empty and is used because Hyprland's IPC socket path has a short
length limit.

The script maps the 320x165 card window with a float rule at `(20,20)` and
scale 2, then captures:

- `card-cairo.png`: `Gsk.CairoRenderer` offscreen render of the widget tree.
- `card-gl.png`: `Gsk.GLRenderer` offscreen render under `GSK_RENDERER=gl`.
- `card-onscreen-gl.png`: `grim -g "20,20 320x165"` of the mapped window
  (640x330 physical pixels).
- `card-gl-vs-cairo.diff.png`: pixdiff output image.

Measured result on this machine:

```text
card-cairo.png 320x165 RGBA
card-gl.png 320x165 RGBA
FAIL differing_pixels=16411 total_pixels=52800 bbox=0,0,320,165 max_channel_delta=82
```

The two GSK renderers do not match. Most differences are a one-step alpha
rounding change on the translucent card background (`128` in Cairo, `127` in
GL). The rest are colour rounding and antialiasing differences on text, button
edges and glyphs.

The canonical pixel comparison reference is the GTK Cairo renderer capture
baseline, not the production GTK OpenGL renderer (`GSK_RENDERER=gl`).
Tinshell v2 Cairo/Pango output must match the Cairo baseline with zero
differing pixels and no tolerances. The measured GL difference above is
documented evidence of an internal GTK rendering difference, not an acceptance
baseline. Measured offscreen renders are at 1x texture size while the mapped
onscreen capture is at 2x physical pixels (`640x330` for a `320x165` logical
window).

## Known limits

- 366 of the 525 manifest entries are captured; the other 159 remain scaffold
  entries.
- Dock menu captures mount the shared 560x296 menu shell and the 142x40
  screengrab capture pill. Menu fade frames are captured by pumping the shared
  window opacity fade. Scrim open and closing states, corner idle and pressed
  states (transparent or non-painted input surfaces), wifi reconnect and
  forget-confirm, bluetooth reconnect, and screengrab settings toggle-on and
  toggle-off stay scaffold. The v1 wifi menu has no reconnect row and forgets
  immediately; the bluetooth menu has no reconnect state; the screengrab
  settings menu renders its toggles only as part of the open menu.
- Dock clock transient volume, brightness and battery readouts are captured.
  The v1 overflow dial has no cpu, ram, temperature or uptime transient readout,
  so `dock-clock-transient-cpu`, `dock-clock-transient-ram`,
  `dock-clock-transient-temp` and `dock-clock-transient-uptime` stay scaffold.
  The reappear rows stay scaffold because v1 arms a 2000 ms reappear timer and
  then fades the clock over `timing.pillAnim` (300 ms), so the manifest
  0/1000/2000 ms phases do not map onto the fade.
- Dock applet captures mount the reference applet modules on the shared surface
  with fixed backend samples. Panel opening and closing frames and dock panel
  opening and closing frames are captured with the frame driver. Still
  scaffold: touch states, transition series, move drag and committed-snap frames
  (v1 drag follows pointer events directly and the release snap is a 200 ms
  `moveSnap` fly with no phase in the rows), dock-pill position hover rows
  (volume is parked in overflow under auto mode), `dock-hover-fade` rows (v1
  hover opens the applet panel and has no separate hover fade), overflow
  `show` collapse rows (show mode parks no applets, so no reveal session
  exists), battery counter variant 6 (v1 formats elapsed time differently and
  only counts plugged-idle `Full` or `Not charging`), battery variant 9 (no
  unavailable-battery state in the applet), media variants 6 and 7 (hover
  action rows) and 9 (v1 despawns the applet with no player), screengrab states
  other than idle, recording and the captured hover/pressed panel states, wifi
  step-glyph rows (`wifiOff`, `wifiOn`, `wifiReconnect`, `wifiOpen`, idle),
  bluetooth step-glyph rows, workspaces tablet-off variant, keyboard tablet on
  and off variants, power sleepBlocked/sleepAllowed rows (v1 paints those icons
  on lockSession) and power menu-hover rows (v1 step panels have no pointer
  hover state).
- Notes has no session list, history list or markdown preview surface in v1.
  `notes-markdown-preview`, `notes-session-list`, `notes-history` and
  `notes-hover-row` stay scaffold.
- Files has no search, loading or overlay surface in v1. `files-loading` stays
  scaffold.
- Annotate colour and stroke-width popovers are separate GTK popover surfaces
  and do not appear in the window widget snapshot. `annotate-colour-picker` and
  `annotate-line-width` stay scaffold. `annotate-clear-confirm` has no v1 clear
  confirmation state.
- Media video transport states need live GStreamer playback with unpinned
  frames; controls hover needs a live video frame, and rotation, fullscreen,
  loading and error surfaces do not exist in v1. Still viewer and audio
  transport states are captured.
- Greeter login and lock captures show the card without the bottom applet
  strip. The v1 strip mounts a subset of six applets and gates each cell on
  live sysfs, proc or session socket readings, so `greeter-strip-default`,
  `greeter-strip-values` and the preview rows stay scaffold. `greeter-preview-*`
  also adds the live strip and the v1 preview window is 960x640 rather than the
  manifest 620x420. `greeter-login-sessions-open` has no separate open state in
  v1 (the session row is always visible), `greeter-login-power-hover` has no
  power control in the card, and unlocking and error-shake rows have no v1
  animation state.
- Launcher has no querying, history, preview or file-result surface in v1.
  `launcher-bang-search` leaves a rotating busy spinner while the bang preview
  fetch is pending; timing, long-content and open/close animation rows stay
  scaffold because v1 toggles the window visibility directly. The row-hover
  state has no separate hover fill in v1, so its row stays at the selected first
  row.
- Promptd button-hover and entry focus states are captured. The remaining
  attempts, lockout, timeout, disabled and validation states need PAM
  validation or v1 has no such UI state; confirm and choice have no typed entry
  so their focus-input rows stay scaffold; the close animation rows have no v1
  animation state.
- Notification popup entrance frames and the `notification-popup-in-*` alias
  rows are captured. Exit animation phases and `notification-popup-out-*`
  aliases stay scaffold because the exit collapse runs in a `Gtk.Revealer`
  C frame-clock transition outside the JS tick driver; centre open animation
  frames stay scaffold because v1 toggles the centre window visibility with no
  fade; the centre clear-confirm row has no v1 confirm state. The centre scrolled
  row is captured.
- Portal loading has no v1 loading surface and stays scaffold. Row-hover and
  scrolled states are captured; the scrolled state uses the larger generated
  fixture folder.
- Clipboard selected-row, row-hover and scrolled states are captured. The
  row-hover state paints the same first-row selection because v1 has no
  separate row hover fill. Preview rows spawn the media viewer rather than a
  picker surface; persist-image toggles have no picker visual, delete is
  immediate, and open animation rows stay scaffold because v1 shows and hides
  the picker window directly.
- Keyboard shift, caps, hover and pressed states are captured for the layouts
  that define them. The ctrl, alt and meta rows and thumbs-caps row have no key
  in the v1 layouts; repeat and touch states have no separate visual state;
  show/hide animation rows stay scaffold because v1 toggles window visibility
  directly. Polkit timeout and cancelled rows stay scaffold.
- The broadway display is 1024x768 logical, so clipboard and launcher widths
  derive from 1024 logical pixels while the keyboard width is pinned to 1440.
  Captured geometry rows record the actual rendered sizes.
- The portal chooser capture needs unprivileged user and mount namespaces to
  mount the fixed 64 MiB tmpfs; on a host without user namespaces the portal
  scenarios fail instead of producing a varying free-space line.
- The Cairo tier composes the old paint primitives with fixed geometry and
  values; it does not mount the full applet widgets.
- The broadway captures use `Gsk.CairoRenderer`, which is the canonical pixel
  comparison baseline. The GL comparison is recorded separately by
  `compare-gsk.sh` as evidence only.
- The nested compositor output size is constrained by the parent compositor's
  window placement. The card geometry is pinned by a Hyprland window rule, so
  captures do not depend on the output size.
- Compositor blur and wallpaper scenarios in the manifest are not captured yet.
- No user config, clipboard, notification, session or image data is used as a
  fixture. All fixtures are generated or copied from shipped defaults.
