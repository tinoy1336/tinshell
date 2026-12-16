# Deterministic pixel harness

This standalone crate and script set captures reference pixels from tinshell v1
and compares them with the new implementation. It is not part of the root Cargo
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
| `capture/capture-v1.sh` | Isolated tinshell v1 capture pipeline for every captured scenario. |
| `capture/snapshot-window.ts` | Shared GTK window snapshot helper with Cairo raw-buffer export. |
| `capture/render-v1-dock-pill.ts` | Renders the v1 dock paint primitives to a transparent Cairo image. |
| `capture/render-v1-card.ts` | Renders a v1 files card header through a GTK snapshot. |
| `capture/render-v1-promptd.ts` | Renders promptd dialogs and polkit password prompts. |
| `capture/render-v1-notifications.ts` | Renders notification popup cards and the control centre. |
| `capture/render-v1-clipboard.ts` | Renders clipboard picker states from fixture history. |
| `capture/render-v1-keyboard.ts` | Renders on-screen keyboard layouts. |
| `capture/render-v1-launcher.ts` | Renders launcher query, unit, URL and emoji states. |
| `capture/render-v1-portal.ts` | Renders the portal file chooser states. |
| `capture/compare-gsk.sh` | Compares `Gsk.CairoRenderer` with `Gsk.GLRenderer` in a nested compositor. |
| `fixtures/` | Pinned configs, fontconfig, font hashes, GTK settings, generated desktop entries, portal listing, Hyprland monitor fixture and generated test data. |
| `expected/v1/` | Committed reference captures for the captured scenarios. |
| `tests/smoke.sh` | End-to-end smoke test for capture, zero-diff pass and failure reporting. |
| `tests/make-synthetic.py` | Builds a mutated image and a cropped image for the smoke failure checks. |

## Requirements

- `cargo` and `rustc`
- `gjs`, `ags` 3.1, `gtk4-broadwayd` and `timeout`
- `python3` with Pillow and Cairo for capture conversion and the smoke test
- `unshare` with user and mount namespaces for the isolated portal fixture
- `Hyprland`, `hyprctl` and `grim` for `compare-gsk.sh`
- JetBrainsMono Nerd Font at `/usr/share/fonts/TTF/`, checked by
  `fixtures/fonts/fonts.sha256`

The tinshell v1 tree path is never recorded in this repository. Pass it with
`--v1-root DIR` or `TINSHELL_V1_ROOT`. The old tree is read only. Generated
bundles, XDG directories, `HOME`, caches and font caches stay inside a temporary
directory that is removed on exit.

## Pixel diff tool

Build and run:

```bash
cargo build --manifest-path harness/Cargo.toml --bin pixdiff
harness/target/debug/pixdiff EXPECTED ACTUAL --diff /tmp/out.diff.png
```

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

The manifest holds 525 scenarios. 50 are captured and 475 remain scaffold
entries. Captured scenarios cover the dock pill and clock renders, the files
card, promptd dialogs and error states, polkit prompts, notification popups and
the notification centre, clipboard picker states, keyboard layouts, launcher
states and portal chooser states. Every captured image is committed under
`harness/expected/v1/` at scale 2.

## Reference capture

```bash
harness/capture/capture-v1.sh \
  --v1-root "$TINSHELL_V1_ROOT" \
  --out /tmp/capture-out \
  dock-pill card promptd-askpass-default notifications-popup-normal \
  clipboard-history keyboard-standard-none launcher-results-apps portal-listing
```

Without scenario names it captures `dock-pill` and `card`. Render scripts are
bundled from the old tree with `ags bundle --gtk 4 -r "$V1_ROOT"`. Every
captured scenario in the manifest is accepted as an argument.

- `dock-pill` imports `@common/applets/backdrop`, `@common/applets/shared/draw-utils`
  and the pinned dock config, then paints a three-applet strip (volume 72,
  brightness 60, workspace 3) to a transparent ARGB32 surface at scale 2. The
  paint functions are the old tree's own functions.
- `card` builds the old `createCardHeader` controls and the old `cardAppCss`
  stylesheet for the files card, maps a fixed 320x165 window on
  `gtk4-broadwayd`, and renders `Gtk.WidgetPaintable` through
  `Gsk.CairoRenderer`.
- `clock-*` renders the slice clock scenarios with the old dock paint functions.
- `promptd-*` and `polkit-*` mount the old `Prompt` component under `createRoot`
  and drive its control interface with fixed payloads. Error states set the entry
  error class and warning note on the rendered widgets.
- `notifications-*` renders the old `NotificationCard` for popup states and the
  old `Centre` component for the centre states, with fixture history seeded into
  the notification state and a fixed clock.
- `clipboard-*` writes generated history entries, pinned ids and the fixture image
  into the isolated data directory, then mounts the old `Picker` component and
  drives its control interface.
- `keyboard-*` mounts the old `Main` component and selects the standard or thumbs
  layout. Monitor width comes from the pinned `hyprctl` fixture stub.
- `launcher-*` mounts the old `Launcher` component with generated desktop entries
  in the isolated data directory and sets the entry query text.
- `portal-*` builds the old chooser window through `createChooserWindow` with the
  pinned fixture folder. The chooser runs inside a private mount namespace with a
  fixed 64 MiB tmpfs at `/tmp/tinshell-harness-portal`, so the breadcrumb path
  and free-space status text are deterministic.

`capture-v1.sh` exports the old tree as `TINSHELL_HOME` so each app config store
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
- `fixtures/portal/listing/`: generated files and folder; the capture script
  copies them into the private tmpfs and sets fixed 2026-01-01T12:00:00Z mtimes.
- `fixtures/notifications/samples.json` and `fixtures/clipboard/samples.json`:
  generated notification and clipboard fixtures, with a fixed clock of
  2026-01-01T12:00:00Z.
- `GTK_THEME=adw-gtk3-dark`, `TZ=UTC`, `LANG=LC_ALL=C.UTF-8`,
  `GSETTINGS_BACKEND=memory`, `GSETTINGS_SCHEMA_DIR=/usr/share/glib-2.0/schemas`,
  and no session bus, `DISPLAY` or Wayland display.
- `gtk4-broadwayd` maps one 1024x768 display. The keyboard scenario pins its
  window width to the 1440 logical width from the monitor fixture; the clipboard,
  launcher and portal windows derive their widths from their old components.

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
manifest: 525 scenarios, 50 captured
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

- 50 of the 525 manifest entries are captured; the other 475 remain scaffold
  entries.
- Dock menus and applet panels are not captured. The old menu framework opens a
  pre-created layer-shell shell whose size is applied by delayed timers after
  map; `gtk4-broadwayd` maps it as a plain GTK window at the default size and
  the menu API returns no window handle. Applet panels draw inside the dock's
  shared dock window and need the live dock applet state. Both would need
  scaffolding outside the old component API, which cannot be added to the old
  tree.
- Captured milestone 2 states are a subset of their manifest matrices. Hover,
  pointer, scroll, keyboard-selection and transition states need input or state
  injection the old components do not expose through their control interfaces;
  promptd typed and focus variants are limited to the entry values captured.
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
