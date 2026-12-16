# tinshell v2 project contract

This repository is tinshell v2, the Rust rewrite of the tinshell v1 Hyprland
desktop shell. tinshell v1 is the old TypeScript, GTK4 and AGS tree, also called
the old tree. It is a read-only reference for behaviour. Its path is supplied by
the task brief and is never recorded in this repository.

Use `tinshell v2` where a project name is needed. Use `tinshell v1` or `the old
tree` for the reference implementation.

## Current state

Milestone 0 discovery and milestone 1 are complete: the Rust workspace, the
frozen shared interface crates, the deterministic pixel comparison harness and
the vertical slice in `crates/`.

## Architecture

The UI is a custom Rust shell with no GTK dependency.

- Wayland integration uses `layershellev` or `wayland-client` with
  `wayland-protocols` for layer-shell surfaces, XDG windows and popups, input
  panel, virtual keyboard, text input and IME. `sessionlockev` handles
  `ext-session-lock-v1`.
- All UI drawing uses `cairo-rs` 0.22.11 and `pangocairo` 0.22.9 against the
  system Cairo and Pango. Layout, widgets, styles and input handling are Rust.
- The UI stack evaluation compared the Rust Cairo/Pango path with the
  gjs/Pango/Cairo baseline on 352,000 pixels at scale 2 and found zero
  differing pixels. Renderers outside Cairo/Pango diverged: `tiny-skia` 0.12
  differed on 23,468 of 80,000 pixels, and `cosmic-text` 0.19 differed on
  17,479 of 240,000 pixels. `iced` with `iced_layershell` needs a `winit-core`
  version pin to compile and its renderers cannot meet the pixel target.
- `wgpu` 27.0.1 offscreen rendering works on the AMD iGPU. Use it for texture
  caching and compositing only where the sampled result stays identical to the
  Cairo reference. Avoid per-frame CPU rasterization for animated elements
  where a GPU path or cached texture remains pixel-identical.
- GTK CSS, GTK widget layout and `GSK_RENDERER=gl` are not used. The Rust
  layout and style engine must reproduce the measured geometry, colours, text
  metrics and decorations of every tinshell v1 surface.
- The deterministic reference harness renders fixed scenarios through the old
  Cairo/Pango path and, for full compositor checks, a headless or nested
  compositor. `gtk4-broadwayd` offscreen snapshots are also validated for old
  GTK widget captures. The canonical pixel comparison reference is the GTK
  Cairo renderer capture baseline, not the production GTK OpenGL renderer
  (`GSK_RENDERER=gl`). The measured Cairo-to-OpenGL delta on the files card is
  16,411 of 52,800 pixels, from antialiasing and alpha 128 versus 127, and is an
  internal GTK rendering detail. Tinshell v2 Cairo/Pango output must match the
  Cairo reference with zero differing pixels and no tolerances. Probes stay off
  the active workspace, use isolated environment directories and distinct names,
  and are cleaned up by exact process id.

## Approved decisions

- Notification popups use the shipped defaults: 15 s for normal urgency and
  8 s for low urgency. The notification centre uses width 500 with content
  height between 220 and 600.
- The keyboard `enabled` default is false in tinshell v2. This is an approved
  intentional divergence from the tinshell v1 effective default of true.
- The greeter binds volume and power-supply events locally, and volume reports
  no sink before login. Greeter config deployment seeds an absent file and
  preserves an existing file. Preview mode accepts `1`, `login` and `lock`; the
  old harness mode is replaced by the Rust test and pixel harness.
- Polkit replies report subject kind `unix-session` from both `polkit status`
  and `polkit register`.
- The tinshell v2 installer runs `loginctl enable-linger` for the session user.
- Tinshell v2 designs new CLI syntax and IPC. Every in-repo caller, including
  scripts, keybinds, clients, probes, units and generated rules, is updated to
  it. Installed promptd wrapper names keep their contracts for external tools.
- Promptd approval password validation uses libpam through the `astal-auth`
  service. Path-shaped placeholders seed text mode only. Approve payload
  `error` text renders in the dialog. The dialog stays locked during the cache
  re-check and Escape is blocked.
- The C boot splash program and its external asset contract stay. Asset
  prerequisites are listed in `parity.md`.
- The palette repository, revision and digest pin stay, along with the emoji
  Unicode and CLDR inputs and the digest and drift gates.
- The lock screen links system libpam. The polkit helper socket stays at
  `/run/polkit/agent-helper.socket`. The `/etc/pam.d/greetd` stack, including
  `pam_gnome_keyring`, stays unchanged.
- No external software consumes the old applets socket line protocol. Tinshell
  v2 replaces the wire syntax and updates every in-repo caller.
- The canonical pixel comparison reference is the GTK Cairo renderer capture
  baseline, not the production GTK OpenGL renderer (`GSK_RENDERER=gl`). The
  Cairo-to-OpenGL delta on the files card is 16,411 of 52,800 pixels, from
  antialiasing and alpha 128 versus 127, and is an internal GTK rendering
  detail. Tinshell v2 Cairo/Pango output must match the Cairo reference with
  zero differing pixels and no tolerances.

## Development isolation

During development the live tinshell v1 shell keeps running from its real paths.
A tinshell v2 development or test instance never reads or writes those paths.
Only the final switchover points tinshell v2 at the real paths and installed
names.

- Run development and test instances with isolated `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME`, `XDG_DATA_HOME`, `XDG_RUNTIME_DIR` and `XDG_CACHE_HOME`
  directories, or with explicit `TINSHELL_*` path overrides for a path that does
  not derive from XDG.
- Development instances use distinct IPC names, D-Bus names, layer namespaces
  and app ids. They never claim a name that live tinshell v1 holds, such as
  `org.freedesktop.Notifications`, the polkit agent registration slot,
  `org.freedesktop.impl.portal.desktop.tinshell-portal`,
  `org.mpris.MediaPlayer2.player`, a layer namespace or an app id.
- Development and test runs never write machine-global paths:
  `/var/lib/tinshell`, `/run/tinshell`, `/etc/greetd`, `/etc/pam.d/greetd`,
  `/usr/local/src/tinshell-splash`, `/usr/local/sbin/tinshell-boot-refresh`
  or shared `/tmp/tinshell-*` files. Fixtures use temporary directories and
  test overrides.
- Internal framework files are not user data. Lazy loaded sets, restore claims,
  build stamps and caches, and IPC runtime files use tinshell v2 equivalents
  with distinct development names while tinshell v1 is live.

## Switchover data compatibility

At switchover tinshell v2 reads existing user files in place. User-facing config
keys, state files and data formats stay compatible with tinshell v1, so existing
user data is not converted.

- Config files keep their paths, keys, defaults, bounds, tiers, open or closed
  schema rule and save behaviour. A key tinshell v1 migrates or prunes keeps the
  same result.
- User state and data files keep their paths and formats: per-app `state.json`
  files, notes session and history files, clipboard history, image blobs,
  thumbnails and pinned ids, note storage, local index data, greeter config and
  last-user files.
- Migrate a user-facing format only where the mechanism genuinely changes, and
  document the change in `parity.md` and here.

## Reference rules

- The old tree is read-only. Do not edit it, run `setup.sh`, run
  `apps/greeter/install.sh`, switch modes, or run any script that changes the
  installed system.
- Read the old root `AGENTS.md`, `CONTRIBUTING.md`, every app `AGENTS.md` and
  the shared specs before using that area as a reference. Cross-check claims
  against the old source. Record conflicts in `parity-open-questions.md`.
- Do not copy the old tree's prose, comments, names for internal mechanisms or
  generated framework files.
- Bound every shell command that could run without end. Never start a GUI app
  in the foreground. Keep scratch files under a temporary directory and delete
  them when done.
- Never read or print credentials, clipboard payloads, session history or
  other user content. Tests use generated fixtures.

## Repository documents

- `AGENTS.md`: this contract.
- `parity.md`: every user-visible feature, app, applet, command, config key,
  state file, generated artifact and machine integration, with a status column.
- `non-parity.md`: old framework and host mechanisms that are replaced, the
  replacement mechanism and the call sites that change.
- `parity-open-questions.md`: conflicts between old docs and old code, and
  resolved decisions with evidence.
- `progress.md`: what is done, in flight and blocked.

Update `parity.md` only with a test name and evidence. Update `progress.md` at
each milestone boundary and when a blocker appears.

## Layout and interfaces

The UI layer is custom Rust on Wayland and layer-shell with Cairo/Pango drawing
and no GTK dependency. The workspace layout and the interfaces frozen before
app work starts are the config store, command and IPC protocol, state
directories, logging, theme tokens, drawing primitives, window and layer-shell
abstractions, and service clients.

### Workspace crates

| Crate | Contract |
| --- | --- |
| `tinshell-paths` | XDG path resolution for config, state, data, cache, runtime and machine paths. Production paths match tinshell v1; `TINSHELL_DEV=1` refuses live paths and requires isolated XDG directories or `TINSHELL_*` overrides. Internal runtime files use `v2-` names while developing. |
| `tinshell-fs` | Atomic file replacement through a temporary file in the same directory and a rename. |
| `tinshell-config` | Schema-driven config store: draft-07 subset, closed and open roots, tier lookup, lenient initial load, atomic reload validation, save reconciliation against the file on disk, dotted paths and CLI coercion. |
| `tinshell-state` | Versioned per-app `state.json` store with key validators, dropping invalid values on load and rejecting invalid values on set. |
| `tinshell-theme` | Token values and palette parsing: derives every colour and geometry token from the pinned palette document, checks carrier records and pin digests, and maps drift, pin mismatch and render failure to exit codes 1 and 2. |
| `tinshell-draw` | Cairo and Pango primitives: rectangles, rounded rectangles, circles, arcs, linear gradients, opacity groups, frost fills, ring geometry, toy-text glyph centring and Pango layout metrics. |
| `tinshell-window` | Production and development layer namespaces and app ids, layer-surface descriptors, anchors, keyboard modes, margins, input regions, floating size rules, session-lock and input-panel descriptors. |
| `tinshell-log` | Tagged log lines with stderr, append-only file and tee sinks, best-effort `log_to`, and debug switch parsing. |
| `tinshell-ipc` | Length-prefixed JSON request and reply frames, versioned calls, structured error categories, exit-code rules, typed applets frames and envelopes, route map parsing and routing decisions. |
| `tinshell-services` | External service names for production and development, notification, portal file-chooser and polkit client traits, PAM authentication through system libpam, Hyprland command and event socket protocols, and systemd user unit command builders. |
| `tinshell-slice` | Milestone 1 vertical slice: dock pill with the clock applet, dock menu, floating card shell and header, deterministic Cairo/Pango PNG renders and the isolated Wayland host entry. |
| `tinshell-app` | Shared app runtime: calloop event loop, timer scheduling, service event channel, command registry over the new IPC protocol, shared `config get|set|reload|all` handlers, IPC listener and request bridge, deployment identity and paths, and Wayland layer-shell and XDG card window hosting through `tinshell-window`. |
| `tinshell-ui` | Shared Cairo/Pango widget toolkit: logical geometry and row/column layout, hit regions, hover/focus/press/scroll/key input routing, text and icon drawing, buttons, rows, scrolling lists, menus, text input editing, popup placement and deterministic headless PNG rendering. |
| `tinshell-dock` | Dock app scaffold: dock config schema and defaults, persisted `position` and `overflowMode` state, dock command routes, applet backend host and applets namespace registration. |
| `tinshell-applets` | Applet contract, one module file per applet in `src/applets/`, one OS-domain file per domain in `src/domains/`, backend dispatch and applets socket frame handler. |
| `tinshell-launcher` | Launcher app scaffold: config, emoji recents state, query source modules under `src/sources/`, command routes. |
| `tinshell-notifications` | Notifications app scaffold: config, DND state, in-memory live stack and history, inhibitor set, command routes. |
| `tinshell-clipboard` | Clipboard app scaffold: config, clipboard storage paths and metadata types, strict command argument rules, command routes. |
| `tinshell-keyboard` | Keyboard app scaffold: config with `enabled` default false, layout state, startup gate with disabled stub reply, command routes. |
| `tinshell-promptd` | Promptd app scaffold: closed config schema, prompt payload models, command routes. |
| `tinshell-polkit` | Polkit app scaffold: agent registration state with `unix-session` subject kind, command routes and external service names. |
| `tinshell-portal` | Portal app scaffold: config, FileChooser option model, impl name from service names, command routes. |

### Shared app runtime and UI framework

`crates/tinshell-app` owns the process runtime shared by every milestone 2 app:

- `AppEnv::resolve` resolves `Paths` and an `AppIdentity` for production or
  development names. Development names derive from `TINSHELL_HOST_INSTANCE` or
  the app default and never collide with production names.
- `Runtime` wraps a calloop event loop. It delivers `RuntimeEvent::Timer`,
  `RuntimeEvent::Service`, `RuntimeEvent::Window` and `RuntimeEvent::Ipc`.
  `Runtime::attach_ipc` binds `Paths::instance_socket_path` and forwards each
  client request to the app loop through a reply channel. `TimerQueue` is the
  deterministic timer model with the uint32 millisecond clamp.
- `Runtime::connect_wayland` attaches `calloop-wayland-source`, binds
  `wl_compositor`, `wl_shm`, `zwlr_layer_shell_v1` and `xdg_wm_base`, and hosts
  layer and XDG windows from `WindowSpec`. `create_window`, `present`,
  `set_input_region`, `set_keyboard_mode`, `set_visible` and `destroy_window`
  cover map, input region, keyboard mode and teardown. `WindowEvent` reports
  configure and close events.
- `CommandRegistry<S>` registers longest-prefix command routes with a function
  pointer per route. `Service<S>` handles `Call::Invoke`, `Ping`,
  `ListNamespaces`, `LazyStatus` and `Quit` and sends replies through IPC.
- `register_config_commands` implements `config get|set|reload` and optional
  `config all` over `ConfigApp` using `coerce_array_aware_value`.

`crates/tinshell-ui` owns drawing and interaction primitives app code uses:

- `UiStyle::from_theme` maps theme values to widget colours, radii and text
  sizes. `geometry`, `layout::Column` and `layout::Row` place widgets in
  logical pixels. `geometry::input_region` converts rectangles to `RectI`
  input regions.
- `HitMap` stores ordered interactive regions in topmost-last order.
  `UiInput::dispatch` routes pointer hover, press, release, click, scroll and
  key events and drives focus. Touch motion never updates pointer hover.
- `text`, `icon`, `button`, `row`, `scroll`, `menu`, `text_input` and `popup`
  provide the shared widgets and placement arithmetic. `ScrollState` exposes
  offset clamping, visible row ranges and scrollbar thumb geometry.
- `HeadlessSurface::render` and `render_png` render logical frames at a chosen
  scale to ARGB32 with stable PNG bytes for the comparison harness.

### Vertical slice

`crates/tinshell-slice` proves the shared crates on one path: a dock pill layer
surface with the clock applet, the dock menu layer surface and a floating card
window.

Deterministic PNG renders use the fixed clock reading 12:00:00, the shipped
dock defaults and scale 2:

```bash
cargo run --offline -p tinshell-slice -- render --out /tmp/tinshell-slice-renders
```

Output files and pixel sizes:

- `dock-clock-digital-stacked.png`, `dock-clock-digital-one-line.png`,
  `dock-clock-analogue-stacked.png`, `dock-clock-clean-stacked.png`,
  `dock-clock-transient-volume.png`, `dock-clock-hover.png` and
  `dock-clock-active.png`, 228x280 (114x140 logical at scale 2).
- `dock-menu-wifi-open.png` and `dock-menu-wifi-row-hover.png`, 760x840
  (380x420 logical at scale 2).
- `files-card-default.png`, 640x330 (320x165 logical at scale 2).

`--config PATH` reads a dock config document; omitted keys keep the shipped
defaults. `--surface all|dock|menu|card` filters the output set. `--scale N`
changes the pixel scale while geometry stays in logical pixels.

The development entry uses isolated directories and the names
`tinshell-v2-dev-slice-dock-pill`, `tinshell-v2-dev-slice-dock-menu` and
`io.Astal.files.v2dev.slice`:

```bash
cargo run --offline -p tinshell-slice -- run --isolated-dir /tmp/tinshell-slice-dev
```

The host entry connects to `WAYLAND_DISPLAY`, binds layer-shell and xdg-shell
and uploads Cairo buffers through `wl_shm`. Production names require
`run --production --allow-production` and `TINSHELL_SLICE_PRODUCTION=1`; never
use that gate while tinshell v1 is live.

Build and test commands:

```bash
cargo fmt --all -- --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
```

Preserve these contracts from the old system:

- Config files live at `~/.config/tinshell/<app>.json` with the same keys,
  validation rules, tiers and seed behaviour. Defaults match tinshell v1 except
  the approved `keyboard.enabled` default of false. Each schema keeps its
  open or closed rule: the root is closed for every user app except annotate
  and notes, which are open at the root, and map objects accept unknown child
  keys. Closed schemas reject unknown keys. Saves write only keys already in
  the file plus keys the session set. The greeter keeps its config under
  `/etc/greetd/tinshell-greeter/` and deploy seeds an absent file and preserves
  an existing one.
- State lives under `~/.local/state/tinshell/apps/<app>/state.json`. User data
  also lives at `~/.local/share/clipboard/`, the notes storage directory,
  `~/.local/share/notes/` by default, and
  `~/.local/share/tinshell/local-index/`. Machine files
  `/var/lib/tinshell/charge-cap` and `/var/lib/tinshell/plugged-since` stay
  world-readable and keep their scoped write rules. Exact paths and formats are
  in `parity.md`.
- One app owns each name: `org.freedesktop.Notifications`, the polkit agent
  slot, `org.freedesktop.impl.portal.desktop.tinshell-portal`, and each layer
  namespace or app id. Names that other software owns or calls stay unchanged.
- Every app operation carries its app prefix in the new CLI and IPC syntax.
  Promptd client wrappers keep their installed names and their fallback
  behaviour. All in-repo callers of the router, host and mode tools are
  updated to the new syntax.
- Window and layer names used by compositor rules stay unchanged.
- The C boot splash program and its external asset contract stay. The
  prerequisites are listed in `parity.md`.
- The palette repository, revision and digest pin stay, along with the emoji
  Unicode and CLDR inputs and the digest and drift gates. The lock screen links
  system libpam. The `/etc/pam.d/greetd` stack, including `pam_gnome_keyring`,
  and the polkit helper socket path stay unchanged.
- Lazy apps keep the 60 s unload grace, per-owner loaded-set memory, exclusive
  restore claim and failure drop behaviour. Loaded-set files and restore claims
  are internal framework files with tinshell v2 equivalents under distinct
  development names. Keep the rest of the invariants recorded in `parity.md`.

For details, use `parity.md`, `non-parity.md` and `parity-open-questions.md`.

## Writing style

Write plain, short sentences. One idea per sentence. In docs, contractions are
fine. In code comments, state what the code does or the one non-obvious reason
or trap. Do not write a comment longer than about three lines; move the rest to
this file or the owning document. Do not restate a function name in a comment.

Do not use inflated labels for important pieces, joinery metaphors for
connections, claims that one place is the only authority, intensifiers that
justify a choice, bug-group phrasing, the word from this project's
`parity.md` filename inside code comments, ALL-CAPS emphasis, bold labels
inside comments, or long em-dash chains. Name parts of the system by what they
do. The milestone brief carries the exact banned-word list and applies it to
every committed file; do not reproduce those words in a rule list. Do not put a
manifesto at the top of a file.

Comments and docs never record history, dates, reviewers, workers, sessions,
plans, discovery stories or removed code. State the constraint in the code's
own terms instead.

Use Canadian English: colour, behaviour, favour, honour, neighbour, centre,
grey, cancelled, labelled, dialogue, catalogue, defence, licence; use -ize
endings, never -ise. Write "artifact". Keep API names, protocol names, CSS and
GTK keys, and identifiers exactly as their owners define them.

Commit messages use `type(scope): lowercase imperative subject`, at most 100
columns, no trailing period. The body explains why the change is needed in
terms of the code. One trailer only: `Co-Authored-By: deepseek-flash`. Never
include a date, home path, hostname, credential or how the problem was found.

## Verification

Every change runs:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Rendered work also runs the pixel comparison harness against the GTK Cairo
renderer capture baseline and the feature tests for the affected app or applet.
Compare raw pixels and accept zero differing pixels with no tolerances. The
production GTK OpenGL renderer (`GSK_RENDERER=gl`) is not a reference. Do not use
model vision as pass or fail evidence. Run script and installation checks in the
new repository before claiming an integration works. Reference captures use
isolated environment directories and distinct names, stay off the active
workspace and clean up by exact process id.

Workspace tests cover path resolution in development and production modes,
config merge and validation rules, state stores, IPC framing and route exit
codes, theme token and palette checks, drawing geometry, window descriptors,
PAM code mapping, Hyprland event parsing, app runtime timers and IPC, widget
layout and input routing, headless render determinism, applet domain coverage,
and milestone 2 app config and command scaffolds. Slice geometry, token pixel
values and byte-identical PNG renders remain covered by `tinshell-slice`.
