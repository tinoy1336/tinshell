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
and dimensions. Other scenarios carry a triage status: `covered-by-feature-test`,
`non-v1-parity` or `v2-only`.

Regenerate after editing the tables:

```bash
python3 harness/manifest/generate.py
```

The manifest holds 525 scenarios. 369 are captured and 156 are non-captured: 21
`covered-by-feature-test`, 134 `non-v1-parity` and 1 `v2-only`. All 369 captured
scenarios compare zero-diff against their committed references. Captured
scenarios cover the dock pill and clock renders, the files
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
  focus states call `grab_focus` on the entry. Captures use the live 96 dpi
  setting; the existing promptd and polkit references stay byte-identical.
- `notifications-*` renders the old `NotificationCard` for popup states and the
  old `Centre` component for the centre states, with fixture history seeded into
  the notification state and a fixed clock. Popup and centre captures snapshot
  the full v1 window (`TINSHELL_HARNESS_TARGET=window`) at 96 dpi, so popup
  references include the 8 px top column margin and centre references are the
  live 500 logical px wide natural-height panel. Popup image and action-hover
  states, centre action-row, image, DND-off, restored, grouped-app, row-hover,
  row-selected and scrolled states use the same fixtures. The scrolled state
  repeats the generated samples with distinct ids so the history exceeds the
  centre height cap. Entrance frames set a fixed monotonic clock to the sampled
  phase so the card's own tick callback paints that frame opacity; the zero
  frame has no render node and is recorded as a zeroed transparent premultiplied
  frame after the window paint retries settle. The `notification-popup-in-*`
  alias rows record the same entrance frames.
- `clipboard-*` writes generated history entries, pinned ids and the fixture image
  into the isolated data directory, then mounts the old `Picker` component and
  drives its control interface. Captures snapshot the full v1 window at 96 dpi,
  so the card fills the natural 512 logical px wide window (500 px content plus
  6 px card padding on each side). The selected-row state sends the old entry key
  controller a Down key event; the row-hover state sets `PRELIGHT` on the first
  row; the scrolled state repeats the generated text samples with distinct ids
  so the list exceeds the card height cap.
- `keyboard-*` mounts the old `Main` component and selects the standard or thumbs
  layout. Monitor width comes from the pinned `hyprctl` fixture stub. Captures
  snapshot the full v1 window at 96 dpi, including the `keyboard-root` 8 px top
  and bottom padding (246 logical px tall for five 38 px rows). Modifier states
  emit the old shift or caps key gesture; hover sets `PRELIGHT` on the `a` key;
  pressed emits the `a` key gesture without release. The scratch `PATH` carries
  a no-op `ydotool` stub so key gestures never send synthetic input.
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
  Captures snapshot the full v1 window at 96 dpi, so headers, places rail,
  preview pane and action bar use the live inherited 13.333 px font.
- `notes-*` mounts the old note window factory with generated text in an
  isolated XDG tree. Large, small and scrolled note states use the old config
  and scroll adjustment. Captures snapshot the full v1 window at 96 dpi with
  the live inherited 13.333 px text size and overlay scrollbar visible only on
  the scrolled state.
- `files-*` mounts the old browser window over a generated listing on a private
  64 MiB tmpfs at `/tmp/tinshell-harness-files` with fixed mtimes. Preview,
  hidden, selected, hover, path-edit, error and scrolled states use the old
  window controls and state stores. Captures snapshot the full v1 window at
  96 dpi and pin the breadcrumb scroller at its start so short paths do not
  race the old idle scroll.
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
  off, Noto Sans 10, dpi 172032; copied into the temporary
  `XDG_CONFIG_HOME`. Notification, clipboard, keyboard, promptd/polkit, portal,
  notes and files captures override the fixture to 98304 (96 dpi) to match the
  Wayland settings portal that overrides the host setting for live windows.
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
| Dock, applets, menus and clocks | 232 | `dock-render` through `tinshell_dock::fixture::render_scenario`, which calls production `render_scene_png` and `render_menu_png`; committed `production_dock_fixtures_match_v1_pixels` compares all 232. The oracle fails if `dock-render` returns to a fixture-only or menu scenario renderer. |
| Slice clocks and files card | 7 + 1 | `tinshell-slice render` writes `slice-clock-*` and `files-card-default`. The slice crate is not linked by production apps, so these 8 are slice-only coverage. |
| Launcher | 13 | `launcher-render` through `tinshell_launcher::fixture::scenarios`, which calls production `LauncherWindow::render_png`; committed `production_renderer_matches_every_captured_launcher_reference` compares all 13 through the same production window path. Launcher captures target the full v1 GtkWindow (`TINSHELL_HARNESS_TARGET=window`), so each reference includes the outer card's 6 px padding. The oracle fails if `launcher-render` returns to a fixture-only scenario renderer. |
| Notifications and centre | 26 | `notifications-render` through `tinshell_notifications::fixture::scenarios`, which calls production `PopupSurfaceState::render_png` and `CentreState::render_png`; committed `production_renderer_matches_every_captured_notification_reference` compares all 26 through the same production paths. The oracle fails if `notifications-render` returns to a fixture-only scenario renderer. |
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

The notifications crate also commits ten live popup references under
`harness/expected/v1/notifications-popup-live-*.png` for no-icon, desktop-entry,
theme-icon, image, actions, wrapped-body, long-summary, wrapped-action and
hover-close states. `fixture::live_scenarios` builds those entries through
`NotificationStore::accept` and compares them with
`production_renderer_matches_live_popup_references`; the same scenarios are
captured from the v1 tree by `capture-v1.sh`. They are crate reference tests
outside the manifest counts.

The production dock, launcher and notifications renderers cover those captured
families. Non-captured scenario dispositions are classified in the next section;
live and staging verification, workspace test counts and the source stamp are
recorded in `parity.md` and `progress.md`. Host-side frame cadence measurement
through `<instance> debug frames` writes `frame-runs.tsv` at runtime and has no
pixel scenario.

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
PASS differing_pixels=0 total_pixels=211680 dimensions=720x294
PASS differing_pixels=0 total_pixels=824000 dimensions=1000x824
PASS differing_pixels=0 total_pixels=409600 dimensions=1024x400
PASS differing_pixels=0 total_pixels=1416960 dimensions=2880x492
PASS differing_pixels=0 total_pixels=512928 dimensions=936x548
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

- Captures mount the reference applets on a shared broadway surface with fixed
  backend samples and do not mount live hardware state.
- Portal and files captures run in private mount namespaces with fixed tmpfs
  fixtures. On a host without unprivileged user namespaces those captures fail
  instead of producing varying free-space lines.
- The broadway display is 1024x768 logical, so clipboard and launcher widths
  derive from 1024 logical pixels while the keyboard width is pinned to 1440.
- The Cairo tier composes the paint primitives with fixed geometry and values;
  it does not mount the full applet widgets.
- `Gsk.CairoRenderer` is the canonical pixel comparison baseline. `compare-gsk.sh`
  records the GL comparison as evidence only.
- The nested compositor output size is constrained by the parent compositor's
  window placement. Card geometry is pinned by a Hyprland window rule.
- The manifest has no compositor blur or wallpaper scenario; those defaults are
  metadata only.
- No user config, clipboard, notification, session or image data is used as a
  fixture. All fixtures are generated or copied from shipped defaults.

## Non-captured scenario dispositions

The 525 manifest scenarios carry one of four status values. 369 are `captured`
with committed v1 reference images and zero-differing-pixel comparisons. The
other 156 have no v1 reference image and carry an explicit disposition:

- `covered-by-feature-test`: 21 rows. v1 has the state or surface, but a
  deterministic v1 Cairo capture is not feasible through the read-only v1 tree.
  Production v2 feature or render tests cover the behaviour.
- `non-v1-parity`: 134 rows. v1 has no corresponding state, surface or mode.
  No v1 reference image can exist for these rows. Production v2 tests are cited
  where the comparable v2 behaviour exists.
- `v2-only`: 1 row. v2 renders a state that v1 does not have, covered by a
  production v2 fixture-backed test.
- `remaining-live-only`: 0 rows. Live-only verification gaps outside the pixel
  matrix are recorded in `parity.md`.

No non-captured row claims a v1 pixel reference or v1 pixel parity.

### covered-by-feature-test rows

- Dock move drag and snap: `dock-move-dragging-t100ms`,
  `dock-move-dragging-t200ms`, `dock-move-committed-snap`. v1 evidence:
  `apps/dock/dock-row.ts` pointer and touch drag handlers and `endMoveDrag`,
  `flyTo` and `commitMove` over `apps/dock/config.defaults.json`
  `timing.moveSnap` (200 ms); the manifest pins no pointer path and the
  committed fly has no phase. v2 tests:
  `tinshell-dock/src/row.rs::move_mode_drag_touch_uses_increments_and_pointer_uses_absolute`,
  `move_release_snaps_nearest_and_commit_reports_rebuild`,
  `move_timeout_exits_and_rebuild_reports_on_changed_position` and
  `tinshell-dock/src/render.rs::row_scene_covers_default_reveal_and_move_states`.
- Dock clock reappear: `dock-clock-reappear-t0ms`,
  `dock-clock-reappear-t1000ms`, `dock-clock-reappear-t2000ms`. v1 evidence:
  `apps/dock/Overflow.tsx` `updateClockState` and `animateClockFade` arm a
  `reappearMs` (2000 ms) timer and fade over `timing.pillAnim`, so the manifest
  phases do not map onto the timer-plus-fade timeline. v2 tests:
  `tinshell-dock/src/clock.rs::timeline_hides_reappears_and_expires_readout` and
  `reappear_fade_frames_render_hidden_mid_and_visible_states`.
- Notification popup exit: `notifications-popup-exit-t0ms`,
  `notifications-popup-exit-t80ms`, `notifications-popup-exit-t160ms`,
  `notification-popup-out-f0-t0ms`, `notification-popup-out-f5-t80ms`,
  `notification-popup-out-f10-t160ms`. v1 evidence:
  `apps/notifications/Popups.tsx` collapses the card in a `Gtk.Revealer` C
  frame-clock transition outside the JS tick driver. v2 test:
  `tinshell-notifications/src/popups.rs::exit_phase_render_clips_the_collapsing_card`.
- Annotate popovers: `annotate-colour-picker`, `annotate-line-width`. v1
  evidence: `apps/annotate/window.tsx` creates separate `Gtk.Popover` surfaces
  outside the window widget snapshot. v2 tests:
  `tinshell-annotate/src/render.rs::popovers_and_hover_change_the_frame`,
  `tinshell-annotate/src/layout.rs::popover_layout_builds_chip_and_width_boxes`
  and `width_popover_updates_live_config_and_persists_once_on_close`.
- Media video and controls: `media-video-playing`, `media-video-paused`,
  `media-controls-hover`. v1 evidence: `apps/media/window.tsx` paints a live
  playbin3 video paintable and fades transport controls over a live frame on
  motion; the manifest has no pinned video fixture. v2 tests:
  `tinshell-media/src/gstreamer.rs::video_appsink_delivers_rgba_frames_without_audio`,
  `tinshell-media/src/render.rs::transport_video_frame_fits_within_the_window_without_stretching`,
  `transport_hidden_controls_leave_the_picture_clear`,
  `partial_controls_opacity_alpha_blends_the_overlay`,
  `tinshell-media/src/window.rs::controls_fade_in_and_out_on_the_auto_hide_timer`,
  `tinshell-media/src/app.rs::controls_tick_fades_out_after_the_auto_hide_timeout`,
  `pointer_hover_clicks_zoom_filename_and_scrub_transport` and
  `tinshell-media/src/render.rs::viewer_footer_layout_matches_spec_and_hover_changes_pixels`.
- Greeter preview and strip: `greeter-preview-login`, `greeter-preview-lock`,
  `greeter-strip-default`, `greeter-strip-values`. v1 evidence:
  `apps/greeter/dev/preview.tsx` is a 960x640 window with the full card and
  strip; `apps/greeter/strip/Strip.tsx` and `backend.ts` mount applets and gate
  cells on live sysfs, proc and session socket readings. v2 tests:
  `tinshell-greeter/src/app.rs::production_preview_and_strip_fixtures_match_expected_images`,
  `tinshell-greeter/src/render.rs::preview_window_size_scales_the_same_card`,
  `strip_renders_deterministic_cells_and_values_change_pixels`,
  `full_login_with_strip_paints_bottom_centre_icons` and
  `tinshell-greeter/src/strip.rs::strip_cells_gate_on_samples_follow_media_and_keep_power`.

### v2-only rows

- `greeter-lock-unlocking`: v1 `apps/greeter/login/window.tsx` submits and
  calls unlock directly with no unlocking progress state. v2 test:
  `tinshell-greeter/src/render.rs::unlocking_progress_dims_the_card_and_preview_lock_stays_transparent`.

### non-v1-parity rows

Dock (59 rows):

- Closed pill hover: `dock-pill-bottom-middle-hover`,
  `dock-pill-bottom-left-hover`, `dock-pill-bottom-right-hover`,
  `dock-pill-top-middle-hover`, `dock-pill-top-left-hover`,
  `dock-pill-top-right-hover`, `dock-pill-left-middle-hover`,
  `dock-pill-left-top-hover`, `dock-pill-left-bottom-hover`,
  `dock-pill-right-middle-hover`, `dock-pill-right-top-hover`,
  `dock-pill-right-bottom-hover`. v1 evidence: `apps/dock/dock-row.ts`
  `DIAL_APPLETS` and `effectiveHidden` park battery, volume and brightness in
  auto mode, so the closed volume row has no icon to hover; hover opens an
  applet panel (`common/applets/surface/surface.ts`), not a closed-row fade.
  v2 tests: `tinshell-dock/src/row.rs::auto_mode_parks_dial_applets_at_every_position_and_show_mode_never_reveals`,
  `auto_mode_parks_status_and_dial_applets_then_reveals` and
  `tinshell-dock/src/render.rs::live_volume_frames_render_growth_and_ring_crossfade`.
- Overflow show collapse: `dock-overflow-show-collapsed-t0ms`,
  `dock-overflow-show-collapsed-t150ms`, `dock-overflow-show-collapsed-t300ms`.
  v1 evidence: `apps/dock/dock-row.ts` `effectiveHidden` returns false in show
  mode and the reveal session only fans out hidden applets, so no reveal or
  collapse session exists. v2 tests:
  `tinshell-dock/src/row.rs::auto_mode_parks_dial_applets_at_every_position_and_show_mode_never_reveals`
  and `tinshell-dock/src/app.rs::overflow_visibility_transitions_resize_pill_band_to_visible_entries`.
- Battery variants: `applet-battery-variant-6`, `applet-battery-variant-9`.
  v1 evidence: `common/applets/battery/charge-counter.ts` and `index.ts` run
  the counter only while plugged idle (`Full` or `Not charging`) and have no
  unavailable state; the greeter gates the cell before mounting. v2 tests:
  `tinshell-applets/src/applets/battery.rs::charge_counter_stamps_resumes_and_clears`,
  `low_warning_latch_handles_crossing_charging_and_restart` and
  `tinshell-dock/src/clock.rs::battery_bands_split_at_cap_and_status`.
- Media variants: `applet-media-variant-6`, `applet-media-variant-7`,
  `applet-media-variant-9`. v1 evidence: `common/applets/media/index.ts` has
  no previous or next hover action on the closed applet; a missing player
  despawns the applet leaving no window. v2 tests:
  `tinshell-dock/src/host.rs::live_dock_models_follow_backend_samples_and_panel_selection`
  and `tinshell-media/src/render.rs::transport_placeholder_paints_and_album_art_fills_the_frame`.
- Screengrab states: `applet-screengrab-capture-mode-step-2`,
  `applet-screengrab-still-3`, `applet-screengrab-video-4`,
  `applet-screengrab-menu-open-8`, `applet-screengrab-settings-open-9`,
  `applet-screengrab-after-capture-10`. v1 evidence:
  `common/applets/screengrab/index.ts` has closed idle and recording states
  only; capture and settings are separate `menu.tsx` and `capture-run.ts`
  surfaces, and the menus have committed references under `dock-menu-*`. v2
  tests: `tinshell-dock/src/host.rs::menu_window_renders_live_content_for_each_menu_kind`,
  `tinshell-dock/src/commands.rs::menu_commands_toggle_and_capture_respects_show_dock`,
  `screengrab_capture_runs_stills_video_and_cancel_from_fake_backend`,
  `tinshell-dock/src/host.rs::screengrab_settings_inline_entries_edit_commit_cancel_and_keep_controls`
  and `menu_pointer_scrolls_settings_and_toggles_rows_and_capture_overlay_runs_still`.
- Wifi step glyphs: `applet-wifi-wifiOff-13`, `applet-wifi-wifiOn-14`,
  `applet-wifi-wifiReconnect-15`, `applet-wifi-wifiOpen-16`,
  `applet-wifi-idle-17`. v1 evidence: `common/applets/wifi/index.ts` maps those
  glyph names to menu step actions, not closed-icon states; `idle` has no
  visual state. v2 tests: `tinshell-dock/src/menu.rs::wifi_menu_model`,
  `tinshell-dock/src/host.rs::menu_window_renders_live_content_for_each_menu_kind`,
  `wifi_menu_row_click_opens_password_entry_and_submit_connects`,
  `tinshell-dock/src/commands.rs::menu_commands_toggle_and_capture_respects_show_dock`
  and `tinshell-dock/src/app.rs::backend_push_updates_refresh_workspace_wifi_and_tablet_models`.
- Bluetooth step glyphs: `applet-bluetooth-bluetoothOff-3`,
  `applet-bluetooth-bluetoothOn-4`, `applet-bluetooth-bluetoothReconnect-5`,
  `applet-bluetooth-bluetoothOpen-6`. v1 evidence:
  `common/applets/bluetooth/index.ts` and `menu.tsx` use those glyphs for
  open-panel step actions, not closed icon states. v2 tests:
  `tinshell-dock/src/menu.rs::bluetooth_menu_model`,
  `tinshell-dock/src/host.rs::menu_window_renders_live_content_for_each_menu_kind`
  and `tinshell-dock/src/commands.rs::menu_commands_toggle_and_capture_respects_show_dock`.
- Workspaces tablet row: `applet-workspaces-variant-12`. v1 evidence:
  `common/applets/workspaces/index.ts` treats tablet mode false as deactivated
  and hidden, so the applet paints no window. v2 tests:
  `tinshell-applets/src/domains/events.rs::workspace_event_lines_carry_only_named_workspace_ids`,
  `tinshell-dock/src/app.rs::backend_push_updates_refresh_workspace_wifi_and_tablet_models`
  and `tinshell-dock/src/render.rs::row_scene_covers_default_reveal_and_move_states`.
- Keyboard tablet rows: `applet-keyboard-tablet-on-2`,
  `applet-keyboard-tablet-off-3`. v1 evidence:
  `common/applets/keyboard/index.ts` tablet visibility toggles deactivation and
  paints the same fixed glyph; tablet-off hides the applet. v2 test:
  `tinshell-dock/src/host.rs::keyboard_step_actions_call_keyboard_domain_when_enabled_and_tablet_active`.
- Power rows: `applet-power-sleepBlocked-2`, `applet-power-sleepAllowed-3`,
  `applet-power-menu-hover-5`, `applet-power-menu-hover-6`,
  `applet-power-menu-hover-7`. v1 evidence:
  `common/applets/power/index.ts` paints sleepBlocked and sleepAllowed only for
  lockSession inhibit state and its step panels have no pointer hover state;
  `common/applets/lockSession/index.ts` owns those glyphs. v2 tests:
  `tinshell-applets/src/domains/power.rs::inhibit_toggle_persists_and_releases_handle`,
  `take_events_reports_inhibit_transitions`,
  `session_actions_spawn_and_lifecycle_actions_report_failure` and
  `tinshell-dock/src/host.rs::live_dock_models_follow_backend_samples_and_panel_selection`.
- Clock transient readouts: `dock-clock-transient-cpu`,
  `dock-clock-transient-ram`, `dock-clock-transient-temp`,
  `dock-clock-transient-uptime`. v1 evidence: `apps/dock/Overflow.tsx` declares
  transient readout sources as volume and brightness only, with battery as the
  idle readout. v2 tests:
  `tinshell-dock/src/host.rs::clock_dial_shows_transient_volume_readout_in_readout_mode`
  and `tinshell-dock/src/clock.rs::timeline_hides_reappears_and_expires_readout`.
- Missing menu states: `dock-menu-wifi-reconnect`,
  `dock-menu-wifi-forget-confirm`, `dock-menu-bluetooth-reconnect`,
  `dock-menu-screengrab-settings-toggle-on`,
  `dock-menu-screengrab-settings-toggle-off`. v1 evidence:
  `common/applets/wifi/menu.tsx` has no reconnect row and forgets immediately;
  `common/applets/bluetooth/menu.tsx` has no reconnect state;
  `common/applets/screengrab/menu.tsx` renders the four settings toggle rows
  together without a single-toggle state. v2 tests:
  `tinshell-dock/src/host.rs::menu_window_renders_live_content_for_each_menu_kind`,
  `menu_pointer_scrolls_settings_and_toggles_rows_and_capture_overlay_runs_still`
  and `tinshell-dock/src/host.rs::screengrab_settings_inline_entries_edit_commit_cancel_and_keep_controls`.
- Transparent input-only layers: `dock-menu-scrim-open`,
  `dock-menu-scrim-closing-t90ms`, `dock-corner-idle`,
  `dock-corner-pressed`. v1 evidence: `apps/dock/identity.ts` names the menu
  scrim namespace and `common/applets/panel-framework.tsx` creates the
  corner-cancel window as input-only transparent layers that paint nothing. v2
  tests: `tinshell-dock/src/host.rs::dock_window_bindings_set_explicit_input_regions_for_hidden_and_open_layers`,
  `tinshell-dock/src/surface.rs::menu_corner_and_overlay_specs_use_frozen_sizes`,
  `input_region_wraps_capture_region` and
  `tinshell-dock/src/input.rs::pointer_hover_opens_immediately_and_press_opens_explicitly`.
- Hover fade: `dock-hover-fade-f0-t0ms`, `dock-hover-fade-f5-t90ms`,
  `dock-hover-fade-f11-t180ms`. v1 evidence:
  `common/applets/surface/surface.ts` hover opens the applet panel after the
  leave grace and has no separate closed-row hover fade. v2 test:
  `tinshell-dock/src/render.rs::live_volume_frames_render_growth_and_ring_crossfade`.

Launcher (17 rows):

- `launcher-querying`, `launcher-results-files`, `launcher-history`,
  `launcher-scroll-history`, `launcher-history-long-content`,
  `launcher-time-parsing`, `launcher-preview-open`, `launcher-preview-image`,
  `launcher-results-empty-long-content`, `launcher-calculator-long-content`,
  `launcher-emoji-grid-long-content`, `launcher-open-f0-t0ms`,
  `launcher-open-f9-t150ms`, `launcher-open-f18-t300ms`,
  `launcher-close-f0-t0ms`, `launcher-close-f9-t150ms`,
  `launcher-close-f18-t300ms`. v1 evidence:
  `apps/launcher/Launcher.tsx`, `combiner.ts` and `sources/` run ordinary app
  search synchronously, have no history view, stored history list, preview
  pane, file search source for ordinary queries or long-content fixtures, and
  toggle window visibility directly with no open or close animation; the time
  source needs a zone or time phrase. v2 tests:
  `tinshell-launcher/src/window.rs::rendered_history_and_busy_states_are_deterministic`,
  `rendered_states_are_deterministic_pngs`,
  `animated_height_eases_endpoints_and_stays_monotonic`,
  `tinshell-launcher/src/host.rs::query_history_persists_versioned_dev_state_and_reloads`,
  `tinshell-launcher/src/combiner.rs::time_source_answers_through_the_combiner`
  and `tinshell-launcher/src/v1_render.rs::production_renderer_matches_every_captured_launcher_reference`.

Notifications (5 rows):

- `notifications-centre-clear-confirm`, `notifications-centre-open-f150ms`,
  `notifications-centre-open-f0-t0ms`, `notifications-centre-open-f9-t150ms`,
  `notifications-centre-open-f18-t300ms`. v1 evidence:
  `apps/notifications/Centre.tsx` clears all entries immediately and toggles
  the centre window visibility directly with no open fade. v2 tests:
  `tinshell-notifications/src/centre.rs::centre_render_png_is_deterministic_and_tracks_states`,
  `centre_geometry_follows_the_v1_scene_and_surface_bounds` and
  `tinshell-notifications/src/commands.rs::dismiss_forget_invoke_and_history_commands_match_replies`.

Clipboard (8 rows):

- `clipboard-preview-open`, `clipboard-preview-image`,
  `clipboard-persist-images-on`, `clipboard-persist-images-off`,
  `clipboard-delete-confirm`, `clipboard-open-f0-t0ms`,
  `clipboard-open-f9-t150ms`, `clipboard-open-f18-t300ms`. v1 evidence:
  `apps/clipboard/Picker.tsx` and `preview.ts` route an image preview by
  spawning the media viewer and have no picker preview view; persist-images has
  no picker visual state; delete runs immediately; window visibility toggles
  directly with no open animation. v2 tests:
  `tinshell-clipboard/src/picker.rs::preview_route_uses_media_new_and_absolute_path`,
  `tinshell-clipboard/src/capture.rs::persist_images_false_skips_image_and_still_tries_text`,
  `tinshell-clipboard/src/commands.rs::clear_delete_pin_unpin_and_errors_follow_store_rules`
  and `tinshell-clipboard/src/picker.rs::render_picker_png_is_deterministic_for_every_state`.

Keyboard (17 rows):

- `keyboard-standard-ctrl`, `keyboard-standard-alt`,
  `keyboard-standard-meta`, `keyboard-thumbs-caps`, `keyboard-thumbs-ctrl`,
  `keyboard-thumbs-alt`, `keyboard-thumbs-meta`, `keyboard-repeat`,
  `keyboard-touch`, `keyboard-show-f0-t0ms`, `keyboard-show-f4-t75ms`,
  `keyboard-show-f9-t150ms`, `keyboard-show-f14-t225ms`,
  `keyboard-show-f18-t300ms`, `keyboard-hide-f0-t0ms`,
  `keyboard-hide-f4-t75ms`, `keyboard-hide-f9-t150ms`. v1 evidence:
  `apps/keyboard/layouts`, `keys`, `Main.tsx` have no ctrl, alt or meta active
  modifier state and the thumbs layout has no caps, ctrl, alt or meta keys;
  repeat and touch are input routing with no separate visual state; visibility
  toggles directly with no show or hide animation. v2 tests:
  `tinshell-keyboard/src/app.rs::modifiers_text_and_actions_emit_expected_keys`,
  `repeat_runs_after_delay_stops_on_release_and_hide`,
  `simultaneous_pointer_and_touch_presses_are_independent`,
  `touch_drag_swipes_without_setting_hover` and
  `tinshell-keyboard/src/render.rs::render_states_change_pixels_on_pressed_and_shift_keys`.

Promptd and polkit (14 rows):

- `promptd-confirm-typed`, `promptd-confirm-focus-input`,
  `promptd-choice-typed`, `promptd-choice-focus-input`,
  `promptd-attempts-remaining`, `promptd-locked-out`,
  `promptd-timeout-warning`, `promptd-button-disabled`,
  `promptd-form-validation-error`, `promptd-close-f0-t0ms`,
  `promptd-close-f5-t90ms`, `promptd-close-f11-t180ms`,
  `polkit-approval-timeout`, `polkit-approval-cancelled`. v1 evidence:
  `apps/promptd/Prompt.tsx` has no entry in confirm or choice, no attempt
  counter or lockout view, no timeout warning, no disabled confirm button, no
  form validation error state and no close animation; `apps/polkit/app.ts` and
  `agent.ts` close or return an error on timeout or cancel with no prompt view.
  v2 tests: `tinshell-promptd/src/state.rs::wrong_password_retries_red_then_fails_on_third_attempt`,
  `tinshell-promptd/src/state.rs::validation_locks_input_and_times_out_at_eight_seconds`,
  `tinshell-promptd/src/ui.rs::locked_dialog_ignores_clicks_and_number_submit_stays_open_on_bad_text`,
  `tinshell-promptd/src/state.rs::confirm_choice_and_form_return_expected_outcomes`,
  `form_fields_move_focus_and_keep_independent_autofill`,
  `tinshell-promptd/src/path.rs::disabled_autofill_ignores_tab`,
  `tinshell-promptd/src/render.rs::every_dialog_kind_and_error_state_renders_deterministically`
  and `tinshell-polkit/src/agent.rs::helper_timeout_and_transport_errors_keep_dismissal_mapping`.

Portal, notes, files, annotate and media (11 rows):

- `portal-loading`: v1 `apps/portal/window.tsx` enumerates the listing
  directly with no loading view. v2 test:
  `tinshell-portal/src/bin/portal-render.rs::captured_portal_scenarios_match_committed_references`.
- `notes-markdown-preview`, `notes-session-list`, `notes-history`,
  `notes-hover-row`: v1 `apps/notes/Note.tsx` has no markdown preview, session
  list or history list; edit history is undo and redo only. v2 tests:
  `tinshell-notes/src/render.rs::render_png_is_deterministic_and_restoring_draws_nothing`,
  `scrolled_selection_and_revealed_states_render_distinct_deterministic_pngs`
  and `tinshell-notes/src/editor.rs::typing_tracks_history_and_throttled_save_writes_content_and_chain`.
- `files-loading`: v1 `apps/files/window.tsx` enumerates directories directly
  with no loading view. v2 tests:
  `tinshell-files/src/reference_tests.rs::captured_files_window_scenarios_match_v1_reference_pixels`.
- `annotate-clear-confirm`: v1 `apps/annotate/window.tsx` clear runs
  immediately with no confirm state. v2 test:
  `tinshell-annotate/src/editor.rs::undo_redo_and_clear_follow_stack_semantics`.
- `media-rotated-90`, `media-fullscreen`, `media-loading`, `media-error`: v1
  `apps/media/window.tsx` has no rotation or fullscreen control, no loading
  view and logs load errors without an error view. v2 tests:
  `tinshell-media/src/render.rs::transport_placeholder_paints_and_album_art_fills_the_frame`
  and `tinshell-media/src/gstreamer.rs::invalid_media_reports_an_error_and_stop_clears_the_pipeline`.

Greeter (3 rows):

- `greeter-login-sessions-open`, `greeter-login-power-hover`,
  `greeter-login-error-shake-f75ms`. v1 evidence:
  `apps/greeter/login/card.tsx` and `sessions.tsx` keep the session rows
  visible inline, provide no power control in the card and show static error
  text with a red mask, not a shake animation. v2 tests:
  `tinshell-greeter/src/app.rs::production_preview_and_strip_fixtures_match_expected_images`,
  `tinshell-greeter/src/render.rs::full_login_with_strip_paints_bottom_centre_icons`
  and `tinshell-greeter/src/auth_failure.rs::credential_failures_use_retry_wording`
  and `pam_reports_map_outcomes_to_card_lines`.
