# Progress

## Current state

- The workspace builds the CLI and service binaries under `crates/tinshell-cli`,
  the shared crates, every app crate and the greeter. The workspace test suite
  passes 1621 tests across 81 suites, with 3 harness crate tests.
- The pixel manifest holds 525 scenarios. 369 have committed reference images
  under `harness/expected/v1/` and 156 carry explicit non-captured dispositions:
  21 `covered-by-feature-test`, 134 `non-v1-parity`, 1 `v2-only` and 0
  `remaining-live-only`. All 369 captured scenarios compare with zero differing
  pixels through `harness/tests/pixel-oracle.sh`. Production-path renderers and
  tests cover 361 captured scenarios; the remaining 8 are `tinshell-slice`
  previews (7 slice clocks and `files-card-default`).
- `<instance> debug frames [seconds] [window-label-prefix]` measures one
  configured window on demand through the host IPC path. It defaults to 5 s and
  caps at 60 s, forces repaints at the fastest output refresh during a bounded
  run, records presented frame timestamps, reports interval statistics and a
  stall guard, and appends one row atomically to `frame-runs.tsv` under the
  configured state directory. Client timeout selection allows 75 s for `debug
  frames` requests, matching the host deferred reply bound, while ordinary
  requests keep the 30 s bound.
- Release binaries and their source stamp are current
  (`fa862a87633de56e172d16d71d2206e37d0ac11f71dc0d629d5c35f991290256`, 455
  source files); `scripts/check-builds.sh` exits 0 after `scripts/build-all.sh`.
  `scripts/check-palette.sh` exits 0 with carriers current at revision 2575377.
  `scripts/check-emoji.sh` exits 2 without its external Unicode and CLDR sources.
  `scripts/check-boot-splash.sh` exits 1 on this host because
  `/efi/grub/bgrt-splash.bmp` is missing; a prepared `TINSHELL_SYSROOT` staging
  root passes its checks.

## Architecture

- UI stack: custom Rust on Wayland and layer-shell with `cairo-rs` 0.22.11 and
  `pangocairo` 0.22.9 drawing against system Cairo and Pango, with no GTK
  dependency.
- Wayland integration: `wayland-client` with `wayland-protocols` for layer-shell
  surfaces, XDG windows and popups, and `ext-session-lock-v1` for the lock
  screen.
- Rendering evidence: Rust Cairo/Pango matched the gjs/Pango/Cairo baseline on
  all 352,000 compared pixels at scale 2. `tiny-skia` differed on 23,468 of
  80,000 pixels and `cosmic-text` on 17,479 of 240,000 pixels. `wgpu` 27.0.1
  offscreen rendering works on the AMD iGPU and is limited to texture caching
  and compositing where pixels stay identical to Cairo.
- Layout and styles: Rust layout and style engine without GTK. The style and
  layout engine reproduces measured geometry, colours, text metrics and
  decorations from the reference surfaces.
- Reference capture: the deterministic pixel harness compares Cairo/Pango
  renders with committed GTK Cairo references for 369 scenarios. The canonical
  baseline is the GTK Cairo renderer, not the production GTK OpenGL renderer
  (`GSK_RENDERER=gl`); the measured Cairo-to-OpenGL delta on the files card is
  16,411 of 52,800 pixels from antialiasing and alpha 128 versus 127.
- Data compatibility: existing user config, state and data paths and formats
  are read in place at switchover. Internal framework files use tinshell v2
  equivalents under distinct development names.

## Verification

- Isolated development instances with `TINSHELL_DEV=1`, isolated XDG and
  runtime directories, distinct `tinshell-v2-dev-*` namespaces, symlinked
  Wayland and Hyprland sockets and exact-pid cleanup ran against the real
  Hyprland compositor while the production shell stayed active. Dock pill, menu
  and corner layers mapped with settled band geometry, explicit empty input
  regions on closed menu and corner layers and live focus state; live volume,
  brightness, backend applet samples, workspace events, hover, touch, overflow,
  clock easing, menu and move debug paths answered. A 2x output received
  `wl_surface.set_buffer_scale(2)` and pixel-doubled buffers.
- Notification D-Bus calls answered `GetCapabilities`, `Notify` and
  `CloseNotification`, and the popup layer mapped at 1440x86 with zero protocol
  errors. A private nested compositor passed `wl-copy` and `wl-paste` text and
  image round trips, `grim` still capture, bounded `wf-recorder` video, a
  private session `gdbus monitor`, and read-only system-bus monitors for
  NetworkManager, BlueZ and UPower.
- The lock screen mapped `ext-session-lock-v1` surfaces for one output and for
  two outputs without a null-buffer commit, and hotplug added a second card.
  The nested multi-output run reported both outputs with the same `WAYLAND-1`
  metadata, so distinct-resolution lock cards were not proven live; output
  removal and scale changes after removal have fake-Wayland coverage.
- Fake-Wayland and private D-Bus tests mapped dock, notifications, promptd and
  portal windows, delivered key and pointer events, and answered notification,
  promptd input and portal `OpenFile` flows.
- An isolated staging rehearsal passed user install, root install, greeter
  deploy, boot splash install, setup dry run and switchover apply and rollback
  with scratch HOME, sysroot and fake tool wrappers. Root install preflights
  the greeter binary and build stamp (exit 3) and `/etc/pam.d/astal-auth`
  (exit 1) before any root write; dry-run reports missing prerequisites without
  writing. Snapshot version 2 manifests record created parent directories and
  file and symlink mtimes; rollback restores metadata and removes empty created
  directories while keeping pre-existing directories and unrelated files.
- Production migration installed v2 user and root configuration, greeter
  payloads and Hyprland rule fragments with `--no-boot`; v2
  `tinshell-shell.service` is active and enabled, greetd stays enabled and
  active, boot assets are untouched and the compositor reload reports no config
  errors. Notification and portal names and the polkit agent are registered,
  the existing dock state, config and user data were read in place, and the v1
  checkout remains untouched. Backups and rollback commands are recorded under
  `$XDG_STATE_HOME/tinshell-v2/switchover/20261219-175641-user` and `-root`,
  with critical login files under
  `$XDG_STATE_HOME/tinshell-v2/migration-backup-20261219-175641`.
- `<instance> debug frames` has host IPC, `tinshell-ipc` client and
  `tinshell-app::frame_log` tests covering option parsing, reply fields,
  percentile and missed-deadline boundaries, stall detection, atomic TSV append,
  local timestamps, isolated development state paths, 60 s cap timeout selection,
  slow replies and bounded timeout failure. Live measurement on the real
  Hyprland session through the isolated v2 dev dock route reported 56 frames over
  1.0 s at 56.0 fps (mean 17.8 ms, p50 17.6 ms, p95 18.5 ms, worst 32.6 ms, best
  16.1 ms, 1 missed 60 Hz deadline, 0 missed 30 Hz deadlines), wrote the TSV
  header and row under the isolated state path, measured 1.33% idle CPU over
  3 s, and left zero dev layers while the production shell stayed active.

## Remaining gaps

- Live checks not exercised: real PAM password authentication for greeter login
  and lock, system-bus polkit registration and authentication, live synthetic
  pointer and keyboard delivery on the user session, and real production
  session lock or shell restart.
- Real PAM password login and lock, system-bus polkit authentication, live
  synthetic pointer and keyboard delivery, a production session lock and a
  service-unit shell restart remain post-migration checks; boot splash install
  was not run because `/efi/grub/bgrt-splash.bmp` is absent.
- Distinct-resolution lock cards were not proven in the nested compositor
  because both outputs shared the same `WAYLAND-1` metadata.
- External inputs absent on this host: the Unicode emoji source and CLDR
  annotations for `scripts/check-emoji.sh` (exit 2), and
  `/efi/grub/bgrt-splash.bmp` for `scripts/check-boot-splash.sh` (exit 1).

## Next work

Complete the remaining live checks when desktop access is available: real PAM
password login and lock, system-bus polkit authentication, live synthetic
pointer and keyboard delivery, and a real production session lock and shell
restart. Provide the external emoji source and boot splash frame asset before
running those gates on the host.
Rerun `scripts/build-all.sh` after any crate source change so the release stamp
stays current. Keep the 156 non-captured rows classified by disposition and add
production tests where a non-captured state has no reference.
