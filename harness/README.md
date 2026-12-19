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
| `tests/smoke.sh` | End-to-end smoke test for capture, zero-diff pass, failure reporting and the production render oracle. |
| `tests/pixel-oracle.sh` | Builds the workspace render binaries, renders every captured manifest scenario and compares each frame with its committed reference. |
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

The manifest holds 525 scenarios. 369 are captured and 156 remain scaffold
entries. All 369 captured scenarios compare zero-diff against their committed
references. Captured scenarios cover the dock pill and clock renders, the files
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
bang search and preview states, the screengrab hover value variant,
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
  240, and row-hover sets `PRELIGHT` on the second result row. Bang states
  replace the Soup session with a fixed Wikipedia payload; `launcher-bang-search`
  keeps the fetch pending and pins the monotonic clock and frame driver so the
  busy spinner paints at a fixed phase.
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

## Production render oracle

```bash
harness/tests/pixel-oracle.sh
```

The runner builds the workspace binaries in release mode and `pixdiff` in
`harness/target/debug`, renders every captured manifest scenario under an
isolated temporary directory with the pinned `FONTCONFIG_FILE` and
`XDG_CACHE_HOME`, and compares each output with `harness/expected/v1/`. Any
differing pixel, dimension mismatch, missing image or renderer failure exits
non-zero. The temporary home, XDG directories, portal fixture root and diff
images are removed on exit. `tests/smoke.sh` runs the oracle as part of the
harness verification.

Renderer coverage by family:

| Family | Count | Pixel path and production classification |
| --- | --- | --- |
| Dock, applets, menus and clocks | 232 | `dock-render` through `tinshell_dock::fixture::render_scenario`, which calls production `render_scene_png` and `render_menu_png`; committed `production_dock_fixtures_match_v1_pixels` compares all 232. The oracle fails if `dock-render` returns to a parity or menu fixture scenario renderer. |
| Slice clocks and files card | 7 + 1 | `tinshell-slice render` writes `slice-clock-*` and `files-card-default`. The slice crate is not linked by production apps, so these 8 are slice-only coverage. |
| Launcher | 13 | `launcher-render` through `tinshell_launcher::fixture::scenarios`, which calls production `LauncherWindow::render_png`; committed `production_renderer_matches_every_captured_launcher_reference` compares all 13 through the same production window path. The oracle fails if `launcher-render` returns to a parity fixture scenario renderer. |
| Notifications and centre | 26 | `notifications-render` through `tinshell_notifications::fixture::scenarios`, which calls production `PopupSurfaceState::render_png` and `CentreState::render_png`; committed `production_renderer_matches_every_captured_notification_reference` compares all 26 through the same production paths. The oracle fails if `notifications-render` returns to a parity fixture scenario renderer. |
| Portal | 11 | `portal-render` builds requests through `PortalBackend::start_request`, routes hover, selection, scroll and path edit through production pointer handlers, and renders with `render_chooser_surface`. |
| Annotate 11, clipboard 9, files 10, greeter 6, keyboard 7, media 4, notes 5, promptd 24, polkit 3 | 79 | Production draw functions called by render binaries with fixture-built state; committed crate reference tests cover the captured images, with live-app or live-editor construction for greeter, keyboard, notes and polkit payloads. |

The oracle reports 361 captured scenarios with production-path proof (232 dock
plus launcher 13, notifications 26, portal 11 and the 79 draw-path scenarios)
and 8 slice-only previews. `files-card-default` is not produced by the
production files renderer. The launcher and notifications render binaries use
shared fixture drivers that call the production window, popup and centre
renderers, matching their production reference tests. The slice crate writes
`slice-clock-*` and `slice-menu-*` output names so its preview renders cannot
overwrite or claim the production `dock-*` reference names. The slice menu has
no committed v1 reference.

Current verification: workspace tests pass 1603 tests across 81 suites,
harness crate tests pass 3, and `pixel-oracle.sh` reports
`ORACLE PASS captured=369 passed=369 failed=0` with 232 dock production ids,
13 launcher, 26 notifications, 11 portal, 79 draw-path and 7 slice-clock ids
plus `files-card-default`. `smoke.sh` reports `SMOKE PASS` with 23 zero-diff
family captures and both failure paths. Release binaries and source stamp are
current over 454 source files
(`4bfe45b0d42ee6f12e0cd2bab392dc0374a9a742d9973fbabe0ab0d85d97349b`). The
production dock, launcher and notifications renderers now cover the earlier
fixture-only families; the remaining 156 scaffold rows stay classified below.
Live and staging verification resolved session-lock mapping, output hotplug,
notification D-Bus calls and popup mapping, output scale buffers, dock layer
geometry and input regions, clipboard development isolation, root install
preflight and snapshot rollback. Remaining live gaps are real PAM and
system-bus polkit authentication, live synthetic pointer and keyboard delivery,
production host install and switchover, and distinct-resolution lock cards in
nested multi-output metadata; external emoji and boot splash frame assets stay
absent.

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
manifest: 525 scenarios, 369 captured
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

- 369 of the 525 manifest entries are captured; the other 156 remain scaffold
  entries. They are grouped by reference or capture limit in the scaffold triage
  section before the per-row list.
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
- Launcher has no querying, history, preview pane or file-result view in v1.
  `launcher-bang-search` and `launcher-bang-preview` are captured with a fixed
  Soup payload and a pinned spinner phase. Time parsing, long-content and
  open/close animation rows stay scaffold because v1 toggles the window
  visibility directly. The row-hover state has no separate hover fill in v1, so
  its row stays at the selected first row.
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
- The manifest has no compositor blur or wallpaper scenario; those defaults are
  metadata only.
- No user config, clipboard, notification, session or image data is used as a
  fixture. All fixtures are generated or copied from shipped defaults.

## Scaffold triage

The 156 scaffold rows have no committed v1 reference image. They fall into
these groups:

- No v1 state or surface: the reference has no such UI state or paints nothing.
  Examples include notification centre clear-confirm and open fade, clipboard
  preview, persist and delete states, launcher history, time parsing and long
  content, promptd attempts, lockout, timeout, disabled and form validation
  rows, keyboard ctrl, alt, meta, thumbs-caps, repeat and touch rows, notes
  markdown, history, session and hover rows, files and portal loading, annotate
  clear-confirm, media rotation, fullscreen, loading and error rows, greeter
  session picker, power hover, unlocking and error-shake rows, and dock
  reconnect, forget-confirm and missing-variant rows.
- Transparent input-only surfaces: dock menu scrim and corner window rows paint
  nothing; production input surfaces and pointer routing are covered by dock
  feature tests.
- Separate windows or live-hardware surfaces: annotate colour and line-width
  popovers are separate GTK popovers; media video playing, paused and controls
  hover need live GStreamer frames; greeter strip and preview use live sysfs,
  proc and socket inputs. Production greeter preview and strip now have
  fixture-backed expected-image tests without a v1 reference, annotate dialogs
  are production Cairo windows, and media transport has simulated pipeline
  feature tests.
- GTK frame-clock timing limits: notification exit frames and aliases run in a
  `Gtk.Revealer` C transition outside the JS frame driver.
- Timing or production-only states: dock move drag and snap, overflow show
  collapse, hover fade, clock reappear and transient cpu, ram, temperature and
  uptime rows; v1 either has no matching phase or no reveal session. Production
  dock live renderers and tests cover move, overflow, panel, menu and clock
  states without v1 references.

Every remaining scaffold row is classified by the v1 behaviour that prevents a
deterministic Cairo reference capture.

- Dock: `dock-pill-bottom-middle-hover`, `dock-pill-bottom-left-hover`, `dock-pill-bottom-right-hover`, `dock-pill-top-middle-hover`, `dock-pill-top-left-hover`, `dock-pill-top-right-hover`, `dock-pill-left-middle-hover`, `dock-pill-left-top-hover`, `dock-pill-left-bottom-hover`, `dock-pill-right-middle-hover`, `dock-pill-right-top-hover`, `dock-pill-right-bottom-hover`. Volume is parked in overflow under auto mode, so the closed row has no volume icon to hover.
- Dock: `dock-overflow-show-collapsed-t0ms`, `dock-overflow-show-collapsed-t150ms`, `dock-overflow-show-collapsed-t300ms`. Show mode parks no applets, so no reveal session or collapse animation exists.
- Dock: `dock-move-dragging-t100ms`, `dock-move-dragging-t200ms`. The v1 drag follows pointer events directly and the manifest pins no pointer path.
- Dock: `dock-move-committed-snap`. The v1 commit runs a 200 ms magnet fly and the row carries no animation phase.
- Dock: `dock-hover-fade-f0-t0ms`, `dock-hover-fade-f5-t90ms`, `dock-hover-fade-f11-t180ms`. A hover opens the applet panel; v1 has no separate hover fade.
- Dock applets: `applet-battery-variant-6`. The v1 charger counter runs only for plugged-idle Full or Not charging; status Charging paints the idle glyph instead of the 1:02 counter.
- Dock applets: `applet-battery-variant-9`. The battery applet has no unavailable reading state; the greeter strip gates the cell before mounting.
- Dock applets: `applet-media-variant-6`, `applet-media-variant-7`. The closed media applet has no previous or next hover action; the panel steps have no pointer hover state.
- Dock applets: `applet-media-variant-9`. A missing player despawns the media applet, leaving no visible applet window.
- Dock applets: `applet-screengrab-capture-mode-step-2`, `applet-screengrab-still-3`, `applet-screengrab-video-4`, `applet-screengrab-menu-open-8`, `applet-screengrab-settings-open-9`, `applet-screengrab-after-capture-10`. The closed screengrab icon has only fixed idle and recording states; capture mode, still, video, menu open, settings open and after-capture are separate windows or absent states (the menus are captured under dock-menu-*).
- Dock applets: `applet-wifi-wifiOff-13`, `applet-wifi-wifiOn-14`, `applet-wifi-wifiReconnect-15`, `applet-wifi-wifiOpen-16`, `applet-wifi-idle-17`. wifiOff, wifiOn, wifiReconnect and wifiOpen are open-panel step glyphs, not closed icon states; idle has no visual state.
- Dock applets: `applet-bluetooth-bluetoothOff-3`, `applet-bluetooth-bluetoothOn-4`, `applet-bluetooth-bluetoothReconnect-5`, `applet-bluetooth-bluetoothOpen-6`. bluetoothOff, bluetoothOn, bluetoothReconnect and bluetoothOpen are open-panel step glyphs, not closed icon states.
- Dock applets: `applet-workspaces-variant-12`. Tablet mode false deactivates and hides the applet; no applet window is painted.
- Dock applets: `applet-keyboard-tablet-on-2`, `applet-keyboard-tablet-off-3`. Tablet mode only toggles applet visibility and paints the same fixed glyph; tablet-off hides the applet and has no visible window.
- Dock applets: `applet-power-sleepBlocked-2`, `applet-power-sleepAllowed-3`. These glyphs belong to the lockSession inhibit state; the power applet never paints them.
- Dock applets: `applet-power-menu-hover-5`, `applet-power-menu-hover-6`, `applet-power-menu-hover-7`. v1 step panels have no pointer hover state.
- Dock clock: `dock-clock-transient-cpu`, `dock-clock-transient-ram`, `dock-clock-transient-temp`, `dock-clock-transient-uptime`. The overflow dial has transient readouts only for volume, brightness and battery.
- Dock clock: `dock-clock-reappear-t0ms`, `dock-clock-reappear-t1000ms`, `dock-clock-reappear-t2000ms`. v1 hides the clock on overflow hover, waits reappearMs (2000 ms), then fades over pillAnim; the manifest 0, 1000 and 2000 ms phases do not match the timer-plus-fade timeline.
- Dock menus: `dock-menu-wifi-reconnect`. The v1 wifi menu has no reconnect row or state.
- Dock menus: `dock-menu-wifi-forget-confirm`. Forget runs immediately; there is no confirm state.
- Dock menus: `dock-menu-bluetooth-reconnect`. The v1 bluetooth menu has no reconnect state.
- Dock menus: `dock-menu-screengrab-settings-toggle-on`, `dock-menu-screengrab-settings-toggle-off`. The settings menu renders four independent toggle rows together; there is no single-toggle state.
- Dock menus: `dock-menu-scrim-open`, `dock-menu-scrim-closing-t90ms`. The scrim is a fully transparent click-dismiss input layer; it paints nothing and has no close animation.
- Dock menus: `dock-corner-idle`, `dock-corner-pressed`. The corner cancel window is an invisible input-only window; both states paint nothing.
- Launcher: `launcher-querying`. Ordinary app search is synchronous; the busy spinner runs only for calc and bang previews, so query 'fire' has no querying state.
- Launcher: `launcher-results-files`. v1 has no file search source; file rows appear only for path-shaped queries, and query 'notes' searches apps.
- Launcher: `launcher-history`, `launcher-scroll-history`, `launcher-history-long-content`. v1 has no history view or stored history list.
- Launcher: `launcher-time-parsing`. The v1 time source needs a zone or time phrase; bare '3pm' produces no row.
- Launcher: `launcher-preview-open`, `launcher-preview-image`. v1 has no preview pane for ordinary results or images; bang preview rows are captured under launcher-bang-preview.
- Launcher: `launcher-results-empty-long-content`, `launcher-calculator-long-content`, `launcher-emoji-grid-long-content`. v1 defines no long-content fixture for these states: an empty result list has no content, calculator returns one short row, and the emoji grid already renders the full table.
- Launcher: `launcher-open-f0-t0ms`, `launcher-open-f9-t150ms`, `launcher-open-f18-t300ms`, `launcher-close-f0-t0ms`, `launcher-close-f9-t150ms`, `launcher-close-f18-t300ms`. v1 toggles the launcher window visibility directly; it has no open or close animation.
- Notifications: `notifications-popup-exit-t0ms`, `notifications-popup-exit-t80ms`, `notifications-popup-exit-t160ms`, `notification-popup-out-f0-t0ms`, `notification-popup-out-f5-t80ms`, `notification-popup-out-f10-t160ms`. The exit collapse runs in a Gtk.Revealer C frame-clock transition with a card opacity tick callback; the JS frame driver cannot drive it.
- Notifications: `notifications-centre-clear-confirm`. Clear all runs immediately; there is no confirm state.
- Notifications: `notifications-centre-open-f150ms`, `notifications-centre-open-f0-t0ms`, `notifications-centre-open-f9-t150ms`, `notifications-centre-open-f18-t300ms`. v1 toggles the centre window visibility directly; it has no open fade.
- Clipboard: `clipboard-preview-open`, `clipboard-preview-image`. Image preview spawns the media viewer; the picker has no preview view.
- Clipboard: `clipboard-persist-images-on`, `clipboard-persist-images-off`. The persist-images setting has no picker visual state.
- Clipboard: `clipboard-delete-confirm`. Delete runs immediately; there is no confirm state.
- Clipboard: `clipboard-open-f0-t0ms`, `clipboard-open-f9-t150ms`, `clipboard-open-f18-t300ms`. v1 toggles the picker window visibility directly; it has no open animation.
- Keyboard: `keyboard-standard-ctrl`, `keyboard-standard-alt`, `keyboard-standard-meta`. The v1 standard layout Ctrl, Super and Alt keys have no action or active modifier state.
- Keyboard: `keyboard-thumbs-caps`. The thumbs layout has no caps key.
- Keyboard: `keyboard-thumbs-ctrl`, `keyboard-thumbs-alt`, `keyboard-thumbs-meta`. The thumbs layout has no ctrl, alt or meta keys.
- Keyboard: `keyboard-repeat`. Key repeat is client-side input handling with no visual state beyond the pressed key.
- Keyboard: `keyboard-touch`. Touch changes device routing; it has no visual state.
- Keyboard: `keyboard-show-f0-t0ms`, `keyboard-show-f4-t75ms`, `keyboard-show-f9-t150ms`, `keyboard-show-f14-t225ms`, `keyboard-show-f18-t300ms`, `keyboard-hide-f0-t0ms`, `keyboard-hide-f4-t75ms`, `keyboard-hide-f9-t150ms`. v1 toggles keyboard visibility directly; it has no show or hide animation.
- Promptd and polkit: `promptd-confirm-typed`, `promptd-choice-typed`. Confirm and choice dialogs have no entry field, so a typed state does not exist.
- Promptd and polkit: `promptd-confirm-focus-input`, `promptd-choice-focus-input`. Confirm and choice dialogs have no entry field to focus.
- Promptd and polkit: `promptd-attempts-remaining`. The askpass wrong-password view has no attempt counter; approve counts attempts internally and closes on the third failure.
- Promptd and polkit: `promptd-locked-out`. promptd has no lockout dialog state.
- Promptd and polkit: `promptd-timeout-warning`. promptd has no timeout warning view; validation timeout resolves as an error.
- Promptd and polkit: `promptd-button-disabled`. Confirm actions are never disabled; the validation lock applies only to the ask and approve entry.
- Promptd and polkit: `promptd-form-validation-error`. Form submission runs no validation and has no validation error state.
- Promptd and polkit: `polkit-approval-timeout`, `polkit-approval-cancelled`. The polkit agent has no timeout or cancelled prompt view; it closes or returns an error.
- Promptd and polkit: `promptd-close-f0-t0ms`, `promptd-close-f5-t90ms`, `promptd-close-f11-t180ms`. promptd hides the window directly; it has no close animation.
- Portal: `portal-loading`. The v1 chooser has no loading view; the listing enumerates directly.
- Notes: `notes-markdown-preview`, `notes-session-list`, `notes-history`, `notes-hover-row`. v1 note windows have no markdown preview, session list or history list; edit history exists only as undo and redo.
- Files: `files-loading`. The v1 browser has no loading view; the listing enumerates directly.
- Annotate: `annotate-colour-picker`, `annotate-line-width`. The colour and stroke-width pickers are separate GTK popovers outside the window widget snapshot.
- Annotate: `annotate-clear-confirm`. Clear runs immediately; there is no confirm state.
- Media: `media-video-playing`, `media-video-paused`. Video states need a real GStreamer video pipeline with a decoded frame and live transport clock; frames and time are unpinned.
- Media: `media-controls-hover`. The v1 window has no transport controls overlay to hover.
- Media: `media-rotated-90`. v1 has no rotation control or state.
- Media: `media-fullscreen`. v1 has no fullscreen control or state.
- Media: `media-loading`. v1 has no loading view.
- Media: `media-error`. Load errors are logged only; v1 has no error view.
- Greeter: `greeter-login-sessions-open`. The session picker is always visible inline; v1 has no open state.
- Greeter: `greeter-login-power-hover`. The login card has no power control.
- Greeter: `greeter-lock-unlocking`. Lock submits and calls unlock directly; there is no unlocking animation.
- Greeter: `greeter-preview-login`, `greeter-preview-lock`. The preview window is 960x640 and includes the live applet strip; the manifest geometry is 620x420 with no strip.
- Greeter: `greeter-strip-default`, `greeter-strip-values`. The strip mounts six applets and gates cells on live sysfs, proc and applets socket samples; there is no fixed fixture path, and the values row names applets outside the six.
- Greeter: `greeter-login-error-shake-f75ms`. Authentication failure shows static error text and a red password mask; v1 has no shake animation.
