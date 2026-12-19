# Progress

## Architecture

- UI stack: custom Rust on Wayland and layer-shell with `cairo-rs` 0.22.11 and
  `pangocairo` 0.22.9 drawing against system Cairo and Pango. No GTK
  dependency.
- Wayland integration: `layershellev` or `wayland-client` with
  `wayland-protocols` for layer-shell surfaces, XDG windows and popups, input
  panel, virtual keyboard, text input and IME. `sessionlockev` handles
  `ext-session-lock-v1`.
- Rendering evidence: Rust Cairo/Pango matched the gjs/Pango/Cairo baseline on
  all 352,000 compared pixels at scale 2. `tiny-skia` differed on 23,468 of
  80,000 pixels and `cosmic-text` on 17,479 of 240,000 pixels. `wgpu` 27.0.1
  offscreen rendering works on the AMD iGPU and is limited to texture caching
  and compositing where pixels stay identical to Cairo. Animated elements avoid
  per-frame CPU rasterization where a GPU path or cached texture stays
  pixel-identical.
- Layout and styles: implemented in Rust without GTK. The style and layout
  engine must reproduce measured geometry, colours, text metrics and
  decorations from the tinshell v1 surfaces.
- Reference capture harness: deterministic renders from the old Cairo/Pango
  path, `gtk4-broadwayd` offscreen snapshots, or a headless or nested
  compositor. The canonical pixel comparison reference is the GTK Cairo renderer
  capture baseline, not the production GTK OpenGL renderer (`GSK_RENDERER=gl`).
  The measured Cairo-to-OpenGL delta on the files card is 16,411 of 52,800
  pixels, from antialiasing and alpha 128 versus 127, and is an internal GTK
  rendering detail. Tinshell v2 Cairo/Pango output must match the Cairo
  reference with zero differing pixels and no tolerances. Probes stay off the
  active workspace, use isolated environment directories and distinct names,
  and clean up by exact process id.
- Data compatibility: existing user config, state and data paths and formats
  are read in place at switchover. Internal framework files use tinshell v2
  equivalents under distinct development names.

## Milestone 0: discovery

### Done

- Read the milestone brief and the tinshell v1 root contract, contributing
  guide, app specs, shared specs, scripts, units, desktop entries, greeter
  deploy files, promptd clients, palette files, generators and config defaults.
- Inventoried every app, applet, command, config key, state file, generated
  artifact and machine integration from the tinshell v1 tree.
- Wrote the repository contract, parity checklist, non-parity list and open
  questions in the new repository root.
- Created the new repository and initialized Git with a Rust build ignore file.
- Applied the project decisions: the project is tinshell v2, the reference tree
  is tinshell v1, development instances use isolated XDG directories and
  distinct names, and user config, state and data formats stay compatible at
  switchover.
- Audited the config and state inventory for exact paths and formats.
- Recorded the UI stack decision, pixel evidence, GPU limits and reference
  harness approach in `AGENTS.md`.
- Recorded requester decisions Q1 to Q8, Q10, Q12, Q13, Q15 and Q16, resolved
  Q9, Q11 and Q14, and applied every ruling in `AGENTS.md`, `parity.md`,
  `non-parity.md` and `progress.md`.
- `parity-open-questions.md` has zero open questions.

### In flight

- Nothing. Milestone 0 authoring is complete.

### Blocked

- No user blockers remain.
- No technical blockers. Milestone 1 foundations, the deterministic harness and
  the vertical slice are complete.

## Milestone 1: foundations

### Done

- Created the Cargo workspace at the repository root with ten shared crates:
  `tinshell-paths`, `tinshell-fs`, `tinshell-config`, `tinshell-state`,
  `tinshell-theme`, `tinshell-draw`, `tinshell-window`, `tinshell-log`,
  `tinshell-ipc` and `tinshell-services`.
- Froze the path resolution contract: production paths match tinshell v1,
  development mode refuses live paths and requires isolated XDG directories or
  `TINSHELL_*` overrides, and internal runtime files use `v2-` names while
  developing.
- Froze the config store contract: schema validation, closed and open roots,
  tiers, lenient initial load, atomic reload, save reconciliation and dotted
  path coercion.
- Froze the state store contract: versioned `state.json`, validators on load
  and set, and atomic writes.
- Froze the theme contract: palette parsing, token derivation, carrier record
  checks, pin digest checks and gate exit codes.
- Froze the drawing contract on system Cairo and Pango: shapes, rounded
  rectangles, gradients, opacity groups, frost fills, ring geometry, glyph
  centring and Pango layout metrics.
- Froze the window contract: production and development layer namespaces and
  app ids, layer-surface descriptors, input regions, sizing rules,
  session-lock and input-panel descriptors.
- Froze the logging contract: tagged lines, stderr, file and tee sinks.
- Froze the command and IPC contract: length-prefixed JSON frames, request and
  reply types, structured error categories, exit-code rules, typed applets
  frames and envelopes, route map parsing and routing outcomes.
- Froze the service interfaces: D-Bus names, notification, portal and polkit
  client traits, PAM through system libpam, Hyprland sockets and systemd unit
  command builders.
- Added workspace unit tests for every shared crate and verified `cargo fmt
  --all -- --check`, `cargo clippy --offline --all-targets -- -D warnings` and
  `cargo test --offline`.
- Updated `AGENTS.md` with the crate layout, frozen interfaces and commands.
- Added the milestone 1 vertical slice in `crates/tinshell-slice`: dock pill
  with volume, workspaces and the clock applet (analogue, digital stacked,
  digital one-line, clean, readout text and hover/active caret states), dock
  menu panel and rows, floating card shell with header controls, status line
  and action bar, and Cairo/Pango drawing on the shared tokens and primitives.
- Added deterministic render-to-PNG output for ten fixed scenarios at scale 2
  with fixed clock reading 12:00:00 and configurable dock config input.
- Added the isolated development entry (`tinshell-v2-dev-slice-*` layer
  namespaces and `io.Astal.files.v2dev.slice` app id); production names stay
  behind `--production --allow-production` and
  `TINSHELL_SLICE_PRODUCTION=1`.
- Added a real Wayland host path using `wayland-client`, layer-shell and
  xdg-shell with `wl_shm` buffers; the path compiles and is not started while
  tinshell v1 is live.
- Extended the foundation crates only where the slice needed it: a round-cap
  line primitive in `tinshell-draw` and layer-shell anchor conversion in
  `tinshell-window`.
- Added 40 slice tests covering geometry, colour tokens, clock states and
  byte-identical PNG output; the full workspace suite passes.
- Added the deterministic pixel comparison harness in `harness/` as a standalone
  crate: the `pixdiff` raw RGBA diff tool, the 516-scenario manifest with pinned
  fixtures, the isolated tinshell v1 capture pipeline for the dock pill and files
  card header, the `Gsk.CairoRenderer` and `Gsk.GLRenderer` comparison script,
  and the smoke test.

### In flight

- Nothing. Milestone 1 foundations, the deterministic pixel comparison harness
  and the vertical slice are complete.

At milestone 1 only the dock pill and files card header had captured reference
images, and the other 514 manifest entries had no reference image. The final
manifest has 369 captured scenarios and 156 non-captured rows with explicit
dispositions, recorded under Milestone 5 below; compositor blur and wallpaper
scenarios are not captured.

### Blocked

- No user blockers.
- No technical blockers.

## Milestone 2: horizontal parity scaffold

### Done

- Added `crates/tinshell-app` with the shared app runtime: calloop event loop
  with timers, service event channel, IPC listener and request bridge, command
  registry over the new IPC protocol, shared config command handlers,
  deployment identity and paths, and layer-shell and XDG card window hosting
  through `tinshell-window`.
- Added `crates/tinshell-ui` with the shared Cairo/Pango widget toolkit:
  logical geometry and row/column layout, hit maps and input routing, text and
  icon drawing, buttons, rows, scrolling lists, menus, text input, popup
  placement and deterministic headless PNG rendering.
- Added app crate scaffolds for every milestone 2 app: `tinshell-dock`,
  `tinshell-applets`, `tinshell-launcher`, `tinshell-notifications`,
  `tinshell-clipboard`, `tinshell-keyboard`, `tinshell-promptd`,
  `tinshell-polkit` and `tinshell-portal`.
- Split `tinshell-applets` into one file per applet module under
  `src/applets/` and one file per OS domain under `src/domains/`, with every
  module and domain file created so each owner has a separate file.
- Split `tinshell-launcher` query sources into one file each under
  `src/sources/`.
- Copied the shipped app config schema and defaults into each app crate and
  applied the approved `keyboard.enabled=false` default. Added dock, keyboard,
  notifications and emoji recents state stores where the old apps persist
  state.
- Added app command route tables covering the milestone 2 command lists,
  with working config, ping, toggle, layout, dnd, history and status basics
  and placeholder replies for commands awaiting implementation.
- Added `Paths::instance_socket_path` with the `v2-` development prefix.
- Updated the root workspace membership for every new crate.
- Documented the crate map, runtime and UI contracts, and work-package
  boundaries in `AGENTS.md`, `progress.md` and `parity.md`.
- Added seat, pointer, keyboard, touch and output bindings to the shared
  Wayland host, with window focus, pointer, touch, key and output events
  delivered through `RuntimeEvent` and `WindowEvent`.
- Added deferred IPC command dispatch with responder ownership, runtime timer
  cancellation and a monotonic clock, and service loop hooks for app daemons,
  capture polling and deadline-driven ticks.
- Re-exported the draw and Pango primitives from `tinshell-ui`, added PNG, JPEG
  and GIF still-image decoding and painting helpers, icon-theme lookup and
  keysym to `Key` mapping.
- Moved the D-Bus wire codec and session-bus client into `tinshell-services`,
  added a bounded `gsettings` helper, PAM error text and detailed PAM reports,
  and updated notifications to use the shared transport and settings client.
- Refreshed the stale `tinshell-applets` command and socket test expectations
  for the implemented volume and cpu providers.

### In flight

- Applet modules, OS domains and each app's full behaviour and pixel matrix
  are implemented on the scaffold.

### Blocked

- No user blockers.
- No technical blockers.

## Milestone 3: lazy apps and greeter scaffold

### Done

- Extended `crates/tinshell-ui` with the shared card window framework:
  `CardFrameSpec`, `CardFrame`, `CardGeometry`, header slots and glyph
  controls with optical ink centring, status bar, action bar, tri-state key
  bindings, path bar state and appearance colour parsing. Added `FocusCycle`,
  `TextBuffer`, `ScrollState::{scroll_to, ensure_visible}` and `TextInput`
  selection and mask-character helpers.
- Extended `crates/tinshell-app` with `LazyHost`, `LazyAppSpec`, `LoadedMemory`,
  `RestoreClaim`, `RestoreReport` and restore claim helpers. The lifecycle keeps
  the 60 s grace, uint32 clamp, non-finite or zero grace as no unload,
  per-owner loaded-set memory, exclusive claims, dead-pid reclaim, unload
  release, two-failure drop and the island file-absent rule.
  `ServiceHooks::with_loaded_apps` answers `Call::LazyStatus`.
- Extended `crates/tinshell-services` with the greetd protocol types, native
  endian length framing, `GreeterTransport`, `GreetdClient`, `GreetdSession`
  and the `Authenticator`/`PamAuthenticator` interface with the `astal-auth`
  lock service and `greetd` login service names.
- Added app scaffolds for milestone 3: `tinshell-notes`, `tinshell-files`,
  `tinshell-annotate`, `tinshell-media` and `tinshell-greeter`, with copied
  config defaults and schemas, typed style views, state stores, module layouts,
  command route tables with ping and config handlers, and compile-time tests.
- Applied the approved greeter decisions: preview accepts `1`, `login` and
  `lock`; the old harness mode is replaced by the Rust test and pixel harness;
  config deploy seeds an absent file and preserves an existing one; the local
  strip domains and no-sink volume policy are recorded in the strip module.
- Updated the root workspace membership and `Cargo.lock` for the five new
  app crates.
- Documented the milestone 3 crate map, shared contracts and work-package
  boundaries in `AGENTS.md`, `parity.md` and this file.
- Verified the milestone 3 crates with `cargo fmt --check`, the workspace with
  `cargo clippy --offline --all-targets -- -D warnings`, and the full workspace
test suite.

### In flight

- Full behaviour and pixel comparisons for notes, files, annotate, media and
  greeter are implemented on these scaffolds.

### Blocked

- No user blockers.
- No technical blockers.

## Milestone 4: machine integration scaffold

### Done

- Added `scripts/` launchers for `tinshell-route`, `tinshell-host`,
  `tinshell-mode` and `tinshell-boot` with binary lookup through
  `TINSHELL_BIN_DIR`, `target/release` and `target/debug`.
- Added the token-based router map, keybind and desktop handlers,
  `notify-failed.sh`, `amdgpu-watch.sh`, and the six promptd client wrappers
  with the shared client library.
- Added systemd user units for shell, warm, fallback island fleet, promptd,
  portal, polkit and amdgpu watch; applets tmpfiles entry; pacman session-log
  redirect hook and script; boot splash dracut module, units and conf drop-ins.
- Added four desktop entry templates and the portal `.portal` file.
- Added the Hyprland rule and bind data in `scripts/hypr-rules.json` with the
  deterministic fragment renderer, duplicate-key rejection, atomic writes,
  local config size reader and stale check. Fragments use fixed three-digit
  names starting with `005-shell.lua`.
- Added the pinned palette document, palette and emoji gate wrappers, and the
  boot splash prerequisite checker in a fake or real sysroot.
- Added `scripts/lib/deploy-config.sh` seed, payload and line rules, template
  rendering helpers and installer steps for packages, user files, root
  settings, greeter deployment and boot splash deployment.
- Added `setup.sh` with dry-run mode, `switchover.sh` plan, apply and rollback
  through `scripts/snapshot.py`, and `scripts/dev-env.sh` isolated development
  environment helper.
- Added `scripts/build-all.sh`, `scripts/build_stamp.py`,
  `scripts/check-builds.sh`, `scripts/check-scripts.sh`, `scripts/check-paths.py`
  and `scripts/tests/run.sh` with shell and Python tests.
- Ported `tinshell-splash.c` and `tinshell-boot-refresh` into
  `scripts/boot-splash/` with the retained external asset paths, dracut module,
  units and drop-ins. Code lines stay unchanged; comments use the repository
  style. `install-boot-splash.sh` deploys the source beside
  `crates/tinshell-greeter/boot-config.defaults.json` and
  `boot-config.schema.json`.
- Updated `scripts/check-paths.py` fixtures in `scripts/tests/test_tools.py` so
  scripts, units, desktop entries, setup, docs and crate sources report no
  path gate hits.
- Added boot splash source checks to `scripts/tests/test_scripts.sh`: source
  presence, executable refresh script, default source directory in dry-run and
  C compilation when `gcc` is available.
- Updated `AGENTS.md`, `parity.md` and `parity-open-questions.md` with the boot
  splash source locations, external asset contract, build tool prerequisites
  and Q12 status.
- Verified all scripts with `bash scripts/check-scripts.sh` (59 scripts), all
  script and Python tests with `bash scripts/tests/run.sh`, the C source with a
  static `gcc` compile into a temporary directory, and the path gate with
  `scripts/check-paths.py` (0 hits in 575 tracked text files).

- Added `tinshell-app::bridge`: `WindowBinding`, `WindowApplication`,
  `WindowPresenter`, `WindowBridge` and `event_window`. The bridge creates,
  destroys, routes events, applies input regions, renders dirty configured
  windows and forwards output updates. `Runtime` implements the presenter.
- Connected window applications for dock, keyboard, notes, files, annotate, media
  and greeter; `tinshell-host` owns one bridge per mounted service and
  `tinshell-greeter` drives a bridge in its present entry. The host and greeter
  connect to Wayland when available and keep serving IPC headless otherwise.
- Added `ext-session-lock-v1` hosting in `tinshell-app::host` for greeter lock
  windows, including lock-surface configure events and drop unlock.
- Added last-window unload signals for files, annotate and media, passed to the
  host idle unload timer; notes already exposed its unload, lazy mount and
  unmount hooks and they stay wired.
- Adopted `tinshell_services::media_preview` in `tinshell-files` and portal.
- Implemented palette write mode in `tinshell-cli`: `write` renders
  `theme.css`, `tokens.rs` and both carrier records under
  `crates/tinshell-cli/assets/palette/` or `TINSHELL_PALETTE_CARRIER_DIR`, and
  `check` verifies records, output hashes and rendered content. Added committed
  carriers generated from the shipped token values.
- Fixed every path gate hit in crates, scripts and docs. `python3 scripts/check-paths.py` reports 0 hits in 639 tracked text files.
- Added tests for bridge sync, event routing, close/teardown, input regions,
  output updates, host service window callbacks, palette write/check round trip,
  and last-window unload signals in files, annotate and media.
- Verified owned crates with `cargo fmt --check`, targeted `cargo clippy
  --all-targets --no-deps -- -D warnings`, `cargo test` and
  `cargo check --offline --workspace --all-targets`; ran
  `scripts/check-scripts.sh`, `scripts/tests/run.sh` and `scripts/check-paths.py`.

### In flight

- Closed in milestone 5: every app attaches through a `WindowApplication`
  implementation and portal uses the shared media-preview store.
- Host service installation, compositor reload and host switchover have not
  run. Staging
  rehearsal of user install, root install and switchover apply and rollback
  passed in isolated scratch HOME and sysroot with fake tool wrappers. Root
  install now preflights the greeter binary, build stamp (exit 3) and
  `/etc/pam.d/astal-auth` (exit 1) before any root write; snapshot manifest
  version 2 records created directories and file and symlink mtimes, and
  switchover preflights root install before snapshot.
- Release binaries and the source stamp are current after `scripts/build-all.sh`.

### Blocked

- No user blockers.
- Host machine rehearsal has not run. The host has `/etc/pam.d/astal-auth`; a
  staging sysroot needs that PAM file supplied for the root install check.

## Milestone 5: parity audit

### Done

- Manifest: 525 scenarios. 369 have committed reference images under
  `harness/expected/v1/` and 156 carry an explicit non-captured status: 21
  `covered-by-feature-test`, 134 `non-v1-parity` and 1 `v2-only`, with 0
  `remaining-live-only`. Each row's v1 evidence and production tests are listed
  in `harness/README.md` and `parity.md`.
- Committed `harness/tests/pixel-oracle.sh` builds the release render binaries
  and `pixdiff`, renders all 369 captured scenarios under isolated HOME, XDG and
  font directories and compares each output with `harness/expected/v1/`:
  `ORACLE PASS captured=369 passed=369 failed=0`. The runner verifies the 232
  production dock ids, 13 launcher ids, 26 notification ids and 7 slice-clock
  ids, and rejects fixture-only scenario renderer fallbacks in `dock-render`,
  `launcher-render` and `notifications-render`.
- Production-path renderers and pixel tests cover 361 captured scenarios: dock,
  applets, menus and clocks 232 through production scene and menu painters;
  launcher 13 through production `LauncherWindow` and
  `production_renderer_matches_every_captured_launcher_reference`; notifications
  26 through production popup and centre state and
  `production_renderer_matches_every_captured_notification_reference`; portal 11
  through production request, pointer routing and chooser rendering;
  annotate 11, clipboard 9, files 10, greeter 6, keyboard 7, media 4, notes 5,
  promptd 24 and polkit 3 through production draw paths. The remaining 8 are
  `tinshell-slice` previews: 7 slice clocks and `files-card-default`.
- Greeter production tests cover all six captured login and lock screens through
  the live app path plus fixture-backed preview and strip images. Promptd tests
  cover all 24 promptd and 3 polkit references, and
  `polkit_production_payloads_match_v1_reference_pixels` builds state from the
  real polkit payload. Keyboard tests render through `KeyboardApp`. Notes tests
  build state through live editors, and portal render tests enter through
  `PortalBackend::start_request` with production pointer routing.
- Production renderers match v1 through captured references and feature tests:
  launcher panel geometry, row styles, scrollbars and prime hover; notification
  popup and centre geometry, hit regions, touch, images, persistence layout and
  entrance frames; dock live applets, panels, menus, capture overlay, overflow,
  move mode, clock easing and low-battery latch; clipboard GIF playback;
  annotate save-as and custom colour dialogs; media portal picker, preload and
  touch cancel; promptd asynchronous validation and cache probes; notes save-as
  off the event loop. Promptd mask placeholder suppression matches the captured
  polkit ask reference while masked approvals keep their placeholder.
- Verification pass results: `cargo fmt --all -- --check` exit 0;
  `cargo clippy --offline --all-targets -- -D warnings` exit 0;
  `cargo check --offline --workspace --all-targets` exit 0;
  `cargo test --offline --workspace --no-fail-fast` with default parallel
  execution exit 0, 81 suites, 1606 tests passed, 0 failed;
  `cargo test --offline --manifest-path harness/Cargo.toml` exit 0, 3 passed;
  `harness/tests/pixel-oracle.sh` exit 0 with 369 passed and 0 failed;
  `harness/tests/smoke.sh --v1-root "$TINSHELL_V1_ROOT"` exit 0 with 23
  family captures zero-diff, both failure-path checks and `SMOKE PASS`;
  `bash scripts/check-scripts.sh` exit 0 with 60 scripts checked;
  `bash scripts/tests/run.sh` exit 0 with all shell checks and 19 Python tests
  passed; `python3 scripts/check-paths.py` exit 0 with 0 hits in 639 tracked
  text files; `bash scripts/check-hypr-rules.sh --target
  /tmp/tinshell-rules-check` exit 0 with 14 fragments;
  `bash scripts/check-builds.sh` exit 0 with binaries present and source stamp
  current (`2e9aeea8f2fb1589b80bcce9d08df9a15a093dff39458e71b11b43b484f9ade8`,
  454 source files); `bash scripts/build-all.sh --dry-run` exit 0;
  `bash scripts/check-builds.sh --dry-run` exit 0;
  `bash scripts/check-palette.sh` exit 0 with carriers current at revision
  2575377; `bash scripts/check-emoji.sh` exit 2 without `--source`;
  `bash scripts/check-boot-splash.sh` exit 1 because
  `/efi/grub/bgrt-splash.bmp` is missing on this host.
- Isolated development instances ran against the real Hyprland compositor with
  `TINSHELL_DEV=1`, isolated XDG and runtime directories, distinct
  `tinshell-v2-dev-*` namespaces, symlinked Wayland and Hyprland sockets and
  exact-pid cleanup. The production shell stayed active. Dock pill, menu and
  corner layers mapped with settled band geometry, explicit empty input regions
  on closed menu and corner layers and live focus state; live volume and
  brightness samples, backend applet values, workspace state, hover and leave
  grace, touch origin, overflow reveal and collapse, clock easing, menu open and
  close, move drag and commit debug paths answered. A 2x output received
  `wl_surface.set_buffer_scale(2)` and pixel-doubled buffers; live D-Bus calls
  and notification popup mapping succeeded; development clipboard capture and
  writes were disabled and logged development isolation.
- Nested compositor checks passed `wl-copy`/`wl-paste` text and image round
  trips, `grim` still capture, bounded `wf-recorder` video, a private session
  `gdbus monitor`, read-only system-bus monitors for NetworkManager, BlueZ and
  UPower, `ext-session-lock-v1` single and two-output surfaces without null
  commits, hotplug adding a second lock card, and greeter preview mapping. The
  nested multi-output run reported both outputs with the same `WAYLAND-1`
  metadata, so distinct-resolution cards were not proven live.
- Fixes landed for the live and staging defects: session-lock null-buffer
  commit, notification D-Bus partial-read hang and destination header, dock
  pill layer geometry and input regions, dock focus debug, clipboard
  development capture and selection writes, output hotplug and per-output lock
  cards, notification popup layer content height, root install preflight, PAM
  refusal and snapshot v2 metadata rollback.
- Isolated fake Wayland compositor and private D-Bus validation mapped dock,
  notifications, promptd and portal windows, delivered key and pointer events,
  and answered notification, promptd input and portal `OpenFile` flows.
- Isolated staging rehearsal passed `install-user.sh --skip-xdg`,
  `install-root.sh --no-boot`, `install-greeter.sh`, `install-boot-splash.sh`,
  `setup.sh --dry-run`, `switchover.sh apply` and `switchover.sh rollback` with
  scratch HOME, sysroot and fake tool wrappers. Missing or mismatched stamp and
  missing PAM left sysroot untouched with exit 3 and exit 1; dry-run reported
  missing prerequisites without writing; a 69-entry snapshot v2 manifest
  restored metadata and removed created directories on rollback.
  No host unit, package, compositor, audio, input or installed config path was
  modified. The host has `/etc/pam.d/astal-auth`; a staging sysroot needs that
  file supplied for the root install check.
- Updated `parity.md`, `parity-open-questions.md`, `harness/README.md` and
  this file with verified evidence, status values, production coverage,
  non-captured scenario dispositions and open gaps. Added production tests for
  dock auto/show visibility across positions, dock clock reappear fade frames
  and launcher card height easing. Fixed stale code comments, Canadian spelling
  and harness capture mountpoints; AGENTS.md and non-parity.md updates remain
  for a follow-up pass.

### In flight

- The 156 non-captured scenarios carry explicit dispositions rather than an
  indefinite scaffold gap: 21 `covered-by-feature-test`, 134 `non-v1-parity`,
  1 `v2-only` and 0 `remaining-live-only`. The rows are listed with v1 evidence
  and v2 production tests in `harness/README.md` and `parity.md`.
- Remaining live gaps: real PAM password authentication for greeter login and
  lock, system-bus polkit registration and authentication, live synthetic
  pointer and keyboard delivery on the user session (including notification
  popup click dismissal and dock pointer or touch delivery through libinput),
  real production session lock or shell restart, full host installation,
  compositor reload and host switchover, and distinct-resolution lock cards in
  the nested compositor's indistinguishable multi-output metadata. Output
  removal and live scale updates after removal have fake-Wayland coverage.

### Blocked

- No user blockers.
- External inputs remain absent on this host: the Unicode emoji source and
  CLDR annotations for `scripts/check-emoji.sh` (exit 2), and
  `/efi/grub/bgrt-splash.bmp` for `scripts/check-boot-splash.sh` (exit 1).
- Host service installation, compositor reload and host switchover have not
  run.

## Milestone plan

1. Foundations: workspace layout, config store, new CLI and IPC, theme, drawing
   primitives, window and layer-shell abstractions, the deterministic pixel
   comparison harness, and one vertical slice proving the dock pill, one
   applet, a menu and a floating card window.
2. Horizontal parity: all applets, launcher, notifications, clipboard,
   keyboard, promptd, polkit and portal, with feature tests and pixel
   comparisons.
3. Lazy apps and greeter: notes, files, annotate, media and greeter login,
   lock, preview and applet strip.
4. Machine integration: installers, scripts, systemd units, desktop entries,
   Hyprland rules, palette and emoji generators, boot splash prerequisites and
   migration, with every in-repo caller updated to the new CLI and IPC.
5. Full audit: every row in `parity.md` checked with feature tests and a
   zero-diff pixel matrix, full visual regression pass, clean build and full
   test suite.

## Next work

Complete the remaining live checks when desktop access is available: real PAM
password login and lock, system-bus polkit
authentication, live synthetic pointer and keyboard delivery, a real
production session lock, and full host installation, compositor reload and
host switchover. Provide the external emoji source and the boot splash frame
asset before running those gates on the host. Rerun `scripts/build-all.sh`
after any crate source change so the release stamp stays current. Keep the 156
non-captured rows classified by disposition and add production tests where a
non-captured state has no v1 reference.
