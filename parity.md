# Parity checklist

This checklist covers the behaviour of tinshell v1 that tinshell v2 must
provide. Each row has a status. Status values are `not-started`, `in-progress`,
`done` and `blocked`. A row is `done` only when a committed programmatic test
covers its required behaviour and, for rendered items, a pixel comparison
passes with zero differing pixels.

tinshell v1 is the reference. Open conflicts found while deriving this list are
recorded in `parity-open-questions.md`. Replaced framework mechanisms are listed
in `non-parity.md`.

Development and test instances of tinshell v2 run with isolated XDG config,
state, data, runtime and cache directories, or explicit `TINSHELL_*` path
overrides, and with distinct IPC names, D-Bus names, layer namespaces and app
ids. They never read or write live tinshell v1 files or machine-global paths.
Only the final switchover uses the installed paths and names. User-facing
config, state and data files are read in place at switchover; internal
framework files are replaced with tinshell v2 equivalents under distinct
development names.

The UI stack is custom Rust on Wayland and layer-shell with `cairo-rs` and
`pangocairo` drawing and no GTK dependency. The deterministic pixel harness
compares every rendered scenario with the tinshell v1 GTK Cairo renderer
capture baseline using the rules in `AGENTS.md`.

The canonical pixel comparison reference is the GTK Cairo renderer capture
baseline, not the production GTK OpenGL renderer (`GSK_RENDERER=gl`). The
measured Cairo-to-OpenGL delta on the files card is 16,411 of 52,800 pixels,
from antialiasing and alpha 128 versus 127, and is an internal GTK rendering
detail. Tinshell v2 Cairo/Pango output must match the Cairo reference with zero
differing pixels and no tolerances. The `TINSHELL_GPU_IMAGES` Vulkan compute
path is enabled by default (`=0` or `off` disables it, `=all` drops the source
threshold for exactness checks), warms its device at resident host startup with
Cairo fallback on warm-up miss or failure, reproduces Cairo's GOOD filter
fixed-point sampling, and passes all captured references with zero differing
pixels in default and `=all` runs.

## Verification evidence

Status values: `not-started`, `in-progress`, `done` and `blocked`. A row is
`done` only when a committed programmatic test or pixel comparison covers its
required behaviour and no live-only check remains for it. `in-progress` marks
implemented behaviour with remaining live-only verification or row-specific
evidence still missing. `blocked` marks behaviour that needs an external asset
or host action outside this repository checkout.

The manifest has 525 scenarios: 369 have committed reference captures and 156
carry a non-captured disposition. `harness/tests/pixel-oracle.sh` builds the
release render binaries and `pixdiff`, renders all 369 captured scenarios in an
isolated temporary directory with the pinned fontconfig and isolated XDG cache,
and compares each output with `harness/expected/v1/`. The run reports
`ORACLE PASS captured=369 passed=369 failed=0` with exact dimensions and zero
differing pixels. Files (10), Portal (11) and Notes (5) references are
live-equivalent full-window 96 dpi captures, and promptd/polkit captures run at
96 dpi with unchanged reference pixels. The 156 non-captured rows have no v1
reference image and are classified explicitly below and in `harness/README.md`:
21
`covered-by-feature-test`, 134 `non-v1-parity`, 1 `v2-only` and 0
`remaining-live-only`.

Per-family evidence:

| Family | Captured rows | Total rows | Pixel path and production proof | Programmatic feature coverage | Pixel result |
| --- | --- | --- | --- | --- | --- |
| dock, applets, menus and clocks | 232 production + 7 slice clocks | 304 | `dock-render` through `tinshell_dock::fixture::render_scenario`, which calls production `render_scene_png` and `render_menu_png`; `fixture::tests::production_dock_fixtures_match_v1_pixels` compares all 232. `tinshell-slice render` owns the 7 `slice-clock-*` previews. | Dock live models, panels, menus, overflow, pointer, touch, move, clock easing, applet domains and socket tests; live Hyprland dev host verified band geometry, explicit input regions, focus debug and 2x output buffers; isolated samples, hover, touch, overflow and menu debug checks. | 232/232 zero diff production path; 7/7 zero diff slice preview. |
| launcher | 13 | 30 | `launcher-render` renders through `tinshell_launcher::fixture::scenarios`, which calls production `LauncherWindow::render_png`; `v1_render::tests::production_renderer_matches_every_captured_launcher_reference` compares all 13 through the same production window path. Launcher references capture the full v1 GtkWindow (`TINSHELL_HARNESS_TARGET=window`), so the outer card includes its 6 px padding and the live card keeps 1:1 logical geometry. | Query sources and bangs, copy and insertion fallback, selection viewport, row debounce, emoji recency, launcher app and host tests. | 13/13 zero diff production test and oracle. |
| notifications and centre | 26 | 37 | `notifications-render` renders through `tinshell_notifications::fixture::scenarios`, which calls production `PopupSurfaceState::render_png` and `CentreState::render_png`; `v1_render::tests::production_renderer_matches_every_captured_notification_reference` compares all 26 through the same production paths. | Popup pointer, touch, swipe, thumbnail, daemon signal, persistence GVariant and real `gsettings` keyfile tests; partial D-Bus read and private-bus `gdbus` tests; centre hit regions, touch and debug geometry; per-thread bounded image decode cache for popup body images and raster header icons; live dev host answered D-Bus calls and mapped the popup layer at 1440x86. | 26/26 zero diff production test and oracle. |
| portal | 11 | 12 | `portal-render` enters through `PortalBackend::start_request`, routes hover, selection, scroll and path edit through production pointer handlers and renders through `render_chooser_surface`. | Portal D-Bus reply, option unwrap, collision, pointer, touch, filter popup and preview open tests; decoded still preview surface reuse keyed on path, length and modification time; `captured_portal_scenarios_match_committed_references`. | 11/11 zero diff production path. |
| annotate | 11 | 14 | `annotate-render` calls production `EditorWindow::render_png` with fixture editor state. | Stroke, tool, pointer, save, copy, save-as and custom colour dialog navigation, validation and cancel tests; colour history tests; `captured_annotate_scenarios_match_v1_reference_pixels`. | 11/11 zero diff production draw. |
| clipboard | 9 | 17 | `clipboard-render` calls production `render_picker_surface` with fixture history. | Capture, startup selection restore of the newest history entry in production with development disablement, duplicate promotion, echo filter, history and reveal contract, GIF timing and selection tests; development capture and write isolation verified live and by fake-tool tests; nested compositor passed `wl-copy`/`wl-paste` round trips. | 9/9 zero diff production draw. |
| files | 10 + `files-card-default` slice | 12 | `files-render` calls production `render_browser_png` for 10 ids. `files-card-default` is rendered by `tinshell-slice` and has no production files comparison. | Listing, sort, hidden filter, navigation, pointer, queued prompt task, fingerprint and deadline tests; decoded still preview surface reuse keyed on path, size and modification time; `captured_files_window_scenarios_match_v1_reference_pixels`. | 10/10 zero diff production draw; `files-card-default` zero diff slice-only. |
| greeter | 6 | 14 | `greeter-render` calls production `render_screen_png`; `production_screen_scene_matches_captured_greeter_references` compares all six through the live app path. Fixture-backed `production_preview_and_strip_fixtures_match_expected_images` covers preview and strip. | Login, lock, preview, strip domains, PAM wording, per-output lock cards, minimal fallback, greetd Unix-socket flow, deploy and field glyph radial hover halo tests; strip pointer and touch routing to visible discs and panel stadiums, single open panel, slider and step drag or click commits, panel cell rendering through shared dock `panel_open` and `growth`, eased open/close/reopen/switch timelines with live ring and option-glyph crossfades and strip frame deadlines, battery threshold and uptime polls, battery slider threshold readout with default 100, closed power cell uptime step glyph instead of the logout fallback, and regression tests `strip_panel_open_grows_linearly_and_closes_with_cubic_ease_in`, `strip_panel_reopen_from_mid_close_finishes_remaining_open_duration`, `strip_panel_switch_animates_old_close_and_new_open_together`, `strip_panel_growth_drives_continuous_ring_and_step_option_samples`, `strip_pointer_opens_power_and_brightness_panels_and_returns_actions`, `battery_panel_readout_tracks_threshold_not_battery_capacity`, `closed_power_cell_renders_uptime_step_instead_of_logout_fallback`, `strip_pointer_open_schedules_strip_frame_deadlines_and_settles` and `window_pointer_events_drive_strip_panels_and_keep_card_clicks`; per-thread bounded wallpaper decode cache; nested `ext-session-lock-v1` runs mapped one and two output cards without null commits and added a card on hotplug; preview mapped live. | 6/6 zero diff production test and oracle; preview and strip fixtures zero diff. |
| keyboard | 7 | 24 | `keyboard-render` calls production `render_png`; `captured_keyboard_scenarios_match_v1_reference_pixels_through_the_live_app` builds and renders through `KeyboardApp`. | Layout, config migration, startup gate, key repeat, injection argv, tablet helper cleanup, pointer and window tests; isolated host keyboard command checks. | 7/7 zero diff production test and oracle. |
| media | 4 | 11 | `media-render` calls production `render_media_png` with fixture window state. | Mode and predicate, transport, animated frames, zoom, pointer, filename editing, footer hover text-shadow, selection, caret and scroll, preload, touch and portal picker tests; GPU frame premultiply and still scaling parity, frame premultiply cache and CPU fallback tests; `captured_media_scenarios_match_v1_reference_pixels`. | 4/4 zero diff production draw. |
| notes | 5 | 9 | `notes-render` calls production `render_note_png`; `captured_notes_scenarios_match_v1_reference_pixels_through_live_editors` builds state through live `NoteEditor`. | Save, debounce, save-as off loop, history, restore, pointer drag selection, focus-loss flush and scroll tests; selection fill clipped to the card rounded path and edge inset; route fixture off event loop and stale-response token tests. | 5/5 zero diff production test. |
| promptd | 24 | 36 | `promptd-render` calls production `render_dialog_png`. | Dialog kinds, async validation and cache probes off the service loop, late-result discard, password file mode, error and cancel rules; `captured_promptd_and_polkit_scenarios_match_v1_reference_pixels`. | 24/24 zero diff production draw. |
| polkit | 3 | 5 | `promptd-render` and `reference_tests::polkit_production_payloads_match_v1_reference_pixels` build state from the production polkit payload, decode it and render through production promptd. | Subject resolution, held `BeginAuthentication` reply, private-bus helper conversation, stale timeout, promptd-less instance fallback and no password logging tests; live system-bus authentication not exercised. | 3/3 zero diff production payload draw. |

Every captured scenario passes the committed oracle. Production-path renderers
and tests cover 361 captured scenarios; the 8 slice-crate previews are 7 slice
clocks and `files-card-default`. `launcher-render` and `notifications-render`
use shared fixture drivers that call the production window, popup and centre
renderers, matching the production reference tests. Dock applet opening and
closing references pin the v1 fade and flat reveal edge through
`StepGlyphReveal::V1Reference`, while live panels use the growth-faded
curved-cap reveal so the leading option crossfades with the applet's own fading
glyph, and animate their ring fill from panel growth even when option 0 or a
continuous dock-origin target keeps the selected circle still. Dock applet
hitboxes and the pill input region union the visible closed applet discs and
open panel stadiums, so square corners, gaps between circles, invisible reveal
entries and backdrop outside the circles are click-through; tests cover circle
and stadium capture, hover, press, release, touch, invisible reveal entries and
move-mode drag circle rejection. Captured launcher fixtures keep the v1 reference emoji glyph painting,
while live launcher windows cap colour emoji glyphs at the full-row cell size
for the configured columns.

Non-captured manifest statuses by family: dock 59 `non-v1-parity` and 6
`covered-by-feature-test`; launcher 17 `non-v1-parity`; notifications 5
`non-v1-parity` and 6 `covered-by-feature-test`; clipboard 8 and keyboard 17
`non-v1-parity`; promptd 12 and polkit 2 `non-v1-parity`; portal, files and
annotate 1 `non-v1-parity` each plus annotate 2 `covered-by-feature-test`;
notes 4 `non-v1-parity`; media 4 `non-v1-parity` and 3
`covered-by-feature-test`; greeter 3 `non-v1-parity`, 4
`covered-by-feature-test` and 1 `v2-only`. Status rows total 901: 602 done,
293 in-progress and 6 blocked.

Verification run results:

- `cargo fmt --all -- --check`: exit 0.
- `cargo clippy --offline --all-targets -- -D warnings`: exit 0.
- `cargo check --offline --workspace --all-targets`: exit 0.
- `cargo test --offline --workspace --no-fail-fast` with default parallel
  execution: exit 0, 81 suites, 2032 tests passed, 0 failed.
- `cargo test --offline --manifest-path harness/Cargo.toml`: exit 0, 3 passed.
- `harness/tests/pixel-oracle.sh`: exit 0, `ORACLE PASS captured=369 passed=369 failed=0`.
- `harness/tests/smoke.sh --v1-root "$TINSHELL_V1_ROOT"`: exit 0, 23
  family captures zero-diff, mutated-image exit 1 and dimension-mismatch exit 2
  checks passed, oracle passed, `SMOKE PASS`.
- Dock hover-reveal live capture at 60 fps verified top-right `overflowMode`
  `auto`: compact band 154x140 at x1278..1432, revealed band 434x140 at
  x998..1432, no stale left-edge buffer frame, monotonic cubic-out fan-out over
  the 300 ms appear window, and repeated clean frames; Notes render checks
  confirm the card background and rounded corners fill 640x480 and 900x300.
- Dock sweep hover: pointer leave records the last sample and an enter within
  `SWEEP_GAP_MS` (250 ms) with movement opens the next applet immediately
  without the tap-guard deadline, while a bare enter still waits 60 ms. Test:
  `tinshell-dock/src/input.rs`
  `gap_leave_enter_crossing_opens_each_applet_immediately`.
- Bluetooth volume colour: the volume domain resolves the sink class from the
  `device.id` device properties (`device.bus`, `device.form-factor`) so
  Bluetooth sinks map to `volumeByType.bluetooth` blue. Tests:
  `tinshell-applets/src/domains/volume.rs`
  `bluetooth_sink_node_resolves_device_bus_for_ring_colour`,
  `tinshell-applets/src/applets/volume.rs::ring_colour_uses_kind_entry_or_base`
  and
  `tinshell-dock/src/app.rs::overflow_volume_transient_uses_bluetooth_ring_colour`.
- Screengrab hover glow: every clickable screengrab settings row carries the
  hovered flag and tracks the row hit geometry; hovered non-active rows paint
  muted right-hand status labels in the menu text colour while active rows keep
  their active paint and inline entry rows brighten only their right-aligned
  value. Save folder renders at the emoji size like v1 and matches the committed
  reference. Tests:
  `tinshell-dock/src/menu.rs::screengrab_settings_every_option_glows_on_hover`,
  `tinshell-dock/src/menu.rs::screengrab_settings_status_labels_brighten_on_hover`,
  `tinshell-dock/src/host.rs::screengrab_settings_pointer_hover_tracks_every_option_row`
  and
  `tinshell-dock/src/host.rs::screengrab_settings_row_after_save_folder_glows_without_scrolling`.
  Menu-pinned wifi, bluetooth and capture panels ignore hover switching to
  another applet until the menu closes. Test:
  `tinshell-dock/src/host.rs::hovering_another_applet_keeps_menu_pinned_panel_open`.
- Bluetooth toggle bounce: dock Bluetooth step selections hold the intended
  power state while the mutation is in flight, ignore stale cached status polls
  and mismatched pushed status events until a matching pushed status confirms
  the new state, roll back to the real backend state with the mutation error on
  failure, and queue rapid repeated toggles as separate mutations settling on
  the last selection; `setBluetoothEnabled` queues each toggle and emits
  `bluetoothActionResult` with `action: "setEnabled"`, the requested `enabled`
  value and the provider result. Tests:
  `tinshell-dock/src/app.rs::bluetooth_toggle_keeps_pending_state_and_ignores_stale_status`
  and `tinshell-applets/src/domains/bluetooth.rs::background_toggle_actions_allow_repeats_and_report_enabled_state`.
- Capture panel pinning: screengrab capture and settings menus pin the capture
  panel open against pointer leave and touch or tablet auto-close, and closing
  either menu runs the animated panel close; capture step actions use the
  `panel_open` guard, capture still and video steps switch the menu mode
  without closing, reselecting the active mode closes through `close_menu`, and
  settings step 3 closes through `close_menu`. Test:
  `tinshell-dock/src/host.rs::screengrab_panel_pins_with_its_menu_and_closes_animated`.
- Dock applet step animation: clicks and drags settle through the shared
  quad-in-out snap over `timing.stepSnap`, backend-driven option changes and
  the off scan snap-back glide over `timing.externalChange`, a pending external
  target waits for a snap commit and then glides from the committed option, and
  pointer drags cancel an in-flight step animation. Wi-Fi and Bluetooth scan
  actions no longer call `set_direct`, so a scan selection from off glides back
  to the enabled option instead of snapping. Tests:
  `tinshell-dock/src/host.rs::all_applet_option_steps_animate_with_the_shared_eased_timeline`,
  `tinshell-dock/src/host.rs::pending_external_target_glides_after_snap_commit_and_drag_cancels_animation`
  and
  `tinshell-dock/src/host.rs::bluetooth_and_wifi_off_to_scan_glide_back_instead_of_snapping`
  (dock 240 tests, applets 254 tests).
- Notes editor interaction fixes: clicks map through wrapped layout and clamped
  scroll with Pango's trailing edge, double-click selects a word, edits
  autoscroll the caret into the viewport, unfocused notes draw no caret, the
  wheel uses the raw surface-local delta, click mapping clamps scroll after
  content shrinks, and Up/Down move across wrapped visual lines preserving
  column and selection. Tests cover each behaviour in `tinshell-notes` and
  `tinshell-ui`.
- Files resize fix: configure resizes update live window geometry and rerender
  in place with the stable card frame binding spec, and `window_width` clamps
  to the card minimum; regression test
  `tinshell-files/src/app.rs::configure_resize_updates_geometry_without_recreating_window`.
- Files resize crash fix: an XDG configure acknowledges the serial and clears
  the host duplicate-frame signature so the next present commits even when the
  rendered frame is unchanged, and the window bridge calls `force_next_frame`
  on configure events so `ack_configure` applies instead of spinning on
  repeated configures. Test:
  `tinshell-app/src/bridge.rs::configure_event_forces_the_next_present_to_commit`.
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
- `tinshell-dock` and `tinshell-app` frame tests cover the top-right compact to
  revealed hover sequence, layer extent and painted right edge, v1 fan-out
  timeline, unique consecutive frames, layer start-margin staging, and XDG
  toplevel configure size adoption; `tinshell-notes` tests cover live configure
  dimensions and full-card rendering across window sizes.
- `bash scripts/check-scripts.sh`: exit 0, 60 scripts checked.
- `bash scripts/tests/run.sh`: exit 0, all shell checks and 19 Python tests
  passed.
- `python3 scripts/check-paths.py`: exit 0, 0 hits in 650 tracked text files.
- `bash scripts/check-hypr-rules.sh --target /tmp/tinshell-rules-check`: exit 0,
  14 fragments written and checked.
- `bash scripts/check-builds.sh`: exit 0, binary and source stamp current
  (`2a9a3e35465459d28d46762fefa0c447231d6225d2cc4d30d3163ddf682559c0`, 465
  source files).
- `bash scripts/build-all.sh --dry-run` and `bash scripts/check-builds.sh
  --dry-run`: exit 0.
- `bash scripts/check-palette.sh`: exit 0, carriers current at revision
  2575377.
- `bash scripts/check-emoji.sh`: exit 2 without `--source` because the external
  Unicode emoji-test and CLDR source inputs are absent on this host.
- `bash scripts/check-boot-splash.sh`: exit 1 because
  `/efi/grub/bgrt-splash.bmp` is missing on this host; a prepared
  `TINSHELL_SYSROOT` staging root passes the script checks. The host has
  `/etc/pam.d/astal-auth`; a staging sysroot needs that file supplied for the
  root install check.
- `<instance> debug frames`: host IPC tests cover the usage and no-mapped-window
  replies, the deferred measurement reply fields, TSV header/append/atomic
  replacement and the isolated development state path. `tinshell-app::frame_log`
  tests cover duration parsing, window label selection, percentile and missed
  deadline boundaries, cycle reporting, stall detection, local ISO timestamps,
  report formatting and output refresh period. `tinshell-ipc` client tests cover
  the 60 s cap timeout selection (`debug frames` requests use 75 s; ordinary
  requests keep 30 s; host socket threads use the 75 s deferred reply bound),
  slow replies within an injected timeout, and bounded timeout failure against a
  stalled peer.
- Isolated development debug frames measurement mapped the v2 dev dock on the
  real Hyprland session, ran `<instance> debug frames 1` through the route path,
  and reported 56 frames over 1.0 s at 56.0 fps (mean 17.8 ms, p50 17.6 ms, p95
  18.5 ms, worst 32.6 ms, best 16.1 ms, 1 missed 60 Hz deadline, 0 missed 30 Hz
  deadlines). The isolated state path received the TSV header and matching row,
  idle CPU measured 1.33% over 3 s, cleanup left zero dev layers and the
  production shell stayed active.

Live validation and rehearsal evidence:

- Isolated development instances ran against the real Hyprland compositor with
  `TINSHELL_DEV=1`, isolated XDG and runtime directories, distinct
  `tinshell-v2-dev-*` layer namespaces, symlinked Wayland and Hyprland sockets
  and exact-pid cleanup. The production shell stayed active throughout. Dock
  pill, menu and corner layers mapped; real volume and brightness state, applet
  backend samples, workspace events, hover and leave grace, touch origin,
  overflow reveal and collapse, clock easing, menu open and close, move drag
  and commit debug paths answered.
- An isolated fake Wayland compositor and private `dbus-daemon` test mapped
  dock, notifications, promptd and portal windows, delivered fake key and
  pointer events, and answered notification, promptd input and portal OpenFile
  flows. That test also fixed a blocking zero read timeout on the session bus.
- Isolated staging rehearsal passed `install-user.sh --skip-xdg`,
  `install-root.sh --no-boot`, `install-greeter.sh`, `install-boot-splash.sh`,
  `setup.sh --dry-run`, `switchover.sh apply` and `switchover.sh rollback` with
  scratch HOME, sysroot and fake tool wrappers. No host unit, package,
  compositor, audio, input or installed config path was modified.

Final live verification fixes and evidence:

Defects D1-D6 and R1-R2 are fixed and covered: D1 session-lock null-buffer
commit, D2 notification D-Bus hang,
D3 dock pill layer geometry, D4 dock closed-layer input regions, D5 clipboard
logical selection in development, D6 dock debug focus state, R1 output hotplug
and session-lock cards, and R2 notification popup layer height.

- Output scale: host windows derive buffer scale from the Wayland outputs after
  an initial queue roundtrip. On a real 2x output the dev host sent
  `wl_surface.set_buffer_scale(2)` for dock corner, menu and pill surfaces and
  committed pixel-doubled buffers (corner 320x320, menu 1120x592, pill
  228x280) with no scale-1 request. Bridge tests cover pre-presentation scale
  selection, live scale changes updating existing windows and per-window lock
  scale.
- Dock geometry, input regions and focus: live dev hosts matched layer geometry
  to `dock debug region` in auto and overflow-show modes with the right edge at
  monitor margin minus 8 (1432 on a 1440-wide output and 696 on a nested
  704-wide output). Closed menu and corner layers sent explicit empty input
  regions over the wire; the pill sent its rounded hit region. `dock debug
  focus` reported live mapped state and menu keymode `ON_DEMAND` while open and
  `NONE` closed.
- Notifications D-Bus and popup mapping: live dev hosts answered
  `GetCapabilities`, `Notify` and `CloseNotification` promptly over the session
  bus, recorded history and popped the popup layer at 1440x86 on real Hyprland
  with zero protocol errors. The popup layer uses `Overlay` with
  `TOP|LEFT|RIGHT` anchors and explicit content height. Private-bus tests cover
  `gdbus` calls, unknown-method errors and `NotificationClosed` signals.
- Session lock and output hotplug: nested Hyprland runs mapped
  `ext-session-lock-v1` surfaces without null-buffer commits for one output and
  for two outputs at startup, with distinct output binds and one card per
  output. A headless output created after lock start produced a second lock
  surface and card. Output removal and scale changes after removal are covered
  by the private fake-Wayland tests. The nested compositor reported both
  outputs with the same `WAYLAND-1` name, mode and scale, so distinct-resolution
  cards were not proven live.
- Clipboard development isolation and tools: live dev hosts logged
  `capture disabled (development-isolation)` and `live selection writes
  disabled (development-isolation)`, reported `captureEnabled:false`,
  `captureIsolated:true` and started no `wl-paste` or `wl-copy` process. A
  private nested compositor passed `wl-copy`/`wl-paste` text and image round
  trips, `grim` still capture, bounded `wf-recorder` video, a private session
  `gdbus monitor` and read-only system-bus monitors for NetworkManager, BlueZ
  and UPower.
- Greeter preview: nested preview login mapped the preview XDG client at
  704x878 and answered status with `preview:true`.
- Install and switchover script fixes: `install-root.sh` preflights the greeter
  binary and build stamp (exit 3) and `/etc/pam.d/astal-auth` (exit 1) before any
  root write; dry-run reports missing prerequisites without writing and
  `switchover.sh apply` runs the root preflight before snapshot or user writes.
  Snapshot manifest version 2 records `created_dirs` and file and symlink
  `mtime_ns`; restore restores mode, mtime, content and symlink target and
  removes empty created directories deepest-first while keeping pre-existing
  directories, non-empty created directories and unrelated files. Staging
  rehearsal verified zero writes on missing or mismatched stamp and missing PAM,
  a 69-entry v2 manifest with 31 created directories, and full metadata and
  directory rollback.

Intentional divergences kept by the contract:

- Polkit masked ask dialogs suppress the placeholder hint to match the
  captured v1 reference with an empty masked field, even though the production
  payload carries `placeholder: "Password"` and a live GTK entry would show
  the hint. Masked approval dialogs keep their reference placeholder.
- `keyboard.enabled` defaults to false in tinshell v2 as approved in Q3,
  while the tinshell v1 effective default was true.
- Promptd renders a caller-provided approve payload `error` as visible error
  text (Q19), and the final cache re-check locks the dialog and blocks Escape
  (Q20), following the contract rulings even where v1 ignored or allowed the
  action.
- Annotate save-as and custom colour dialogs are Cairo dialog windows with
  matching title, navigation, validation, apply and cancel behaviour, not
  pixel clones of GTK `FileDialog` or `ColorDialog`, which have no committed
  v1 reference.
- Notes has no in-window drag grip; window movement belongs to the compositor's
  generic move binding, matching v1.
- Greeter strip, preview and generated sample fixtures cover production
  rendering without live sysfs, proc or session socket readings; captured
  greeter login and lock screens have no applet strip.

Non-captured scenario dispositions and live gaps:

The 156 non-captured scenarios carry one manifest status each. No non-captured
row claims a v1 pixel reference or v1 pixel parity. `covered-by-feature-test`
rows have a v1 state or surface whose reference capture is not deterministic
through the read-only v1 tree and have production v2 tests; `non-v1-parity`
rows have no corresponding v1 state, surface or mode; `v2-only` rows render a
v2 state that v1 does not have; `remaining-live-only` is empty. The per-row
evidence and production test paths are listed below and in `harness/README.md`.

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
  `tinshell-greeter/src/strip.rs::strip_cells_gate_on_samples_follow_media_and_keep_power`,
  `tinshell-greeter/src/strip.rs::strip_panel_open_grows_linearly_and_closes_with_cubic_ease_in`,
  `tinshell-greeter/src/strip.rs::strip_panel_reopen_from_mid_close_finishes_remaining_open_duration`,
  `tinshell-greeter/src/strip.rs::strip_panel_switch_animates_old_close_and_new_open_together`,
  `tinshell-greeter/src/strip.rs::strip_panel_growth_drives_continuous_ring_and_step_option_samples`,
  `tinshell-greeter/src/strip.rs::strip_pointer_opens_power_and_brightness_panels_and_returns_actions`,
  `tinshell-greeter/src/strip.rs::battery_panel_readout_tracks_threshold_not_battery_capacity`,
  `tinshell-greeter/src/strip.rs::closed_power_cell_renders_uptime_step_instead_of_logout_fallback`,
  `tinshell-greeter/src/app.rs::strip_pointer_open_schedules_strip_frame_deadlines_and_settles`
  and
  `tinshell-greeter/src/app.rs::window_pointer_events_drive_strip_panels_and_keep_card_clicks`.
  Preview login and lock fixtures pin deterministic uptime `1h` and were
  regenerated to show the uptime power cell.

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
  The volume and brightness readouts and the clock transient dial centre on a
  fixed tabular digit cell through `Canvas::draw_digits`, with regression test
  `tinshell-draw/src/lib.rs::digit_readout_origin_stays_equal_across_glyph_ink_widths`.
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
- `notes-image-paste`: v1 `apps/notes/Note.tsx` has no block image rendering
  or image clipboard flow; v2-only. Tests:
  `tinshell-notes/src/images.rs::parser_recognises_only_exact_image_lines`,
  `tinshell-notes/src/render.rs::image_block_layout_paints_fits_width_and_missing_falls_back`
  and
  `tinshell-notes/src/app.rs::image_paste_copy_cut_delete_and_text_precedence_use_injected_clipboard`.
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

Remaining live gaps:

- Real PAM password authentication for greeter login and lock, and system-bus
  polkit registration and authentication have not run live.
- Live synthetic pointer and keyboard delivery on the user session (including
  notification popup click dismissal and dock pointer or touch delivery
  through libinput) has not run; deterministic and fake-Wayland tests cover it.
- Real production session lock has not run. Shell restart, host service
  installation, compositor reload and host switchover have run on this host.
- Live hand tests remain for volume and brightness drag smoothness and
  progressive lag, overflow click/drag and hover-reveal auto collapse, A-to-B
  panel animations, notification popup visuals and click dismissal, and the
  sudo approval dialog in a fresh pi session.
- Distinct-resolution lock cards were not proven in the nested compositor's
  indistinguishable multi-output metadata; output removal and live scale
  updates after removal are covered by fake-Wayland tests.
- Live GStreamer video frame pixel parity remains a live gap; simulated
  pipeline and render tests cover the media transport states.

## Surfaces, apps and modes

| Item | Required behaviour | Status |
| --- | --- | --- |
| Dock layer window | One window per monitor, band height equal to `layout.pillHeight`, applet row, backdrop pill, input region, panel overlays, placement edges and margins, move mode, touch and tablet handling. | in-progress |
| Launcher window | Layer window with query entry, result list, preview row, emoji grid, centred vertical placement, scroll handover, insertion path and clipboard restore. | done |
| Notification popup overlay | Full-screen overlay whose input region is the card column; newest-first stack, urgency tiers, default popup timeouts of 15 s normal and 8 s low, critical visibility, DnD and inhibitor suppression, card actions, swipe and close, artwork and body markup, bounded per-thread image decode cache. | done |
| Notification centre | Width 500 with content height between 220 and 600 following content; history list, grouping, clear, inhibitors control, scroll cap at `centre.maxHeight`, keymode exclusive while open, blur and close behaviour. | done |
| Notification daemon | Own `org.freedesktop.Notifications`, ignore client timeout, resolve and forget entries, history memory, action handlers, persistence of unresolved entries in gsettings. | done |
| Keyboard window | `keyboard-main` layer window, standard and thumbs layouts, key scale, repeat, modifiers, shift and caps state, show modes, touch and tablet behaviour, key injection through ydotool. | done |
| Keyboard gate | `keyboard.enabled` read at startup; default is false in tinshell v2 as an approved divergence from the tinshell v1 effective default of true; disabled mode registers only the stub reply and imports no keyboard code. | done |
| Clipboard capture loop | Resident capture gated on `clipboard.capture`, startup selection restore of the newest history entry with development disablement, `wl-paste` probes with timeout, flavour selection order, GIF before PNG, own-echo 500 ms filter, content hash duplicate promotion, image and thumbnail storage. | done |
| Clipboard picker | Searchable history, pinned rows, pin and delete controls, preview route, persist-images toggle, Escape and outside-click dismissal, keyboard bindings in capture phase. | done |
| Promptd dialog | Single reused centred layer window; ask, approve, input, confirm, choice and form kinds; focus on map; Return and Escape; path autofill; scrolling lists; spinner and lock during validation; cancel and error handling, including visible approve payload `error` text. | done |
| Promptd sudo approval | `cacheValid` handling, local `sudo -n -v` fallback, password validation through libpam using the `astal-auth` service, cache re-check lock, red mask and error message, three attempts then `auth-failed`, 0600 password file with newline. | in-progress |
| Polkit agent | Register and unregister on system bus, `unix-session` subject with active graphical session id from both status and register replies, held `BeginAuthentication` reply, PAM helper socket conversation at `/run/polkit/agent-helper.socket`, cancel and failure replies, one auth at a time, no password logging. | in-progress |
| Portal FileChooser | Own impl name, `OpenFile`, `SaveFile` and `SaveFiles` with deferred inline reply, Request `Close`, option unpacking, shared card listing, places rail, decoded still preview pane, multi-select, save-name and overwrite guards, `SaveFiles` collision check. | done |
| Portal `.portal` and `portals.conf` | Install backend id `tinshell-portal`, prefer `FileChooser=tinshell-portal` without clobbering other keys, no session-bus activation file for the impl name. | in-progress |
| Notes windows | One frameless window per note, auto-save debounce, Ctrl+S save target, Ctrl+Shift+S save-as, Ctrl+Shift+T reopen, Ctrl+Z and Ctrl+Y history, title rules, storage cap prune by real mtime, session restore with geometry and workspace, selection fill clipped to the card rounded path and edge inset. | done |
| Notes session store | Persist open notes, closed-note stack with geometry and per-note save targets in `notes/state.json`; per-note history files; restore gating and ownership. | done |
| Files browser windows | Multi-window browser with per-window navigation, listing generation and cancellable loads, directory monitors, sorting, hidden filter, view columns, path bar, decoded still preview pane, mkdir, rename, trash, reveal, open-with-default. | done |
| Annotate windows | One window per open image, image decode, canvas zoom and pan, tool selection, strokes, text, colour history, popovers, save to suffix, copy to clipboard, multi-window registry, close teardown. | done |
| Media windows | One window per media item or ring, viewer with zoom and animated GIF/WebP frames, playbin3 transport with audio and video, playlist, MPRIS player, status and debug reads, cascade titles, close teardown, GPU frame premultiply and still scaling with cached CPU fallback surfaces. | in-progress |
| Greeter login | Greetd login screen in its own compositor, user and session selection, last-user persistence, PAM submit and retry through the unchanged `/etc/pam.d/greetd` stack including `pam_gnome_keyring`, error message mapping, caps lock warning, handoff script on success, session environment through `start_session`. | in-progress |
| Greeter lock | In-session session lock through ext-session-lock protocol, PAM authentication of process owner through system libpam, unchanged PAM stack, no greetd or handoff, no last-user state file, same card UI and applet strip, cached lock wallpaper decode. | in-progress |
| Greeter preview | Windowed prototype for login and lock cards with the real applet strip, no greetd, PAM or session lock. Preview development mode accepts `1`, `login` and `lock`; the old harness mode is replaced by the Rust test and pixel harness. | done |
| Greeter applet strip | Shared applet renderer on an embedded row, local domains for pre-session readings including volume and power-supply events, volume reports no sink before login, socket reads for session domains, charge cap shared with session, logind power actions. Pointer and touch hover/press/click routing uses dock capture discs and open panel stadiums, opens one panel at a time, commits slider and step drags and clicks, paints panel cells through `panel_open` and `growth`, and polls battery threshold and uptime. | in-progress |
| Session-transition overlay | Full-screen scrim for lock and logout transitions, compositor blur and no animation, held until the next surface paints. | in-progress |
| Boot screen | Initramfs passphrase screen: retained C program, external asset contract and prerequisites, committed images, fade steps and timing, LUKS ask-password integration, frame restore, mark reveal, fallback to text prompt. | blocked |
| Desktop entries | Four entries installed with tree path substitution, mime types and `xdg-mime` defaults, markdown only for notes, directory only for files, no mime type for annotate, concrete media types. | in-progress |
| Launcher sources and bangs | App, path, URL, time, units, calculator, bangs, emoji sources; query dispatch rules; cancellation of pending async work; about 60 bangs; emoji mode, recents and ranking. | in-progress |

## Applets and dock row

| Item | Required behaviour | Status |
| --- | --- | --- |
| Dock row | Config-driven applet order, slot layout, eager grow and lazy shrink, segmented backdrop, input region, single-open panel hub, panel placement, panel close grace, reopen in place, deactivated applets. | done |
| Dock pointer and touch | Geometric pointer router, device-based touch detection, touch-open origin, tablet auto-close timer, touch interaction span, release routing, no-hover behaviour, move mode drag increments. | in-progress |
| Dock applet crossing | Birth intro alpha, declared element cross-fades, value tick for numeric readouts, shared drawing helpers, Cairo draw path. | done |
| Dock overflow | Overflow dial and clock, auto, show and hide modes, reveal fan-out, overflow idle timer, move-mode entry, deactivated applet gate. | done |
| Clock | Analogue, clean and digital modes; stacked and one-line digital layout; tick dials; transient volume and brightness readouts; battery idle readout; reappear and hold timings; clock text and colours; local wall time from the system TZif offset in 24-hour HH/MM digits with no date. | done |
| Applet: performance | CPU, RAM and temperature rings, auto profile, profile restore and TLP profile reading, uptime text, temperature colour policy, CPU and RAM thresholds. | in-progress |
| Applet: battery | Charge percentage and ring, wattage readout, charging and plugged colour policy, charge limit segment, charge-threshold slider, sysfs drift heal, fully-charged counter, low-battery warning latch, plugged-since store. | in-progress |
| Applet: media | MPRIS player and track readout, play/pause, previous and next controls, progress ring, player-colour selection, idle fallback and click-to-open. | in-progress |
| Applet: volume | Default-sink level and mute, ring and percentage readout, drag and wheel control, per-device-type ring colour, no-sink state. | in-progress |
| Applet: brightness | Screen backlight level, ring and percentage readout, drag and wheel control, writer through logind session on the greeter. | in-progress |
| Applet: screengrab | Capture mode step, still, video and region selection, overlay controls, recording blink and stop, show-dock setting, capture settings menu, notification with annotate and preview actions, clipboard copy. | in-progress |
| Applet: wifi | Connection state icon set, signal ring, rate rings, scan and connect menu, saved networks, forget, enable toggle, scan cache and menu polling. | in-progress |
| Applet: bluetooth | Adapter power, connection state, device list, discovery start and stop, pair, connect, disconnect, remove, agent registration, persisted adapter power, device-type glyphs. | in-progress |
| Applet: workspaces | Slider from workspace 1 to 11, workspace number in disc, active workspace tracking, drag hover number, Hyprland event stream, commit on release, poll fallback. | in-progress |
| Applet: keyboard | Show-mode step, layout cycle step, on-screen keyboard toggle, disabled gate state. | in-progress |
| Applet: lockSession | Sleep inhibit toggle with logind fd and restore, notifications toggle, lock, logout actions, step menu rows. | in-progress |
| Applet: power | Uptime disc readout, sleep, hibernate, restart and shutdown step selector, logind confirmation and denial handling. | in-progress |
| Applet backend domains | Battery, bluetooth, brightness, CPU, fs, media window, MPRIS, network, power, power profile, power-supply events, screengrab, screengrab naming, system, tablet, TLP, volume, wifi and workspaces domains with the same members and error envelope. Domain watchers and background workers queue updates and set the shared backend wake flag; Wi-Fi and Bluetooth mutations return pending immediately and deliver final results through action-result events; `setBluetoothEnabled` queues each toggle and emits `bluetoothActionResult` with action `setEnabled`, the requested enabled value and the provider result; screengrab publishes recording and show-dock state. | done |
| Applet backend socket | Unix socket `/run/tinshell/applets.sock` in `/run/tinshell` mode 2750, group `tinshell-greeter`, new tinshell v2 typed framing in place of the old line protocol, request ids and hello version equivalent, owner-only mutators and stores, member token resolution, group exception for brightness write, every in-repo caller updated. | in-progress |

## Commands

Every path is registered in the old request registry. Tinshell v2 designs new
CLI syntax and IPC. Every in-repo caller, including scripts, keybinds,
clients, probes, unit files and generated rules, is updated to it. Each
operation, its arguments, reply data and error behaviour must exist. Status
applies to the equivalent tinshell v2 command and its tests.

### App commands

| Command | Behaviour | Status |
| --- | --- | --- |
| `annotate ping` | Reply `pong`. | in-progress |
| `annotate open <image-path>` | Mount a new editor for a decodable still; refuse missing, directory, non-regular and non-image paths with the old errors. | in-progress |
| `annotate save` | Save the newest editor image and strokes to `<base><suffix>.png`; notify; copy when configured. | in-progress |
| `annotate close` | Close every editor window. | in-progress |
| `annotate config get`, `set`, `reload`, `all` | Shared config command contract. | in-progress |
| `clipboard toggle`, `show`, `hide` | Picker visibility. | in-progress |
| `clipboard focus-search` | Focus the search entry. | in-progress |
| `clipboard history [<limit>]` | Metadata rows newest first, default 20, strict argument check. | in-progress |
| `clipboard entry <id> [--reveal]` | One metadata row; `--reveal` alone returns text or absolute image path; unknown flags refused. | in-progress |
| `clipboard clear` | Clear entries, keep pins. | in-progress |
| `clipboard delete <id>` | Delete one entry. | in-progress |
| `clipboard pin <id>`, `unpin <id>` | Change pin state. | in-progress |
| `clipboard debug` | Capture state and entry and pin counts. | in-progress |
| `clipboard dump-heap <absolute-path>` | Write heap snapshot diagnostic. | in-progress |
| `clipboard config get`, `set`, `reload` | Shared config command contract. | in-progress |
| `dock config get`, `set`, `reload`, `update` | Dock config paths, atomic batch update, tier response and rebuild or redraw. | in-progress |
| `dock debug geo` | Geometry log dump. | in-progress |
| `dock debug gc` | Trigger collection diagnostic. | in-progress |
| `dock debug windows` | Applet list debug. | in-progress |
| `dock debug toplevels` | Toplevel census by label. | in-progress |
| `dock debug state` | Dock state store dump. | in-progress |
| `dock debug redraw` | Force redraw. | in-progress |
| `dock debug menu` | Menu state dump. | in-progress |
| `dock debug wifi` | Wifi status, scan and saved list with timings. | in-progress |
| `dock debug screengrab` | Drive still or video capture in fullscreen, window or select mode, or stop recording. | in-progress |
| `dock debug overflow` | Overflow info dump. | in-progress |
| `dock debug region` | Single-window band region dump. | in-progress |
| `dock debug focus` | Layer-window keyboard and focus state. | in-progress |
| `dock menu wifi`, `bluetooth`, `close`, `screengrab-capture`, `screengrab-settings` | Open and close dock menus. | in-progress |
| `dock screengrab capture still|video fullscreen|window|select` | Applet capture path used by Print and menu actions. | in-progress |
| `dock tablet get`, `set` | Read or override tablet mode. | in-progress |
| `dock quit` | Fade own dock; quit only when this process is the dock island. | in-progress |
| `files ping` | Reply `pong`. | in-progress |
| `files open [path]` | Surface browser and navigate, create when none open, expand tilde. | in-progress |
| `files new [path]` | Open a new independent browser window. | in-progress |
| `files navigate <path>` | Navigate active window; error when none. | in-progress |
| `files up`, `back`, `forward`, `reload` | Navigation and reload on active window. | in-progress |
| `files close` | Close active window through its close path; other windows stay. | in-progress |
| `files toggle-hidden` | Toggle hidden filter in every window; reply `hidden: on|off`. | in-progress |
| `files mkdir <name>` | Create directory in current directory. | in-progress |
| `files rename <new-name>` | Rename selected item. | in-progress |
| `files trash` | Trash selected item. | in-progress |
| `files reveal <path>` | Navigate to parent and select item after listing. | in-progress |
| `files config get`, `set`, `reload`, `all` | Shared config command contract. | in-progress |
| `keyboard toggle`, `show`, `hide` | Keyboard visibility. | in-progress |
| `keyboard ping` | Reply `pong`. | in-progress |
| `keyboard rebuild` | Rebuild key rows after layout or scale change. | in-progress |
| `keyboard status` | Layout, show mode, visibility, shift and caps state. | in-progress |
| `keyboard key <key>` | Inject a key. | in-progress |
| `keyboard repeat get` | Repeat state. | in-progress |
| `keyboard layout get`, `set`, `next` | Layout state store read and write. | in-progress |
| `keyboard show-mode get`, `set` | Show policy. | in-progress |
| `keyboard tablet get`, `set` | Tablet-mode override. | in-progress |
| `keyboard debug css`, `debug tree` | Introspection dumps. | in-progress |
| `keyboard config get`, `set`, `reload`, `all` | Shared config command contract. | in-progress |
| `launcher toggle`, `show`, `hide` | Launcher visibility. | in-progress |
| `launcher emoji` | Open emoji mode; close when already emoji; switch otherwise. | in-progress |
| `launcher emoji-insert <glyph>` | Insert glyph without opening grid. | in-progress |
| `launcher emoji-debug` | Table size, mode, typer, grid and recents. | in-progress |
| `launcher apps reload` | Re-index desktop entries. | in-progress |
| `launcher debug activate`, `debug entry`, `debug preview`, `debug query <query>` | Drive or read the live launcher. | in-progress |
| `launcher debug scroll <wheel|surface|status> <delta> [list|grid]` | Apply or read scroll position. | in-progress |
| `launcher config get`, `set`, `reload`, `all` | Shared config command contract. | in-progress |
| `media ping` | Reply `pong`. | in-progress |
| `media open [path-or-url]` | Focus newest window or create; load one file and switch mode by kind; empty argument only focuses. | in-progress |
| `media new [path-or-url]` | Always open another window. | in-progress |
| `media ring <path-or-dir>` | Load directory stills sorted starting at named entry; refuse when none. | in-progress |
| `media append <path-or-url>` | Queue and play; open transport when none. | in-progress |
| `media close` | Close active window; error when none. | in-progress |
| `media toggle`, `pause` | Transport state. | in-progress |
| `media play` | Resume transport; with index, jump playlist. | in-progress |
| `media seek <+sec|-sec|sec|pct%>` | Seek position. | in-progress |
| `media volume <0-100|+N|-N>`, `mute` | Transport volume and mute. | in-progress |
| `media next`, `prev` | Step active viewer ring or transport queue. | in-progress |
| `media zoom fit|in|out|100` | Active surface zoom in viewer or transport. | in-progress |
| `media playlist` | JSON entries with filename, title, current and playing. | in-progress |
| `media play <idx>` | Jump to playlist index. | in-progress |
| `media remove <idx>`, `clear`, `shuffle` | Queue edits. | in-progress |
| `media speed <x>` | Playback rate. | in-progress |
| `media status` | JSON transport status or no-window error. | in-progress |
| `media preview on|off|toggle|mode pane|full|width <px>|status` | Shared preview state read and write. | in-progress |
| `media debug viewer`, `debug-unload` | Viewer mode and frame count; force lazy unload cycle. | in-progress |
| `media config get`, `set`, `reload`, `all` | Shared config command contract. | in-progress |
| `notes ping` | Reply `pong`. | in-progress |
| `notes fresh` | New empty note; never consult closed history. | in-progress |
| `notes new` | Reopen most recent closed note with geometry, or fresh blank. | in-progress |
| `notes open <name-or-path>` | Create or open note, focus when already open. | in-progress |
| `notes close <name-or-path>` | Close window but keep file. | in-progress |
| `notes list` | Note file names one per line. | in-progress |
| `notes session` | Session tracking debug state. | in-progress |
| `notes history` | Edit chains of open notes. | in-progress |
| `notes config get`, `set`, `reload`, `all` | Shared config command contract. | in-progress |
| `notifications ping` | Reply `pong`. | in-progress |
| `notifications toggle-centre`, `show-centre`, `hide-centre` | Centre visibility. | in-progress |
| `notifications dnd get`, `dnd set on|off` | Do-not-disturb state. | in-progress |
| `notifications dismiss <id>` | Remove from screen, keep history row. | in-progress |
| `notifications forget <id>` | Remove from screen and history. | in-progress |
| `notifications close-all` | Dismiss live entries and wipe history. | in-progress |
| `notifications invoke <id> [action]` | Run notification action. | in-progress |
| `notifications history` | Current history entries. | in-progress |
| `notifications inhibitor add|remove|clear|get <app-id>` | Inhibitor set. | in-progress |
| `notifications debug centre`, `debug dump` | Introspection dumps. | in-progress |
| `notifications config get`, `set`, `reload`, `all` | Shared config command contract. | in-progress |
| `polkit status` | Agent bus state, session id, locale and active cookie. | in-progress |
| `polkit register` | Register agent and return session subject. | in-progress |
| `polkit unregister` | Unregister agent. | in-progress |
| `polkit debug ping` | Reply `pong`. | in-progress |
| `portal ping` | Reply `pong` with impl name. | in-progress |
| `promptd ping` | Reply `pong`. | in-progress |
| `promptd askpass <b64>` | Password prompt; password or cancelled. | in-progress |
| `promptd approve <b64>` | Command approval payload with decision, password file, deny or auth failure. | in-progress |
| `promptd input <b64>` | Masked, text or number input. | in-progress |
| `promptd confirm <b64>` | Confirmation dialog with optional labels. | in-progress |
| `promptd choice <b64>` | Option list dialog. | in-progress |
| `promptd form <b64>` | Multi-field form returning JSON. | in-progress |
| `promptd close` | Dismiss the open prompt. | in-progress |
| `promptd config get`, `set`, `reload`, `all` | Config contract; schema rejects every key. | in-progress |

### Coordinator commands

| Command | Behaviour | Status |
| --- | --- | --- |
| `lazy status` | List loaded lazy apps in the instance without loading any. | in-progress |
| `<lazy-app> quit` | Unload a lazy app in a resident host and release its claim; never quit the host. | in-progress |
| `<instance> quit` | Run teardown and quit the instance. | in-progress |
| `<instance> debug build` | Report bundle and source stamp. | in-progress |
| `<instance> debug frames [seconds] [window-label-prefix]` | Measure one configured window's frame cadence on demand: default 5 s, cap 60 s, first match by label prefix, paced repaints at the fastest output refresh, interval stats, stall guard and atomic TSV append. | done |

### Applet backend requests

Each row is the `applets <domain> <member>` request and its socket equivalent.
Arguments travel base64-encoded JSON and replies use the `{ok,value}` or
`{ok:false,error}` envelope.

| Command | Behaviour | Status |
| --- | --- | --- |
| `applets battery batteryColour` | domain member. | in-progress |
| `applets battery chargeThresholdStore.path` | state store method. | in-progress |
| `applets battery chargeThresholdStore.get` | state store method. | in-progress |
| `applets battery chargeThresholdStore.ready` | state store method. | in-progress |
| `applets battery chargeThresholdStore.set` | state store method. | in-progress |
| `applets battery chargeThresholdStore.reload` | state store method. | in-progress |
| `applets battery chargeThresholdStore.dump` | state store method. | in-progress |
| `applets battery pluggedSinceStore.path` | state store method. | in-progress |
| `applets battery pluggedSinceStore.get` | state store method. | in-progress |
| `applets battery pluggedSinceStore.ready` | state store method. | in-progress |
| `applets battery pluggedSinceStore.set` | state store method. | in-progress |
| `applets battery pluggedSinceStore.reload` | state store method. | in-progress |
| `applets battery pluggedSinceStore.dump` | state store method. | in-progress |
| `applets battery batteryState` | domain member. | in-progress |
| `applets bluetooth bluetoothEnabledStore.path` | state store method. | in-progress |
| `applets bluetooth bluetoothEnabledStore.get` | state store method. | in-progress |
| `applets bluetooth bluetoothEnabledStore.ready` | state store method. | in-progress |
| `applets bluetooth bluetoothEnabledStore.set` | state store method. | in-progress |
| `applets bluetooth bluetoothEnabledStore.reload` | state store method. | in-progress |
| `applets bluetooth bluetoothEnabledStore.dump` | state store method. | in-progress |
| `applets bluetooth isBluetoothEnabled` | domain member. | in-progress |
| `applets bluetooth setBluetoothEnabled` | domain member. | in-progress |
| `applets bluetooth bluetoothStatus` | domain member. | in-progress |
| `applets bluetooth subscribeBluetoothStatus` | stream member. | in-progress |
| `applets bluetooth adapterExists` | domain member. | in-progress |
| `applets bluetooth listBluetoothDevices` | domain member. | in-progress |
| `applets bluetooth adapterDiscovering` | domain member. | in-progress |
| `applets bluetooth startDiscovery` | domain member. | in-progress |
| `applets bluetooth stopDiscovery` | domain member. | in-progress |
| `applets bluetooth connectDevice` | domain member. | in-progress |
| `applets bluetooth disconnectDevice` | domain member. | in-progress |
| `applets bluetooth removeDevice` | domain member. | in-progress |
| `applets bluetooth pairDevice` | domain member. | in-progress |
| `applets bluetooth registerAgent` | domain member. | in-progress |
| `applets bluetooth unregisterAgent` | domain member. | in-progress |
| `applets brightness brightnessState` | domain member. | in-progress |
| `applets brightness setScreenBrightness` | domain member. | in-progress |
| `applets cpu cpuUtilization` | domain member. | in-progress |
| `applets cpu cpuTemperature` | domain member. | in-progress |
| `applets cpu ramUtilization` | domain member. | in-progress |
| `applets fs readFile` | domain member. | in-progress |
| `applets fs listDir` | domain member. | in-progress |
| `applets fs readFileAsync` | domain member. | in-progress |
| `applets fs writeFileAsync` | domain member. | in-progress |
| `applets fs readUserFileAsync` | domain member. | in-progress |
| `applets fs writeUserFileAsync` | domain member. | in-progress |
| `applets media-window findMediaWindow` | domain member. | in-progress |
| `applets mpris mprisState` | stream member. | in-progress |
| `applets mpris playPause` | domain member. | in-progress |
| `applets mpris next` | domain member. | in-progress |
| `applets mpris previous` | domain member. | in-progress |
| `applets network netState` | domain member. | in-progress |
| `applets power executePowerAction` | domain member. | in-progress |
| `applets power isInhibitActive` | domain member. | in-progress |
| `applets power restoreInhibitState` | domain member. | in-progress |
| `applets power-profile profileStore.path` | state store method. | in-progress |
| `applets power-profile profileStore.get` | state store method. | in-progress |
| `applets power-profile profileStore.ready` | state store method. | in-progress |
| `applets power-profile profileStore.set` | state store method. | in-progress |
| `applets power-profile profileStore.reload` | state store method. | in-progress |
| `applets power-profile profileStore.dump` | state store method. | in-progress |
| `applets power-profile readProfile` | domain member. | in-progress |
| `applets power-profile writeProfile` | domain member. | in-progress |
| `applets power-profile onProfileChanged` | stream member. | in-progress |
| `applets power-supply-events onPowerSupplyEvent` | stream member. | in-progress |
| `applets system gpuColour` | domain member. | in-progress |
| `applets system systemUptime` | domain member. | in-progress |
| `applets system systemTick` | domain member. | in-progress |
| `applets tablet onTabletChange` | stream member. | in-progress |
| `applets tablet startTabletWatchdog` | domain member. | in-progress |
| `applets tablet setTabletOverride` | domain member. | in-progress |
| `applets tablet tabletInfo` | domain member. | in-progress |
| `applets tlp tlpProfile` | domain member. | in-progress |
| `applets tlp tlpProfileColour` | domain member. | in-progress |
| `applets volume sinkReady` | domain member. | in-progress |
| `applets volume volumeState` | domain member. | in-progress |
| `applets volume setVolume` | domain member. | in-progress |
| `applets volume setMuted` | domain member. | in-progress |
| `applets wifi wifiStatus` | domain member. | in-progress |
| `applets wifi activeWifiSsid` | domain member. | in-progress |
| `applets wifi subscribeWifiStatus` | stream member. | in-progress |
| `applets wifi setWifiEnabled` | domain member. | in-progress |
| `applets wifi scanWifiNetworks` | domain member. | in-progress |
| `applets wifi connectWifi` | domain member. | in-progress |
| `applets wifi rescanWifi` | domain member. | in-progress |
| `applets wifi savedSsidList` | domain member. | in-progress |
| `applets wifi forgetWifiNetwork` | domain member. | in-progress |
| `applets wifi disconnectWifi` | domain member. | in-progress |
| `applets workspaces fetchWorkspaceState` | stream member. | in-progress |
| `applets workspaces jumpToWorkspace` | domain member. | in-progress |
| `applets workspaces onWorkspaceEvents` | stream member. | in-progress |

## Config keys

Each row is a key in the app's config file. The tinshell v1 defaults tree
carries the value and the schema carries the type, enum, bounds and tier.
tinshell v2 preserves the key path, type, bounds, default, tier and open or
closed schema rule. The root schema is closed for every user app except
annotate and notes, which are open at the root. Open map groups such as
`timing.poll`, `appearance.thresholds` and the `ringColours`,
`performanceTempColours` and `batteryWattColours` maps keep their shipped child
keys and accept arbitrary child keys where the schema is an open map. Keys
generated only by a session write are not listed unless a shipped default
carries them.

| Key | Status |
| --- | --- |
### annotate

| Key | Status |
| --- | --- |
| `appearance.cardColour` | done |
| `appearance.cardAlpha` | done |
| `appearance.textColour` | done |
| `appearance.accentColour` | done |
| `appearance.selectionColour` | done |
| `appearance.hoverColour` | done |
| `window.defaultWidth` | done |
| `window.defaultHeight` | done |
| `tools.lineWidth` | done |
| `tools.fontSize` | done |
| `tools.colours` | done |
| `export.suffix` | done |
| `export.copyToClipboard` | done |

### clipboard

| Key | Status |
| --- | --- |
| `capture` | done |
| `maxEntries` | done |
| `persistImages` | done |
| `window.width` | done |
| `window.maxWidth` | done |
| `window.maxHeight` | done |
| `appearance.cardRgb` | done |
| `appearance.cardAlpha` | done |
| `appearance.radius` | done |
| `appearance.ink` | done |
| `appearance.muted` | done |
| `appearance.accent` | done |
| `appearance.hoverBg` | done |
| `appearance.focusBg` | done |

### dock

| Key | Status |
| --- | --- |
| `applets` | done |
| `layout.iconSize` | done |
| `layout.pillHeight` | done |
| `layout.spacing` | done |
| `layout.marginTop` | done |
| `layout.marginBottom` | done |
| `layout.marginLeft` | done |
| `layout.marginRight` | done |
| `fonts.family` | done |
| `fonts.iconSize` | done |
| `fonts.labelSize` | done |
| `fonts.degreeSize` | done |
| `timing.framerate` | done |
| `timing.clockTickMs` | done |
| `timing.leaveGrace` | done |
| `timing.pillAnim` | done |
| `timing.externalChange` | done |
| `timing.stepSnap` | done |
| `timing.appearAnim` | done |
| `timing.appearOutAnim` | done |
| `timing.fadeAnim` | done |
| `timing.fadeEasing` | done |
| `timing.tickAnim` | done |
| `timing.overflowIdle` | done |
| `timing.moveModeTimeout` | done |
| `timing.recordingBlink` | done |
| `timing.menuFade` | done |
| `timing.poll.tlp` | done |
| `timing.poll.chargeThreshold` | done |
| `timing.poll.batteryPower` | done |
| `timing.poll.cpu` | done |
| `timing.poll.ram` | done |
| `timing.poll.temp` | done |
| `timing.poll.brightness` | done |
| `timing.poll.volume` | done |
| `timing.poll.uptime` | done |
| `timing.poll.wifi` | done |
| `timing.poll.bluetooth` | done |
| `timing.poll.autoProfile` | done |
| `timing.poll.media` | done |
| `timing.poll.wifiMenu` | done |
| `timing.poll.bluetoothMenu` | done |
| `timing.moveSnap` | done |
| `timing.tabletCloseMs` | done |
| `timing.touchCloseMs` | done |
| `timing.workspacePoll` | done |
| `timing.mediaIdleMs` | done |
| `appearance.disc.rgb` | done |
| `appearance.disc.alpha` | done |
| `appearance.unfilled.rgb` | done |
| `appearance.unfilled.alpha` | done |
| `appearance.ringThickness` | done |
| `appearance.backdrop.rgb` | done |
| `appearance.backdrop.alpha` | done |
| `appearance.debugFill` | done |
| `appearance.textShadow.rgb` | done |
| `appearance.textShadow.alpha` | done |
| `appearance.textShadow.offset` | done |
| `appearance.glyphColour.rgb` | done |
| `appearance.glyphColour.alpha` | done |
| `appearance.pctTextColour.rgb` | done |
| `appearance.pctTextColour.alpha` | done |
| `appearance.uptimeTextColour.rgb` | done |
| `appearance.uptimeTextColour.alpha` | done |
| `appearance.disabledDisc.rgb` | done |
| `appearance.disabledDisc.alpha` | done |
| `appearance.disabledGlyph.rgb` | done |
| `appearance.disabledGlyph.alpha` | done |
| `appearance.icons.volumeSilent` | done |
| `appearance.icons.volumeLow` | done |
| `appearance.icons.volumeHigh` | done |
| `appearance.icons.brightness` | done |
| `appearance.icons.batteryIdle` | done |
| `appearance.icons.sleepBlocked` | done |
| `appearance.icons.sleepAllowed` | done |
| `appearance.icons.autoProfile` | done |
| `appearance.icons.powerSaver` | done |
| `appearance.icons.balanced` | done |
| `appearance.icons.performanceProfile` | done |
| `appearance.icons.hibernate` | done |
| `appearance.icons.restart` | done |
| `appearance.icons.shutdown` | done |
| `appearance.icons.wifiDisabled` | done |
| `appearance.icons.wifiScanningWeak` | done |
| `appearance.icons.wifiScanningFair` | done |
| `appearance.icons.wifiScanningGood` | done |
| `appearance.icons.wifiScanningStrong` | done |
| `appearance.icons.wifiConnectedWeak` | done |
| `appearance.icons.wifiConnectedFair` | done |
| `appearance.icons.wifiConnectedGood` | done |
| `appearance.icons.wifiConnectedStrong` | done |
| `appearance.icons.wifiNoInternetWeak` | done |
| `appearance.icons.wifiNoInternetFair` | done |
| `appearance.icons.wifiNoInternetGood` | done |
| `appearance.icons.wifiNoInternetStrong` | done |
| `appearance.icons.wifiOff` | done |
| `appearance.icons.wifiOn` | done |
| `appearance.icons.wifiReconnect` | done |
| `appearance.icons.wifiOpen` | done |
| `appearance.icons.bluetoothDisabled` | done |
| `appearance.icons.bluetoothIdle` | done |
| `appearance.icons.bluetoothConnected` | done |
| `appearance.icons.bluetoothOff` | done |
| `appearance.icons.bluetoothOn` | done |
| `appearance.icons.bluetoothReconnect` | done |
| `appearance.icons.bluetoothOpen` | done |
| `appearance.icons.volumeMuted` | done |
| `appearance.icons.mediaPlaying` | done |
| `appearance.icons.mediaPaused` | done |
| `appearance.icons.mediaPrev` | done |
| `appearance.icons.mediaNext` | done |
| `appearance.icons.mediaPause` | done |
| `appearance.icons.lock` | done |
| `appearance.icons.logout` | done |
| `appearance.icons.sleep` | done |
| `appearance.icons.overflow` | done |
| `appearance.icons.overflowShowAll` | done |
| `appearance.icons.overflowHideAll` | done |
| `appearance.icons.menuWifiWeak` | done |
| `appearance.icons.menuWifiFair` | done |
| `appearance.icons.menuWifiGood` | done |
| `appearance.icons.menuWifiStrong` | done |
| `appearance.icons.menuLock` | done |
| `appearance.icons.menuCheck` | done |
| `appearance.icons.menuForget` | done |
| `appearance.icons.menuBluetooth` | done |
| `appearance.icons.menuAudio` | done |
| `appearance.icons.menuKeyboard` | done |
| `appearance.icons.menuMouse` | done |
| `appearance.icons.menuPhone` | done |
| `appearance.icons.menuWatch` | done |
| `appearance.icons.menuHeadphones` | done |
| `appearance.icons.overflowAuto` | done |
| `appearance.icons.overflowMove` | done |
| `appearance.icons.screengrabStill` | done |
| `appearance.icons.screengrabVideo` | done |
| `appearance.icons.screengrabFiles` | done |
| `appearance.icons.screengrabSettings` | done |
| `appearance.icons.screengrabRecording` | done |
| `appearance.icons.screengrabFullscreen` | done |
| `appearance.icons.screengrabIdle` | done |
| `appearance.icons.screengrabWindow` | done |
| `appearance.icons.screengrabSelect` | done |
| `appearance.icons.screengrabCancel` | done |
| `appearance.icons.menuSpinner` | done |
| `appearance.icons.screengrabStorage` | done |
| `appearance.icons.menuEye` | done |
| `appearance.icons.menuEyeOff` | done |
| `appearance.icons.mediaOpen` | done |
| `appearance.icons.notifications` | done |
| `appearance.icons.mediaReturn` | done |
| `appearance.icons.keyboardShow` | done |
| `appearance.icons.keyboardHide` | done |
| `appearance.icons.keyboardCycle` | done |
| `appearance.performanceTempColours.red.rgb` | done |
| `appearance.performanceTempColours.red.alpha` | done |
| `appearance.performanceTempColours.yellow.rgb` | done |
| `appearance.performanceTempColours.yellow.alpha` | done |
| `appearance.performanceTempColours.green.rgb` | done |
| `appearance.performanceTempColours.green.alpha` | done |
| `appearance.performanceTempColours.none.rgb` | done |
| `appearance.performanceTempColours.none.alpha` | done |
| `appearance.batteryWattColours.red.rgb` | done |
| `appearance.batteryWattColours.red.alpha` | done |
| `appearance.batteryWattColours.green.rgb` | done |
| `appearance.batteryWattColours.green.alpha` | done |
| `appearance.batteryWattColours.none.rgb` | done |
| `appearance.batteryWattColours.none.alpha` | done |
| `appearance.ringColours.volume.rgb` | done |
| `appearance.ringColours.volume.alpha` | done |
| `appearance.ringColours.brightness.rgb` | done |
| `appearance.ringColours.brightness.alpha` | done |
| `appearance.ringColours.battery.charging.rgb` | done |
| `appearance.ringColours.battery.charging.alpha` | done |
| `appearance.ringColours.battery.plugged.rgb` | done |
| `appearance.ringColours.battery.plugged.alpha` | done |
| `appearance.ringColours.battery.ok.rgb` | done |
| `appearance.ringColours.battery.ok.alpha` | done |
| `appearance.ringColours.battery.warn.rgb` | done |
| `appearance.ringColours.battery.warn.alpha` | done |
| `appearance.ringColours.battery.low.rgb` | done |
| `appearance.ringColours.battery.low.alpha` | done |
| `appearance.ringColours.battery.cap.rgb` | done |
| `appearance.ringColours.battery.cap.alpha` | done |
| `appearance.ringColours.cpu.low.rgb` | done |
| `appearance.ringColours.cpu.low.alpha` | done |
| `appearance.ringColours.cpu.mid.rgb` | done |
| `appearance.ringColours.cpu.mid.alpha` | done |
| `appearance.ringColours.cpu.high.rgb` | done |
| `appearance.ringColours.cpu.high.alpha` | done |
| `appearance.ringColours.ram.rgb` | done |
| `appearance.ringColours.ram.alpha` | done |
| `appearance.ringColours.wifiRate.down.rgb` | done |
| `appearance.ringColours.wifiRate.down.alpha` | done |
| `appearance.ringColours.wifiRate.up.rgb` | done |
| `appearance.ringColours.wifiRate.up.alpha` | done |
| `appearance.ringColours.media.rgb` | done |
| `appearance.ringColours.media.alpha` | done |
| `appearance.ringColours.volumeByType.bluetooth.rgb` | done |
| `appearance.ringColours.volumeByType.bluetooth.alpha` | done |
| `appearance.ringColours.volumeByType.usb.rgb` | done |
| `appearance.ringColours.volumeByType.usb.alpha` | done |
| `appearance.ringColours.volumeByType.speaker.rgb` | done |
| `appearance.ringColours.volumeByType.speaker.alpha` | done |
| `appearance.ringColours.volumeByType.headset.rgb` | done |
| `appearance.ringColours.volumeByType.headset.alpha` | done |
| `appearance.ringColours.mediaByPlayer.spotify.rgb` | done |
| `appearance.ringColours.mediaByPlayer.spotify.alpha` | done |
| `appearance.ringColours.mediaByPlayer.vlc.rgb` | done |
| `appearance.ringColours.mediaByPlayer.vlc.alpha` | done |
| `appearance.ringColours.mediaByPlayer.firefox.rgb` | done |
| `appearance.ringColours.mediaByPlayer.firefox.alpha` | done |
| `appearance.ringColours.mediaByPlayer.mpv.rgb` | done |
| `appearance.ringColours.mediaByPlayer.mpv.alpha` | done |
| `appearance.stepColours.performance` | done |
| `appearance.stepColours.lockSession` | done |
| `appearance.stepColours.power` | done |
| `appearance.stepColours.wifi` | done |
| `appearance.stepColours.bluetooth` | done |
| `appearance.stepColours.media` | done |
| `appearance.stepColours.overflow` | done |
| `appearance.stepColours.screengrab` | done |
| `appearance.stepColours.keyboard` | done |
| `appearance.thresholds.batteryLow` | done |
| `appearance.thresholds.batteryNotifyPct` | done |
| `appearance.thresholds.batteryWarn` | done |
| `appearance.thresholds.cpuHigh` | done |
| `appearance.thresholds.cpuMid` | done |
| `appearance.thresholds.dragDeadZone` | done |
| `appearance.thresholds.volumeHigh` | done |
| `appearance.wifi.floor` | done |
| `appearance.wifi.window` | done |
| `appearance.menu.width` | done |
| `appearance.menu.maxWidth` | done |
| `appearance.menu.cornerRadius` | done |
| `appearance.menu.rowHeight` | done |
| `appearance.menu.fontSize` | done |
| `appearance.menu.emojiSize` | done |
| `appearance.menu.maxRows` | done |
| `appearance.menu.bg.rgb` | done |
| `appearance.menu.bg.alpha` | done |
| `appearance.menu.rowHighlight.rgb` | done |
| `appearance.menu.rowHighlight.alpha` | done |
| `appearance.menu.rowActive.rgb` | done |
| `appearance.menu.rowActive.alpha` | done |
| `appearance.menu.text.rgb` | done |
| `appearance.menu.text.alpha` | done |
| `appearance.menu.mutedText.rgb` | done |
| `appearance.menu.mutedText.alpha` | done |
| `appearance.menu.accent.rgb` | done |
| `appearance.menu.accent.alpha` | done |
| `appearance.menu.glowAlpha` | done |
| `appearance.menu.danger.rgb` | done |
| `appearance.menu.danger.alpha` | done |
| `appearance.recordingColour.rgb` | done |
| `appearance.recordingColour.alpha` | done |
| `appearance.clock.enabled` | done |
| `appearance.clock.reappearMs` | done |
| `appearance.clock.transientHoldMs` | done |
| `appearance.clock.minorTicksPerGap` | done |
| `appearance.clock.mode` | done |
| `appearance.clock.digitalLayout` | done |
| `appearance.clock.text.rgb` | done |
| `appearance.clock.text.alpha` | done |
| `appearance.clock.hour.rgb` | done |
| `appearance.clock.hour.alpha` | done |
| `appearance.clock.minute.rgb` | done |
| `appearance.clock.minute.alpha` | done |
| `appearance.clock.second.rgb` | done |
| `appearance.clock.second.alpha` | done |
| `appearance.clock.centre.rgb` | done |
| `appearance.clock.centre.alpha` | done |
| `appearance.clock.dot.rgb` | done |
| `appearance.clock.dot.alpha` | done |
| `screengrab.dir` | done |
| `screengrab.format` | done |
| `screengrab.jpegQuality` | done |
| `screengrab.codec` | done |
| `screengrab.framerate` | done |
| `screengrab.videoQuality` | done |
| `screengrab.nameTemplate` | done |
| `screengrab.audio` | done |
| `screengrab.cursor` | done |
| `screengrab.notify` | done |
| `screengrab.showDock` | done |
| `screengrab.overlayPos` | done |
| `screengrab.overlayOffset` | done |
| `screengrab.captureMode` | done |
| `screengrab.hwEncode` | done |
| `screengrab.vaapiDevice` | done |

### files

| Key | Status |
| --- | --- |
| `appearance.cardColour` | done |
| `appearance.cardAlpha` | done |
| `appearance.textColour` | done |
| `appearance.accentColour` | done |
| `appearance.selectionColour` | done |
| `appearance.hoverColour` | done |
| `appearance.fontSize` | done |
| `appearance.iconSize` | done |
| `window.width` | done |
| `window.height` | done |
| `startup.dir` | done |
| `view.sortDirsFirst` | done |
| `view.showSize` | done |
| `view.showModified` | done |
| `timing.reloadDebounceMs` | done |
| `trash.useTrash` | done |
| `trash.confirm` | done |

### greeter

| Key | Status |
| --- | --- |
| `defaultUser` | done |
| `defaultSession` | done |
| `appearance.timeFormat` | done |
| `appearance.dateFormat` | done |
| `appearance.clockVisible` | done |
| `appearance.sessionPickerVisible` | done |
| `appearance.userFieldVisible` | done |
| `appearance.cardWidth` | done |
| `appearance.fieldWidth` | done |
| `dock.applets` | done |
| `dock.marginBottom` | done |

### greeter/boot

| Key | Status |
| --- | --- |
| `fade.steps` | done |
| `fade.stepMs` | done |
| `mark.top` | done |
| `mark.height` | done |
| `field.width` | done |
| `field.height` | done |
| `field.radius` | done |
| `field.edge` | done |
| `bullet.size` | done |
| `frame.left` | done |
| `frame.top` | done |

### keyboard

| Key | Status |
| --- | --- |
| `keyScale` | done |
| `repeat.delayMs` | done |
| `repeat.rateHz` | done |
| `appearance.panel.rgb` | done |
| `appearance.panel.alpha` | done |
| `appearance.key.rgb` | done |
| `appearance.key.alpha` | done |
| `appearance.keyAction.rgb` | done |
| `appearance.keyAction.alpha` | done |
| `appearance.keyPressed.rgb` | done |
| `appearance.keyPressed.alpha` | done |
| `appearance.text.rgb` | done |
| `appearance.text.alpha` | done |
| `enabled` | done |
| `showMode` | done |
| `autoTextApps` | done |

`enabled` defaults to false in tinshell v2. This is an approved intentional
divergence from the tinshell v1 effective default of true.

### launcher

| Key | Status |
| --- | --- |
| `window.width` | done |
| `window.maxWidth` | done |
| `listHeight` | done |
| `sources.applications` | done |
| `sources.calc` | done |
| `sources.time` | done |
| `sources.units` | done |
| `sources.bangs` | done |
| `sources.emoji` | done |
| `calc.debounceMs` | done |
| `calc.timeoutMs` | done |
| `currency.cacheMs` | done |
| `currency.timeoutMs` | done |
| `bangs.browserFirefox` | done |
| `bangs.browserChromium` | done |
| `bangs.searchUrl` | done |
| `grid.columns` | done |
| `grid.glyphSize` | done |
| `grid.visibleRows` | done |
| `insert.mode` | done |
| `insert.typer` | done |
| `insert.delayMs` | done |
| `insert.restoreClipboard` | done |
| `insert.restoreDelayMs` | done |
| `insert.terminalClasses` | done |
| `recents.max` | done |
| `recents.limit` | done |
| `appearance.accentColour` | done |
| `appearance.selectionColour` | done |
| `appearance.hoverColour` | done |

### media

| Key | Status |
| --- | --- |
| `appearance.cardColour` | done |
| `appearance.cardAlpha` | done |
| `appearance.selectionColour` | done |
| `appearance.textColour` | done |
| `appearance.accentColour` | done |
| `appearance.hoverColour` | done |
| `window.width` | done |
| `window.height` | done |
| `timing.autoHideMs` | done |
| `timing.pollIntervalMs` | done |

### notes

| Key | Status |
| --- | --- |
| `appearance.cardColour` | done |
| `appearance.cardAlpha` | done |
| `appearance.textColour` | done |
| `appearance.caretColour` | done |
| `appearance.selectionColour` | done |
| `appearance.fontSize` | done |
| `window.width` | done |
| `window.height` | done |
| `window.padding` | done |
| `storage.dir` | done |
| `storage.maxFiles` | done |
| `export.defaultDir` | done |
| `timing.saveDebounceMs` | done |
| `session.enabled` | done |
| `session.pollMs` | done |

### notifications

| Key | Status |
| --- | --- |
| `popup.width` | done |
| `popup.timeout` | done |
| `popup.timeoutLow` | done |
| `popup.timeoutCritical` | done |
| `popup.maxVisible` | done |
| `popup.spacing` | done |
| `centre.width` | done |
| `centre.minHeight` | done |
| `centre.maxHeight` | done |
| `grouping.enabled` | done |
| `code.apps` | done |
| `code.keywords.strong` | done |
| `code.keywords.weak` | done |
| `code.keywords.context` | done |
| `appearance.cardRgb` | done |
| `appearance.cardAlpha` | done |
| `appearance.cardAlphaCritical` | done |
| `appearance.radius` | done |
| `appearance.ink` | done |
| `appearance.muted` | done |
| `appearance.accent` | done |
| `appearance.hoverBg` | done |
| `appearance.focusBg` | done |
| `appearance.closeBg` | done |
| `appearance.closeBgHover` | done |
| `appearance.actionBg` | done |
| `appearance.iconSize` | done |
| `appearance.thumbnailSize` | done |
| `appearance.bodyImageRadius` | done |
| `appearance.summaryFontSize` | done |
| `appearance.bodyFontSize` | done |
| `appearance.timeFontSize` | done |
| `behaviour.hideOnAction` | done |
| `timing.transitionMs` | done |
| `timing.collapseMs` | done |

`popup.timeout` defaults to 15 and `popup.timeoutLow` to 8. `centre.width` is
500, and the centre height follows content between `centre.minHeight` 220 and
`centre.maxHeight` 600.

### portal

| Key | Status |
| --- | --- |
| `appearance.cardColour` | done |
| `appearance.cardAlpha` | done |
| `appearance.textColour` | done |
| `appearance.accentColour` | done |
| `appearance.selectionColour` | done |
| `appearance.hoverColour` | done |
| `appearance.fontSize` | done |
| `window.defaultWidth` | done |
| `window.defaultHeight` | done |

### promptd

No config keys; the closed empty schema rejects every write.


## State and data files

All config files are JSON objects. Every `state.json` below is a JSON object with
`version: 1` and the named keys. Values are validated on set and on load, and
invalid values are dropped. Writes are synchronous and atomic. A missing or
unparseable state file loads as an empty state.

| File | Format and owner | Status |
| --- | --- | --- |
| `~/.config/tinshell/annotate.json`, `~/.config/tinshell/clipboard.json`, `~/.config/tinshell/dock.json`, `~/.config/tinshell/files.json`, `~/.config/tinshell/keyboard.json`, `~/.config/tinshell/launcher.json`, `~/.config/tinshell/media.json`, `~/.config/tinshell/notes.json`, `~/.config/tinshell/notifications.json`, `~/.config/tinshell/portal.json`, `~/.config/tinshell/promptd.json` | Live user config, one JSON object per app, merged over the app's shipped defaults and schema. The root schema is closed except for annotate and notes, which are open at the root; map sections stay open. Saves write only keys already in the file plus keys the session set. promptd has an empty closed schema and rejects every write. | done |
| `/etc/greetd/tinshell-greeter/config.json` | Greeter live config, seeded from `config.defaults.json` on first deploy and preserved when present. JSON object with the greeter config keys; never written by the greeter. | done |
| `/etc/greetd/tinshell-greeter/dock/config.json` | Mirror of `~/.config/tinshell/dock.json` refreshed at greeter deploy when the live file is readable. JSON object with the dock config keys. | done |
| `/etc/greetd/tinshell-greeter/config.defaults.json`, `/etc/greetd/tinshell-greeter/config.schema.json`, `/etc/greetd/tinshell-greeter/dock/config.defaults.json`, `/etc/greetd/tinshell-greeter/dock/config.schema.json` | Deployed copies of the greeter and dock defaults and generated schemas. JSON defaults and JSON schema. tinshell v2 replaces the generated schema artifact mechanism and reads the live config files in place; see `non-parity.md` and the resolved question Q14. | in-progress |
| `/usr/local/src/tinshell-splash/config.defaults.json`, `/usr/local/src/tinshell-splash/config.schema.json` | Deployed boot splash build-time defaults and generated schema. JSON; every key is baked at image build time and no live boot config file exists. | in-progress |
| `/usr/local/src/tinshell-splash/mark.svg`, `/efi/grub/bgrt-splash.bmp`, `/boot/grub/themes/house/theme.txt`, `/run/systemd/ask-password` | Boot splash external inputs and request directory: distribution mark, firmware frame, GRUB theme and the systemd ask-password socket directory read during boot. The image assets are not shipped in tinshell v1. See question Q12. | blocked |
| `~/.local/state/tinshell/apps/dock/state.json` | Version 1; `position` one of `bottom-middle`, `bottom-left`, `bottom-right`, `top-middle`, `top-left`, `top-right`, `left-middle`, `left-top`, `left-bottom`, `right-middle`, `right-top`, `right-bottom` (default `top-right`) and `overflowMode` (`auto`, `show`, `hide`). Legacy `layout.position` config key migrates into `position` and is pruned. | done |
| `~/.local/state/tinshell/apps/keyboard/state.json` | Version 1; `layout` is a name from the shipped layout set (`standard` or `thumbs`). Legacy `layout` config key migrates into the store and is pruned. | done |
| `~/.local/state/tinshell/apps/files/state.json` | Version 1; `showHidden` boolean. Legacy `view.showHidden` config key migrates into the store; `view.showHidden` and `view.iconStyle` are pruned. | done |
| `~/.local/state/tinshell/apps/annotate/state.json` | Version 1; `colours` array of up to six hex colour strings, most recent first. Empty history is seeded from `tools.colours`. | done |
| `~/.local/state/tinshell/apps/notes/state.json` | Version 1; `notes` array of `{path, ws, x, y, w, h}` open-note entries; `closed` array of bare path strings or `{path, geometry?: {x, y, w, h}}`; `named` object mapping note path to save-target string. | done |
| `~/.local/state/tinshell/apps/notes/history-<pathKey>.json` | Per-note edit chain: `{v: 1, path, base, steps: [{o, d, i, cb, ca, t}], at, folded, cursor, owner: {instance, pid}, updated}`. `pathKey` is a 12-hex FNV-1a digest of the note path. Files are pruned to 300 by mtime; a live owner pid makes the chain read-only. Bounds: 400 steps, 256 KiB log, 3000 chars per step and 256 KiB note snapshot. | done |
| `~/.local/state/tinshell/apps/notifications/state.json` | Version 1; `dndEnabled` boolean. Legacy `dnd.enabled` config key migrates into the store and is pruned. | done |
| `~/.local/state/tinshell/apps/emoji/state.json` | Version 1; `emoji` map of glyph to `{count, last}` with `last` in epoch milliseconds. | done |
| `~/.local/state/tinshell/apps/media-preview/state.json` | Version 1; `enabled` boolean (default false), `mode` (`pane` or `full`, default `pane`), `width` integer at least 200 (default 260). | done |
| `~/.local/state/tinshell/apps/battery/state.json` | Version 1; `lowBatteryWarned` boolean. | done |
| `~/.local/state/tinshell/apps/power-profile/state.json` | Version 1; `autoProfile` boolean and `profile` (`performance`, `balanced` or `power-saver`). | done |
| `~/.local/state/tinshell/apps/power/state.json` | Version 1; `sleepInhibit` boolean. | done |
| `~/.local/state/tinshell/apps/bluetooth/state.json` | Version 1; `bluetoothEnabled` boolean. | done |
| `/var/lib/tinshell/charge-cap` | Machine-level JSON with `version: 1` and `chargeThreshold` percent; world-readable, written through scoped sudo tee rules. | done |
| `/var/lib/tinshell/plugged-since` | Machine-level JSON with `version: 1` and `pluggedSince` epoch seconds; world-readable, session user writes through sudo tee. | done |
| `~/.local/share/clipboard/history.jsonl` | One JSON entry per line, newest first: `{id, ts, mime: "text"|"image", text?, imagePath?, imageExt?: "png"|"gif", hash?}`. `id` is a base-36 timestamp and `hash` is the payload MD5. | done |
| `~/.local/share/clipboard/img/<id>.png` or `.gif` | Image payload blobs. | done |
| `~/.local/share/clipboard/thumbs/<id>.png` | Cached 96 px thumbnails. | done |
| `~/.local/share/clipboard/pinned.json` | JSON array of pinned entry ids. | done |
| `~/.local/share/notes/*.md` | Default note storage directory from `storage.dir`; capped at `storage.maxFiles` by oldest mtime. | done |
| `~/Notes/` | Default export directory from `export.defaultDir`. | done |
| `~/.local/share/tinshell/local-index/wordnet-3.0/manifest.json`, `keys.idx`, `rows.dat` | Local index directory: JSON manifest (format `tinshell-local-index`, format version 2, entry count, file sizes and sha256, dataset descriptor) plus little-endian key and row files with magic headers and uint32 offset tables. | done |
| `/etc/greetd/tinshell-greeter/last-user` | Last submitted username, one line with trailing newline; greeter user owns the file; `TINSHELL_GREETER_STATE_FILE` overrides the path for tests. | done |
| `/etc/greetd/config.toml`, `/etc/greetd/greeter.lua`, `/etc/pam.d/greetd` | Deployed greetd, greeter compositor and PAM configuration. TOML, Lua and PAM stack text, always replaced from the templates with the superseded md5 reported. | done |
| `/etc/greetd/tinshell-greeter/wallpaper.png` | Greeter compositor wallpaper asset read by `greeter.lua`. | done |
| `$XDG_RUNTIME_DIR/tinshell/lazy-loaded.json` | Production shell loaded-set memory: `{loaded: string[], failCounts: Record<string, number>}`. Internal framework file with a tinshell v2 equivalent under a distinct development name. | done |
| `$XDG_RUNTIME_DIR/tinshell/lazy-loaded-<instance>.json` | Per-instance loaded-set memory for other resident instances, same JSON shape. Internal framework file with a tinshell v2 equivalent under a distinct development name. | done |
| `$XDG_RUNTIME_DIR/tinshell/restore-claim-<app>` | Exclusive restore claim JSON `{instance, pid}`; created exclusively, reclaimed when the pid is dead and released on unload. Internal framework file with a tinshell v2 equivalent under a distinct development name. | done |
| `/run/tinshell/applets.sock` | Applets backend unix socket with new tinshell v2 typed framing, one request and reply per connection, group `tinshell-greeter`, mode 0660; `/run/tinshell` is mode 2750 owned by the session user with group `tinshell-greeter`. The old line protocol is replaced and no external software consumes it. | in-progress |
| `/tmp/tinshell-crashes.log` | Tee target for instance stderr, appended and re-emitted to stderr; value overridable by `TINSHELL_CRASH_LOG`. | in-progress |
| `/tmp/tinshell-route-<first>.lock` | Flock file for router cold start, keyed by the first app in the request. | in-progress |
| `/tmp/tinshell-<app>-debug.log` | Per-app text debug logs for annotate, files, media, notes, polkit and portal; dock, notifications, keyboard, clipboard and launcher append to `/tmp/tinshell-debug.log`. | in-progress |
| `~/.local/state/tinshell/frame-runs.tsv` | Frame cadence measurements, one TSV row per run under the configured state directory with header `ts_iso window seconds frames fps mean_ms p50_ms p95_ms worst_ms missed_60hz missed_30hz`, appended atomically. | done |
| `/tmp/greeter-compositor.log`, `/tmp/greeter-awww.log` | Greeter compositor and wallpaper daemon output logs written by the greeter templates. | in-progress |
| `~/.local/state/amdgpu-crashes.log` and `~/.local/state/amdgpu-devcoredumps/` | Watchdog log lines and `devcoredump-<timestamp>.bin` files from the amdgpu monitor service. | in-progress |
| `gsettings io.astal.notifd` | Persistent unresolved notification records in the `notifications` key, written by the tinshell v1 Astal daemon. | done |

## Generated artifacts

| Artifact | Required result | Status |
| --- | --- | --- |
| Universal bundle | One self-contained build for every host shape, rebuilt from current sources, cached under the bundle store. | in-progress |
| Per-app bundles | One bundle per manifest app for island and fallback use, rebuilt from current sources. | in-progress |
| Greeter login bundle | Self-contained login bundle in `dist/` and deployed to `/etc/greetd/tinshell-greeter.sh` with stamp sidecar. | in-progress |
| Greeter lock bundle | Self-contained lock bundle in `dist/` with stamp sidecar. | in-progress |
| Deployed greeter config | Live seed, defaults, schema, dock trio, handoff script and PAM file under `/etc/greetd/` and `/etc/pam.d/greetd`. | in-progress |
| Greeter compositor files | `/etc/greetd/config.toml`, `/etc/greetd/greeter.lua` and `greeter-handoff.sh` deployed. | in-progress |
| Boot splash artifacts | Retained C splash program in `scripts/boot-splash/tinshell-splash.c`, refresh script `scripts/boot-splash/tinshell-boot-refresh`, its dracut module, units and drop-ins, raw mark, field, bullet and frame pixels, initramfs, unified kernel image, GRUB font and menu. External asset prerequisites are listed below. | blocked |
| Config schemas | User app schemas and defaults are embedded in Rust config types. Greeter live config files keep their paths and keys; old generated greeter schema artifacts need not ship. The retained C boot splash keeps its build-time config defaults and schema inputs under `/usr/local/src/tinshell-splash/`. | done |
| Emoji data table | Emoji entries, names and keywords generated from the pinned Unicode `emoji-test.txt` and CLDR inputs, with the digest and drift gates kept. | blocked |
| Theme stylesheet carrier | Theme stylesheet carrier rendered from the pinned palette repository and revision, keeping exact colour and geometry token values, the record and the digest and drift gates. | done |
| Token module carrier | Token module carrier rendered from the same pinned palette and revision, keeping exact token values, the record and the digest and drift gates. | done |
| Hyprland rule fragments | Ordered fragments `00-placeholder.lua`, `005-shell.lua`, `010-dock.lua`, `020-launcher.lua`, `030-notifications.lua`, `040-keyboard.lua`, `050-clipboard.lua`, `060-promptd.lua`, `070-session.lua`, `080-notes.lua`, `090-files.lua`, `100-media.lua`, `110-portal.lua`, `120-annotate.lua` generated from identity and rule data. | done |
| Installed desktop entries | Four rendered `.desktop` files under `~/.local/share/applications` and mime associations. | in-progress |
| Installed systemd units | Seven rendered user units under `~/.config/systemd/user` plus manifest dev units; only shell and warm enabled. | in-progress |
| Applets tmpfiles entry | `/etc/tmpfiles.d/tinshell-applets.conf` created and applied, `/run/tinshell` owned by session user with group `tinshell-greeter`. | in-progress |
| Development isolation | Development and test instances run with isolated XDG config, state, data, runtime and cache directories or explicit `TINSHELL_*` path overrides, use distinct IPC names, D-Bus names, layer namespaces and app ids, and never read or write live tinshell v1 files or machine-global paths. Only final switchover uses the installed paths and names. | done |
| Switchover data compatibility | Existing tinshell v1 user config, state and data files are read in place with the same paths, keys and formats. Internal framework files are replaced with tinshell v2 equivalents under distinct development names. | in-progress |
| Hyprland session-log redirect | `/usr/local/lib/hyprland-session-redirect.sh` and pacman hook installed and applied to the wayland session entry. | in-progress |
| Machine root files | `input` group membership, `asus_nb_wmi tablet_mode_sw=2`, charge-threshold udev rule, charge-cap and plugged-since files, scoped sudoers rules. | in-progress |
| Promptd client wrappers | Installed names `prompt`, `zenity`, `pinentry-promptd`, `ssh-askpass-promptd`, `sudo-approve-askpass`, `sudo-approve-password-cat` linked into `~/.local/bin`. | in-progress |
| Portal backend files | Installed `.portal` file and `portals.conf` preference line. | in-progress |

## Boot splash asset prerequisites

The C boot splash program and its external asset contract stay in tinshell v2.
`scripts/boot-splash/tinshell-splash.c` and
`scripts/boot-splash/tinshell-boot-refresh` carry the program and build step.
A fresh machine must provide these inputs:

- `/usr/local/src/tinshell-splash/mark.svg`: distribution mark SVG.
- `/efi/grub/bgrt-splash.bmp`: firmware frame bitmap.
- `/boot/grub/themes/house/theme.txt`: GRUB theme.
- The invoking user's colourway palette configuration.
- `/run/systemd/ask-password` at boot: systemd ask-password socket directory.

The build-time config inputs
`/usr/local/src/tinshell-splash/config.defaults.json` and
`/usr/local/src/tinshell-splash/config.schema.json` stay available to the C
program. Their source copies are
`crates/tinshell-greeter/boot-config.defaults.json` and
`crates/tinshell-greeter/boot-config.schema.json`. These assets are not shipped
in the tinshell v1 tree or the tinshell v2 repository. `tinshell-boot-refresh`
also requires `gcc`, `rsvg-convert`, `magick`, `grub-mkfont`,
`dracut-rebuild`, `uki-rebuild` and `grub-mkconfig`. The installer and refresh
script keep the dracut module, units, drop-ins, raw RGBA pixels, initramfs,
unified kernel image and GRUB menu flow. Static tests check the script syntax,
compile the C source when `gcc` is present, and check the deployed files in a
temporary sysroot; they never run the refresh on the host.

## Machine integration

The host, mode and router commands use new tinshell v2 CLI syntax and IPC.
Every in-repo caller, including scripts, keybinds, desktop actions, promptd
clients, probes, unit files and generated rules, is updated to it. Operations,
routing order, fallback paths, timing and exit-code meanings stay as listed.
Installed promptd wrapper names keep their contracts for external tools.

| Integration | Required behaviour | Status |
| --- | --- | --- |
| Shell host shape | One process hosting dock, launcher, notifications, keyboard, clipboard, promptd, portal and polkit plus lazy registrations for notes, files, annotate and media. | done |
| Island host shape | One process per app for development, with its own IPC name and unit, managed by the mode tool. | in-progress |
| Combined host shape | Arbitrary comma-separated app set hosted by one instance with sorted instance name and all namespaces. | in-progress |
| Lazy app lifecycle | Load on first naming request, 60 s unload grace after last window, mount and teardown hooks, persistent CSS provider, failure handling. | done |
| Lazy restore | Per-owner loaded set, durable `notes` session signal, exclusive claim, dead-pid reclaim, unload release, two-failure drop, island file-absent rule. | done |
| Duplicate host guard | Refuse an app served by a live instance with exit 2, `--if-absent` no-op success, retire single-app shims for larger sets. | done |
| Instance launch | Transient user unit `tinshell-<name>`, restart on failure, env union, crash log tee, extra argv forwarding, health probe. | in-progress |
| Instance stop and list | Stop sends instance quit then unit stop and reset-failed; list and status show live instances and served apps. | in-progress |
| Router | New CLI syntax and IPC; app to live instance routing in map order then live scan, cold start via lock and 15 s wait, equivalent `--no-start` exit 2, error prefix exit 1, envelope pass-through, and every in-repo caller updated. | done |
| Mode tool | Status table, shell, island, island app and toggle commands with probes and up checks. | in-progress |
| Boot orchestrator | Warm, spawn foreground shell, 45 s probe window, healthy wait and exit propagation, unhealthy fallback fleet and exit 0. | in-progress |
| Fallback fleet | Shutdown-safe per-app units, manifest unit dispatch vs transient unit, no-double-spawn guard, restart exhaustion path after one probe window. | in-progress |
| Boot warm service | Oneshot warm of every artifact at boot; the installer runs `loginctl enable-linger` for the session user so the service runs at login. | in-progress |
| Router map | `dock`, `launcher`, `notifications`, `keyboard`, `clipboard`, `promptd`, `polkit`, `notes`, `files`, `media`, `annotate` and `portal` entries with shell first and island fallback; `applets` live-scan only. | done |
| Keybind handlers | Print, SUPER+Space, SUPER+period, SUPER+TAB, SUPER+SHIFT+V, SUPER+N, SUPER+SHIFT+N, SUPER+SHIFT+B and workspace 10 and 11 focus and move binds. | done |
| Hyprland socket and rules | Hyprland socket2 workspace events, client queries, dispatchers, runtime window rules for notes and annotate, static cascade rules for media, layer blur rules and no-animation rules. | in-progress |
| Notification service name | Claim `org.freedesktop.Notifications` once in the host that mounts notifications. | in-progress |
| Portal service name | Claim `org.freedesktop.impl.portal.desktop.tinshell-portal` before window toolkit init; no activation file. | in-progress |
| Polkit service names | Register agent on system bus at `/org/freedesktop/PolicyKit1/AuthenticationAgent` for `org.freedesktop.PolicyKit1.AuthenticationAgent`. | in-progress |
| MPRIS name | Own `org.mpris.MediaPlayer2.player` in media transport. | in-progress |
| Greetd service | Run greeter in separate compositor on VT 1 as greeter user; PAM file with gnome-keyring lines; DM switch keeping plasmalogin rollback. | in-progress |
| Greeter handoff | Kill greeter compositor tree in order on login success so last frame stays until session paints. | in-progress |
| Session-log redirect | Pacman hook and script rewrite the hyprland wayland session Exec line to the runtime log path. | in-progress |
| Applet OS sources | Sysfs and proc for battery, CPU, RAM, temperature, brightness, uptime, GPU state; NetworkManager D-Bus; BlueZ D-Bus; UPower power profiles; TLP; logind inhibit and power actions; MPRIS; WirePlumber sink; tablet helper reading `EVIOCGSW`; uevents for power supply and backlight. | in-progress |
| External tools | grim, slurp, wf-recorder, wl-paste, wl-copy, qalc, notify-send, hyprctl, systemctl, systemd-run, loginctl, brightnessctl, ydotool, wtype, yad fallback, zenity fallback, sudo, python3 tablet helper and awww. | in-progress |
| Machine bootstrap | Idempotent installer installing packages, font check, scripts, desktop entries, units, portal files, root settings, greeter files and boot splash files with the same ordering rules. | in-progress |
| Dev tool coverage | Behavioural coverage from the 56 old probe files moves into Rust tests and the deterministic pixel harness. | done |
| Reference capture harness | Headless or nested compositor capture and `gtk4-broadwayd` offscreen snapshots render tinshell v1 scenarios with fixed inputs; the canonical pixel reference is the GTK Cairo renderer capture baseline and the production GTK OpenGL renderer (`GSK_RENDERER=gl`) is not a reference; probes stay off the active workspace, use isolated environment directories and distinct names, and clean up by exact process id. | done |

## Edge case tests

These tests state expected behaviour before implementation. They come from the
old specs and the matching code paths.

| Test | Expected outcome | Status |
| --- | --- | --- |
| Config save reconciliation | Saving a config writes only keys already in the file plus keys set this session; no defaults are added to a file that lacked them. | done |
| Config prune on legacy key | A leftover removed key in dock, keyboard, files or notifications config is migrated where required and pruned so reload succeeds. | done |
| Config closed schema | Setting an unknown path such as `notifications config set dnd.enabled true` answers an unknown path error and changes nothing. | done |
| Config reload atomicity | An invalid key rejects the whole reload and leaves the live config untouched. | done |
| Lazy unload timer clamp | A grace above uint32 clamps; zero or non-finite means never unload; arming never throws inside a close handler. | done |
| Lazy unload promise | An unload promise lives outside the state map and repeated ensure-loaded calls do not recurse forever. | done |
| Restore claim race | Two resident instances booting without memory: only one restores the app; a dead claim pid is reclaimed; a genuine unload releases the claim. | done |
| Router exit mapping | Reply starting `error:` maps to exit 1; JSON envelope stays exit 0; `--no-start` miss exits 2; unknown app with no map entry exits 1 without spawning. | done |
| Boot unhealthy exit | Unhealthy boot kills child, starts fleet and exits 0 so the unit becomes inactive and can be started again. | done |
| Boot warm fallback | When universal bundling fails the fleet starts per-app bundles; healthy boot spawns only one universal host. | done |
| Duplicate host guard | A live instance serving an app refuses another host with exit 2; `--if-absent` returns success; a single-app shim leaves for a larger set. | done |
| Crash log tee | Foreground and transient unit spawns copy instance stderr to `TINSHELL_CRASH_LOG` and keep journal copy; greeter and bare dev runs are exempt. | done |
| Clipboard reveal contract | `clipboard history` never contains payload content; `entry <id> --reveal` returns one entry only; unknown flags refused; `history --reveal` refused. | done |
| Clipboard duplicate promotion | Exact content hash match moves the existing row to the front and drops the new blob; no trimming or normalisation. | done |
| Clipboard capture echo | A capture within 500 ms of the previous selection is dropped. | done |
| Notification expiry tiers | Normal popup expires at `popup.timeout`, low at `popup.timeoutLow`, critical never expires; DnD allows critical through; open centre suppresses all popups. | done |
| Notification defaults and centre geometry | Popup defaults are 15 s normal and 8 s low. The centre is 500 wide with content height between 220 and 600. | done |
| Notification action handler | In-process notification action invokes the registered handler rather than a dead sender round trip. | done |
| Notification list keying | Adding a notification updates only the new row and keeps other cards and textures stable. | done |
| Promptd password validation | Wrong password keeps window open with red mask; three attempts close with `auth-failed` and attempt count; validation uses libpam on the `astal-auth` service; successful validation locks window with spinner and resets state on next placement. | in-progress |
| Promptd approve cache | Caller-provided `cacheValid` chooses cache mode; absent value uses local `sudo -n -v`; cache mode hides password and commits directly; final cache re-check locks the dialog and blocks Escape. | done |
| Promptd approve error text | Caller-provided approve payload `error` renders as visible error text; state clears it between dialogs. | done |
| Promptd cancel reply | Cancel returns `error: cancelled` or the approve cancel object with exit code still reused by callers checking prefix. | done |
| Polkit session resolution | Registered session is active graphical session from `loginctl show-user` fallback, never first `list-sessions` row. | done |
| Polkit subject reply | Both `polkit status` and `polkit register` report subject kind `unix-session`. | done |
| Polkit held reply | `BeginAuthentication` reply is held until PAM outcome; cancel or failure answers once with the matching polkit error. | done |
| Portal deferred reply | Reply sent exactly once per request; `Close()` answers cancelled; SaveFiles checks collisions before reply. | done |
| Portal option unwrap | Variant-wrapped options unpack deeply, preserving suggested name, folder, filters, directory, multiple and modal flags. | done |
| Launcher query cancellation | Pending async kickoff is cancelled before early return; debounce reads current query when it fires. | done |
| Launcher insertion fallback | Copy path runs first; uncertain target check keeps synthetic keystroke off; missing wtype and ydotool degrades to copy only; terminal paste uses Ctrl+Shift+V. | done |
| Launcher bangs | Path-shaped, URL-shaped, bang, emoji and ordinary queries select the documented sources; calc answer rules drop echoed and decomposed results. | done |
| Notes close teardown | Close path flushes and latches before destroy; a closed window leaves the registry and cannot become a zombie; rapid open and close leaves no window behind. | done |
| Notes geometry restore | Note title at map time is basename; restore rule registered before map; session poll does not sample before restore applies. | done |
| Files stale listing | Older async enumeration cannot overwrite a newer view; monitor cancelled on destroy; reveal selects after listing. | done |
| Files hidden filter | `files config set view.showHidden` refuses; `files toggle-hidden` writes state store and re-filters every open window. | done |
| Media one-file open | `open` loads exactly the named file; `ring` is the only folder ring; refused targets build no window and add no queue entry. | done |
| Media cascade titles | Window title stays `media` or `media-N` and matches cascade rule; artwork natural size does not resize the window. | done |
| Annotate open registry | Every open maps one window and registers one editor; every close path restores registry and window list; invalid path mounts nothing. | done |
| Greeter auth failure text | Refused credentials, expired password, locked account, stack failure, session start failure and caps lock map to their documented messages; retry is a new submit. | done |
| Greeter local domains | Volume and power-supply events bind locally in the greeter; volume reports no sink before login. | done |
| Greeter config deploy | An absent `/etc/greetd/tinshell-greeter/config.json` seeds from defaults; an existing file stays unchanged unless forced. | done |
| Greeter preview modes | Preview development mode accepts `1`, `login` and `lock`; no harness mode remains and the Rust test harness replaces it. | done |
| Greeter PAM and lock | Lock authenticates through system libpam against the unchanged `/etc/pam.d/greetd` stack including `pam_gnome_keyring`; polkit keeps `/run/polkit/agent-helper.socket`. | in-progress |
| Greeter session env | `XDG_SESSION_TYPE` and `XDG_CURRENT_DESKTOP` come from greeter `start_session` call, not profile. | done |
| Boot splash fallback | Missing or failed splash falls through to systemd console agent; masked splash unit starts text prompt fallback; frame and mark placement match config. | in-progress |
| Dock touch open | Finger tap opens panel with touch origin; hover enter waits 60 ms and a press cancels it; touch sample never updates cursor position; emulated leave ignored. | done |
| Dock press and release | Press inside and release outside closes panel; release never opens; touch panel restarts auto-close on touch and selection. | done |
| Dock move mode | Position drag uses absolute pointer reconstruction and incremental touch motion; position and overflow mode persist in state store. | done |
| Workspace applet | Ten steps cover workspaces 1 to 11; dispatch fires once on release; event stream line carries workspace id and skips `hyprctl`. | done |
| Battery charge cap | Machine-level cap store observed across greeter and dock; drift heal reapplies intent; an explicit set writes the intent file; a denied read never seeds 100. | done |
| Battery low warning | Warning latch raises notification on descent past threshold and resets; fully charged counter resumes from machine stamp. | done |
| Applets socket permissions | Group peer reads allowed domains, `fs` user files and stores are denied, mutators are owner-only except brightness write, unresolved member fails closed. | done |
| Hyprland rule generation | Duplicate normalized keybind is a hard failure; fragments written atomically; wildcard require has placeholder; sizes read live config with defaults fallback. | done |
| Palette gate | Drift exits 1, render failure exits 2, pinned palette mismatch fails; rendered carriers match hash and record. | done |
| Emoji data gate | Emoji entries, names and keywords match the pinned Unicode and CLDR inputs; input drift fails the check. | blocked |
| Keyboard default disabled | Tinshell v2 config defaults set `keyboard.enabled` to false and the keyboard gate starts disabled. | done |
| Installer linger | The installer runs `loginctl enable-linger` for the session user so the boot warm service runs at login. | done |
| Boot splash prerequisites | The retained C boot splash locates its external mark, frame, theme, palette and ask-password inputs and reports missing prerequisites instead of falling through silently. | blocked |
| Applet socket new framing | The applets socket accepts only the tinshell v2 framing, denies unauthenticated and wrong-member access, keeps owner-only mutators, and every in-repo caller uses the new client. | done |
| New CLI call sites | Every script, keybind, desktop action, promptd client, probe, unit and generated rule invokes the new router, host and mode CLI syntax and handles its replies and exit codes. | done |
| Cairo/Pango raster match | Glyphs, strokes, gradients, rounded shapes and opacity from the Rust Cairo/Pango renderer match the GTK Cairo renderer capture baseline with zero differing pixels and no tolerances; the production GTK OpenGL renderer (`GSK_RENDERER=gl`) is not a reference. | done |
| Path gate | No tracked file names the checkout location; stale allowlist entry reported. | done |
| Development isolation | A development instance with isolated XDG directories and distinct names leaves live tinshell v1 config, state, runtime and data files and machine-global paths unchanged. | done |
| Dock mode visibility | Auto mode parks battery, volume and brightness at every dock position; show mode keeps every applet visible and starts no reveal session. | done |
| Dock clock reappear frames | Hidden, mid-fade and visible clock frames render deterministically through the production clock draw path. | done |
| Launcher height easing | Card height easing reaches both endpoints and changes monotonically across ten steps. | done |
| Notification popup exit collapse | The production popup renderer clips the collapsing card at exit phases. | done |
| Greeter unlock progress | Lock progress dims the card and preview lock stays transparent. | done |
| Switchover user data read | Existing tinshell v1 config, state, clipboard, notes, local index, greeter config and last-user files load in place without conversion. | in-progress |

## Crate map

These rows map each app crate to its owned modules, interfaces and tests.

| Area | Crate and owned paths | Contract and tests |
| --- | --- | --- |
| Shared app runtime | `tinshell-app` | Calloop loop, timers, service events, IPC listener, command registry, shared config commands, deployment identity and paths, layer-shell and card window host. Tests: timer clamp and ordering, command prefix dispatch, config commands, service request handling, runtime event and timer delivery, IPC socket round trip. |
| Shared UI toolkit | `tinshell-ui` | Cairo/Pango text and icon drawing, buttons, rows, scroll state, menus, text input editing, popup placement, hit regions, input state routing and headless PNG rendering. Tests: hit test topmost and scroll target, hover and touch rules, press and click routing, focus and key routing, text input Unicode editing, scroll ranges, popup clamping, deterministic PNG bytes. |
| Dock host | `tinshell-dock` | Dock config, `position` and `overflowMode` state, dock command routes, applets namespace delegation, live applet models, dock row renderer and dock layer windows. |
| Dock applets | `tinshell-applets/src/applets/<key>.rs` | One file per applet: `performance`, `battery`, `media`, `volume`, `brightness`, `screengrab`, `wifi`, `bluetooth`, `workspaces`, `keyboard`, `lock_session`, `power`. Shared contract lives in `applet.rs` and `applets/mod.rs`. |
| Applet backend and domains | `tinshell-applets/src/backend.rs`, `src/socket.rs`, `src/domains/<domain>.rs` | Domain registry, `applets` namespace dispatch and typed socket frame handler. One file per domain: `battery`, `bluetooth`, `brightness`, `cpu`, `fs`, `media_window`, `mpris`, `network`, `power`, `power_profile`, `power_supply_events`, `screengrab`, `screengrab_naming`, `system`, `tablet`, `tlp`, `volume`, `wifi`, `workspaces`. |
| Launcher | `tinshell-launcher` | Launcher config, emoji recents state, command routes and shared `LauncherSource` trait. One file per source under `src/sources/`: `applications`, `path`, `url`, `bangs`, `time`, `units`, `calc`, `emoji`, `history`. |
| Notifications | `tinshell-notifications` | Notifications config, DND state, live stack, history and inhibitor set, command routes. Shared entry types live in `notifd.rs`; popups, centre and daemon transport live in their own modules. |
| Clipboard | `tinshell-clipboard` | Clipboard config, storage paths and metadata records, strict command argument rules, command routes, capture loop, store payload handling, thumbnails and picker. |
| Keyboard | `tinshell-keyboard` | Keyboard config with `enabled` default false, layout state, startup gate stub reply, command routes, layouts, key repeat, injection and keyboard window. |
| Promptd | `tinshell-promptd` | Closed config schema, prompt payload models, command routes, dialog window, validation, password file and client wrappers. |
| Polkit | `tinshell-polkit` | Agent registration state with `unix-session` subject kind, command routes, service names, D-Bus registration, held reply and helper socket conversation. |
| Portal | `tinshell-portal` | Portal config, FileChooser option model, impl name from service names, command routes, D-Bus interface, request objects and chooser window. |

### Shared runtime and UI contracts

- Every app resolves paths and deployment names through `AppEnv::resolve`
  and exposes a `CommandRegistry<AppState>` over `tinshell-app`.
- IPC calls use `tinshell-ipc` framing at
  `Paths::instance_socket_path(instance)`. `Service::handle_request` serves
  `Invoke`, `Ping`, `ListNamespaces`, `LazyStatus` and `Quit`; `Invoke`
  dispatches through `CommandRegistry::invoke`.
- Shared config commands use `register_config_commands` and
  `ConfigApp`; replies are `get` JSON, `set` `ok`, `reload` `reloaded` and
  `all` JSON, with structured `Usage`, `UnknownPath` and `InvalidValue`
  errors.
- Window hosting uses `WindowSpec::layer` and `WindowSpec::xdg` through
  `Runtime::create_window`, `present`, `set_input_region`,
  `set_keyboard_mode`, `set_visible` and `destroy_window`. An XDG configure
  acknowledges the serial and forces the next present to commit even when the
  rendered frame is unchanged.
- Widgets draw through `UiStyle` and `tinshell-draw`, register interaction in
  `HitMap`, route events through `UiInput` and render deterministically
  through `HeadlessSurface`.

## Lazy app and greeter crates

These rows map the notes, files, annotate, media and greeter crates to their
config, state, command routes, shared contracts and tests.

| Area | Crate and owned paths | Contract and tests |
| --- | --- | --- |
| Shared card framework and editing primitives | `tinshell-ui/src/card/**`, `src/text_buffer.rs`, `src/input.rs`, `src/scroll.rs`, `src/text_input.rs` | Card frame, geometry, header controls, status bar, action bar, tri-state key bindings, path bar state and colour parsing. Focus cycle, multi-line text buffer, scroll visibility and text input selection and mask helpers. Tests: `header_slots_place_leading_title_and_trailing_controls`, `geometry_stacks_header_body_status_and_actions`, `tri_state_modifiers_and_first_match_win`, `edit_mode_prefills_the_path_and_returns_to_breadcrumbs`, `focus_cycle_wraps_through_focusable_regions`, `unicode_insert_delete_and_selection_work`, `line_navigation_and_splice_preserve_indices`, `ensure_visible_moves_the_minimum_offset`, `appearance_derives_ink_levels_and_card_alpha`. |
| Shared lazy lifecycle and restore | `tinshell-app/src/lazy.rs`, `src/hooks.rs`, `src/service.rs` | `LazyAppSpec`, `LazyHost`, `LoadedMemory`, `RestoreClaim`, restore plan and `ServiceHooks::with_loaded_apps`. Tests: `lazy_host_loads_clamps_grace_and_unloads_on_deadline`, `lazy_status_reports_loaded_apps_from_hooks`, `restore_claim_is_exclusive_reclaims_dead_pids_and_releases`, `restore_adopts_candidates_and_drops_after_two_failures`, `island_restore_skips_durable_signal_when_memory_file_exists_and_does_not_write_empty_file`, `loaded_memory_reports_missing_corrupt_and_valid_files`. |
| Shared greetd and authentication | `tinshell-services/src/greetd.rs`, `src/auth.rs` | greetd request and response wire types, native-endian length framing, one connection per request, `GreeterTransport`, `GreetdClient`, `GreetdSession`, `Authenticator`, `PamAuthenticator` and PAM service names. Tests: `json_shapes_match_the_greetd_wire_tags`, `frames_carry_native_endian_length_prefix`, `client_exchanges_one_frame_per_connection`, `missing_socket_and_oversized_length_are_errors`, `service_names_match_the_pam_stack`, `authenticator_trait_accepts_a_stub_backend`. |
| Notes | `crates/tinshell-notes/**` | Copied `config.defaults.json` and open-root `config.schema.json`; config tiers and bounds; style view; session state keys `notes`, `closed`, `named` with legacy closed-entry shapes; history model, constants and FNV path key; history file path; session tracker; note window descriptor; `notes` command routes with ping and config working. Tests: `defaults_match_shipped_notes_values`, `schema_is_open_at_root_and_enforces_bounds`, `notes_closed_and_named_round_trip`, `invalid_persisted_values_are_dropped_on_reload`, `path_key_is_twelve_hex_digits`, `history_model_round_trips_json_field_names`, `map_title_uses_basename_without_markdown_suffix`, `every_notes_route_is_registered_and_ping_config_work`. |
| Files | `crates/tinshell-files/**` | Copied closed-root config trio; defaults and tiers; style view; hidden-filter state with legacy `view.showHidden` read; entry model and sort policy; preview pane state; browser window descriptor; `files` command routes with ping, `toggle-hidden` and config working. Tests: `defaults_match_shipped_files_values`, `schema_is_closed_and_enforces_bounds`, `hidden_filter_persists_and_legacy_config_value_is_read`, `sort_policy_reads_config_and_orders_directories_first`, `toggling_off_clears_the_previewed_item`, `every_files_route_is_registered_and_basic_commands_work`. |
| Annotate | `crates/tinshell-annotate/**` | Copied open-root config trio; defaults and tiers; style view; colour history state with case-insensitive dedupe and six-colour cap; tool and stroke model; export path helper; editor window descriptor; `annotate` command routes with ping and config working. Tests: `defaults_match_shipped_annotate_values`, `schema_is_open_at_root_and_keeps_tiers`, `history_seeds_from_config_and_records_reused_colours`, `dedupe_is_case_insensitive_and_capped`, `tool_names_and_colours_match_expected_spellings`, `stroke_serializes_with_old_type_tags`, `export_path_replaces_extension_with_annotated_png`, `every_annotate_route_is_registered_and_basic_commands_work`. |
| Media | `crates/tinshell-media/**` | Copied closed-root config trio; defaults and timing bounds; style view; media-kind and still-image predicate; transport contracts and status shape; pipeline constants for playbin3, decoder ranks and poll clamp; animated frame timing and scaling; zoom arithmetic; MPRIS identity; cascade titles and pinned window descriptor; active transport selection; `media` command routes with ping and config working. Tests: `defaults_match_shipped_media_values`, `schema_is_closed_and_enforces_bounds`, `extensions_map_to_media_kinds`, `status_serializes_with_camel_case_keys`, `playlist_entry_omits_false_flags_and_absent_title`, `poll_period_clamps_to_the_minimum_and_reads_config`, `clock_tracks_frames_and_minimum_delay`, `scaled_size_fits_within_cap_without_upscaling`, `fit_and_steps_follow_the_old_model`, `titles_cascade_by_window_index`, `playback_status_maps_from_transport_state`, `playing_window_wins_over_focused_and_close_clears_both`, `every_media_route_is_registered_and_basic_commands_work`. |
| Greeter | `crates/tinshell-greeter/**` | Copied greeter config defaults and schema; deployed config store and dock config resolution; boot splash defaults and schema inputs; run modes; last-user state; login card state; greetd response steps and PAM notice precedence; PAM failure wording; lock surface fallback; strip local and session domains with logind power actions and no-sink volume policy; preview submission; theme palette; deployment seed rule; window descriptors; `greeter` ping and build report routes. Tests: `defaults_match_shipped_greeter_values`, `schema_is_closed_and_bounds_widths_and_applets`, `settings_read_live_config_over_defaults`, `dock_config_view_prefers_live_then_deployed_then_none`, `preview_accepts_one_login_and_lock_and_ignores_other_values`, `from_env_reads_mode_and_preview_variables`, `last_user_round_trips_and_empty_write_is_ignored`, `submission_validates_user_session_and_busy_state`, `auth_failure_sets_error_state_and_caps_lock_suffix`, `responses_map_to_card_steps`, `specific_pam_notice_survives_the_following_credential_line`, `card_failure_uses_minimal_surface_and_strip_failure_keeps_card`, `local_and_session_domains_are_split`, `power_actions_map_to_logind_methods`, `preview_message_names_session_and_user`, `login_layer_uses_greeter_namespace_overlay_and_exclusive_keyboard`, `lock_and_preview_descriptors_use_greeter_app_id`, `seed_preserves_existing_unless_forced`, `boot_defaults_match_shipped_values_and_schema_bounds`, `greeter_registers_ping_and_build_report`, `mirrored_defaults_match_the_dock_menu_tokens`, `credential_failures_use_retry_wording`, `expired_and_locked_accounts_get_actionable_lines`, `stack_failures_keep_raw_evidence_and_unknown_codes_stay_visible`. |

### Shared contracts

- Card windows use `CardFrameSpec`/`CardFrame` with pinned size rules and the
  resolved XDG app id through `CardFrame::window_spec`. `CardGeometry` splits
  header, body, status line and action bar. Header controls, status text,
  actions, path bar and appearance colours draw and lay out through
  `tinshell_ui::card`.
- Editing primitives are `FocusCycle`, `UiInput::{focus_next, focus_previous}`,
  `TextBuffer`, `ScrollState::{scroll_to, ensure_visible}` and the `TextInput`
  selection and mask-character helpers.
- Lazy apps use `LazyHost` with `LazyAppSpec` mount, unmount and restore
  callbacks. The 60 s unload grace clamps to the uint32 millisecond range;
  non-finite or zero grace leaves no timer. `LoadedMemory` writes the per-owner
  loaded-set file; `RestoreClaim` creates exclusive claim files, reclaims dead
  process ids, releases on unload and drops an app after two failed restores.
  `ServiceHooks::with_loaded_apps` answers `Call::LazyStatus`.
- Greetd uses `tinshell_services::greetd` framing and client types; test and
  alternate transports implement `GreeterTransport`. The lock screen uses the
  `Authenticator` interface with `astal-auth`; login uses greetd's `greetd` PAM
  service.
- Greeter config lives under `paths.greeter_dir`; deploy seeds an absent
  `config.json` and preserves an existing file unless forced. Payload files are
  replaced on deploy. Preview mode accepts `1`, `login` and `lock`; the old
  harness mode is replaced by the Rust test and pixel harness. Greeter local
  domains bind in process, session domains read the applets socket, power
  actions call logind directly, and volume reports no sink before login.

### Module boundaries

- Each app crate contains its app code; shared crate contracts hold the common
  runtime, UI and service interfaces.
- The resident host registers `<lazy-app> quit` through `LazyHost`. App crates
  register only their app command rows; config routes come from
  `register_config_commands` with `config all` for all four lazy apps.
- `tinshell_media::classify` owns the extension predicate. Annotate, files and
  portal import it instead of defining another table.
- The shared preview preference lives in `tinshell_services::media_preview`.
  Files, media and portal read it from that store.
- Greeter dock config resolution prefers the live dock config once that file is
  readable and otherwise uses the deployed dock directory under
  `paths.greeter_dir`; neither present omits the strip.

## Machine integration

These rows map the machine integration scripts, units, generators and
documented contracts. Script, unit and generator tests run in isolated
temporary directories and dry-run mode. The workspace binaries for the CLI
launchers, boot orchestrator, greeter, rules, palette and emoji commands exist
and their unit and CLI integration tests pass. Release binaries and the source
stamp are current. Production migration installed the v2 user and root paths,
greeter payloads and compositor rule fragments with `--no-boot`; the v2 shell
unit is active and enabled, greetd stays enabled and active, the compositor
reload returned no config errors, and boot assets remain untouched. Backups
sit under `$XDG_STATE_HOME/tinshell-v2/switchover/20261219-175641-user` and
`-root` with `switchover.sh rollback --backup-dir` for the user snapshot and
`switchover.sh rollback --root-only --backup-dir` as root for the root one;
the release binaries were rebuilt and `tinshell-shell.service` restarted onto
them; the fast boot path skipped the warm build (`tinshell-boot: artifacts
current - skipping warm`) with no error, panic, failed or protocol lines. Live
probes answered `dock ping`, `promptd ping`, `notifications dnd get`,
`clipboard debug` and dock debug reads with dock pill 114x140 at 1318,8, menu
560x296 at 440,302 and corner 160x160 at 0,0 mapped, idle CPU 2.33-2.37%
host (2.68-2.73% cgroup) and rchar 16.4-16.7 KB/s over two 60 s samples with no
MPRIS player, and direct socket p50 latency 0.14-0.18 ms. Real PAM authentication for promptd approval, greeter login and
lock, system-bus polkit authentication, the fresh pi session sudo approval
dialog, live pointer/keyboard hand tests and real production session lock
remain.

| Area | Owned paths | Contract and tests | Status |
| --- | --- | --- | --- |
| CLI launchers and handlers | `scripts/tinshell-*`, `scripts/ensure-*.sh`, `scripts/notify-failed.sh`, `scripts/restart-shell.sh`, `scripts/route-map.conf` | Token-based launcher dispatch, environment defaults and handler argument mapping. Tests: `scripts/tests/test_scripts.sh` launcher and handler checks. Required binaries are listed in `AGENTS.md`. | in-progress |
| Promptd client wrappers | `scripts/clients/**` | Installed names keep their contracts; requests use separate tokens and base64 payloads; cancel and fallback paths stay unchanged. Tests: `scripts/tests/test_scripts.sh` prompt, zenity and pinentry checks. | in-progress |
| Systemd, tmpfiles and pacman files | `systemd/**` | Shell, warm, fallback fleet, dev promptd, portal, polkit and amdgpu units; applets tmpfiles; session-log hook. Tests: rendered into an isolated HOME by `scripts/install-user.sh` in `test_scripts.sh`; shellcheck and `bash -n` through `scripts/check-scripts.sh`. | in-progress |
| Desktop entries and portal files | `desktop/**` | Four templates with tree and home tokens, mime types unchanged, portal file installed and `portals.conf` merged idempotently. Tests: `test_scripts.sh` user install checks. | in-progress |
| Hyprland rules and binds | `scripts/hypr-rules.json`, `scripts/gen-hypr-rules.py`, `scripts/gen-hypr-rules.sh`, `scripts/check-hypr-rules.sh` | Fixed three-digit fragment names, duplicate normalized key rejection, placeholder, local config size reader with defaults fallback, atomic writes and stale check. Tests: `scripts/tests/test_rules.py`. | in-progress |
| Palette and emoji gates | `scripts/palette/**`, `scripts/check-palette.sh`, `scripts/check-emoji.sh`, `scripts/lib/palette_pin_check.py` | Pin validation, exit codes 0, 1 and 2, input checks, wrapper argument forwarding. Rust `tinshell-palette` and `tinshell-emoji` generators and committed carriers exist; palette is current at revision 2575377. Emoji source data is external and absent on this host, so `check-emoji.sh` exits 2 without `--source`. Tests: `test_scripts.sh` gate checks and `test_tools.py` pin checks. | in-progress |
| Boot splash integration | `systemd/boot/**`, `scripts/boot-splash/**`, `scripts/check-boot-splash.sh`, `scripts/install-boot-splash.sh` | External asset checks, dracut module and unit deployment, ported C source and refresh script, source-directory contract. Tests: `test_scripts.sh` fake sysroot check, source presence check and C compile check; `check-scripts.sh` syntax and shellcheck. Refresh against boot images is not run by tests. | in-progress |
| Deploy config and installers | `setup.sh`, `scripts/install-*.sh`, `scripts/lib/**` | Seed, payload and line rules; user and root installers; greeter stamp refusal and config seed; root preflight for greeter binary, stamp (exit 3) and PAM (exit 1) before any root write; dry-run reports missing prerequisites without writing; boot splash deploy; linger plan. Tests: `test_scripts.sh` deploy rules, template rendering, user install, greeter deploy and zero-write preflight refusals; setup dry-run writes nothing. | in-progress |
| Switchover and development isolation | `scripts/switchover.sh`, `scripts/snapshot.py`, `scripts/dev-env.sh` | Root preflight before snapshot; snapshot and restore of files, symlinks, absent paths, created parent directories and file and symlink mtimes; digest check; dry-run writes nothing; `--user-only` and `--root-only` phases, `--no-boot` omits boot splash snapshot paths, full apply refuses root-owned user writes; clipboard development capture and write isolation; isolated XDG and names. Tests: `test_tools.py` snapshot v1 and v2 checks and `test_scripts.sh` dev-env, switchover plan, phase, no-boot, preflight and staging rollback checks. | in-progress |
| Verification gates | `scripts/build-all.sh`, `scripts/build_stamp.py`, `scripts/check-builds.sh`, `scripts/check-scripts.sh`, `scripts/check-paths.py` | Source fingerprint with changed, added and removed names; required binary check; script lint; local path detector and allowlist. Tests: `test_tools.py` path and stamp checks; `check-scripts.sh`; `check-builds.sh --dry-run`. `scripts/check-paths.py` reports 0 hits in 642 tracked text files; `scripts/check-hypr-rules.sh --target ...` renders 14 fragments; `scripts/build-all.sh` and `scripts/check-builds.sh` pass with current release binaries and source stamp (`8f76c129...`, 457 source files). | in-progress |
| Host bridge and palette write | `crates/tinshell-app/src/bridge.rs`, `crates/tinshell-cli/src/{host,greeter,palette}.rs`, `crates/tinshell-cli/assets/palette/**`, app window implementations across all app crates, `crates/tinshell-portal/src/pointer.rs` | Bridge tests `bridge::tests::sync_creates_dedupes_and_destroys_host_windows`, `events_route_by_key_and_present_only_configured_dirty_windows`, `close_event_destroys_the_window_and_unknown_events_are_ignored`, `input_region_is_applied_on_create_and_when_it_changes`, `output_event_reaches_app_and_marks_windows_dirty`; CLI tests `host_service_box_attaches_window_bindings_events_and_render`, `portal_window_routes_pointer_hover_selection_and_accept`, `portal_pointer_clicks_header_toggle_and_cancel_button`; portal crate tests `app::tests::pointer_filter_dropdown_opens_and_selects_option_through_bridge`, `app::tests::pointer_preview_open_button_accepts_selected_file_through_bridge` and `app::tests::external_preview_write_changes_host_fingerprint_and_syncs_on_poll`; palette tests `palette_write_renders_carriers_and_check_reads_them_back` and `palette_gate_maps_drift_and_render_failures_to_exit_codes`; unload tests `closing_the_last_window_signals_unload_and_windows_render` in files and media and `closing_the_last_editor_signals_unload_and_windows_render` in annotate; `dbus::tests::zero_read_timeout_returns_would_block_without_blocking`. Isolated fake-Wayland validation mapped dock, notifications, promptd and portal windows and delivered key and pointer events. Isolated dev instances on real Hyprland mapped dock layers and served live applet, hover, touch, menu, overflow and clock debug paths. Live verification also covered output scale buffers, dynamic output hotplug and per-output lock cards, notification D-Bus calls and popup mapping, dock geometry, input regions and focus state, clipboard development isolation, nested tool round trips and greeter preview. Gaps: live synthetic pointer and keyboard delivery, real PAM and system-bus polkit authentication, real production session lock, and distinct-resolution lock cards in indistinguishable nested multi-output metadata. The host presents only dirty windows and skips unchanged buffers. | in-progress |
