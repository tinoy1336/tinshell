# tinshell v2 project contract

This repository is tinshell v2, the Rust rewrite of the tinshell v1 Hyprland
desktop shell. tinshell v1 is the old TypeScript, GTK4 and AGS tree, also called
the old tree. It is a read-only reference for behaviour. Its path is supplied by
the task brief and is never recorded in this repository.

Use `tinshell v2` where a project name is needed. Use `tinshell v1` or `the old
tree` for the reference implementation.

## Current state

Milestones 0 through 4 are complete: discovery, foundations, horizontal app
crates, lazy apps and greeter, and machine integration scripts, units,
generators, gates and reversible install helpers. The runtime binaries live in
`crates/tinshell-cli`. The host and greeter binaries present app windows through
`tinshell_app::bridge`, and the palette binary writes both token carriers under
`crates/tinshell-cli/assets/palette/`.

The pixel manifest holds 525 scenarios. 161 have committed references under
`harness/expected/v1/` and 364 remain `scaffold` with no reference image. All
161 captured scenarios re-render from the current workspace binaries with zero
differing pixels against the references: 85 dock, applet and clock; 11
annotate; 6 clipboard; 10 files; 6 greeter; 2 keyboard; 6 launcher; 3 media; 5
notes; 8 notifications; 3 polkit; 6 portal; 10 promptd. The owned crate tests
(portal, services, app, window, ui) and the CLI window integration tests pass.
A full workspace test run reports 1412 passed and one failing dock manifest
coverage test while the manifest and dock scenario list are out of step. The
script, rule, path and dry-run gates pass. See `parity.md` for the per-family
evidence and `progress.md` for open work.

Live host attach and input ran in an isolated fake Wayland compositor with
private XDG, HOME, runtime and D-Bus paths: dock layer windows mapped and
rendered, notifications centre took Escape and destroyed its window, promptd
accepted typed keys and returned the answer, and portal mapped its XDG window
over a private D-Bus OpenFile call and accepted a pointer hover and double
click. No production display, bus or state was touched. Portal chooser pointer
input is wired through the shared window bridge, and portal uses the shared
media preview store.

Known gaps: the 364 scaffold scenarios are not captured; live validation used
a fake Wayland compositor, so a real compositor configure path, layer-shell
keyboard interactivity and popup/parent behaviour are unverified; the host
marks every bridged window dirty each loop and redraws at loop cadence; portal
pointer input does not open the filter dropdown popup or preview-pane open
button; no compositor reload, service installation or switchover rehearsal has
run; the release stamp and release palette binary are not built; three tracked
`__pycache__` files sit under `harness/`; and the root `Cargo.lock` has
unstaged dependency entries.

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
| `tinshell-services` | External service names for production and development, notification, portal file-chooser and polkit client traits, PAM authentication through system libpam, greetd framing and client, the `Authenticator` interface, Hyprland command and event socket protocols, and systemd user unit command builders. |
| `tinshell-slice` | Milestone 1 vertical slice: dock pill with the clock applet, dock menu, floating card shell and header, deterministic Cairo/Pango PNG renders and the isolated Wayland host entry. |
| `tinshell-app` | Shared app runtime: calloop event loop, timer scheduling, service event channel, command registry over the new IPC protocol, shared `config get|set|reload|all` handlers, IPC listener and request bridge, deployment identity and paths, Wayland layer-shell, XDG card and session-lock window hosting through `tinshell-window`, and the `bridge` window attach and present API. |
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
| `tinshell-notes` | Notes app scaffold: open-root config, session state (`notes`, `closed`, `named`), history model and file paths, note window descriptor, command routes. |
| `tinshell-files` | Files app scaffold: closed-root config, hidden-filter state, directory entry and sort policy, preview pane state, browser window descriptor, command routes. |
| `tinshell-annotate` | Annotate app scaffold: open-root config, colour history state, tool and stroke model, export path helper, editor window descriptor, command routes. |
| `tinshell-media` | Media app scaffold: closed-root config, media-kind predicate, playback transport contracts, pipeline constraints, animated frame timing, zoom arithmetic, MPRIS identity, cascade titles, active transport selection, command routes. |
| `tinshell-greeter` | Greeter app scaffold: deployed config and dock config view, run modes, last-user state, login card state, greetd response handling, PAM failure wording, lock surface fallback, strip domains, logind power actions, deployment seed rule, boot splash contract and descriptors. |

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
  `wl_compositor`, `wl_shm`, `zwlr_layer_shell_v1`, `xdg_wm_base` and
  `ext_session_lock_manager_v1`, and hosts layer, XDG and session-lock windows
  from `WindowSpec`. `create_window`, `present`, `set_input_region`,
  `set_keyboard_mode`, `set_visible` and `destroy_window` cover map, input
  region, keyboard mode and teardown. `WindowEvent` reports configure and close
  events.
- `bridge` owns `WindowBinding`, the `WindowApplication` trait, the
  `WindowPresenter` trait and `WindowBridge`. The bridge creates host windows
  from an app's bindings, applies input regions, routes window events by stable
  key, presents dirty rendered frames and forwards output updates. `Runtime`
  implements `WindowPresenter`. Notes, files, annotate, media, dock, keyboard
  and greeter implement `WindowApplication`; notes, files, annotate and media
  expose last-window unload signals.
- `CommandRegistry<S>` registers longest-prefix command routes with a function
  pointer per route. `Service<S>` handles `Call::Invoke`, `Ping`,
  `ListNamespaces`, `LazyStatus` and `Quit` and sends replies through IPC.
- `register_config_commands` implements `config get|set|reload` and optional
  `config all` over `ConfigApp` using `coerce_array_aware_value`.
- `lazy` owns the lazy app lifecycle: `LazyAppSpec` and `LazyHost` mount,
  unmount, idle-unload and restore; `LoadedMemory` and `RestoreClaim` own the
  per-owner loaded-set files and exclusive restore claims. `ServiceHooks::with_loaded_apps`
  feeds `Call::LazyStatus`.

`crates/tinshell-ui` owns drawing and interaction primitives app code uses:

- `UiStyle::from_theme` maps theme values to widget colours, radii and text
  sizes. `geometry`, `layout::Column` and `layout::Row` place widgets in
  logical pixels. `geometry::input_region` converts rectangles to `RectI`
  input regions.
- `HitMap` stores ordered interactive regions in topmost-last order.
  `UiInput::dispatch` routes pointer hover, press, release, click, scroll and
  key events and drives focus. Touch motion never updates pointer hover.
- `text`, `icon`, `button`, `row`, `scroll`, `menu`, `text_input`, `text_buffer`
  and `popup` provide the shared widgets and placement arithmetic.
  `ScrollState` exposes
  offset clamping, visible row ranges and scrollbar thumb geometry.
- `card` provides the shared floating card window framework: `CardFrameSpec`
  and `CardFrame` hold the pinned size, title and lifecycle; `CardGeometry`
  splits header, body, status line and action bar; `CardHeaderSpec`,
  `layout_header`, `HeaderControl`, `GlyphButtonState` and `draw_header` draw
  toolbar controls with optical glyph centring; `CardStatusBar`,
  `CardAction`/`CardActionBarLayout`, `CardKeys`/`CardKeyBinding`,
  `PathBarState` and `CardPalette`/`parse_colour` cover the rest of the family.
- `FocusCycle` and `UiInput::{focus_next, focus_previous}` move focus across
  focusable hit regions. `TextBuffer` owns multi-line editing with selection and
  line navigation. `TextInput` carries selection, a configurable mask character
  and masked rendering.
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

### Milestone 3 shared contracts and crate map

New shared interfaces are additive:

- `tinshell-ui::card` owns card window geometry, header controls, status bar,
  action bar, key bindings, path bar state and appearance colour parsing.
  Card apps build a `CardFrame` from `CardFrameSpec` and draw through
  `tinshell-draw`. `FocusCycle`, `TextBuffer`, `ScrollState::{scroll_to,
  ensure_visible}` and the `TextInput` selection helpers are shared editing
  primitives.
- `tinshell-app::lazy` owns `LazyAppSpec`, `LazyHost`, `LoadedMemory`,
  `RestoreClaim`, `take_restore_claim`, `release_restore_claim` and
  `RestoreReport`. It implements the 60 s default grace, the uint32 clamp,
  non-finite or zero grace as no unload, per-owner loaded-set memory,
  exclusive claims, dead-pid reclaim, unload release, two-failure drop and the
  island file-absent rule. `ServiceHooks::with_loaded_apps` answers
  `Call::LazyStatus`.
- `tinshell-services::greetd` owns greetd request and response types, native
  endian length framing, `GreeterTransport`, `GreetdClient` and
  `GreetdSession`. `tinshell-services::auth` owns `Authenticator`,
  `PamAuthenticator`, `LOCK_PAM_SERVICE` (`astal-auth`) and
  `GREETER_LOGIN_SERVICE` (`greetd`).

New app crates and work packages:

| Work package | Owned paths | Contract |
| --- | --- | --- |
| Notes | `crates/tinshell-notes/**` | Config defaults and open-root schema, session state keys, history model and file naming, note window descriptor, `notes` command routes. |
| Files | `crates/tinshell-files/**` | Config defaults and closed-root schema, hidden-filter state and legacy config read, entry model and sort policy, preview pane state, browser window descriptor, `files` command routes. |
| Annotate | `crates/tinshell-annotate/**` | Config defaults and open-root schema, colour history state, tool and stroke model, export path helper, editor window descriptor, `annotate` command routes. |
| Media | `crates/tinshell-media/**` | Config defaults and closed-root schema, `classify` extension predicate, transport contracts, pipeline constraints, animated timing, zoom arithmetic, MPRIS identity, cascade titles, active transport selection, `media` command routes. |
| Greeter | `crates/tinshell-greeter/**` | Greeter config and dock config view, run modes (`1`, `login`, `lock` preview accepted; old harness mode removed), last-user state, login card state, greetd response handling, PAM failure wording, lock surface fallback, strip domains and logind power actions, deployment seed rule, boot splash config inputs and descriptors. |
| Shared UI | `crates/tinshell-ui/**` | Card framework and editing primitives. Shared edits are coordinated before app workers edit their crates. |
| Shared runtime | `crates/tinshell-app/**` | Lazy lifecycle, restore claims and loaded-set memory. Shared edits are coordinated before app workers edit their crates. |
| Shared services | `crates/tinshell-services/**` | greetd protocol, authentication interface and existing service clients. Shared edits are coordinated before app workers edit their crates. |

Ownership rules for parallel work:

- Each app worker edits only its own crate directory. Shared crate changes are
  requested from the lead rather than added per app.
- The resident host registers `<lazy-app> quit` through `LazyHost`; app crates
  register only the app command rows in `parity.md`.
- `tinshell_media::classify` is the one media-kind predicate for annotate,
  media, files and portal; do not add a second extension table.
- Greeter config lives only at `paths.greeter_dir`: deploy seeds an absent
  `config.json` and preserves an existing one unless forced. Payload files
  (greetd config, compositor config, handoff script, PAM file) are replaced on
  deploy. Greeter dock configuration prefers the live dock file and falls back
  to the deployed dock directory; neither present omits the strip.
- The shared preview preference lives in `tinshell_services::media_preview`.
  Files and media use that store; portal still carries its own copy and is due
  to adopt the shared one. Do not add a third store for it.

## Milestone 4 machine integration

### Required binaries and CLI contracts

Shell launchers in `scripts/` select a compiled binary from `TINSHELL_BIN_DIR`,
`target/release/` or `target/debug/` and exit 127 when it is missing. The
installed links in `~/.local/bin` point at these launchers. The binaries below
must exist before `scripts/check-builds.sh` passes.

| Binary | CLI contract |
| --- | --- |
| `tinshell-route` | `tinshell-route [--map PATH] [--no-start] <app> <command> [args...]`. Arguments are separate tokens; the old joined request string is gone. The map comes from `--map`, `TINSHELL_ROUTE_MAP` or `$XDG_DATA_HOME/tinshell/route-map.conf`. Routing follows `tinshell-ipc::route`: map order, live scan, then cold start of the first map instance through `tinshell-host start --set <instance>`, serialized by `Paths::route_lock_path` with a 15 s probe wait. Exit 0 for text or JSON replies, 1 for an error reply, usage or cold-start failure, and 2 for a `--no-start` miss. |
| `tinshell-host` | `env`; `start --set <set> [--name NAME] [--foreground] [--force] [--if-absent] [-- extra argv...]`; `warm --set <set> [--name NAME]`; `stop <instance>`; `list [--names]`; `status`; `namespaces <instance>`; `restart [instance]`. `--set shell` expands to `dock,launcher,notifications,keyboard,clipboard,promptd,portal,polkit`. The default instance name is `shell` for that preset, otherwise the sorted set joined with `.`. A live host serving an app refuses a second claim with exit 2; `--if-absent` returns 0; a single-app shim retires when a larger set arrives. `stop` sends `Call::Quit` then stops and resets the user unit. `restart` restarts the live shell, or every live island, through the unit names in `tinshell-services::systemd`. |
| `tinshell-mode` | `tinshell-mode [status|shell|island [app...]|toggle]`. Probes use `Call::ListNamespaces` and `Call::LazyStatus` over `Paths::instance_socket_path`. `shell` prints `tinshell-mode: shell up` only after the shell answers. Status lists every live host and loaded lazy app. |
| `tinshell-boot` | `tinshell-boot boot|fleet`. `boot` warms artifacts, spawns the shell in the foreground through the host, probes the `dock` namespace for up to 45 s, waits on a healthy child and propagates its exit code. An unhealthy child is killed, the fallback fleet starts, and the command exits 0. `fleet` waits one probe window before starting missing fleet apps. |
| `tinshell-greeter` | Installed at `/etc/greetd/tinshell-greeter.sh` with a stamp sidecar. `TINSHELL_GREETER_MODE=lock` selects lock mode; preview accepts `TINSHELL_GREETER_PREVIEW=1`, `login` or `lock`. |
| `tinshell-rules` | Optional replacement for `scripts/gen-hypr-rules.py`: `generate [--target DIR] [--data PATH]` and `check [--target DIR] [--data PATH]`, same fragment output and exit codes as the script. |
| `tinshell-palette` | `check|write --pin PATH`. Exit 0 current, 1 drift or pin mismatch, 2 render failure. Uses `tinshell-theme` carriers and the pinned palette inputs. |
| `tinshell-emoji` | `--source PATH|URL [--annotations PATH|URL] [--check]`. Exit 0 current, 1 input or table drift, 2 missing input or generator. |

Host environment: `tinshell-host env` prints the session block, including
`WAYLAND_DISPLAY=wayland-1`, `DISPLAY=:0`, `XDG_CURRENT_DESKTOP=Hyprland`,
`XDG_SESSION_TYPE=wayland`, `XDG_SESSION_DESKTOP=Hyprland`,
`DESKTOP_SESSION=/usr/share/wayland-sessions/hyprland.desktop`,
`MOZ_ENABLE_WAYLAND=1`, `_JAVA_AWT_WM_NONREPARENTING=1`, the Mesa EGL vendor
file and the AMD Vulkan ICD file. The host also exports `TINSHELL_HOST_SET`,
`TINSHELL_HOST_INSTANCE`, `TINSHELL_SHELL` when the set has an eager member,
`TINSHELL_HOME` and `TINSHELL_CRASH_LOG`. `TINSHELL_CRASH_LOG` tees instance
stderr on both foreground and transient-unit spawns. The removed AGS variables
`TINSHELL_HOST_ENTRY`, `TINSHELL_HOST_NAME` and `TINSHELL_BUNDLE_*` have no v2
replacement; Cargo build artifacts replace the bundle cache. `GSK_RENDERER` is
GTK-specific and is not set by the v2 host. No bus-name wait script is needed:
the instance socket and the duplicate-host guard replace it.

### Host window bridge and palette carriers

`crates/tinshell-app/src/bridge.rs` defines `WindowBinding`, `WindowApplication`,
`WindowPresenter`, `WindowBridge` and `event_window`. Apps declare live windows
as bindings keyed by stable strings. `WindowBridge::sync` creates and destroys
host windows, `handle_event` routes configure, close, focus, pointer, touch and
key events by key, `present_dirty` renders changed configured windows, and
`output_event` forwards output updates. `tinshell-host` owns one bridge per
mounted service; `tinshell-greeter` drives a bridge in its present entry.

`tinshell-palette` writes `theme.css`, `tokens.rs`, `theme.record.json` and
`tokens.record.json` under `crates/tinshell-cli/assets/palette/`, or under
`TINSHELL_PALETTE_CARRIER_DIR` when set. Check mode verifies the carriers
against the pinned palette-derived theme; write mode replaces them.

### Script layout

| Path | Role |
| --- | --- |
| `scripts/tinshell-route`, `tinshell-host`, `tinshell-mode`, `tinshell-boot` | Launchers for the required binaries above. |
| `scripts/route-map.conf` | App to instance map with shell first and island fallback; `applets` stays unlisted. |
| `scripts/ensure-*.sh`, `notify-failed.sh`, `restart-shell.sh` | Keybind and desktop handlers. The installed names `tinshell-ensure-screengrab`, `tinshell-restart-shell` and `tinshell-notify-failed` are used by generated rules. |
| `scripts/clients/` | Promptd client library and the six installed wrappers `prompt`, `zenity`, `pinentry-promptd`, `ssh-askpass-promptd`, `sudo-approve-askpass`, `sudo-approve-password-cat`. Requests use separate tokens `promptd <command> <base64>`. |
| `scripts/hypr-rules.json`, `gen-hypr-rules.py`, `gen-hypr-rules.sh`, `check-hypr-rules.sh` | Hyprland rule and bind data, renderer and stale check. |
| `scripts/lib/deploy-config.sh`, `lib/common.sh`, `lib/install.sh`, `lib/tinshell-bin.sh` | Template rendering, binary lookup, install helpers and config deployment rules. |
| `scripts/install-user.sh`, `install-root.sh`, `install-greeter.sh`, `install-boot-splash.sh`, `install-packages.sh` | Idempotent install steps. `setup.sh` runs them in order and adds `loginctl enable-linger` for the session user. |
| `scripts/switchover.sh`, `snapshot.py` | Reversible installed-file switchover. `plan` lists targets, `apply` snapshots then installs, `rollback` restores the manifest. |
| `scripts/dev-env.sh` | Runs a command with `TINSHELL_DEV=1`, isolated XDG directories, distinct instance name, isolated crash and debug logs, and the tree route map. |
| `scripts/build-all.sh`, `build_stamp.py`, `check-builds.sh`, `check-scripts.sh`, `check-paths.py` | Build, source stamp, binary and style gates. |
| `scripts/palette/pin.json`, `check-palette.sh`, `check-emoji.sh`, `check-boot-splash.sh` | Pinned palette inputs and external-data gates. |
| `scripts/boot-splash/` | Retained C boot splash program source and `tinshell-boot-refresh` build step, deployed by `scripts/install-boot-splash.sh`. |
| `scripts/greeter/templates/` | Greetd config, greeter compositor config, handoff script, PAM stack and lock launcher. |
| `scripts/tests/run.sh`, `test_scripts.sh`, `test_rules.py`, `test_tools.py` | Static, dry-run and unit checks. |

### Installed units and files

- `systemd/tinshell-shell.service` runs `scripts/tinshell-boot boot` with
  `Restart=on-failure`, `RestartSec=5`, `StartLimitBurst=3`,
  `StartLimitIntervalSec=60` and `OnFailure=tinshell-islands-fallback.service`.
- `systemd/tinshell-warm.service` is a oneshot running
  `scripts/build-all.sh --quiet`; `systemd/tinshell-islands-fallback.service`
  runs `scripts/tinshell-boot fleet`.
- `systemd/tinshell-promptd.service`, `tinshell-portal.service` and
  `tinshell-polkit.service` are development units. They start through
  `scripts/tinshell-host start --set <app> --foreground`; the portal unit adds
  `--if-absent`. Only the shell and warm units are enabled in production.
- `systemd/tmpfiles.d/tinshell-applets.conf` creates `/run/tinshell` with mode
  2750 for the session user and group `tinshell-greeter`.
- `systemd/pacman.d/` holds the Hyprland session-log redirect script and pacman
  hook. `systemd/boot/` holds the dracut module, splash units and conf drop-ins
  for the retained C boot splash.
- `desktop/` holds the four desktop entries and `tinshell-portal.portal`.
  Entries render `__TREE__` and `__HOME__` at install time and keep their
  original ids, names and mime types.
- `scripts/boot-splash/` holds `tinshell-splash.c` and `tinshell-boot-refresh`.
  `scripts/install-boot-splash.sh` requires both in `scripts/boot-splash` or the
  `--source` directory, also requires `crates/tinshell-greeter/boot-config.defaults.json`
  and `crates/tinshell-greeter/boot-config.schema.json`, deploys the source,
  config, dracut module, units and conf drop-ins under `/usr/local/src/tinshell-splash`,
  `/usr/local/sbin/tinshell-boot-refresh`, `/usr/lib/dracut/modules.d/80tinshell-splash`,
  `/usr/lib/systemd/system` and `/etc/dracut.conf.d`, then runs the refresh
  outside a staging root.

### Hyprland fragments

`scripts/gen-hypr-rules.py` renders one fragment per owner from
`scripts/hypr-rules.json`. Names use fixed three-digit prefixes so byte order
matches numeric override order: `00-placeholder.lua`, `005-shell.lua`,
`010-dock.lua`, `020-launcher.lua`, `030-notifications.lua`,
`040-keyboard.lua`, `050-clipboard.lua`, `060-promptd.lua`, `070-session.lua`,
`080-notes.lua`, `090-files.lua`, `100-media.lua`, `110-portal.lua` and
`120-annotate.lua`. Bind commands resolve under `$HOME/.local/bin`, derived at
compositor load from `$HOME`. A duplicate key after modifier normalization is a
hard failure. Pinned map sizes read `$HOME/.config/tinshell/<app>.json` and
fall back to the crate defaults. Writes use a temporary file in the target
directory, fsync and rename; stale `.lua` files are removed. `--check` checks
determinism, duplicate keys, write and read-back in a temporary directory, and
the target directory when it exists.

### Palette, emoji and boot assets

`scripts/palette/pin.json` keeps the pinned renderer package, palette
repository, revision and digest. `scripts/check-palette.sh` validates the pin,
runs `tinshell-palette` and preserves exit codes 0, 1 and 2. `scripts/check-emoji.sh`
validates local inputs, runs `tinshell-emoji` and preserves exit codes 0, 1 and 2.
`scripts/check-boot-splash.sh` reports every missing external boot asset: mark
`/usr/local/src/tinshell-splash/mark.svg`, firmware frame
`/efi/grub/bgrt-splash.bmp`, GRUB theme `/boot/grub/themes/house/theme.txt`,
colourway palette, and ask-password directory `/run/systemd/ask-password`, plus
installed splash files with `--installed`. `install-boot-splash.sh` refuses to
install when any prerequisite is missing.

`scripts/boot-splash/tinshell-splash.c` and `scripts/boot-splash/tinshell-boot-refresh`
keep the retained C program and its build step. The refresh script paints the
mark, frame, field and bullet to raw RGBA at panel size, compiles the static C
program with the timing and position values in `config.defaults.json`, and
rebuilds the initramfs, unified kernel image and GRUB menu. Building boot
images also needs `gcc`, `rsvg-convert`, `magick`, `grub-mkfont`,
`dracut-rebuild`, `uki-rebuild` and `grub-mkconfig`. Tests check script syntax,
compile the C source when `gcc` is present, and check the deployed contract in a
staging sysroot without running the refresh on the host.

### Install, deploy and switchover rules

- `scripts/lib/deploy-config.sh` keeps the seed, payload and line rules.
  `deploy_seed_config` installs an absent file, preserves a differing file and
  replaces it only with `TINSHELL_DEPLOY_FORCE=1`. `deploy_payload_config`
  always replaces and reports the superseded md5. `deploy_config_line` appends
  one line when its marker is absent, validates the merged file and reports
  `created`, `appended`, `already-set` or `failed` in
  `TINSHELL_DEPLOY_OUTCOME`.
- `install-greeter.sh` verifies the compiled greeter binary and the workspace
  stamp before touching `/etc/greetd`, and exits 3 when they do not match. It
  seeds `tinshell-greeter/config.json`, mirrors the live dock config, replaces
  `config.toml`, `greeter.lua`, `greeter-handoff.sh`, `tinshell-lock.sh` and
  `/etc/pam.d/greetd`, and does not deploy old schema artifacts.
- `setup.sh` runs package checks, `scripts/build-all.sh`, `install-user.sh`,
  `loginctl enable-linger`, `sudo env TINSHELL_SESSION_USER=... TINSHELL_SESSION_HOME=...
  scripts/install-root.sh`, and starts `tinshell-shell.service`. `--dry-run`
  prints each operation and writes nothing.
- `switchover.sh` snapshots installed user paths, and root paths when
  `--user-only` is absent, before installing. Backups live under
  `$XDG_STATE_HOME/tinshell-v2/switchover/<timestamp>` with `manifest.json` and
  file blobs; restore verifies every blob digest. `--dry-run` writes nothing.
- `dev-env.sh` keeps development runs off live paths. `TINSHELL_SYSROOT`
  prefixes machine paths in root install checks; it is for staging only.

### Verification

```bash
bash scripts/check-scripts.sh
bash scripts/tests/run.sh
bash scripts/check-hypr-rules.sh --target /tmp/tinshell-rules-check
bash scripts/check-builds.sh --dry-run
bash scripts/build-all.sh --dry-run
```

`scripts/tests/run.sh` runs `test_scripts.sh` for deploy rules, templates,
launchers, handlers, promptd clients, user install, greeter deploy, gates,
boot splash source checks, dev isolation, switchover dry-run and setup dry-run,
plus Python tests for the rule generator, path gate, build stamp, snapshot
restore and palette pin.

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

Audit commands and results:

```bash
cargo fmt --all -- --check                       # exit 0
cargo clippy --offline --all-targets -- -D warnings  # exit 0
cargo check --offline --workspace --all-targets  # exit 0
cargo test --offline --workspace --no-fail-fast  # exit 0, 1406 passed
cargo test --offline --manifest-path harness/Cargo.toml  # exit 0, 3 passed
bash harness/tests/smoke.sh --v1-root <old-tree> # SMOKE PASS
bash scripts/check-scripts.sh                    # 59 scripts
bash scripts/tests/run.sh                        # all suites passed
python3 scripts/check-paths.py                   # 0 hits, 575 files
bash scripts/check-hypr-rules.sh --target DIR    # 14 fragments
bash scripts/check-builds.sh --dry-run           # exit 0
bash scripts/build-all.sh --dry-run              # exit 0
```

`scripts/check-builds.sh` without `--dry-run` exits 1 until `scripts/build-all.sh`
writes the release stamp, and `scripts/check-palette.sh` exits 2 until the
release palette binary is built. One smoke run failed when a gjs capture
aborted under Broadway; rerunning that capture alone and a second smoke run
both passed.
