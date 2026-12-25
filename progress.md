# Progress

## Current state

- The workspace builds the CLI and service binaries under `crates/tinshell-cli`,
  the shared crates, every app crate and the greeter. The workspace test suite
  passes 2032 tests across 81 suites, with 3 harness crate tests.
- The pixel manifest holds 525 scenarios. 369 have committed reference images
  under `harness/expected/v1/` and 156 carry explicit non-captured dispositions:
  21 `covered-by-feature-test`, 134 `non-v1-parity`, 1 `v2-only` and 0
  `remaining-live-only`. All 369 captured scenarios compare with zero differing
  pixels through `harness/tests/pixel-oracle.sh`. Production-path renderers and
  tests cover 361 captured scenarios; the remaining 8 are `tinshell-slice`
  previews (7 slice clocks and `files-card-default`). Ten live popup references
  under `harness/expected/v1/notifications-popup-live-*.png` are crate
  reference tests outside the manifest counts.
- Tooling speedups: development builds use line-table-only debug info and no
  dependency debuginfo, the eight testless CLI binaries skip test harnesses,
  shellcheck runs in bounded parallel batches of eight with deterministic
  reporting, and the build stamp includes project and user cargo config files.
- Shared window sizing core: layer windows report content-derived extents via
  `window_content_extent` and `window_content_generation`; the bridge resizes in
  place, preserves dirty frames until configure, and stages margins, input and
  blur regions with the new-size buffer. XDG card windows keep pinned and
  configure sizing. Hit regions carry `CursorRole` through `pointer_cursor` and
  `wp_cursor_shape_v1`, and wheel routing uses `HitMap::scroll_target`.
- Dock menus size their layer from content, clear empty input regions, paint no
  scrollbars, align right-hand values on one advance edge, brighten hovered
  status labels without pinning toggle rows active, and keep menu-pinned panels
  open across hover while clearing stale hover state after menu close. Dock
  output events reflow logical geometry for rotated transforms, move mode
  resets offsets, output selection prefers the origin output, vertical docks
  stack the capture overlay, and lockSession inhibit toggles hold optimistic
  intent until pushed confirmation or rollback.
- Notes image copy/paste renders block lines `![alt](relative-path)` while
  text-only Pango output stays unchanged. Images live in a sibling
  `<note-stem>.assets/` sidecar with content-hash names, prune cleanup without
  symlink following, undo-safe asset retention, and save-as/named-save export
  copying with rewritten relative links. Clipboard image paste and copy use a
  production-only bounded adapter with development isolation refusal and
  fake-backed tests.
- Notifications resolve centre group headers from the representative entry
  icon metadata, shrink exiting popup layer height, input and blur regions with
  the frame content, and drop collapsed centre retained height when children
  change. Launcher layout and paint derive card and viewport height from
  content and retarget height on results, pending glyph, config and width
  changes.
- Consumer app sizing: annotate editors and portal choosers adopt compositor
  Configure extents in place, clipboard pickers derive monitor dimensions from
  output logical size, files clamps render width to the configured window and
  routes wheel scrolling through rows, keyboard anchors input regions to the
  configured surface, and files and portal request ew-resize over preview
  dividers.
- Greeter strip pointer and touch input opens and drives applet panels, polls
  the live sysfs charge threshold before the store with verified gliding
  updates, resets power action slots on panel close, and holds lockSession
  inhibit intent until pushed confirmation or failure rollback.
- `<instance> debug frames [seconds] [window-label-prefix]` measures one
  configured window on demand through the host IPC path. It defaults to 5 s and
  caps at 60 s, forces repaints at the fastest output refresh during a bounded
  run, records presented frame timestamps, reports interval statistics and a
  stall guard, and appends one row atomically to `frame-runs.tsv` under the
  configured state directory. Client timeout selection allows 75 s for `debug
  frames` requests, matching the host deferred reply bound, while ordinary
  requests keep the 30 s bound.
- Release binaries and their source stamp are current
  (`2a9a3e35465459d28d46762fefa0c447231d6225d2cc4d30d3163ddf682559c0`, 465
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
  offscreen rendering works on the AMD iGPU and is limited to texture caching,
  sampling and compositing where pixels stay identical to Cairo. `tinshell-ui`
  has a Vulkan compute path for large image scaling, enabled by default;
  `TINSHELL_GPU_IMAGES=0` or `off` disables it, `=1`, `on`, `true` or `yes`
  keeps the 512x512 source-area threshold, and `=all` drops it for exactness
  checks. It reproduces Cairo's GOOD filter (pixman bilinear or separable box
  convolution) in fixed-point integer arithmetic. Measured on the AMD Radeon
  890M: 1920x1080 to 1340x752 scaling dropped from 16.33 ms to 3.01 ms wall and
  16.5 ms to 2.0 ms CPU per frame (iGPU busy 10% to 24%), and 1000x750 to
  666x500 from 5.35 ms to 0.69 ms; small upscales stay on Cairo. Resident host
  startup warms the wgpu device and pipelines on a background thread; an image
  before warm-up completes and any init, shader, device or unsupported case
  falls back to Cairo. The GPU path matches Cairo zero-diff in unit tests
  across bilinear, box, fractional-edge and alpha cases, and both
  `harness/tests/pixel-oracle.sh` and `TINSHELL_GPU_IMAGES=all
  harness/tests/pixel-oracle.sh` pass all 369 captured references.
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
- Final validation after the drag, fast-boot, notification and dock overflow
  fixes passed: `cargo fmt --all -- --check`, `cargo clippy --offline
  --all-targets -- -D warnings`, `cargo check --offline --workspace
  --all-targets`, `cargo test --offline --workspace --no-fail-fast` (1963
  passed across 81 suites), harness tests (3 passed),
  `harness/tests/pixel-oracle.sh` (369/369),
  `harness/tests/smoke.sh --v1-root "$TINSHELL_V1_ROOT"` (SMOKE PASS),
  `scripts/check-scripts.sh` (60
  scripts), `scripts/tests/run.sh` (19 tests), `scripts/check-paths.py` (0 hits
  in 646 tracked files), `scripts/check-hypr-rules.sh` (14 fragments),
  `scripts/build-all.sh --quiet`, `scripts/check-builds.sh`, both dry runs and
  `scripts/check-palette.sh`; `scripts/check-emoji.sh` exits 2 and
  `scripts/check-boot-splash.sh` exits 1 for their absent external assets.
- Dock, launcher and notifications UI fixes: selected applet steps keep the
  panel open, wifi, bluetooth and capture panels pin open while their menu is
  on screen and close with the menu, overflow mode steps stay open and move
  mode animates
  the panel closed; live step option glyphs fade in with panel growth under a
  curved leading-cap mask so the leading option crossfades with the applet's
  own fading glyph, while captured opening frames keep the v1 reference
  painting; clock notch cross-fades scale layer shadows, skip the idle underlay
  on lit ticks and use the overflow clock fade once. Dock external commands,
  openers, notifiers, route calls and hyprctl go through an injected runner so
  unit tests spawn no desktop services and screengrab folder expansion uses the
  isolated AppEnv home. Launcher emoji grids honor `grid.visibleRows` beyond
  five and cap live glyphs at the full-row cell size for the configured columns.
  Notification centre window size comes from the last sync, rendered frames are
  cached by visual state, off-viewport cards are skipped and icon-theme lookups
  build cached indexes with background prewarm. Release profiling of a
  30-notification centre render dropped from 640 ms to about 35 ms after the
  first icon-index prewarm, with cached repeated frames under 0.2 ms and
  unchanged-hover frames avoiding repaint; all 369 pixel references stay zero
  diff. A production shell restart after a fresh normal-priority notification
  reported `tinshell-boot: artifacts current - skipping warm`, all three dock
  layers mapped at 234x140, 560x296 and 160x160, position top-right and overflow
  mode auto preserved, dock and promptd pings answering, and a clean journal.
- Dock applet hitboxes are circular: the pill input region and hit test use the
  union of visible closed applet discs and open panel stadiums, rejecting
  square corners, gaps between circles, invisible reveal entries and backdrop
  outside the circles; pointer, hover, press/release, touch, panel-drag and
  move-mode drag routes share that geometry. Crate tests cover circle and
  stadium capture, hover, press, release, touch, invisible reveal entries and
  move-mode drag circle rejection.
- Live applet panel rings retract and expand on the open and close timelines
  even when the selected circle stays at the dock origin: same-glyph option 0
  step panels keep the glyph opaque while the ring fill follows panel growth,
  and continuous panels with a stationary target follow growth instead of the
  degenerate zero travel distance. Frame-stepped host, live model and pixel
  tests cover four-option panels on option 0 across dock positions, moving
  selections and continuous values at the origin; captured reference frames
  keep the legacy ring fill.
- Dock pill layers anchor the row axis at the start edge with the live start
  margin; band resizes stage the start margin until the new-size buffer commit,
  so top-right hover reveal keeps the compact content anchored with no
  stale-buffer jump, matching v1 cubic-out slot glide and cubic-in appear
  frames. Frame-stepped host tests cover the compact-to-revealed sequence,
  layer/buffer extent, painted right edge, v1 timeline and unique frames. XDG
  toplevel configure sizes are adopted after the pinned initial size, and Notes
  tracks configured window dimensions for pointer, menu and card render
  geometry; rendered card checks cover 250x250, 640x480 and 900x300.
- Dock interaction tests cover touch double-tap move cancellation, immediate
  hover rearm after move cancel, rapid pointer sweeps opening every crossed
  applet, continuous battery and workspace drag displays across backend polls
  with quantized final commits, and one-frame value-tick advance with v1
  rise/fall frame sequences. Battery release keeps its local cap target and
  repeated polls leave drag targets and slider displays intact. Panel timeline
  tests pin linear open, cubic ease-in close, leave grace, reopen and action or
  Escape close frames; volume and brightness drags render fractional subpixel
  sliders with step readouts and commands; overflow reveal, collapse, mode and
  status visibility transitions assert layer extent and painted content bounds
  at every frame across dock positions with disjoint boxes. Numeric volume and
  brightness readouts and the clock transient dial centre on a fixed tabular
  digit cell through `Canvas::draw_digits`
  (`tinshell-draw/src/lib.rs::digit_readout_origin_stays_equal_across_glyph_ink_widths`),
  keeping the readout still across digit ink width changes while the 369
  captured references stay zero-diff.
- Files and Portal visual parity fixes cover narrow-listing column sizing and
  clipping with header labels, blank loading lists without focus rings, decoded
  still previews hiding the open action, local-time listing and preview stamps,
  Portal preview details with decoded stills, and Portal header column expansion
  and sorting. Dock and app frame-boundary tests cover in-place layer size and
  keyboard updates, region commits, and panel open and close frames that stay
  opaque across the transition.
- Live-equivalent 96 dpi capture now covers Files (10 references), Portal
  (11 references), Notes (5 references) and promptd/polkit captures, matching
  the Wayland settings portal font DPI. Files preview buttons measure 30 logical
  px tall; Portal rows keep the two pixel right margin and clip the selected
  name-entry top antialias row; Notes use the live inherited 13.333 px text
  size. The 26 refreshed references and the unchanged promptd/polkit references
  all match the production renderers with zero differing pixels across the 369
  captured scenarios.
- Dock clock reads local wall time from the system TZif offset through
  `tinshell-app::localtime`, using 24-hour HH/MM digits with no date; the
  shared helper also serves clipboard and frame-run timestamps. On this MST
  host the clock now matches `date` instead of displaying UTC seven hours
  ahead.
- Media and Greeter visual parity fixes cover the v1 10 px white text-shadow on
  hovered viewer and transport footer labels, filename editor selection
  highlighting, focused caret, pointer and keyboard selection and horizontal
  scroll to the caret, and Greeter field glyph hover radial halos with a white
  eye glyph and off-white field accent glow. Side-by-side v1 and v2 renders
  match pixel-for-pixel, and the 4/4 media and 6/6 greeter committed references
  remain exact.
- Final validation restarted the production shell onto the rebuilt release
  binaries with `ActiveState=active`, `SubState=running`, `NRestarts=0` and
  `ExecMainStatus=0`; dock pill 114x140 at 1318,8, menu 560x296 at 440,302 and
  corner 160x160 at 0,0 mapped with dock position `top-right`, `dock ping`,
  `promptd ping`, `notifications dnd get`, `clipboard debug` and read-only dock
  debug geo, state, focus, menu, overflow and region requests answered, and the
  journal logged `tinshell-boot: artifacts current - skipping warm` with no
  error, panic, failed or protocol lines. A normal notification popup mapped
  and cleared by 18 s, and `scripts/check-builds.sh` stayed current over 460
  source files.
- Launcher and host input fixes have crate tests for rewinding a keymap fd left
  at EOF, in-place layer size and keyboard updates without recreating the
  window, non-ASCII numeral literal guards, icon theme index caching and
  scroll-shifted list row painting. Live production checks through the route
  path typed, selected, pointer-scrolled and dismissed the launcher with the
  layer window id stable across the animated height change; the notification
  popup layer mapped on send and cleared after 17 s under the wall-clock expiry
  fix.
- Post-rebuild host behaviour: interactive promptd requests wait without a
  read cap; PAM validation on `astal-auth` authenticates without the account
  stage; promptd caches layout and rendered frames by visual fingerprint and
  schedules redraws only for visual changes; notification live popups use v1
  card geometry, measured wrapped layout, resolved header icons with fallback,
  action rows and image thumbnails, with ten live popup references matching v1
  pixels; clipboard history and GIF/thumbnail work are cached off the poll
  path and service hooks run once per loop; dock redraws use painted-field
  per-window dirty keys, A-to-B panel transitions animate the outgoing close,
  opening spans about 300 ms of frame-paced deadlines, overflow pointer clicks
  and drags select steps, volume and brightness pointer motion updates display
  immediately while background writers coalesce commits at 33 ms and release
  writes the final value, overflow auto mode closes after leave grace, panel
  close animation and idle delay and re-arms collapse when a hidden applet
  panel closes, and periodic applet probes run on coalesced background workers
  with cached values. Applet domain watchers publish volume, brightness, MPRIS,
  tablet, workspace, Wi-Fi, Bluetooth, battery-store and screengrab events with
  a backend wake flag shared with the host loop, and Wi-Fi and Bluetooth
  mutation calls return pending immediately while final results arrive as
  action-result events; greeter strip unwraps MPRIS envelopes and eases live
  values; shared media preview state syncs across Files, Media and Portal
  processes and windows; files monitors poll on a bounded interval and catch
  in-place writes; notification, launcher and promptd animations run on frame
  deadlines; portal chooser preview revisions enter the host fingerprint.
- Live applet parity fixes have crate tests for sleep-inhibit intent persistence,
  mount restore, failed-acquire rollback and dropped-provider cleanup; wifi
  NetworkManager D-Bus watch and pushed-status updates without waiting for the
  30 s poll; value-tick walking, deadband, first-reading adoption, absent and
  hidden readings and frame deadlines for performance temperature and battery
  wattage; overflow mode-change frames for all hide, show and auto pairs from
  idle and revealed sessions with ordered fade-out, glide and fade-in phases;
  overflow transient readout updates across rapid backend volume and brightness
  events and timeout cross-fade; and move-mode drag, snap persistence,
  double-click restore, held pointer timeout suspension and margin-only
  in-place layer updates that keep the window and pointer route.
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
- `tinshell-boot boot` checks the artifact stamp and required binaries through
  `scripts/check-builds.sh` before warming. Current artifacts skip the warm
  build and spawn the shell immediately; stale or missing artifacts run
  `tinshell-host warm --set shell` first and keep the existing warm-failure
  per-app fallback. `scripts/build-all.sh` serializes concurrent builds with a
  lock at `target/.build-all.lock`.
- Dock sweep hover: pointer leave records the last sample and an enter within
  `SWEEP_GAP_MS` (250 ms) with movement opens the crossed applet immediately
  instead of waiting the 60 ms tap guard. Crate tests cover gap leave/enter
  crossing and the bare-enter delay.
- Bluetooth volume colour: the volume domain reads the sink node's `device.id`
  device properties (`device.bus`, `device.form-factor`) so Bluetooth sinks map
  to `volumeByType.bluetooth` blue. Crate tests cover parser and classifier
  shapes, the volume applet ring and the overflow dial transient.
- Screengrab hover glow: screengrab settings option rows set the hovered row
  flag for every clickable row, pointer hover routes every settings option, and
  hovered non-active rows brighten muted right-hand status labels while active
  rows keep their active paint and inline entry rows brighten only their value.
  The Save folder label renders at the emoji size like v1, matching the
  committed reference. Crate tests cover row flags, status-label hover, the row
  after Save folder, pixel changes and pointer motion per row.
- Greeter applet strip input, actions and animation: pointer hover and pointer
  or touch presses route to visible discs and open panel stadiums with the
  shared dock `CaptureShape` geometry. One panel opens at a time; slider and
  step drag or click handling commits volume, brightness and battery sliders
  and performance, media and power steps through the greeter local domains, the
  session applets socket and direct logind power calls. Panel cells render
  through the shared dock renderer with per-cell `panel_open` and `growth`;
  opening, closing, reopening and switching panels follow the dock's eased
  frame timelines with live ring and curved option-glyph crossfades, and the
  strip exposes its next frame deadline so the greeter loop repaints while
  animating and settles idle. Battery threshold and system uptime are polled
  locally. Presses over the strip are consumed while outside clicks still
  reach the login card. Regression tests:
  `tinshell-greeter/src/strip.rs::strip_panel_open_grows_linearly_and_closes_with_cubic_ease_in`,
  `tinshell-greeter/src/strip.rs::strip_panel_reopen_from_mid_close_finishes_remaining_open_duration`,
  `tinshell-greeter/src/strip.rs::strip_panel_switch_animates_old_close_and_new_open_together`,
  `tinshell-greeter/src/strip.rs::strip_panel_growth_drives_continuous_ring_and_step_option_samples`,
  `tinshell-greeter/src/strip.rs::strip_pointer_opens_power_and_brightness_panels_and_returns_actions`,
  `tinshell-greeter/src/app.rs::strip_pointer_open_schedules_strip_frame_deadlines_and_settles`
  and
  `tinshell-greeter/src/app.rs::window_pointer_events_drive_strip_panels_and_keep_card_clicks`.
- Greeter battery slider and closed power glyph: the open battery panel slider
  reads the charge threshold over 0-100 in 5-point steps with default 100
  instead of the pack percentage, and closed power cells render uptime through
  the shared `StepIcon::Power` step sample (shutdown glyph when uptime is
  unreadable) instead of the logout fallback glyph. Preview login and lock
  fixtures pin deterministic uptime `1h` and were regenerated to show the
  uptime power cell. Regression tests:
  `tinshell-greeter/src/strip.rs::battery_panel_readout_tracks_threshold_not_battery_capacity`
  and
  `tinshell-greeter/src/strip.rs::closed_power_cell_renders_uptime_step_instead_of_logout_fallback`.
- Menu-pinned applet hover guard: wifi, bluetooth and capture panels pinned by an
  open menu ignore hover opens from another applet until the menu closes, then
  hover switching resumes. Crate tests cover hovering while pinned and resume.
- Bluetooth toggle bounce: dock Bluetooth step selections hold the intended
  power state while the background mutation is in flight, ignore stale cached
  status polls and mismatched pushed status events until a matching pushed
  status confirms the new state, and roll back to the real backend state with
  the mutation error on failure; rapid repeated toggles queue as separate
  mutations and settle on the last selection. `setBluetoothEnabled` queues each
  toggle on the Bluetooth worker and reports `bluetoothActionResult` with
  `action: "setEnabled"`, the requested `enabled` value and the provider
  result. Crate tests cover off-to-on, on-to-off, stale events and polls,
  repeated toggles and failure rollback
  (`bluetooth_toggle_keeps_pending_state_and_ignores_stale_status`,
  `background_toggle_actions_allow_repeats_and_report_enabled_state`).
- Capture panel pinning: the screen grab capture and settings menus pin the
  capture panel open against pointer leave and touch or tablet auto-close, and
  closing either menu animates the panel closed. Capture step actions use the
  `panel_open` guard; capture still and video steps switch the menu mode
  without closing, reselecting the active mode closes through `close_menu`, and
  settings step 3 closes through `close_menu`. Crate test
  `screengrab_panel_pins_with_its_menu_and_closes_animated` covers pinning,
  menu mode switching, leave grace and animated close for both capture menus.
- Notes editor interaction fixes: clicks use the Pango trailing edge so clicking
  past the last glyph places the caret at end-of-text, double-click within
  400 ms selects the word under the pointer, typing and edits autoscroll the
  caret into the viewport, unfocused notes draw no caret, wheel scrolling uses
  the raw surface-local delta, click mapping clamps the scroll offset against
  freshly built wrapped layout, and Up/Down move across wrapped visual lines
  preserving column and selection. Crate tests cover each behaviour.
- Files resize fix: `window_bindings` keeps the stable card frame spec so a
  configure resize updates live geometry and rerenders in place instead of
  destroying and recreating the XDG window, and `window_width` clamps to the
  card minimum for shrink repaints. Regression test
  `configure_resize_updates_geometry_without_recreating_window` covers
  820x520 and 560x400 configure events with stable host window id.
- Files resize crash fix: an XDG configure acknowledges the serial and clears
  the host duplicate-frame signature so the next present commits even when the
  rendered frame matches the previous one, and the window bridge calls
  `force_next_frame` on configure events so repeated or same-size configures
  apply `ack_configure` instead of spinning on a redraw loop. Regression test
  `configure_event_forces_the_next_present_to_commit` covers the forced commit;
  live resize verification remains for the user.

- Clipboard startup restore: at startup the clipboard app re-claims the newest
  history entry as the active selection, text through `wl-copy` or image bytes
  from its stored blob, records the claim fingerprint so the watcher ignores
  the echo, and leaves history and pins unchanged. Development deployments skip
  the restore and run no `wl-copy`. Unit and fake-tool tests cover newest-text
  and image restore, empty, missing and unusable history, production one-shot
  restore and development disablement; no live selection ownership was checked.
- Notes selection clip: per-line selection fill is clipped to the card
  rounded-rect path and a 4 px inset from the card edge, keeping highlighted
  lines off the corners. Regression test
  `selection_fill_clips_to_card_rounded_path_and_edge_inset` covers the corner,
  both edge insets and interior selection paint.
- Notifications image cache: decoded popup body images and raster header icons
  are cached per thread in a bounded LRU keyed by path, cap dimensions, file
  length and modification time (16 entries, 32 MiB). Crate tests cover cache
  hits, stale-identity replacement and LRU eviction.
- Files preview decode: the preview stores the decoded `Rc<ImageSurface>` keyed
  on entry path, size and modification time, so frames reuse it without a PNG
  encode or per-frame decode and a changed entry replaces it. Crate test covers
  surface reuse and replacement.
- Portal preview decode: the preview stores the decoded `Rc<ImageSurface>` keyed
  on path, length and modification time, so rendering reuses it without a PNG
  encode or per-frame decode. Crate test covers reuse and changed-source reload.
- Greeter wallpaper cache: the lock wallpaper is decoded once per source
  identity (path, length, modification time) into a per-thread bounded LRU (4
  entries, 64 MiB) reused across lock frames and outputs. Crate tests cover
  cache hits, stale-identity replacement and LRU eviction.
- Media frame offload: video, album-art and animated frames try
  `try_paint_rgba_gpu` before the CPU premultiply path, and the CPU fallback
  caches one premultiplied ARGB32 surface per slot keyed by frame identity and
  cleared when frames are replaced. Tests cover shader premultiply parity, the
  integer premultiply formula and frame cache reuse.
- Media still scaling: media stills use `paint_image_with_matrix` with the Gtk
  f32 scale/origin matrix; the GPU pattern-matrix centre uses integer clipped
  painted extents so fractional destinations and clips match Cairo. Tests cover
  fractional and clipped still parity.
- Dock applet step animation: clicks and drags settle through the shared
  quad-in-out snap over `timing.stepSnap`, backend-driven option changes and
  the off scan snap-back glide over `timing.externalChange`, a pending external
  target waits for a snap commit and then glides from the committed option, and
  pointer drags cancel an in-flight step animation. Wi-Fi and Bluetooth scan
  actions no longer call `set_direct`, so a scan selection from off glides back
  to the enabled option instead of snapping; keyboard and overflow `set_direct`
  calls after the snap commit stay because they do not produce a visible snap.
  Crate tests cover every applet's option steps, the pending external target
  after a snap commit, drag cancellation and the off-to-scan glide for both
  radios (dock 240 tests; 3 added by these fixes and 3 by the later hover glow
  and pin guards); live visual confirmation of the Bluetooth
  off to scan click path stays for the user.
## Remaining gaps

- The production shell service was restarted onto the rebuilt release binaries
  and verified active/running with dock pill, menu and corner layers mapped at
  scale-2 geometry (pill 234x140 at 1198,8, menu 560x296 at 440,302, corner
  160x160 at 0,0), closed empty input regions, `dock debug overflow` clean idle
  state (`revealed=false`, `overflowPanel=false`, no open panels), clean shell
  journal with no error, panic, failed or protocol lines. The fast boot path
  skipped the warm build (`tinshell-boot: artifacts current - skipping warm`).
  Direct socket p50 latency measured 0.14-0.18 ms across dock, promptd,
  notifications and clipboard probes. Idle host CPU measured 2.33-2.37% host
  (2.68-2.73% cgroup) and rchar 16.4-16.7 KB/s over two 60 s samples with no
  MPRIS player. Remaining live hand tests: volume and
  brightness drag smoothness and progressive lag, overflow click/drag and
  hover-reveal auto collapse, A-to-B panel animations, Bluetooth off to scan
  disc glide, notification popup visual spacing/icon/close and click dismissal, sudo approval dialog in a
  fresh pi session, real PAM password authentication for promptd approval,
  greeter login and lock, system-bus polkit authentication, live synthetic
  pointer and keyboard delivery on the user session, and real production
  session lock.
- Real PAM password login and lock, system-bus polkit authentication, live
  synthetic pointer and keyboard delivery, and a production session lock
  remain post-migration checks; boot splash install was not run because
  `/efi/grub/bgrt-splash.bmp` is absent.
- The host starts two tablet-helper Python pollers and `hypridle` logs
  `applets.sock` connection warnings because `/run/tinshell/applets.sock` is
  absent; both predate the shell restart and are recorded as residual host
  state.
- Distinct-resolution lock cards were not proven in the nested compositor
  because both outputs shared the same `WAYLAND-1` metadata.
- External inputs absent on this host: the Unicode emoji source and CLDR
  annotations for `scripts/check-emoji.sh` (exit 2), and
  `/efi/grub/bgrt-splash.bmp` for `scripts/check-boot-splash.sh` (exit 1).

## Next work

Complete the remaining live hand tests when desktop access is available:
volume and brightness drags, overflow click/drag and auto collapse, panel
animations, notification popup visuals and click dismissal, sudo approval in a
fresh pi session, real PAM password login, lock and promptd approval,
system-bus polkit authentication, live synthetic pointer and keyboard delivery,
and a real production session lock. Provide the external emoji source and boot
splash frame asset before running those gates on the host.
Rerun `scripts/build-all.sh` after any crate source change so the release stamp
stays current. Keep the 156 non-captured rows classified by disposition and add
production tests where a non-captured state has no reference.
