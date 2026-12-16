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
| `manifest/scenarios.json` | 516 pinned scenarios with expected image paths and status. |
| `capture/capture-v1.sh` | Isolated tinshell v1 capture pipeline for the dock pill and card header. |
| `capture/render-v1-dock-pill.ts` | Renders the v1 dock paint primitives to a transparent Cairo image. |
| `capture/render-v1-card.ts` | Renders a v1 files card header through a GTK snapshot. |
| `capture/compare-gsk.sh` | Compares `Gsk.CairoRenderer` with `Gsk.GLRenderer` in a nested compositor. |
| `fixtures/` | Pinned configs, fontconfig, font hashes, GTK settings and generated test data. |
| `expected/v1/` | Committed reference captures for the captured scenarios. |
| `tests/smoke.sh` | End-to-end smoke test for capture, zero-diff pass and failure reporting. |
| `tests/make-synthetic.py` | Builds a mutated image and a cropped image for the smoke failure checks. |

## Requirements

- `cargo` and `rustc`
- `gjs`, `ags` 3.1, `gtk4-broadwayd` and `timeout`
- `Hyprland`, `hyprctl` and `grim` for `compare-gsk.sh`
- `python3` with Pillow for fixture generation and the smoke test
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

The capture script currently records two captured references:
`dock-pill-default` (228x280, transparent ARGB32 at scale 2) and
`files-card-default` (320x165, GTK `Gsk.CairoRenderer` under
`gtk4-broadwayd`).

## Reference capture

```bash
harness/capture/capture-v1.sh \
  --v1-root "$TINSHELL_V1_ROOT" \
  --out /tmp/capture-out \
  dock-pill card
```

Without scenario names it captures both. Both renderers are bundled from the
old tree with `ags bundle --gtk 4 -r "$V1_ROOT"`.

- `dock-pill` imports `@common/applets/backdrop`, `@common/applets/shared/draw-utils`
  and the pinned dock config, then paints a three-applet strip (volume 72,
  brightness 60, workspace 3) to a transparent ARGB32 surface at scale 2. The
  paint functions are the old tree's own functions.
- `card` builds the old `createCardHeader` controls and the old `cardAppCss`
  stylesheet for the files card, maps a fixed 320x165 window on
  `gtk4-broadwayd`, and renders `Gtk.WidgetPaintable` through
  `Gsk.CairoRenderer`.

Pinned capture inputs:

- `fixtures/fonts/fonts.conf`: JetBrainsMono Nerd Font first and mono fallback,
  antialias on, hinting on, hintstyle hintslight, autohint off, lcdfilter
  lcddefault, rgba none, embeddedbitmap on, font cache under `XDG_CACHE_HOME`.
- `fixtures/gtk-4.0/settings.ini`: dark theme, animations off, cursor blink
  off, Noto Sans 10, dpi 172032; copied into the temporary `XDG_CONFIG_HOME`.
- `fixtures/config/<app>.json`: copies of the v1 shipped defaults for every app.
- `fixtures/state/dock.json`: fixed dock state.
- `GTK_THEME=adw-gtk3-dark`, `TZ=UTC`, `LANG=LC_ALL=C.UTF-8`,
  `GSETTINGS_BACKEND=memory`, and no session bus, `DISPLAY` or Wayland display.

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

The smoke test checks the manifest, rebuilds `pixdiff`, captures both reference
scenarios into isolated temporary directories, compares both against the
committed images, then checks two failure paths:

1. A copy of the dock pill with three pixels changed at `(10,20)`, `(11,20)`
   and `(30,40)` must fail with exit 1, `differing_pixels=3`,
   `bbox=10,20,21,21`, and a written diff PNG.
2. A 227x279 crop must fail with exit 2 and a dimension mismatch line.

Last run result:

```text
manifest: 516 scenarios, 2 captured
PASS differing_pixels=0 total_pixels=52800 dimensions=320x165
PASS differing_pixels=0 total_pixels=63840 dimensions=228x280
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

- Only the dock pill and the files card header have captured expected images.
  The other 514 manifest entries are scaffold entries.
- The Cairo tier composes the old paint primitives with fixed geometry and
  values; it does not mount the full applet widgets.
- The broadway card capture uses `Gsk.CairoRenderer`, which is the canonical
  pixel comparison baseline. The GL comparison is recorded separately by
  `compare-gsk.sh` as evidence only.
- The nested compositor output size is constrained by the parent compositor's
  window placement. The card geometry is pinned by a Hyprland window rule, so
  captures do not depend on the output size.
- Compositor blur and wallpaper scenarios in the manifest are not captured yet.
- No user config, clipboard, notification, session or image data is used as a
  fixture. All fixtures are generated or copied from shipped defaults.
