# tinshell developer guide

tinshell is a Hyprland desktop shell written in Rust. It provides the dock and
its applets, launcher, notifications, on-screen keyboard, clipboard manager,
promptd dialogs, polkit agent, portal file chooser, the notes, files, annotate
and media apps, and the greetd login and session-lock screens.

The codebase has one runtime shape in production and one development shape:

- **Shell**: one process hosting the resident apps on an IPC socket.
- **Islands**: one process per app, each with its own socket and unit, so a
  reload is targeted and a crash stays local. Both shapes use the same binary
  set and runtime crates.

All binaries and scripts are built from the workspace at the repository root.
The project does not depend on GTK or AGS.

## Current state

The workspace builds the CLI and service binaries under `crates/tinshell-cli`,
the shared crates, every app crate and the greeter. The workspace test suite
passes 2813 tests across 61 suites.

Known gaps:

- Isolated development instances with `TINSHELL_DEV=1`, isolated XDG and
  runtime directories, distinct `tinshell-v2-dev-*` namespaces and a private
  instance ran against the live Hyprland compositor without touching the
  installed shell. The dock pill, menu and corner layers mapped with settled
  band geometry, explicit empty input regions on closed menu and corner layers
  and live focus state; live volume, brightness, backend applet samples, hover,
  touch, overflow and menu debug paths answered. On a 2x output the host
  requested `wl_surface.set_buffer_scale(2)` and committed pixel-doubled
  buffers. Live notification D-Bus calls answered `GetCapabilities`, `Notify`
  and `CloseNotification`, and the popup layer mapped without a protocol error.
  A private nested compositor passed `wl-copy` and `wl-paste` text and image
  round trips, `grim` still capture, bounded `wf-recorder` video, a private
  session `gdbus monitor` and read-only system-bus monitors for
  NetworkManager, BlueZ and UPower. The lock screen mapped an
  `ext-session-lock-v1` surface for one output and for two outputs without a
  null-buffer commit, and added a second card when a headless output was
  hotplugged. The nested multi-output run reported both outputs with the same
  `WAYLAND-1` metadata, so distinct-resolution lock cards were not proven live;
  output removal is covered by the private fake-Wayland tests. On an isolated
  v2 dev dock, `<instance> debug frames 1` through the route path measured 56
  frames over 1.0 s at 56.0 fps, appended the `frame-runs.tsv` header and
  matching row under the isolated state directory, and measured 1.33% idle CPU
  over 3 s; cleanup left zero dev layers while the production shell stayed
  active.
- The production `tinshell-shell.service` runs the rebuilt release binaries
  from this tree. A service-unit restart brought the host up active with dock
  pill, menu and corner layers mapped at scale-2 geometry and closed empty
  input regions, and the shell answered `dock ping`, `promptd ping`,
  `notifications dnd get`, `clipboard debug`, `applets volume volumeState`,
  `applets brightness brightnessState` and
  `dock debug focus|live|region|state|gc|overflow` without protocol errors.
  The restart exited 0 with `NRestarts=0` and `ExecMainStatus=0`; the journal
  logged `tinshell-boot: artifacts current - skipping warm` with no error,
  panic, failed or protocol lines. Idle host CPU measured 2.33-2.37% host
  (2.68-2.73% cgroup) and `/proc/<pid>/io` rchar 16.4-16.7 KB/s over two 60 s
  samples with no MPRIS player; direct socket p50 latency measured
  0.14-0.18 ms across dock, promptd, notifications and clipboard probes.
- Live checks not exercised: real PAM password authentication for promptd
  approval, greeter login and lock, system-bus polkit authentication, a fresh
  pi session sudo approval dialog, live synthetic pointer and keyboard
  delivery on the user session (including volume and brightness drags, overflow
  click/drag and auto-collapse, panel open/close and step animations, Bluetooth
  off-to-scan glide, notification popup click dismissal and dock pointer or
  touch delivery through libinput), and real production session lock.
- Production migration on this host installed v2 user and root configuration,
  greeter payloads and Hyprland rule fragments with `--no-boot`; v2
  `tinshell-shell.service` is active and enabled, greetd remains enabled and
  active, boot assets are untouched and the compositor reload reports no config
  errors. Notification and portal names and the polkit agent are registered;
  the existing dock state, config and user data were read in place. Backups are
  under `$XDG_STATE_HOME/tinshell-v2/switchover/20261219-175641-user` and
  `...-root`, with a critical-file copy under
  `$XDG_STATE_HOME/tinshell-v2/migration-backup-20261219-175641`; rollback uses
  `switchover.sh rollback --backup-dir` for the user snapshot and
  `switchover.sh rollback --root-only --backup-dir` as root for the root
  snapshot. The v1 checkout remains untouched.
- Isolated staging rehearsal passed user install, root install, greeter deploy,
  boot splash install, setup dry run and switchover apply and rollback with
  scratch HOME, sysroot and fake tool wrappers. Root install preflights the
  greeter binary and build stamp (exit 3) and `/etc/pam.d/astal-auth` (exit 1)
  before any root write; dry-run reports missing prerequisites without writing,
  and switchover preflights root install before taking a snapshot. Snapshot
  manifests record created parent directories and file and symlink mtimes;
  rollback removes empty created directories and restores file and symlink
  metadata while keeping pre-existing directories and unrelated files. The
  host has `/etc/pam.d/astal-auth`; a staging sysroot needs that PAM file
  supplied for the root install check.
- Release artifacts and their source stamp are current over 654 source files
  (`fb0857dd35c9fae80babf86bee7ea58cd2f35b9612730f12b8ffb37673af6bf1`);
  `scripts/check-builds.sh` exits 0 and `scripts/build-all.sh` must run after
  any crate source change. `scripts/check-palette.sh` exits 0 with carriers
  current at revision 2575377.
- `scripts/check-emoji.sh` exits 2 without its external Unicode emoji source
  inputs. `scripts/check-boot-splash.sh` exits 1 on this host because the
  external frame asset `/efi/grub/bgrt-splash.bmp` is missing; it exits 0 with a
  prepared `TINSHELL_SYSROOT` staging root.

## Architecture

The UI is custom Rust on Wayland and layer-shell with Cairo and Pango drawing.

- Wayland integration uses `layershellev` or `wayland-client` with
  `wayland-protocols` for layer-shell surfaces, XDG windows and popups, input
  panel, virtual keyboard, text input and IME. `sessionlockev` handles
  `ext-session-lock-v1`.
- All drawing uses `cairo-rs` 0.22.11 and `pangocairo` 0.22.9 against system
  Cairo and Pango. Layout, widgets, styles and input handling are Rust.
- The Rust Cairo/Pango path matches the gjs/Pango/Cairo reference renderer on
  all 352,000 compared pixels at scale 2. `tiny-skia` 0.12 differed on 23,468 of
  80,000 pixels and `cosmic-text` 0.19 differed on 17,479 of 240,000 pixels.
  `wgpu` 27.0.1 offscreen rendering works on the AMD iGPU; use it only for
  texture caching, sampling and compositing where the result stays identical to
  the Cairo reference. Avoid per-frame CPU rasterization for animated elements
  where a GPU path or cached texture is pixel-identical. `tinshell-ui::image`
  has a Vulkan compute path for large surface scaling, enabled by default.
  `TINSHELL_GPU_IMAGES=0` or `off` disables it, `=1`, `on`, `true` or `yes`
  keeps the 512x512 source-area threshold, and `=all` drops the threshold for
  exactness checks. It reproduces Cairo's default GOOD filter: pixman bilinear
  for scale up to 1.333 and Cairo's separable box convolution for larger
  downscales, including the fixed-point matrix conversion and a 1/256 pixel
  compositing nudge so Cairo's mask rounding matches a scaled pattern. It also
  accepts straight RGBA frames, premultiplying each source pixel in the shader
  before filtering. An explicit Cairo pattern matrix serves media stills. The
  shader writes a temporary ARGB32 surface that Cairo composites through the
  normal path. Resident host startup warms the wgpu device and pipelines on a
  background thread, and an eligible image arriving before warm-up completes
  falls back to Cairo. Any unsupported matrix, format, size or adapter, and any
  init, shader or device error, falls back to Cairo.
- GTK CSS, GTK widget layout and `GSK_RENDERER=gl` are not used. The Rust layout
  and style engine reproduces the measured geometry, colours, text metrics and
  decorations of every surface.
- Probes stay off the active workspace, use isolated environment directories
  and distinct names, and are cleaned up by exact process id.

## Development isolation

A development or test instance never reads or writes the installed shell's
paths, names or machine state.

- Run with isolated `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME`,
  `XDG_RUNTIME_DIR` and `XDG_CACHE_HOME`, or with explicit `TINSHELL_*` path
  overrides where a path does not derive from XDG. `TINSHELL_DEV=1` refuses
  live paths.
- Development instances use distinct IPC names, D-Bus names, layer namespaces
  and app ids. They never claim `org.freedesktop.Notifications`, the polkit
  agent registration slot, `org.freedesktop.impl.portal.desktop.tinshell-portal`,
  `org.mpris.MediaPlayer2.player`, or a production layer namespace or app id.
- Development and test runs never write `/var/lib/tinshell`, `/run/tinshell`,
  `/etc/greetd`, `/etc/pam.d/greetd`,
  `/usr/local/src/tinshell-splash`, `/usr/local/sbin/tinshell-boot-refresh`
  or shared `/tmp/tinshell-*` files. Fixtures use temporary directories and
  test overrides.
- Internal runtime files (lazy loaded sets, restore claims, build stamps,
  caches and IPC runtime files) use `v2-` development names while developing.
- Development deployments disable clipboard live capture and selection writes.
  `TINSHELL_DEV=1` or a development identity logs `development-isolation`,
  spawns no `wl-paste` watcher and runs no `wl-copy` write. `clipboard debug`
  reports `captureEnabled`, `captureConfigured`, `captureIsolated` and
  `captureDisabledReason`.

## Workspace crates

| Crate | Contract |
| --- | --- |
| `tinshell-paths` | XDG path resolution for config, state, data, cache, runtime and machine paths. Production paths use the installed locations; `TINSHELL_DEV=1` requires isolated XDG directories or `TINSHELL_*` overrides. Internal runtime files use `v2-` names while developing. |
| `tinshell-fs` | Atomic file replacement through a temporary file in the same directory and a rename. |
| `tinshell-config` | Schema-driven config store: draft-07 subset, closed and open roots, tier lookup, lenient initial load, atomic reload validation, save reconciliation against the file on disk, dotted paths and CLI coercion. |
| `tinshell-state` | Versioned per-app `state.json` store with key validators, dropping invalid values on load and rejecting invalid values on set. |
| `tinshell-theme` | Token values and palette parsing: derives every colour and geometry token from the pinned palette document, checks carrier records and pin digests, and maps drift, pin mismatch and render failure to exit codes 1 and 2. |
| `tinshell-draw` | Cairo and Pango primitives: rectangles, rounded rectangles, circles, arcs, linear gradients, opacity groups, frost fills, ring geometry and optional-value ring smoothing, toy-text glyph centring and Pango layout metrics. |
| `tinshell-window` | Production and development layer namespaces and app ids, layer-surface descriptors, anchors, keyboard modes, margins, input and blur regions, floating size rules, session-lock and input-panel descriptors, and the shared `AxisSource` and `KeyModifiers` input value types. |
| `tinshell-log` | Tagged log lines with stderr, append-only file and tee sinks, best-effort `log_to`, and debug switch parsing. |
| `tinshell-ipc` | Length-prefixed JSON request and reply frames, versioned calls, structured error categories, exit-code rules, typed applets frames and envelopes, route map parsing and routing decisions. |
| `tinshell-services` | External service names for production and development, notification, portal file-chooser and polkit client traits, the XDG portal FileChooser frontend session-bus client, PAM authentication through system libpam, greetd framing and client, the `Authenticator` interface, Hyprland command and event socket protocols, the shared media preview store and systemd user unit command builders. |
| `tinshell-slice` | Dock pill with the clock applet, dock menu, floating card shell and header, deterministic Cairo/Pango PNG renders and an isolated Wayland host entry for development. |
| `tinshell-app` | Shared app runtime: calloop event loop, timer scheduling, service event channel, command registry over the IPC protocol, shared `config get\|set\|reload\|all` handlers, IPC listener and request bridge, deployment identity and paths, Wayland layer-shell, XDG card and session-lock window hosting through `tinshell-window`, the `bridge` window attach and present API, the lazy app lifecycle, shared `mime` guessing with one Gio FFI helper, `localtime` TZif parsing with a file-stamp cache, and shared `md5` and `base64` helpers. |
| `tinshell-ui` | Shared Cairo/Pango widget toolkit: logical geometry and row/column layout, hit regions, hover/focus/press/scroll/key input routing, text and icon drawing (including shared SVG theme lookup and rendering), bounded decoded-image surface cache, buttons, rows, scrolling lists, menus, text input editing, popup placement, the card window framework and deterministic headless PNG rendering. |
| `tinshell-cli` | Binaries, host, mode, router, boot, rules, palette, emoji and greeter entry points. |
| `tinshell-applets` | Applet contract, one module file per applet in `src/applets/`, one OS-domain file per domain in `src/domains/`, backend dispatch and applets socket frame handler. |
| `tinshell-notes` | Open-root config, session state (`notes`, `closed`, `named`), per-note history, note windows, storage cap prune, restore and `notes` commands. |
| `tinshell-files` | Closed-root config, hidden-filter state, browser windows, directory listing and sort, preview pane, mkdir, rename, trash, reveal and `files` commands. |
| `tinshell-annotate` | Open-root config, colour history state, tool and stroke model, editor windows, export to suffixed PNG, clipboard copy and `annotate` commands. |
| `tinshell-media` | Closed-root config, media-kind predicate, playbin3 transport, animated frame timing, zoom arithmetic, MPRIS identity, cascade titles, viewer windows and `media` commands. |
| `tinshell-greeter` | Greeter config and dock config views, login, lock and preview modes, last-user state, greetd response handling, PAM failure wording, lock surface fallback, permission-scoped applet backend adapter over the shared dock engine, deployment seed rule and boot splash config inputs. |
| `tinshell-dock` | Dock config, persisted `position` and `overflowMode` state, dock command routes, dock row and panel rendering, applet backend host and applets namespace registration. |
| `tinshell-launcher` | Launcher config, emoji recents state, query source modules under `src/sources/`, command routes and insertion path. |
| `tinshell-notifications` | Notification daemon, popups, centre, config, DND state, live stack and history, inhibitor set and command routes. |
| `tinshell-clipboard` | Clipboard capture loop, storage, thumbnails, picker window, config and strict command argument rules. |
| `tinshell-keyboard` | Keyboard config with `enabled` default false, layout and show-mode state, startup gate, on-screen keyboard window, key repeat and injection, command routes. |
| `tinshell-promptd` | Closed empty config schema, prompt payload models, dialog window for all prompt kinds, PAM password validation and command routes. |
| `tinshell-polkit` | Polkit agent registration and helper socket conversation, `unix-session` subject replies, command routes and service names. |
| `tinshell-portal` | Portal FileChooser implementation, option model, deferred D-Bus replies, chooser window and command routes. |

### Shared app runtime

`crates/tinshell-app` owns the process runtime shared by the apps:

- `AppEnv::resolve` resolves `Paths` and an `AppIdentity` for production or
  development names. Development names derive from `TINSHELL_HOST_INSTANCE` or
  the app default and never collide with production names.
- `tinshell_app::mime` owns `guess_mime` and the single `gio_content_type`
  FFI helper used by Files and Portal. `tinshell_app::localtime` owns the
  unified TZif parser and the file-stamp offset cache shared by Files, Notes,
  Portal and the dock clock. `tinshell_app::md5::md5_hex` and
  `tinshell_app::base64` (`encode`, `decode`, `decode_text`) back clipboard
  hashes, launcher bangs, note/file prompt payloads and promptd/polkit tokens.
- `tinshell_app::session` carries the shared `workspace_focus_dispatch`,
  `HYPRCTL_TIMEOUT_MS` and `CLOSED_STACK_MAX` values used by Notes, Annotate
  and Media.
- `Runtime` wraps a calloop event loop. It delivers `RuntimeEvent::Timer`,
  `RuntimeEvent::Service`, `RuntimeEvent::Window` and `RuntimeEvent::Ipc`.
  `Runtime::attach_ipc` binds `Paths::instance_socket_path` and forwards each
  client request to the app loop through a reply channel. `TimerQueue` is the
  deterministic timer model with the uint32 millisecond clamp. Every runtime in
  one process shares one monotonic millisecond clock from process start, so
  host window-event timestamps and each app service's tick and deadline clock
  compare directly with no per-service mount offset.
- `Runtime::wake_handle()` returns a cloneable eventfd `RuntimeWake` that wakes
  `Runtime::poll(None)` from worker threads or callbacks. `Runtime::control()`
  adds `RuntimeFdWatch` readable-socket sources on the loop thread, and dropping
  the watch removes the source. `HostState::poll_timeout` returns `None` when no
  service or frame-run deadline exists, and the host service box merges app
  deadlines, `ServiceHooks` deadlines and `wake_pending` immediate wakes.
  Notification history fingerprints are gated on a dirty revision, closed apps
  expose window-bindings revisions so the bridge reuses cached bindings, and
  redraw deadline callbacks evaluate once per idle/animation poll.
- `Runtime::connect_wayland` attaches `calloop-wayland-source`, binds
  `wl_compositor`, `wl_shm`, `zwlr_layer_shell_v1`, `xdg_wm_base`,
  `ext_session_lock_manager_v1` and optional `ext_background_effect_manager_v1`,
  and binds each advertised `wl_output` global
  by name. It tracks `Global` and `GlobalRemove`, emits `OutputEvent` with
  `Added`, `Updated` or `Removed` metadata, releases removed outputs and
  performs an initial queue roundtrip so output scales exist before the first
  presentation. It hosts layer, XDG and session-lock windows from `WindowSpec`.
  `create_window`, `present`, `set_input_region`, `set_keyboard_mode`,
  `set_visible`, `set_buffer_scale` and `destroy_window` cover map, input
  region, keyboard mode, buffer scale and teardown. A session-lock surface
  skips the null-buffer commit and waits for `ack_configure` before attaching a
  buffer. `WindowEvent` reports configure and close events. Layer size changes
  commit the new extent with the old buffer and staged start margin, then apply
  the pending margin with the new-size buffer after configure. XDG toplevel
  configure sizes are adopted after the initial pinned map size. An XDG
  configure acknowledges the serial and forces the next present to commit even
  when the rendered frame is unchanged; the host clears the duplicate-frame
  signature and the bridge calls `force_next_frame`, so `ack_configure`
  applies instead of spinning on repeated configures. A layer surface
  with a non-empty `LayerSurfaceSpec::blur_region` gets an
  `ext_background_effect_surface_v1` object and commits `set_blur_region` from
  those surface-local rectangles; changes apply in place in
  `update_window_spec`.
- `bridge` owns `WindowBinding`, the `WindowApplication` trait, the
  `WindowPresenter` trait and `WindowBridge`. The bridge creates host windows
  from an app's bindings, applies input regions, routes window events by stable
  key, tracks per-window output scale from the presenter's outputs, updates
  existing windows and rerenders them on live scale changes, binds session-lock
  windows to stable output ids with one card per output, presents only dirty
  rendered frames and forwards output updates. The host skips unchanged
  buffers and blocks its idle poll instead of redrawing every window each loop.
  `Runtime` implements `WindowPresenter`. Notes, files, annotate, media, dock,
  keyboard, launcher, notifications, clipboard, promptd, polkit, portal and
  greeter implement `WindowApplication`. Notes, files, annotate and media
  expose last-window unload signals. `WindowEvent::Pointer` carries keyboard
  modifiers and the event serial, and `WindowApplication::take_drag_start` /
  `WindowPresenter::start_drag` initiate Wayland drag-and-drop. The host binds
  `wl_data_device_manager`, tracks pointer press serials, offers `text/uri-list`
  and GNOME copied-files payloads with copy/move actions on a `wl_data_source`,
  adds a `text/plain;charset=utf-8` offer when `DragStartRequest::text` carries
  a text payload, renders the drag icon on a dedicated `wl_surface`, and delivers
  `DndEnter`, `DndMotion`, `DndLeave`, `DndDrop` (decoded URI-list paths plus
  the negotiated action) and `DragSourceFinished` window events. Target drops
  read `text/uri-list` through a pipe off the event loop. A drag offer stays
  alive across enter, motion and drop even when the source is this same
  client, negotiates actions inside the source action mask, accepts
  `text/uri-list` or nothing, and finishes only after an accepted offer
  received an action; a selection offer is destroyed without disturbing an
  active drag. `WindowApplication::drag_start_failed` restores an app's
  in-window drag fallback when the presenter cannot start the Wayland drag.
- `tinshell-app::session` owns the shared window-session and placement
  contract: validated `WindowGeometry`, `WindowRecord` and `WindowSession`
  records written atomically through each app's `StateStore` under its
  `windows` key, `CloseMode` (`User` removes a record; `Unmount` and `Restart`
  preserve it), `resolve_placement` clamping missing outputs to primary and
  genuinely missing named workspaces to the current workspace while preserving
  saved numeric workspace ids even when empty, and `PlacementTracker` Hyprland
  rule registration with unique per-restore rule names, app-id plus title
  matching, polling, failsafe and graceful non-Hyprland fallback.
  `PlacementContext` fills workspace, monitor, output-name and current-workspace
  data through the shared `HyprlandBridge` queries and Wayland output names, and
  the tracker exposes the resolved clamped placement and untrack-without-
  sampling. On each client poll the tracker also records whether each matched
  window is the sole tiled window in its workspace (`is_sole_tiled`, counting
  non-floating clients with the same workspace id or name). Files, Notes and
  Media paint square card corners with zero radius (no rounded content clip or
  outset shadow) while that flag is set, and return to the style radius when
  another tiled window exists or the window is floating; Annotate already
  paints a square card in every state. Persistent card apps are notes, files,
  annotate and media; they restore per-window state after Wayland output
  discovery. Launcher, clipboard
  picker, notification centre and popups, keyboard visibility, dock menus and
  panels, and promptd, polkit and portal dialogs restore no windows.
- `tinshell_app::clipboard` encodes selected paths as percent-encoded `file://`
  URIs in a CRLF `text/uri-list`, parses `text/uri-list` plus GNOME
  `x-special/gnome-copied-files` copy/cut headers while recognizing KDE
  URI-list offers, and drives bounded `wl-copy --type text/uri-list` and
  `wl-paste` through `SystemClipboardTransport`; development deployments refuse
  reads and writes without spawning.
- `WindowApplication::window_content_extent` reports a content-derived logical
  extent for layer windows from layout computed without the current allocation.
  The bridge reconciles Some axes into the layer spec in place, keeps the old
  frame and dirty state while a layer resize waits for configure, and replays
  the dirty frame when the extent settles. Host layer resizes stage new
  margins, input and blur regions and commit them with the new-size buffer.
  `window_content_generation` and `render_window_generation` invalidate cached
  frames on extent or generation changes. XDG card windows keep their pinned
  and compositor-configure sizing and ignore reported content extents.
- Hit regions carry a `CursorRole`. `WindowApplication::pointer_cursor` selects
  the role per window and `WindowPresenter::set_pointer_cursor` forwards it;
  the Wayland host binds optional `wp_cursor_shape_manager_v1`, tracks the
  `wl_pointer` enter serial, sends `set_shape` on role changes or enter and
  resets default on leave, with a no-op fallback when the global is absent.
  `CursorRole::Pointer` maps to `wp_cursor_shape_v1::Shape::Pointer` (the
  finger pointer).
- `CommandRegistry<S>` registers longest-prefix command routes with a function
  pointer per route. `Service<S>` handles `Call::Invoke`, `Ping`,
  `ListNamespaces`, `LazyStatus` and `Quit` and sends replies through IPC.
  Service poll hooks run once per service loop, not twice.
- `register_config_commands` implements `config get|set|reload` and optional
  `config all` over `ConfigApp` using `coerce_array_aware_value`.
- `lazy` owns the lazy app lifecycle: `LazyAppSpec` and `LazyHost` mount,
  unmount, idle-unload and restore; `LoadedMemory` and `RestoreClaim` own the
  per-owner loaded-set files and exclusive restore claims. Claim-busy restore
  candidates retry without counting a load failure; mount failures release the
  claim and drop after two failures. Loaded memory unions restored apps with
  loaded apps. Unmount, restart and host shutdown preserve window records and
  claims; explicit lazy quit releases its claim and loaded set while preserving
  records; explicit user close removes the record.
  `ServiceHooks::with_loaded_apps` feeds `Call::LazyStatus`.
- `tinshell_app::detach::spawn_detached` runs external app spawns through
  `systemd-run --user --scope --collect --quiet --slice=app.slice --expand-environment=no --`
  so launched applications start in a transient user scope outside the shell
  unit cgroup and survive a shell restart. It falls back to a direct spawn when
  `systemd-run` cannot be started. Launcher `open`/`spawn`, dock `xdg-open`
  and files default opens use it; launcher desktop entries still dispatch
  through `hyprctl dispatch hl.dsp.exec_cmd` under Hyprland's
  `session-4.scope`.

### Shared UI framework

`crates/tinshell-ui` owns drawing and interaction primitives:

- `UiStyle::from_theme` maps theme values to widget colours, radii and text
  sizes. `style::CardStyle::from_store` parses the shared card colours from an
  app config store for Media and Annotate. `icon` exposes the shared SVG theme
  lookup, prewarm and rendering helpers (`lookup_svg_icon`, `prewarm_svg_icons`,
  `draw_svg_icon`, `draw_svg_bytes`) used by Launcher and Notifications, and
  `image_cache::SurfaceCache` is the bounded LRU decoded-surface cache used by
  Greeter lock wallpapers and Notifications bitmaps. `DOUBLE_CLICK_MS` and
  `PRIMARY_POINTER_BUTTON` are the shared pointer timing constants.
- Input conversions live with the target types: `From<tinshell_window::AxisSource>`
  for `ScrollSource` and `From<tinshell_window::KeyModifiers>` for `Modifiers`.
  `GlyphStyle` and `GlyphRun` drive `Canvas::draw_glyph`, `draw_glyph_boxed`,
  `draw_digits` and `draw_layout_clipped`. `geometry`, `layout::Column` and `layout::Row` place widgets in
  logical pixels. `geometry::input_region` converts rectangles to `RectI`
  input regions, and `Size::content_extent` rounds a content layout `Size`
  into a whole logical-pixel `tinshell_window::ContentExtent`.
- `HitMap` stores ordered interactive regions in topmost-last order, exposes
  `scroll_target` for the topmost scrollable region under the pointer and
  carries a `CursorRole` per region. `UiInput::dispatch` routes pointer hover,
  press, release, click, scroll and key events and drives focus. Touch motion
  never updates pointer hover.
- `text`, `icon`, `button`, `row`, `scroll`, `menu`, `text_input`, `text_buffer`
  and `popup` provide the shared widgets and placement arithmetic.
  `ScrollState` exposes offset clamping, visible row ranges and scrollbar thumb
  geometry. `tinshell_draw::TextStyle` carries a `ligatures` flag that defaults
  off and inserts Pango `FontFeatures` `liga=0,clig=0,dlig=0`, so shared UI
  text and editable fields never ligate; `TextStyle::without_ligatures` /
  `input_text_style` keep fields off even for a prose style, and prose surfaces
  such as the Notes editor body opt in with `TextStyle::with_ligatures`.
- `tinshell_ui::scroll` owns the shared `FlickScroll` kinetic engine and
  `ScrollSource`; the host batches Wayland pointer axis frames into
  `PointerKind::ScrollAxis` for finger and continuous sources while wheel
  frames keep `PointerKind::Axis`. The host maps Wayland axis event times onto
  the runtime clock to preserve protocol spacing across batched frame dispatch,
  emits a stop frame separately from any final motion delta, and keeps the
  axis source sticky through a gesture. Touchpad deltas apply directly while
  fingers are down; `FlickScroll` fits velocity by least squares over a 100 ms
  sample window, caps it at 6 px/ms, discards stale velocity when release
  pauses 40 ms, and continues from that release velocity with GTK exponential
  friction (`dv/dt = -4 v`, tau 250 ms, 0.02 px/ms stop threshold) on frame
  deadlines, with no displacement on the release event. Wheel stays discrete
  raw logical deltas and cancels glides, and press, key, touch-down, leave or
  boundary clamping cancels or stops the coast. Files, notes, launcher,
  notifications centre, portal, dock menus, promptd choices, clipboard picker
  and annotate save-as use the shared engine.
- `tinshell_ui::glow` owns the shared blur and radial glyph glow painters and
  their painted extent and clip padding so glow surfaces expand clips and
  popups without cutting hover glow. `tinshell_ui::loading` owns the shared
  animated `...` loading placeholder, its ping-pong glow phases, frame timing
  and `call_site_size(viewport)` scaling
  (`((min(width, height) * 0.14).round().clamp(24.0, 44.0))`); call sites lay
  it out centred in a viewport and paint it with their own base and glow ink.
  `tinshell_draw::caret` owns the GTK caret pulse alpha, frame deadline and
  opacity-aware caret paint shared by Notes, the Launcher and dock menu inline
  entries.
  The shared confirmation popup uses
  the glass panel fill, promptd-style outset shadows and compact padding with
  content-sized wrapped text and glyph-only glowing cancel and confirm actions.
  `ConfirmPopup`, `FooterFlash` and Promptd dialog bodies normalize messages
  through `footer_flash::house_message` to lowercase first letter and no
  trailing sentence punctuation. It focuses Confirm by default; a held Enter arms the focused action glow
  without committing, and release commits only while that same popup still has
  the press armed. Pointer press, pointer leave, cancel, focus loss and popup
  close clear hover and armed press glow.
- `file_browser` owns the shared file-browser presentation components used
  directly by Files and the portal chooser: card window shadow/outline chrome,
  column header cells with centered titles, hover glow and sort caret,
  column separators, shared column-resize boundaries/widths/hit geometry
  (`ColumnResizeBoundary`, `ColumnResize`, `ColumnWidths`, `column_min_widths`,
  `resolve_column_widths`, `column_separator_hits`) with bounded drag resize
  and persisted widths, row highlight/selection-blue and hover-white text
  glow, places-rail geometry and painting with hit rectangles, rounded action
  buttons and borderless single-line text fields (`draw_text_field`). Files
  keeps its page and text-layout caches around the shared painters; Portal
  uses the same components for its chooser card, header buttons, places rail,
  column headers/separators, row selection glow, status line,
  save-name/path fields and Cancel/Confirm actions so it reads as a sister app
  to Files. Places-rail row hover paints white text and glyph glow with no
  rectangular fill, and an active/current place paints selection-blue ink and
  glow. `text_input::draw_text_input` is the shared single-line input paint
  path (text/placeholder/scroll/selection/caret through `TextCaretSpec`,
  `TextCaretPulse` and `tinshell_draw::caret`) used by Files path edit, inline
  rename and Portal path/save-name fields; carets pulse on the shared GTK
  blink timeline with re-armed deadlines, host fingerprints include caret
  opacity, and TextInput Up/Down move to line start/end with Shift selection.
  Pointer clicks preserve the current horizontal scroll so the clicked glyph
  boundary stays under the pointer after the cursor moves, including padded
  fields, scrolled long values, proportional fonts and scaled surfaces.
  `footer_flash` owns the shared footer error and timed flash state
  (`FooterFlash`, `FooterMessageKind`, `format_status`) and normalizes
  messages to the lowercase no-punctuation house convention; Files and Portal
  render error/warning messages through it instead of validation modals. `tooltip` owns lowercase tooltip wording
  (`tooltip_label`), the 350 ms `TooltipState` delay, placement and paint;
  every app renders tooltips through it. `path_navigator` owns the shared
  breadcrumb path strip used by Files and Portal: root and segment geometry,
  edge overflow indicators, thin overflow scrollbar, hover/drop glow, clipped
  hit boxes and tail box, with `breadcrumb_bases_for_path`, `layout_path_navigator`,
  `draw_path_navigator`, `breadcrumb_hit_boxes`, `breadcrumb_segment_at`,
  `breadcrumb_arrow_at`, `breadcrumb_separator_rect` and
  `BreadcrumbSegment::is_separator`. Separator chevrons paint through the same
  shared strip and glow neutral white on hover with no rectangular fill in
  both Files and Portal. It also owns the shared
  sibling-directory popup for breadcrumb separator arrows: sorted directory
  discovery (`open_breadcrumb_popup`), frosted popup layout and paint with
  active/hover/drop glow and overflow scrollbar (`layout_breadcrumb_popup`,
  `draw_breadcrumb_popup`), hit rows and containment, vertical/horizontal wheel
  and scrollbar drag clamping, `PopupFade` open/close ticks with deadlines, and
  keyboard routing (Escape closes, Up/Down move the hovered row, Enter
  activates). Files and Portal both call these helpers directly. `preview_divider` owns the
  shared pane split geometry, drag arithmetic with snap-shut/reopen threshold,
  cursor hit width and divider paint used by Files and Portal.
  `file_picker_footer` owns the shared clickable bottom-left file-picker footer
  used by Media, Annotate and the chooser status strip: `layout_file_picker_footer`,
  `file_picker_footer_hit` (grab cursor), `file_picker_footer_clicked`,
  `file_picker_footer_label` and `draw_file_picker_footer`.
- `popup_surface` owns frosted popup and menu surfaces: `PopupSurfaceSpec`,
  `FrostedPopup`, `frosted_menu_spec`, `frosted_popup_spec`,
  `frosted_popup_cache_key`, `place_popup_panel`, `paint_frosted_popup`,
  `paint_frosted_menu`, and `PopupFade`/`PopupFadePhase` open-close opacity with
  deterministic deadlines; zero opacity skips painting.
- `card` provides the shared floating card window framework: `CardFrameSpec`,
  `CardFrame` and `CardGeometry` split header, body, status line and action bar;
  header controls, status bar, action bar, key bindings, path bar state and
  `parse_colour` cover the card apps. Glyph buttons measure ink with Pango at
  map time because MDI glyphs overflow the label cell.
- `chrome` owns the shared card window header and status bar primitives used
  directly by Files and Annotate: `HEADER_HEIGHT`/padding/control constants,
  `header_bar`, `layout_header`/`clamp_header_scroll`, `header_control_hit` and
  `header_absorb_hit`, `HeaderButtonState`, `draw_header_hairline`,
  `draw_header_glyph`, `draw_header_button_background` and
  `draw_header_button`; and `STATUS_HEIGHT`/padding/font constants,
  `status_bar_rect`, `layout_status` with optional name and pluggable detail
  spans, `measure_status_text`/`measure_status_text_cached`, `status_name_at`,
  `StatusBarState`, `draw_status_bar`/`draw_status_fallback_line` and
  `status_bar_hit`/`status_name_hit`. Files renders its header and status bar
  through these primitives with unchanged visuals and interactions: pressed
  controls keep the rounded selection fill and hovered controls a white glyph
  glow. Active controls paint the glyph in the selection colour with a matching
  selection-coloured glow and no rectangular background fill, and
  `draw_header_button_flat` paints glyph-only controls that never draw the
  pressed selection fill; Annotate uses it for every tool control so no tool
  paints a rectangular fill in any state (selected, active, pressed, held,
  hover or resting), while Files keeps using `draw_header_button` and keeps
  its pressed fill. Annotate reuses the same 45 px header bar, 32x34 glyph
  controls with 2 px gaps, 14 px bold glyphs, hover glow, active blue
  glyph/glow, flat tool controls, disabled dimming, and the same status bar
  with its own segments.
- `tinshell_draw::TextSpan` and `Canvas::pango_layout_attributed_logical` build one Pango layout from a base `TextStyle` plus byte-range overrides for weight, italic, family, underline, strikethrough, size scale and colour.
- `FocusCycle` and `UiInput::{focus_next, focus_previous}` move focus across
  focusable hit regions. `TextBuffer` owns multi-line editing with selection and
  line navigation; Down on the last line moves the caret to the end of that
  line and Shift extends the selection. `TextBuffer::{select_range,
  move_cursor_to}` select a character range and move with optional selection
  extension, and `word_range_at` returns the word or whitespace run under a
  cursor character index. `TextInput` carries selection, a configurable mask
  character and masked rendering.
- `HeadlessSurface::render` and `render_png` render logical frames at a chosen
  scale to ARGB32 with stable PNG bytes for deterministic renders.
- `tinshell_ui::image::try_paint_rgba_gpu` uploads straight RGBA bytes and
  premultiplies each source pixel in the shader before filtering; the GPU
  pattern-matrix centre uses integer clipped painted extents so fractional
  destination rectangles and clips match Cairo.
- `tinshell_ui::image::paint_image_with_matrix` paints a surface with an
  explicit Cairo pattern matrix through the GPU image path and falls back to
  the same Cairo pattern.

## Commands and IPC

Every app registers commands prefixed with its own name. All in-repo callers,
including scripts, keybinds, desktop actions, promptd clients, unit files and
generated rules, use the CLI below. The router and host tools document their
own syntax:

- `tinshell-route [--map PATH] [--no-start] <app> <command> [args...]`
- `tinshell-host env|start|warm|stop|list|status|namespaces|restart`
- `tinshell-mode [status|shell|island [app...]|toggle]`
- `tinshell-boot boot|fleet`
- `tinshell-rules generate|check`
- `tinshell-palette check|write --pin PATH`
- `tinshell-emoji --source PATH|URL [--annotations PATH|URL] [--check]`

App operations:

| App | Operations |
| --- | --- |
| `annotate` | `ping`, `open [<image-path>]` (an empty path opens an empty editor), `save`, `close`, `reopen-last` (reopens the newest closed editor or opens a blank editor when the stack is empty), `config get\|set\|reload\|all`. |
| `clipboard` | `toggle`, `show`, `hide`, `focus-search`, `history [<limit>]`, `entry <id> [--reveal]`, `clear`, `delete <id>`, `pin <id>`, `unpin <id>`, `debug`, `dump-heap <absolute-path>`, `config get\|set\|reload`. |
| `dock` | `config get\|set\|reload\|update`, `debug geo\|gc\|windows\|toplevels\|state\|redraw\|menu\|wifi\|screengrab\|overflow\|region\|focus`, `menu wifi\|bluetooth\|close\|screengrab-capture\|screengrab-settings`, `screengrab capture still\|video fullscreen\|window\|select`, `tablet get\|set`, `quit`. |
| `files` | `ping`, `open [path]`, `new [path]`, `navigate <path>`, `up`, `back`, `forward`, `reload`, `close`, `toggle-hidden`, `mkdir <name>`, `rename <new-name>`, `trash`, `reveal <path>`, `config get\|set\|reload\|all`. |
| `keyboard` | `toggle`, `show`, `hide`, `ping`, `rebuild`, `status`, `key <key>`, `repeat get`, `layout get\|set\|next`, `show-mode get\|set`, `tablet get\|set`, `debug css\|debug tree`, `config get\|set\|reload\|all`. |
| `launcher` | `toggle`, `show`, `hide`, `emoji`, `emoji-insert <glyph>`, `emoji-debug`, `apps reload`, `debug activate\|entry\|preview\|query <query>|scroll`, `config get\|set\|reload\|all`. |
| `media` | `ping`, `open [path-or-url]`, `new [path-or-url]`, `ring <path-or-dir>`, `append <path-or-url>`, `close`, `toggle`, `pause`, `play`, `seek`, `volume`, `next`, `prev`, `zoom fit`, `playlist`, `play <idx>`, `remove <idx>`, `clear`, `shuffle`, `speed <x>`, `status`, `preview on\|off`, `debug viewer\|debug-unload`, `config get\|set\|reload\|all`. |
| `notes` | `ping`, `fresh`, `new`, `open <name-or-path>`, `close <name-or-path>`, `list`, `session`, `history`, `config get\|set\|reload\|all`. |
| `notifications` | `ping`, `toggle-centre`, `show-centre`, `hide-centre`, `dnd get`, `dnd set on\|off`, `dismiss <id>`, `forget <id>`, `close-all`, `invoke <id> [action]`, `history`, `inhibitor add\|remove`, `debug centre\|debug dump`, `config get\|set\|reload\|all`. |
| `polkit` | `status`, `register`, `unregister`, `debug ping`. |
| `portal` | `ping`. |
| `promptd` | `ping`, `askpass <b64>`, `approve <b64>`, `input <b64>`, `confirm <b64>`, `choice <b64>`, `form <b64>`, `close`, `config get\|set\|reload\|all`. |

Coordinator commands:

| Command | Behaviour |
| --- | --- |
| `lazy status` | List loaded lazy apps in the instance without loading any. |
| `<lazy-app> quit` | Unload a lazy app in a resident host and release its claim; never quit the host. |
| `<instance> quit` | Run teardown and quit the instance. |
| `<instance> debug build` | Report the artifact and source stamp. |
| `<instance> debug frames [seconds] [window-label-prefix]` | Measure one configured window's frame cadence on demand: default 5 s, maximum 60 s, first configured label prefix match, paced repaints at the fastest output refresh, stats reply and one appended TSV row. |

The applets backend serves `applets <domain> <member>` requests and the socket
protocol with the same domain members:

- `battery`: `batteryColour`, `batteryState`, `chargeThresholdStore.*`,
  `pluggedSinceStore.*`.
- `bluetooth`: `bluetoothEnabledStore.*`, `isBluetoothEnabled`,
  `setBluetoothEnabled`, `bluetoothStatus`, `bluetoothRate`,
  `subscribeBluetoothStatus`, `adapterExists`, `listBluetoothDevices`,
  `adapterDiscovering`, `startDiscovery`, `stopDiscovery`, `connectDevice`,
  `disconnectDevice`, `removeDevice`, `pairDevice`, `registerAgent`,
  `unregisterAgent`.
- `brightness`: `brightnessState`, `setScreenBrightness`.
- `cpu`: `cpuUtilization`, `cpuTemperature`, `ramUtilization`.
- `fs`: `readFile`, `listDir`, `readFileAsync`, `writeFileAsync`,
  `readUserFileAsync`, `writeUserFileAsync`.
- `media-window`: `findMediaWindow`.
- `mpris`: `mprisState`, `playPause`, `next`, `previous`.
- `network`: `netState`.
- `power`: `executePowerAction`, `isInhibitActive`, `restoreInhibitState`.
- `power-profile`: `profileStore.*`, `readProfile`, `writeProfile`,
  `onProfileChanged`.
- `power-supply-events`: `onPowerSupplyEvent`.
- `system`: `gpuColour`, `systemUptime`, `systemTick`.
- `tablet`: `onTabletChange`, `startTabletWatchdog`, `setTabletOverride`,
  `tabletInfo`.
- `tlp`: `tlpProfile`, `tlpProfileColour`.
- `volume`: `sinkReady`, `volumeState`, `setVolume`, `setMuted`.
- `wifi`: `wifiStatus`, `activeWifiSsid`, `subscribeWifiStatus`,
  `setWifiEnabled`, `scanWifiNetworks`, `connectWifi`, `rescanWifi`,
  `savedSsidList`, `forgetWifiNetwork`, `disconnectWifi`.
- `workspaces`: `fetchWorkspaceState`, `jumpToWorkspace`,
  `onWorkspaceEvents`.

Arguments travel base64-encoded JSON and replies use the `{ok,value}` or
`{ok:false,error}` envelope.

## Config and state

Config files are JSON objects. Each app carries `config.defaults.json` and
`config.schema.json` in its crate; config loads through the schema-driven store.
The root schema is closed for every user app except annotate and notes, which
are open at the root. Open map groups such as `timing.poll`,
`appearance.thresholds`, `ringColours`, `performanceTempColours` and
`batteryWattColours` keep their shipped child keys and accept arbitrary child
keys. Keys are saved only when already in the file or set during the session;
defaults are not added to a file that lacked them. An invalid reload rejects
the whole reload and leaves the live config untouched.

Notable settings:

- Live user config lives at `~/.config/tinshell/<app>.json` for annotate,
  clipboard, dock, files, keyboard, launcher, media, notes, notifications,
  portal and promptd.
- `promptd` declares no config keys; its closed empty schema rejects every
  write.
- `keyboard.enabled` defaults to false. The keyboard gate starts disabled and
  disabled mode registers only the stub reply and imports no keyboard code.
- Notification popups default to 15 s for normal urgency and 8 s for low
  urgency; critical notifications stay until dismissed. The centre is 500 wide
  with content height between 220 and 600 following content.
- Dock `appearance.ringColours.cpu` holds `low`, `mid` and `high` stops; the
  CPU ring interpolates RGB and alpha continuously from `low` at 0% to `mid`
  at `appearance.thresholds.cpuMid`, then to `high` at `cpuHigh`, holding
  `high` above it. Invalid thresholds fall back to a two-stop `low` to `high`
  gradient. `appearance.ringColours.ram` is a user-configurable `rgb`/`alpha`
  colour (default green `[0.35, 0.85, 0.35]`, alpha 1).
- Greeter live config is `/etc/greetd/tinshell-greeter/config.json`, seeded
  from defaults on first deploy and preserved when present. The dock mirror is
  `/etc/greetd/tinshell-greeter/dock/config.json`.

State rules:

- Every `state.json` is a JSON object with `version: 1` and named keys. Values
  are validated on set and load; invalid values are dropped. Writes are
  synchronous and atomic. A missing or unparseable file loads as empty state.
- `~/.local/state/tinshell/apps/dock/state.json`: `position`
  (`bottom-middle`, `bottom-left`, `bottom-right`, `top-middle`, `top-left`,
  `top-right`, `left-middle`, `left-top`, `left-bottom`, `right-middle`,
  `right-top`, `right-bottom`, default `top-right`) and `overflowMode`
  (`auto`, `show`, `hide`). Legacy `layout.position` migrates here and is
  pruned.
- `~/.local/state/tinshell/apps/keyboard/state.json`: `layout` (`standard` or
  `thumbs`) and `showMode` (`auto`, `show`, `hide`, default `hide`). Legacy
  `layout` and `showMode` config keys migrate here and are pruned.
- `~/.local/state/tinshell/apps/files/state.json`: `showHidden` and a
  validated `windows` `WindowSession` whose records hold `key`, `title`,
  shared geometry/workspace/output and per-window `state` (path, back/forward
  stacks, selected path/row, scroll offset, sort key/direction, column widths,
  preview open/mode/width/full/item and live width/height), plus an active key.
  Legacy `view.showHidden` migrates here; `view.showHidden` and
  `view.iconStyle` are pruned.
- `~/.local/state/tinshell/apps/annotate/state.json`: `colours`, up to six hex
  colours most recent first seeded from `tools.colours`, and a validated
  `windows` `WindowSession` with per-editor `state` (`sourcePath`, `imagePath`,
  `workingPath`, `strokes`, `redoStack`, `mode`, `colour`, `lineWidth`,
  `dirty`, `toolsScroll`, width, height, `titleBase`, plus the unified undo/redo
  history steps). Records whose source, image and working paths are all gone
  are pruned. A `closed` array holds the explicit-close reopen stack, newest
  first, capped at 20 entries of `{key?, state, geometry?}` where `state` is the
  same editor payload and `geometry` carries the shared
  `{x, y, w, h, workspace_id?, workspace_name?, output_name?,
  output_description?}` placement; in-memory documents with no image path are
  never recorded.
- `~/.local/state/tinshell/apps/notes/state.json`: `notes` array of
  `{path, ws, x, y, w, h}` with optional workspace/output identity, `cursor`,
  `selection` endpoints and `scrollOffset`; `closed` array of paths or
  `{path, geometry?: {x, y, w, h}}` whose geometry may also carry `ws`,
  `workspace_name`, `output_name` and `output_description`; `named` path to
  save-target map; `active` active note path.
- `~/.local/state/tinshell/apps/media/state.json`: validated `windows`
  `WindowSession` records holding shared geometry/workspace/output and a media
  payload (mode, path/URL, ring path/index, playlist paths and position,
  volume, muted, speed, zoom, animation frame, saved time position, paused
  state and live width/height).
- `~/.local/state/tinshell/apps/notes/history-<pathKey>.json`: per-note edit
  chain `{v: 1, path, base, steps: [{o, d, i, cb, ca, t}], at, folded, cursor,
  owner: {instance, pid}, updated}`. `pathKey` is a 12-hex FNV-1a digest of the
  note path. Prune to 300 files by mtime; a live owner pid makes the chain
  read-only. Bounds: 400 steps, 256 KiB log, 3000 chars per step and 256 KiB
  note snapshot.
- `~/.local/state/tinshell/apps/portal/state.json`: `columnWidths` with
  optional positive `size` and `modified` widths persisted from chooser column
  separator drags.
- `~/.local/state/tinshell/apps/notifications/state.json`: `dndEnabled`.
  Legacy `dnd.enabled` migrates here and is pruned.
- `~/.local/state/tinshell/apps/emoji/state.json`: glyph to
  `{count, last}`, with `last` in epoch milliseconds.
- `~/.local/state/tinshell/apps/media-preview/state.json`: `enabled` (default
  false), `mode` (`pane` or `full`, default `pane`), `width` at least 200
  (default 260).
- `~/.local/state/tinshell/apps/battery/state.json`: `lowBatteryWarned`.
- `~/.local/state/tinshell/apps/power-profile/state.json`: `autoProfile` and
  `profile` (`performance`, `balanced`, `power-saver`).
- `~/.local/state/tinshell/apps/power/state.json`: `sleepInhibit`.
- `~/.local/state/tinshell/apps/bluetooth/state.json`: `bluetoothEnabled`.
- `/var/lib/tinshell/charge-cap`: JSON `{version: 1, chargeThreshold}`,
  world-readable, written through scoped sudo tee rules.
- `/var/lib/tinshell/plugged-since`: JSON `{version: 1, pluggedSince}` epoch
  seconds, world-readable, written by the session user through sudo tee.
- `$XDG_STATE_HOME/tinshell-v2/switchover/<timestamp>/`: switchover backup with
  `manifest.json` and blobs. Version 2 manifests hold entries, `created_dirs`
  and `mtime_ns`; rollback restores file and symlink metadata and removes empty
  created directories while keeping pre-existing directories and unrelated
  files.

User data:

- `~/.local/share/clipboard/history.jsonl`: one JSON entry per line, newest
  first: `{id, ts, mime: "text"|"image", text?, imagePath?, imageExt?:
  "png"|"gif", hash?}`. `id` is a base-36 timestamp and `hash` is the payload
  MD5. Images live at `img/<id>.png|gif`, 96 px thumbnails at
  `thumbs/<id>.png`, pinned ids in `pinned.json`.
- `~/.local/share/notes/*.md`: default note storage directory from
  `storage.dir`, capped at `storage.maxFiles` by oldest mtime.
  `~/notes/` is the default export directory from `export.defaultDir`, which
  is configurable and accepts tilde or absolute paths.
- `~/.local/share/tinshell/local-index/wordnet-3.0/`: `manifest.json` (format
  `tinshell-local-index`, version 2, entry count, file sizes and sha256, dataset
  descriptor), `keys.idx` and `rows.dat` (little-endian key and row files with
  magic headers and uint32 offset tables).
- `/etc/greetd/tinshell-greeter/last-user`: last submitted username, one line
  with trailing newline, owned by the greeter user;
  `TINSHELL_GREETER_STATE_FILE` overrides the path for tests.
- `/etc/greetd/tinshell-greeter/wallpaper.png`: machine fallback wallpapers
  read by `greeter.lua` and used by preview fixtures. Per-user wallpapers live
  at `/etc/greetd/tinshell-greeter/users/<username>.png` with a sibling
  `<username>.json` carrying `{"fit":"crop|fit|stretch|no"}`; the directory
  is `2775` with group `tinshell-greeter`, and both the greeter and session
  users are in that group. `wallpapers apply`, `next`, `set` and `fit` publish
  the session user's copy atomically, `unset` removes it, and `apply-greeter`
  prefers the user copy before falling back to `wallpaper.png`.
- `/etc/greetd/config.toml`, `/etc/greetd/greeter.lua` and
  `/etc/pam.d/greetd` are always replaced from templates with the superseded
  md5 reported.
- Lazy runtime files live under `$XDG_RUNTIME_DIR/tinshell/`:
  `lazy-loaded.json` for the shell and `lazy-loaded-<instance>.json` for other
  resident instances, each `{loaded: string[], failCounts: Record<string,
  number>}`; `restore-claim-<app>` is an exclusive claim JSON `{instance, pid}`,
  reclaimed when the pid is dead and released on unload.
- `/run/tinshell/applets.sock`: unix socket with typed framing, one request and
  reply per connection, group `tinshell-greeter`, mode 0660. `/run/tinshell` is
  mode 2750 owned by the session user with group `tinshell-greeter`.
- `/tmp/tinshell-crashes.log`: tee target for instance stderr, appended and
  re-emitted to stderr; `TINSHELL_CRASH_LOG` overrides it. A bare development
  run and the greeter are exempt.
- `/tmp/tinshell-route-<first>.lock`: flock file for router cold start, keyed by
  the first app in the request.
- `/tmp/tinshell-<app>-debug.log` for annotate, files, media, notes, polkit and
  portal; dock, notifications, keyboard, clipboard and launcher append to
  `/tmp/tinshell-debug.log`.
- `~/.local/state/tinshell/frame-runs.tsv`: one tab-separated row per
  `debug frames` run under the configured state directory; header `ts_iso
  window seconds frames fps mean_ms p50_ms p95_ms worst_ms missed_60hz
  missed_30hz`. Missing or empty files gain the header on the first append;
  every append replaces the file atomically. Development instances write under
  their isolated state directory.
- `/tmp/greeter-compositor.log`, `/tmp/greeter-awww.log`,
  `~/.local/state/amdgpu-crashes.log` and
  `~/.local/state/amdgpu-devcoredumps/devcoredump-<timestamp>.bin`.
- Unresolved notification entries persist in `gsettings io.astal.notifd` under
  the `notifications` key.

## Host, services and machine integration

Host shapes:

- Shell: one process hosting dock, launcher, notifications, keyboard, clipboard,
  promptd, portal and polkit, plus lazy registrations for notes, files, annotate
  and media.
- Islands: one process per app with its own IPC name and unit, managed by
  `tinshell-mode`.
- Combined: an arbitrary comma-separated app set in one instance with a sorted
  instance name and all namespaces. `--set shell` expands to
  `dock,launcher,notifications,keyboard,clipboard,promptd,portal,polkit`.

Instance rules:

- `tinshell-host start` spawns a transient user unit `tinshell-<name>` with
  `Restart=on-failure`. The unit runs the host with the session environment
  block (`WAYLAND_DISPLAY`, `DISPLAY=:0`, `XDG_CURRENT_DESKTOP=Hyprland`,
  `XDG_SESSION_TYPE=wayland`, `XDG_SESSION_DESKTOP=Hyprland`,
  `DESKTOP_SESSION=/usr/share/wayland-sessions/hyprland.desktop`,
  `MOZ_ENABLE_WAYLAND=1`, `_JAVA_AWT_WM_NONREPARENTING=1`, Mesa EGL vendor,
  AMD Vulkan ICD and `GSK_RENDERER=gl` for the GTK reference path), plus
  `TINSHELL_HOST_SET`, `TINSHELL_HOST_INSTANCE`, `TINSHELL_SHELL` when the set
  has an eager member, `TINSHELL_HOME`, `TINSHELL_CRASH_LOG` and
  `TINSHELL_GPU_IMAGES` when set. Extra argv after the set is forwarded to the
  entry's `main()`.
- Host surfaces derive their buffer scale from the Wayland outputs: a 2x
  output receives `wl_surface.set_buffer_scale(2)` and pixel-doubled shm
  buffers, and a live scale change updates existing windows and rerenders them.
  Each output gets a session-lock card at its own scale; dynamic output hotplug
  adds and removes outputs and lock cards by stable output ids.
- The duplicate host guard refuses any app a live instance already serves with
  exit 2. `--if-absent` turns that refusal into a no-op success. A single-app
  shim is retired when an incoming set is larger.
- `stop` sends instance quit first, then stops the unit and runs
  `reset-failed`.
- The router selects the first live instance hosting the app in map order, then
  any other live instance, then cold-starts the map's first entry serialized by
  flock with a 15 s probe wait. `--no-start` exits 2 on a miss. A reply starting
  with `error:` exits 1; JSON envelopes pass through with exit 0.
- `tinshell-mode shell` reports `shell up` only after the instance answers.
  Status lists every live host and loaded lazy app.
- Host restore connects Wayland and snapshots outputs before mounting or
  restoring windows, sends initial outputs to each new service before
  `restore_session`, and restores persistent apps in fixed order `notes`,
  `files`, `annotate`, `media` for lazy shell and explicit/island sets alike.
  Lazy files restore runs only during the startup restore pass and claim-busy
  retry, never on an on-demand launcher command, so launcher opens land on the
  active workspace. `notes_restore_wanted`, `files_restore_wanted`,
  `annotate_restore_wanted` and `media_restore_wanted` read each app's durable
  restore signal; lazy restore
  claim-busy retries run on a short timer while load failures count toward the
  drop rule.
- `tinshell-boot boot` checks the workspace artifacts and source stamp through
  `scripts/check-builds.sh`. Current artifacts skip the warm build and spawn
  the shell in the foreground immediately; stale or missing artifacts run
  `tinshell-host warm --set shell` first. It then probes the `dock` namespace
  for up to 45 s, waits on a healthy child and propagates its exit code. An
  unhealthy child is killed, the fallback fleet starts in per-app units and the
  command exits 0 so the unit becomes inactive and can be started again.
  `tinshell-boot fleet` waits one probe window before starting missing apps.

Service names:

- Notifications: `org.freedesktop.Notifications`, claimed once in the host that
  mounts notifications, on first use rather than at import. The popup layer
  uses Overlay with `TOP|LEFT|RIGHT` anchors and an explicit computed content
  height, so the compositor accepts the top-anchored layer without a bottom
  anchor. Its `blur_region` is the union of rounded scanline rectangles for the
  visible cards, so the compositor blurs only the rounded popup shapes and not
  the gaps or rectangular corner backing.
- Portal: `org.freedesktop.impl.portal.desktop.tinshell-portal`, claimed before
  window toolkit init; no session-bus activation file is installed for the impl
  name.
- Polkit agent: `/org/freedesktop/PolicyKit1/AuthenticationAgent` on the system
  bus for `org.freedesktop.PolicyKit1.AuthenticationAgent`; helper socket
  `/run/polkit/agent-helper.socket`.
- Media: `org.mpris.MediaPlayer2.player` in the media transport.
- Applets socket: `/run/tinshell/applets.sock`, group `tinshell-greeter`, mode
  0660, directory mode 2750; `AppletsServer` accepts requests on a background
  thread and the dock poll hook serves them on the owning backend thread.
  Group peers read allowed domains, `fs` user files and stores are denied,
  mutators are owner-only except brightness write. The greeter reaches session
  domains through `RemoteDomain`, so lock/preview share the user owner path
  while login reads MPRIS but gets owner-only action denials that surface as
  strip errors. Regression test:
  `tinshell-dock/src/applet_engine.rs::dock_mount_serves_the_session_applets_socket`.

Systemd units and installed files:

- `systemd/tinshell-shell.service` runs `scripts/tinshell-boot boot` with
  explicit `KillMode=control-group` (helper children are reaped on stop while
  launched apps detach into transient user scopes), `Restart=on-failure`,
  `RestartSec=5`, `StartLimitBurst=3`, `StartLimitIntervalSec=60` and
  `OnFailure=tinshell-islands-fallback.service`.
- `systemd/tinshell-warm.service` is a oneshot running
  `scripts/build-all.sh --quiet`. `systemd/tinshell-islands-fallback.service`
  runs `scripts/tinshell-boot fleet`.
- `systemd/tinshell-promptd.service`, `tinshell-portal.service` and
  `tinshell-polkit.service` are development units starting through
  `scripts/tinshell-host start --set <app> --foreground`; portal adds
  `--if-absent`. Only shell and warm are enabled in production.
- `systemd/tmpfiles.d/tinshell-applets.conf` creates `/run/tinshell` with mode
  2750.
- `systemd/pacman.d/` holds the Hyprland session-log redirect script and pacman
  hook. The hook rewrites the Hyprland wayland-session Exec line to write the
  compositor log to `${XDG_RUNTIME_DIR:-/tmp}/hyprland-session.log` and
  re-applies after a hyprland package update.
- `systemd/boot/` holds the dracut module, splash units and conf drop-ins for
  the C boot splash.
- `desktop/` holds four desktop entry templates and
  `tinshell-portal.portal`. Entries substitute `__TREE__` and `__HOME__` at
  install time and keep their ids, names and mime types: markdown only for
  notes, directory only for files, no mime type for annotate, concrete media
  types for media.
- `~/.local/bin` links `tinshell-mode`, `tinshell-host`, `tinshell-route`,
  `tinshell-boot`, `tinshell-restart-shell`, `tinshell-rebuild-restart`,
  `tinshell-ensure-screengrab`, `tinshell-notify-failed`, `tinshell-perf` and
  the promptd wrappers `prompt`, `zenity`, `pinentry-promptd`,
  `ssh-askpass-promptd`, `sudo-approve-askpass` and
  `sudo-approve-password-cat`.
- Root machine configuration: `input` group membership, `asus_nb_wmi`
  `tablet_mode_sw=2`, charge-threshold udev rule, `/var/lib/tinshell/charge-cap`,
  `/var/lib/tinshell/plugged-since` and scoped sudo rules.

Script layout:

| Path | Role |
| --- | --- |
| `scripts/tinshell-route`, `tinshell-host`, `tinshell-mode`, `tinshell-boot` | Launchers selecting a compiled binary from `TINSHELL_BIN_DIR`, `target/release` or `target/debug`; exit 127 when missing. |
| `scripts/route-map.conf` | App to instance map with shell first and island fallback; `applets` stays unlisted and is live-scan only. |
| `scripts/ensure-*.sh`, `notify-failed.sh`, `restart-shell.sh`, `rebuild-shell.sh` | Keybind and desktop handlers; `rebuild-shell.sh` runs `build-all.sh --quiet` then `restart-shell.sh`. |
| `scripts/tinshell-perf` | Python 3 memory probe and live scan. `probe` appends one 32-column TSV row to `$XDG_STATE_HOME/tinshell/shell-mem.tsv` under the `SHELL_MEM_PROBE_*` env contract; `scan [seconds] [--out PATH]` renders the live dashboard/HTML report under `$XDG_STATE_HOME/tinshell/perf-scans/`. `--headless` or `--format json` emits one compact final summary JSON line of scan aggregates, and `--samples` adds the per-second NDJSON sample objects before that summary. `--no-html` skips the report, `--unit NAME` targets another systemd user unit, and `--latency` adds route ping and per-app `ipc_ping_ms` timings for dock, promptd, notifications and clipboard plus summary latency aggregates. Scan samples carry `anon_mib`/`file_mib`/`kernel_mib`/`slab_mib` from cgroup `memory.stat` of the cgroup containing the sampled pid, cumulative context switches with `*_delta` interval increments, and cumulative `run_delay_ms` from schedstat field 2 with `run_delay_ms_delta`. Process RSS comes from `/proc/<pid>/status` `VmRSS`; cgroup `memory.current` counts pages charged to the unit and can sit below process RSS when shared libraries or page cache are charged to another cgroup. |
| `scripts/clients/` | Promptd client library and the six installed wrappers. Requests use separate tokens `promptd <command> <base64>`. |
| `scripts/hypr-rules.json`, `gen-hypr-rules.py`, `gen-hypr-rules.sh`, `check-hypr-rules.sh` | Hyprland rule and bind data, renderer and stale check. |
| `scripts/lib/deploy-config.sh`, `lib/common.sh`, `lib/install.sh`, `lib/tinshell-bin.sh`, `lib/palette_pin_check.py` | Template rendering, binary lookup, install helpers and deploy rules. |
| `scripts/install-user.sh`, `install-root.sh`, `install-greeter.sh`, `install-boot-splash.sh`, `install-packages.sh` | Idempotent install steps invoked in order by `setup.sh`; root and greeter install preflight stamps, PAM and boot prerequisites before writing. |
| `scripts/switchover.sh`, `snapshot.py` | Reversible installed-file switchover. `plan` lists targets, `apply` preflights root install then snapshots and installs, `rollback` restores files, symlinks, modes, mtimes and created-directory state from the manifest. |
| `scripts/dev-env.sh` | Runs a command with `TINSHELL_DEV=1`, isolated XDG directories, distinct instance name, isolated crash and debug logs, and the tree route map. |
| `scripts/build-all.sh`, `build_stamp.py`, `check-builds.sh`, `check-scripts.sh`, `check-paths.py` | Build, source stamp, binary and path gates. |
| `scripts/palette/pin.json`, `check-palette.sh`, `check-emoji.sh`, `check-boot-splash.sh` | Pinned palette inputs and external-data gates. |
| `scripts/boot-splash/` | C boot splash source and `tinshell-boot-refresh` build step. |
| `scripts/greeter/templates/` | Greetd config, greeter compositor config, handoff script, PAM stack and lock launcher. |
| `scripts/tests/run.sh`, `test_scripts.sh`, `test_rules.py`, `test_tools.py`, `test_perf.py` | Static, dry-run and unit checks. |

Hyprland fragments:

`scripts/gen-hypr-rules.py` renders one fragment per owner from
`scripts/hypr-rules.json`. Names use fixed three-digit prefixes so byte order
matches numeric override order: `00-placeholder.lua`, `005-shell.lua`,
`010-dock.lua`, `020-launcher.lua`, `030-notifications.lua`,
`040-keyboard.lua`, `050-clipboard.lua`, `060-promptd.lua`, `070-session.lua`,
`080-notes.lua`, `090-files.lua`, `100-media.lua`, `110-portal.lua` and
`120-annotate.lua`. Bind commands resolve under `$HOME/.local/bin`, derived at
compositor load from `$HOME`. A duplicate key after modifier normalization is a
hard failure. Pinned map sizes read `$HOME/.config/tinshell/<app>.json` and fall
back to the crate defaults. Writes use a temporary file in the target
directory, fsync and rename; stale `.lua` files are removed. `--check` checks
determinism, duplicate keys, write and read-back in a temporary directory, and
the target directory when it exists.

Current binds:

| Key | Fires |
| --- | --- |
| `SUPER + Space` | `tinshell-route launcher toggle` |
| `SUPER + period` | `tinshell-route launcher emoji` |
| `SUPER + TAB` | `tinshell-route notifications toggle-centre` |
| `SUPER + SHIFT + V` | `tinshell-route clipboard toggle` |
| `SUPER + N` | `tinshell-route notes fresh` |
| `SUPER + SHIFT + N` | `tinshell-route notes new` |
| `Print` | `tinshell-ensure-screengrab` |
| `SUPER + 0` / `SUPER + MINUS` | focus workspace 10 / 11 |
| `SUPER + SHIFT + 0` / `SUPER + SHIFT + MINUS` | move the window to workspace 10 / 11 |
| `SUPER + B` | `tinshell-restart-shell` |
| `SUPER + SHIFT + B` | `tinshell-rebuild-restart` |

Palette, emoji and boot splash:

- `scripts/palette/pin.json` pins the renderer package, palette repository,
  revision and digest. `scripts/check-palette.sh` validates the pin, runs
  `tinshell-palette` and preserves exit codes 0, 1 and 2.
  `tinshell-palette write` writes `theme.css`, `tokens.rs` and both carrier
  records under `crates/tinshell-cli/assets/palette/` or
  `TINSHELL_PALETTE_CARRIER_DIR`.
- `scripts/check-emoji.sh` validates inputs, runs `tinshell-emoji` and preserves
  exit codes 0, 1 and 2.
- `scripts/boot-splash/tinshell-splash.c` and
  `scripts/boot-splash/tinshell-boot-refresh` are the C boot splash and refresh
  step. The refresh paints mark, frame, field and bullet to raw RGBA at panel
  size, compiles the static C program with the timing and position values in
  `config.defaults.json`, and rebuilds initramfs, unified kernel image and GRUB
  menu.
- A fresh machine must provide these boot splash inputs:
  `/usr/local/src/tinshell-splash/mark.svg`,
  `/efi/grub/bgrt-splash.bmp`, `/boot/grub/themes/house/theme.txt`, the
  invoking user's colourway palette configuration and
  `/run/systemd/ask-password` at boot. Build-time config inputs live at
  `/usr/local/src/tinshell-splash/config.defaults.json` and
  `config.schema.json`; their source copies are
  `crates/tinshell-greeter/boot-config.defaults.json` and
  `crates/tinshell-greeter/boot-config.schema.json`. Building boot images also
  needs `gcc`, `rsvg-convert`, `magick`, `grub-mkfont`, `dracut-rebuild`,
  `uki-rebuild` and `grub-mkconfig`. `scripts/check-boot-splash.sh` reports every
  missing prerequisite and `--installed` also checks installed files;
  `install-boot-splash.sh` refuses to install when a prerequisite is missing.

Install, deploy and switchover rules:

- `scripts/lib/deploy-config.sh` implements three rules. `deploy_seed_config`
  installs an absent file, preserves a differing file and replaces it only with
  `TINSHELL_DEPLOY_FORCE=1`. `deploy_payload_config` always replaces and
  reports the superseded md5. `deploy_config_line` appends one line when its
  marker is absent, validates the merged file and reports `created`,
  `appended`, `already-set` or `failed` in `TINSHELL_DEPLOY_OUTCOME`.
- `install-greeter.sh` verifies the compiled greeter binary and workspace stamp
  before touching `/etc/greetd`, and exits 3 when they do not match. It seeds
  `tinshell-greeter/config.json`, mirrors the live dock config, replaces
  `config.toml`, `greeter.lua`, `greeter-handoff.sh`, the rendered
  `tinshell-lock.sh` and `/etc/pam.d/greetd`. On a live host it also creates
  `/etc/greetd/tinshell-greeter/users` with mode `2775` and group
  `tinshell-greeter`. `/etc/pam.d/greetd` keeps its stack including
  `pam_gnome_keyring`. `--preflight` runs the same checks and exits before any
  write; `--dry-run` reports missing prerequisites without writing.
- `install-root.sh` preflights before any root write: the greeter binary and
  workspace stamp must match (exit 3) and `/etc/pam.d/astal-auth` must exist
  (exit 1); boot splash prerequisites are checked when boot is enabled. It
  adds both `greeter` and the session user to the `tinshell-greeter` group.
  `--dry-run` reports a missing prerequisite and exits 0 without writing.
- `setup.sh` runs package checks, `scripts/build-all.sh`, `install-user.sh`,
  `loginctl enable-linger`, `sudo env TINSHELL_SESSION_USER=...
  TINSHELL_SESSION_HOME=... scripts/install-root.sh`, and starts
  `tinshell-shell.service`. `--dry-run` prints each operation and writes
  nothing.
- `switchover.sh` preflights root install after the optional build and before
  creating a snapshot or writing user files, so a refusal exits non-zero with
  no backup, home or sysroot writes. It snapshots installed user paths, and
  root paths when `--user-only` is absent, before installing. `--user-only`
  runs as the session user and `--root-only` runs as root; full apply without
  `TINSHELL_SYSROOT` refuses before writes so user files are never installed as
  root and root install never starts unprivileged. `--no-boot` forwards to
  `install-root.sh` and omits boot splash target paths from the snapshot.
  Backups live under `$XDG_STATE_HOME/tinshell-v2/switchover/<timestamp>` with
  `manifest.json` and file blobs. Version 2 manifests record entries,
  `created_dirs` (parent directories absent at snapshot time) and `mtime_ns`
  for files and symlinks; version 1 manifests remain accepted. Restore verifies
  every blob digest, restores file content, mode and mtime and symlink target
  and mtime, and removes empty created directories deepest-first while keeping
  pre-existing directories, non-empty created directories and unrelated files.
  `--dry-run` writes nothing.
- `TINSHELL_SYSROOT` prefixes machine paths in root install checks; it is for
  staging only.

## Behaviour contracts and edge cases

Config and state:

- Legacy keys migrate where listed above and are pruned so reload succeeds.
  Unknown paths in a closed schema answer an unknown path error and change
  nothing.
- Saves write only keys already in the file plus keys set in the session; no
  defaults are added to a file that lacked them.

Lazy apps:

- Lazy apps load on the first request naming them and unload after their last
  window closes. The default unload grace is 60 s; values above uint32 clamp,
  and zero or non-finite means never unload. The in-flight unload promise lives
  outside state so repeated ensure-loaded calls do not recurse.
- The loaded set is remembered per owner. A durable restore signal reads global
  state (the notes session file names the same windows to every instance), so
  every restore candidate takes an exclusive claim. A claim whose pid is dead is
  reclaimed; a genuine unload releases it; a failed load keeps none. Two
  consecutive load failures drop the app from restore for that boot. A resident
  island skips the durable signal when its own memory file exists.
- CSS providers are applied once per lazy app and never removed while the
  process lives.

Host and boot:

- The unhealthy boot path kills the child, engages the fallback fleet and exits
  0. When universal warm fails, the fleet starts per-app artifacts; a healthy
  boot spawns one universal host.
- `tinshell-host restart` holds a runtime lock so overlapping invocations skip
  an in-flight restart, clears the target unit's failed state with
  `systemctl --user reset-failed` before restarting so repeated presses do not
  exhaust the shell start limit, and targets the production shell when no live
  instance answers. An explicit shell restart writes a ten-second
  `restart-skip-warm` runtime marker and waits for boot to consume it;
  `tinshell-boot` consumes that marker once so the single explicit restart
  skips the artifact check and warm, while normal boot, login and crash
  recovery still check stale stamps.
- Crash log tee applies to foreground and transient unit spawns; a bare
  development run and the greeter are exempt.
- External applications launched by the launcher (`Open`, `Spawn`, bang
  commands), dock (`xdg-open`) or files (default open) run in a transient user
  scope under `app.slice`, outside `tinshell-shell.service`; a shell restart
  leaves them and their early Electron/Chromium GPU and zygote children alive.
  Electron moves only its main PID into `app-<id>-<pid>.scope`, so child
  processes inherit the caller's cgroup and must be detached by the
  launcher.
- `<instance> debug frames [seconds] [window-label-prefix]` measures one
  configured window without blocking the host loop: duration defaults to 5 s
  and caps at 60 s, invalid or non-positive durations answer the usage error,
  and an unmatched prefix answers no mapped window. The host forces repaints
  at the fastest output refresh only while a run is active and records each
  presented frame timestamp. The reply reports window, frames, elapsed time,
  fps, mean, p50, p95, worst and best interval milliseconds, missed 60 Hz and
  30 Hz deadlines (strictly past 1.5 times the period), and a stall past
  1.5 s ends the run early. Rows append atomically under the configured state
  directory. `tinshell-ipc` selects request timeouts by command: interactive
  promptd commands `askpass`, `approve`, `input`, `confirm`, `choice` and `form`
  wait for a reply or host disconnect with no read cap, `debug frames` gets
  75 s for the 60 s cap, and ordinary requests keep 30 s. Socket writes stay
  bounded. Host socket threads apply the same reply-wait selection to deferred
  replies, so interactive promptd replies are not cut off. Idle redraw gating
  and idle CPU stay unchanged after the run.
- Service poll hooks and the host service box request an immediate eventfd wake
  when a domain watcher or worker queues events, and a readable D-Bus socket
  wakes the loop through its `RuntimeFdWatch` source. The host loop blocks until
  the earliest real deadline or wake event. Idle clipboard, keyboard,
  notifications and portal services carry no periodic poll deadline; clipboard
  watcher lines, keyboard tablet lines and notification or portal D-Bus calls
  wake them on arrival. The dock clock deadline provides a 1 Hz surface floor
  while no frame animation is active, and complex overflow animations keep their
  own active deadlines.
- Router: `error:` reply exits 1, JSON envelope exits 0, `--no-start` miss exits
  2, and an unknown app with no map entry exits 1 without spawning.

Clipboard:

- `clipboard history` never contains payload text; `entry <id> --reveal`
  returns one entry only; unknown flags and `history --reveal` are refused.
  Exact content hash match promotes the existing row and drops the new blob
  without trimming or normalization. A capture within 500 ms of the previous
  selection is dropped. Capture probes `wl-paste` with timeout, chooses flavour
  order GIF before PNG, and stores images and 96 px thumbnails. Thumbnails
  downsample through the Cairo good filter on premultiplied ARGB32 preserving
  transparent areas; a `thumbs/.version` marker (version 2) invalidates older
  thumbnails and regenerates them from stored blobs on mount. Picker
  `draw_thumbnail` clips the pattern paint to the fitted aspect rectangle after
  scaling, so letterboxed rows and columns show the row backdrop instead of
  padded edge pixels, and transparent thumbnail areas show the row background. Development
  deployments disable live capture and selection writes before any tool
  spawn. Watcher lines wake the host through the wake notifier; idle capture
  keeps a 2 s store revalidation deadline and a 1 s watcher respawn deadline.
  The poll hook serves parsed history from cache and refreshes the history file
  only on capture or store change; backfill and GIF thumbnail work runs on
  bounded intervals, not every host wake.
- At startup the clipboard app re-claims the newest history entry as the active
  selection, text through `wl-copy` or image bytes from its stored blob, and
  records the claim fingerprint so the watcher ignores the echo; history and
  pins are left unchanged. Restore, orphan image GC and thumbnail backfill read
  row metadata scanned incrementally from the JSONL without loading text
  payloads; only the newest text row up to 8 MiB is read for `wl-copy`, and
  larger newest rows are skipped with the file unchanged. An append whose dedup,
  pin and trim result matches stored history skips the rewrite, and history
  rewrites stream rows to the temporary file before renaming. Development
  deployments skip the restore and run no `wl-copy`. Clipboard picker layout
  consumes `OutputEvent` logical output dimensions (mode or physical divided by
  scale) for monitor width and max height, replacing the 1280x800 fallback
  defaults. An empty filtered result list reserves no rows viewport height so
  the search-only card keeps `CARD_PADDING` above and below the search entry.
  The picker listing uses the shared
  thin-strip `Scrollbar` with
  interactive thumb drags and track clicks clamped above row hit regions;
  hover and scroll wake its fade deadlines, touchpad flick glides rows and
  wheel stays discrete. File-list selections are probed before plain text,
  stored as `files` history rows carrying canonical `text/uri-list` payloads,
  re-claimed as file offers, restored at startup, and republished by picker
  activation; text and image capture and restore behaviour is unchanged.

Notifications:

- Normal popups expire at `popup.timeout`, low at `popup.timeoutLow`, critical
  never expires. DND allows critical through; an open centre suppresses all
  popups. Client timeouts are ignored. Notification action handlers run in
  process. Adding a notification updates only the new row and keeps other cards
  and textures stable. Unresolved entries persist and re-seed at shell start.
- The popup layer uses Overlay with `TOP|LEFT|RIGHT` anchors and an explicit
  computed content height. Live popup cards stack by rendered layout height
  rather than fixed per-kind heights, so wrapped or short bodies settle at
  their painted extent. Live popup cards measure: header at
  `card+24`, body offset `+93` with a thumbnail or `+60` for text, close at
  `width - 28`, wrapped Pango body height, action rows of up to seven columns at
  39 px height with 4/8 px flow padding, and card height from rendered rows.
  Header icons resolve `app_icon` then `desktop_entry` as files or theme icons,
  with the missing-image fallback for unresolved names and the generic
  executable fallback with no name; symbolic fallback renders in `#bebebe` and
  raster icons clip to a circle. Centre group headers resolve the
  representative entry's `app_icon` then `desktop_entry` through the same
  header-icon helper as cards, with `image-missing` for unresolved names and
  the generic executable fallback when both are empty.
  Non-blocking session-bus reads buffer partial messages across polls, the
  claimed bus socket wakes the host when readable, and method replies set the
  destination header. Popup enter and exit transitions
  and exit collapse advance on frame deadlines, and the app exposes its next
  deadline to the host loop. The centre window size comes from the last sync,
  rendered centre frames are cached by visual state so repeated hover motion
  reuses pixels, and cards outside the list viewport are skipped. Icon-theme
  lookups index each theme once and cache results and GTK icon resources, with
  the theme index prewarmed after mount. Popup body images and raster header
  icons decode through a per-thread bounded LRU cache keyed by path, cap
  dimensions, file length and modification time, so repeated paint frames reuse
  the decoded surface. Exiting popup cards shrink their slots while remaining
  cards reflow to the top; the popup layer height, input region and rounded
  blur region follow the current frame content, so a collapsing card never
  holds full-layer space or blurs vacated pixels. Collapsed centre groups keep
  their mapped height only while their children are unchanged; a child add,
  remove or content change clears retained height so the centre resizes
  immediately to current content.

Promptd:

- Wrong password keeps the window open with a red mask; three attempts close it
  with `auth-failed` and the attempt count. Validation uses libpam on the
  `astal-auth` service with authenticate-only flow (`pam_authenticate`, no
  account stage), matching the auth-only stack; greetd login keeps its account
  stage and the lock screen skips it for `astal-auth`. The 8 s validation
  timeout stays, a result arriving at the deadline wins, and a late result from
  a timed-out attempt is discarded after retry. A successful validation locks
  the window with a spinner and resets state on next placement.
- Dialog layout and rendered frames are cached by geometry and visual
  fingerprint. Deadlines request a redraw only while a visible dialog's visual
  state differs from the last render, not on 16 ms worker polls. Window event
  timestamps extrapolate from the last service tick. The validation spinner
  rotates on frame deadlines.
- Caller-provided `cacheValid` chooses cache mode; absent value uses local
  `sudo -n -v`. Cache mode hides password and commits directly. The final cache
  re-check locks the dialog and blocks Escape. Caller-provided approve payload
  `error` renders as visible error text and clears between dialogs. Cancel
  returns `error: cancelled` or the approve cancel object. The password file is
  mode 0600 with trailing newline. Only text mode seeds a path-shaped
  placeholder as entry text; masked and number modes never seed. Dialog body
  descriptions normalize through `footer_flash::house_message` to lowercase
  first letter with no trailing sentence punctuation.
- Entry and form field text paint uses the shared `TextInput` scroll offset
  and visible text, so a pointer click holds the horizontal scroll and keeps
  the clicked glyph boundary under the pointer through padding, proportional
  text and 1x/2x scale.
- Dialog layout renders its natural padded outer card in logical pixels with
  uniform content scale: content rects translate by card padding, window specs
  and 1x/2x surfaces share that natural extent with no anisotropic squeezing,
  and choice lists use shared touchpad flick with discrete wheel and press and
  key cancellation.

Polkit:

- Register and unregister on the system bus. The subject kind is `unix-session`
  from both `polkit status` and `polkit register`. The registered session is the
  active graphical session from `loginctl show-user` fallback, never the first
  `list-sessions` row. The `BeginAuthentication` reply is held until the PAM
  outcome; cancel or failure answers once with the matching polkit error. One
  authentication runs at a time and no password is logged. Masked ask dialogs
  suppress the placeholder hint while masked approvals keep it.

Portal:

- Own the impl name and `OpenFile`, `SaveFile` and `SaveFiles` with deferred
  inline replies. Reply exactly once per request; `Close()` answers cancelled;
  `SaveFiles` checks collisions before replying. Variant-wrapped options unpack
  deeply, preserving suggested name, folder, filters, directory, multiple and
  modal flags. Shared card listing, places rail, preview pane, multi-select,
  save-name and overwrite guards apply. The chooser renders as a Files sister
  app through `tinshell_ui::file_browser`, `tinshell_ui::chrome`,
  `tinshell_ui::path_navigator`, `tinshell_ui::preview_divider` and
  `tinshell_ui::tooltip`: shared 45 px rounded card header with glowing glyph
  controls and preview toggle, shared breadcrumb path navigator, shared 30 px
  centred column headers with sort caret, shared places rail with glow hover
  and no rectangular fill where the active/current place paints selection-blue
  glyph/text with blue glow, Files-style selected/hover row text glow instead
  of rectangular selection fills, shared status-bar typography in the thin
  footer strip with glyph-only cancel/accept actions, shared text input fields
  and lowercase tooltips. Portal uses the shared breadcrumb segment/arrow
  lookup and hover state for its separator chevrons with no local path paint.
  Validation warnings and errors (no file selected, missing
  name, slash in name, directory errors) render in the footer status strip
  through the shared `FooterFlash` instead of opening a modal, always lowercase
  and without trailing punctuation; the only remaining chooser modal is the
  overwrite confirmation, rendered with the shared `ConfirmPopup` frosted glass
  panel, fade and glyph-only actions, and it closes when its target disappears
  (polled on a 100 ms modal deadline), the chooser navigates, the window
  closes, or a portal `Request.Close` arrives. `FileChooserPrompt::cancel`
  sends portal `Request.Close` for the open request before returning, so
  closing a Media or Annotate window tears down its portal chooser and modal.
  Duplicate portal chooser requests focus and raise the existing chooser
  window rather than opening another, matching any active request for the
  same app and parent; `FileChooserPrompt::focus_existing`,
  `focus_existing_in_class` and `focus_existing_file_chooser` expose the same
  focus path for trigger clients, dispatching Hyprland Lua focus
  (`hl.dsp.focus`) and switching workspace only when the chooser sits on
  another workspace. Files path edit and inline rename, Portal path/save-name
  fields and dock menu entries paint their caret through the shared
  text-input/caret components, including the borderless path editor. The
  SaveFile/SaveFiles name field is the shared borderless text input; clicks in
  the long Save As name hold the observed horizontal scroll so the caret lands
  under the clicked glyph. `name_entry_text_style` is the single measured and
  painted style for the Save As field (same `DEFAULT_FONT_SIZE`/`FONT_FAMILY`)
  so glyph, caret, click-index and drag-selection metrics match at 1x and 2x. Quick
  access places start with the real home directory basename (for example
  `tinoy`) followed by actual directory names in lowercase, and an
  active/current place paints blue ink/glow with no rectangular fill. Portal
  column separators use the shared Files resize component with ew-resize
  cursor, bounded minimum widths and persisted `columnWidths` in portal state.
- Chooser pointer input routes hover, row and place selection, double-click
  accept, navigation, path edit, name focus, modal buttons, listing scroll,
  preview divider drag, filter dropdown open and option select, and the
  preview-pane open button through `WindowApplication` and the host bridge.
  External shared preview store writes mark open chooser windows dirty through
  a per-window preview revision folded into the host fingerprint, wake the host
  through a preview-store listener, and the chooser syncs preview settings
  before render. The portal D-Bus socket wakes the host when readable. The
  preview stores the decoded `Rc<ImageSurface>` with its path, length and
  modification time identity, so
  rendering reuses it without a per-selection PNG encode or per-frame decode.
  Chooser windows adopt compositor Configure width and height in place for
  layout, rendering, pointer hit testing and cursor roles while the pinned map
  spec keeps defaultWidth and defaultHeight; the preview divider requests
  ew-resize while hovered or dragging. The chooser has no bottom action bar:
  its thin 26 px footer status strip carries path/count/free-space text and
  glyph-only x/checkmark cancel/accept actions at the right (accept is the
  selection-colour active glyph). The preview toggle sits in the shared
  header trailing controls, the breadcrumb strip uses the shared Files path
  navigator with scroll, tail-to-edit and shared hit boxes, the preview divider
  uses the shared Files divider width and held fold/reopen drag, and the places
  rail uses shared glow hover with no rectangular fill. Breadcrumb separator
  chevrons open the shared sibling-directory popup with Files parity: row hover
  glow, shared frosted surface and fade, wheel/horizontal scrollbar scrolling,
  selection navigation, and closing on click, Escape, outside press, chevron
  toggle/switch or navigation. Header, places and footer actions show lowercase
  tooltips through shared `tinshell_ui::tooltip` state. The SaveFile/SaveFiles
  name input opens focused and selected, allocates 336 px (double the earlier
  168 px slot) bottom-right to the left of the x/checkmark footer actions, and
  owns Up/Down/Left/Right/Home/End input while focused instead of moving the
  embedded listing selection; Enter still confirms and Tab stays consumed.

Launcher:

- Query sources are apps, path, URL, time, units, calculator, bangs and emoji,
  with about 60 bangs. Pending async work is cancelled before early returns;
  debounce reads the current query when it fires.
- Query history is persisted newest first, capped at 20 entries, deduplicated
  and recent-query rows suppress entries echoing
  the current query. A history query that resolves to an app renders that
  app's normal row (icon, display name, launch action) and is dropped when the
  app result is already present; non-app history rows commit directly on Enter
  when re-evaluation has a settled executable result, and Right on a selected
  recent row fills its query into the entry without
  executing it. An empty query shows the five most recent lookups from the
  history source instead of an empty card. Recent rows, app-resolved or not,
  sort together by persisted store recency rank so launching an app moves it to
  the top. Lookups are recorded when an
  executable result is committed by Enter or activation; without Enter only
  calculator, unit and currency conversions and the approved pure lookup bangs
  (`!q`, `!def`, `!tr`, `!port`, `!epoch`, `!cron`, `!jwt`, `!rgb`, `!b64`,
  `!b64d`, `!enc`, `!dec`, `!json`, `!sha`, `!md5`, `!uuid`, `!wc`, `!cc`)
  auto-save, while searches, openers, actions, `!py`, apps, paths and URLs wait
  for Enter. A settling conversion or lookup commits after `calc.debounceMs`
  or when async work merges as one provisional recent that the next settled
  query in the same edit chain replaces; typed intermediate states never enter
  history. Recent rows whose evaluation has no settled executable result
  (Preview conversion, plain lookup, pending calculator) fill their query into
  the entry and re-evaluate it on Enter instead of no-op, keeping the launcher
  open; fresh typed non-executable rows (empty, Preview, Refuse, SetQuery)
  remain complete Enter no-ops with entry, results, selection and history
  unchanged. Calculator, currency, unit, time and shape conversion rows carry
  display-only `RowAction::Preview`: Enter and activation leave the card,
  entry, results, selection and history unchanged, while conversion rows still
  auto-save history after settle when eligible. App launches, URL/path opens
  and bang/lookup `Copy` result rows execute and hide.
- Debounced python, calculator and bang preview work runs on a worker thread
  and wakes the host loop through the runtime wake handle when finished.
  Dropping a job cancels its token between requests, stale sequences are
  discarded before merge, and a worker failure or panic clears the busy state
  without blocking redraw or input. `launcher debug query` is deferred until
  its background result merges, and an open launcher or cancelled debug query
  replies with an error instead of hanging.
- Insertion tries copy first; an uncertain target check keeps synthetic
  keystrokes off; missing `wtype` and `ydotool` degrades to copy only; terminal
  paste uses Ctrl+Shift+V. Calc answer rules drop echoed and decomposed results.
  Emoji recents and ranking use the persisted recency store. Card height easing,
  wheel scroll easing and the busy spinner advance on frame deadlines. Emoji
  grid layout and painting use `grid.visibleRows` without a five-row cap, and
  live emoji glyphs cap at the full-row size for the configured columns so fewer
  recents, first-row and selected cells never enlarge the colour bitmap strike;
  the legacy `v1_reference_glyphs` path keeps the uncapped glyph strike for comparison tests.
- Launcher card height and internal layout derive from current content at the
  configured card width, capped by `listHeight` and `grid.visibleRows`, not
  from the allocated surface height. Results, pending glyph, config and width
  changes retarget the height animation; `window_content_extent` reports the
  current animated height axis while the binding keeps pinned width, and
  `window_content_generation` invalidates frames when visible content changes
  without changing the extent. Rendering at a stale larger allocation paints
  only the content card, leaving no stale panel space.
- Path rows keep the default-handler `Open — <path>` row first. File
  suggestions offer only apps compatible with the file kind: `tinshell notes`
  for markdown and plain-text notes, `tinshell annotate` for editable images,
  `tinshell media` for image, audio and video files, and `tinshell files` for
  directories. The default handler's own suggestion row is omitted, and apps
  whose declared MIME types do not match the content are not suggested. HTML
  files therefore show only the default browser row.

Notes, files, annotate and media:

- Notes: close path flushes and latches before destroy; a closed window leaves
  the registry and cannot become a zombie. Note title at map time is the
  basename; the restore rule is registered before map and session poll does not
  sample before restore applies. Window configure dimensions update per-window
  pointer, menu and render geometry so the card background and rounded rect
  fill the live window size across resizes. Note clicks map through freshly
  built wrapped layout and clamped scroll, include Pango's trailing edge so
  clicking past the last glyph places the caret at end-of-text, and a second
  primary click within 400 ms selects the word under the pointer. Typing,
  navigation, paste, undo/redo and context edits autoscroll the least amount
  that keeps the caret inside the viewport; unfocused notes draw no caret. The
  note wheel uses the raw surface-local logical delta with no multiplier.
  The text viewport keeps symmetric padding on all four sides and centres the
  retractable thin scrollbar strip inside the right padding gutter without
  overlapping the text edge or changing wrapping. Window movement stays with
  the compositor move binding. Pointer cursor shows the finger pointer
  (`CursorRole::Pointer`) only over checkbox and link interiors; edges that
  place a caret or reveal raw markdown keep the text cursor. Host key repeat
  allows Return and KP Enter while keeping Escape and Tab excluded; holding
  Enter repeats the smart Enter edit once per repeat event, and
  Ctrl/Alt/Super shortcuts remain suppressed. Fresh notes pick
  unique timestamped paths
  against open and on-disk notes so repeated `notes fresh` opens new windows
  immediately alongside existing notes. Up/Down move one wrapped visual line and
  preserve horizontal offset across wraps and paragraph boundaries; Down on
  the last visual line moves the caret to the end of that line. Dragging a
  primary selection past the top or bottom of the text viewport auto-scrolls
  on frame deadlines in proportion to the pointer distance beyond the edge,
  extends the selection as content scrolls, clamps at the content bounds and
  stops on release, leave, blur or returning inside. Note content (text,
  images, selection fill and caret) clips to the rounded inner viewport with
  radius `panel_radius - padding`, keeping content corners concentric with the
  card, and wrapped-line selection fill spans the full viewport width so right
  padding matches left. A user-closed note records its workspace and output
  identity with its geometry; the explicit reopen path clamps only the saved
  output rectangle, keeps saved numeric or named workspace identity even when
  empty or missing, seeds placement before tracking so the next poll keeps it
  off the active workspace, maps the reopened window on its saved workspace and
  focuses that workspace, while session restore keeps other windows silent and
  keeps each note on its saved workspace. Note windows restore persisted cursor,
  selection endpoints, scroll offset and active note order; `NoteEditor::create`
  applies them instead of resetting to zero, and the restored active note is
  presented without stealing focus. A restored
  window's first presented frame paints the themed card background while
  content stays gated; reveal starts the fade and arms frame deadlines until
  settled.
- Notes images: a line whose trimmed content is exactly `![alt](relative-path)`
  renders as a block image; text-only notes keep the existing Pango layout.
  Pasted image bytes are saved in a sibling `<note-stem>.assets/` directory
  under content-hash names with atomic writes, and markdown links use
  percent-encoded relative paths. Missing, corrupt, oversized or escaping
  image targets fall back to literal markdown text. `storage.maxFiles` pruning
  removes a note's sidecar without following symlinks; deleted tokens keep
  assets for undo until prune or delete. Paste is text-first and reads an image
  only when no `text/plain` is offered through a production-only bounded
  `wl-paste`/`wl-copy` adapter; the text read matches the offered `text/plain`
  MIME type and refuses invalid UTF-8 or NUL payloads so binary clipboard data
  never becomes note text. Development identities refuse clipboard reads and
  writes and log `tinshell-notes: image clipboard disabled
  (development-isolation)`. Logical lines longer than 4096 bytes render a
  clipped prefix with an ellipsis in layout so corrupted binary notes stay cheap
  to open and scroll. Copy and Cut write image bytes only for an exact
  image block selection; mixed or text selections copy markdown text. Save-as
  and Ctrl+S to a named target copy referenced assets beside the target and
  rewrite links. Multi-frame GIF image blocks render animated through the
  shared `tinshell-media` GIF decoder and `AnimatedPlayer`, painting frames
  through the GPU straight-RGBA path with one premultiplied Cairo fallback
  surface per animated image. GIF clipboard bytes and dropped GIF
  files stay `.gif` assets under the existing content-hash `<stem>.assets/`
  writer and markdown links. Animation advances only on per-note frame
  deadlines for focused, revealed notes with a visible animated block;
  unfocused, restoring, hidden, offscreen, text-only and static-PNG notes arm
  no animation deadline. Single-frame GIFs,
  corrupt GIFs, missing files and static PNGs keep the existing static
  first-frame or literal-markdown fallback, and save-as asset rewrite
  behaviour is unchanged.
- Notes live Markdown: render live Markdown from raw buffer text through
  `markdown::ParsedLine` and per-line `DisplayLine` projections with
  raw/display char maps. Inline bold (`**`), italic (`*`), bold+italic (`***`),
  inline code (`` ` ``), strikethrough (`~~`), links `[text](uri)`, headings
  `#`..`######`, unordered/ordered lists with hanging indent and drawn
  bullet/number markers, blockquotes, fenced code blocks and checkboxes
  `- [ ]` / `- [x]` render styled. The editor body opts into OpenType
  ligatures through `TextStyle::with_ligatures` while shared UI text and input
  fields keep them off. Exact-line image blocks stay separate and
  image parsing is suppressed inside fenced code. Backslash escapes and code
  spans suppress inner parsing; escaped sequences reveal their raw backslash
  and escaped char when the caret or selection is inside or adjacent while
  every raw position stays mapped and hit-testable. Completed delimiters hide when the
  caret/selection is outside the token; entering or overlapping reveals raw
  markers, and unmatched markers stay visibly literal while valid inner pairs
  still resolve; `**foo*` renders `*foo` with the leading star literal, `foo`
  italic and the closing marker hidden, and `***foo*` resolves two literal
  stars plus italic `foo`. Delete/Backspace edit raw chars directly, so
  removing a closing marker exposes incomplete syntax. Raw-text typing aids keep
  Markdown markers consistent: Enter preserves the current line's leading
  indentation and continues `-`/`*`/`+` bullets, ordered lists with the next
  number and kept delimiter, `>` blockquotes, and task checkboxes as unchecked
  `- [ ] ` at the same indent; Enter on an empty list/checkbox/quote item
  clears its marker and indentation instead of extending, fenced code blocks
  suppress list and quote continuation, and selection Enter stays a plain
  replacement newline. Tab and Shift+Tab indent or outdent the current or
  selected lines by two spaces; smart Backspace drops one indent level, quote
  level or list marker at a line or content start before joining; each
  automatic edit is one isolated undo step with the caret after the inserted
  marker. Reveal state is
  view-only; cursor/selection changes update affected line projections without
  bumping `text_revision` or rebuilding the whole model, and per-line cache
  keys include projection spans, block kind, reveal state and indent/spec.
  Block-boundary edits invalidate the suffix model. Checkbox markers inset 1 px
  inside the viewport edge so the stroke is not clipped, align to the first
  visual line of wrapped task items with continuation lines hanging under the
  text, and incremental edits keep rounded line-top spacing matching a full
  rebuild. Clicking a checkbox toggles
  `[ ]` to `[x]` through an undoable one-character raw edit; clicking a link
  opens it only through the app link opener for allowlisted `http`, `https`
  and `mailto` targets. Copy, Cut and drag-out keep raw markdown, display
  titles strip heading and emphasis markers, and the 4096-byte line cap and
  large-note measure reuse stay intact.
- Notes drag-and-drop: dropping files on a note embeds image files by copying
  them into the note's sibling `<stem>.assets/` directory with the content-hash
  atomic write and inserting an image block at the drop or caret position
  through the existing pasted-image pipeline; non-image regular files insert a
  percent-encoded markdown link to the dropped path. Empty, relative,
  `..`-escaping, missing, symlink, non-file and corrupt-image drops are refused
  before any edit so note text and assets stay unchanged. Dragging from a
  selected text range in the note viewport starts a shared drag offering the
  note file's `file://` URI as `text/uri-list` and the selection as
  `text/plain;charset=utf-8` when non-empty; drags that leave the text viewport
  fall back to text-selection autoscroll. An exact image block selection
  instead offers only the resolved safe image asset path as a `file://` URI in
  `text/uri-list` with no plain-text markdown payload; mixed, text, missing or
  escaping selections keep the note URI and raw markdown text.
- Files: older async enumeration cannot overwrite a newer view; directory
  monitors are cancelled on destroy; reveal selects after listing. The monitor
  polls on a bounded interval, snapshots directory and child metadata to catch
  in-place writes and directory replacement, and stops when cancelled. `files
  config set view.showHidden` refuses; `files toggle-hidden` writes state and
  re-filters every open window. A configure resize updates live window geometry
  and rerenders in place without changing the declared binding spec, so the XDG
  window stays mapped and does not close and reopen. `window_width` clamps live
  width to the card minimum rather than the initial configured width, so
  shrinking repaints at the configured extent. Regression test:
  `tinshell-files/src/app/tests.rs::configure_resize_updates_geometry_without_recreating_window`.
  Wheel scrolling routes through the listing's scrollable hit region so rows
  never swallow the wheel, and the preview divider requests ew-resize during
  hover and drag. The Up control is disabled and dimmed at the filesystem root,
  including root-equivalent empty or slash-only paths, keeps its hit region so
  it is never hidden, ignores hover and press, and the `/` breadcrumb segment
  tooltip reads lowercase `root`; header and breadcrumb tooltips render through
  shared `tinshell_ui::tooltip` lowercase layout; the deterministic render test
  `tinshell-files/src/render/tests.rs::root_up_control_paints_disabled_colour_matching_back_and_forward`
  proves its disabled colour matches Back and Forward. Ctrl+A and Shift+arrow
  collect multiple selected rows; Ctrl+C publishes selected files, directories
  and symlinks to the system clipboard as a `text/uri-list` file offer and
  keeps the internal path list as an unavailable-clipboard fallback; Ctrl+V
  reads copied file lists from the system clipboard (`text/uri-list` or GNOME
  `x-special/gnome-copied-files`), falls back to the internal list only when
  the clipboard cannot be queried, and pastes into the active directory,
  copying files, directories and symlinks without following links. Existing
  destination names open the shared overwrite confirmation before any write,
  cancelled or failed pastes leave targets unchanged, stale or missing paths
  report an error, non-file text clipboards report nothing to paste, errors
  report in the status bar, and a successful paste reloads and selects the
  first pasted entry. Shift-click extends a contiguous range from the existing
  selection anchor, keeping the anchor fixed for subsequent Shift-clicks.
  Ctrl-click toggles the clicked row in the picked set: adding a row makes it
  primary and moves the anchor there; removing the primary chooses the nearest
  remaining picked row, and removing the anchor or the last row updates or clears
  the anchor and primary accordingly. Dragging a row already in a multi-selection carries the whole selection;
  dragging an unselected row selects and drags only it, and a plain click on a
  selected row collapses to that row when released without motion. Listing rows
  paint no rectangular selection or hover fill: focused or selected rows paint
  their Name, Size and Modified column text in the selection colour blue and
  glow it in the same blue, while a non-selected hovered row keeps normal ink
  and glows its column text white, using the shared glow blur and row-bounded
  clip so the glow stays inside the row. Row icons sit centered in a fixed-width
  cell measured from the file-type glyph metrics, so every row's Name text
  starts at the same x regardless of glyph width or type. While a drag hovers a
  valid drop target, folder rows, breadcrumb segments and breadcrumb popup rows
  pulse a white hover glow on 16 ms window frame deadlines with a 1280 ms
  period and the listing background shows a pulsing white edge glow; invalid,
  self and descendant targets stay
  unlit, and the pulse clears on leave, drop, cancel, focus loss, navigation or
  teardown so idle rendering returns to no animation deadline. Drops move
  within a filesystem and fall back to copy plus delete across devices, or copy
  for the copy drop action; self and descendant targets are refused, valid
  targets are folder rows, breadcrumb segments/popups and the listing
  background for the current directory, and existing names use the shared
  overwrite confirmation before overwriting. Dragged entries paint a
  type-emoji ghost with a count badge for multiple entries as an in-window
  fallback only when Wayland drag start is unavailable; otherwise the shell
  host forwards the app's drag-start request and the compositor moves a 42x42
  drag icon surface (buffer scale 1, attached and committed after start_drag so
  the compositor maps the role, and destroyed on finish, cancel, replacement or
  host teardown) across and outside Files. If the presenter cannot start the Wayland drag, the CLI host
  forwards `drag_start_failed` back to the app, which restores the in-window
  ghost and local drop at the last pointer position. `file_emoji` classifies folder, image, video, audio, archive,
  pdf, text, code, executable, symlink and unknown entries. Two-finger touchpad
  horizontal swipes on the body navigate history on the axis stop frame:
  rightward negative dx goes back, leftward positive dx goes forward, with a
  100 px threshold, horizontal dominance lock, and cancellation by press, key,
  wheel, leave, reversal or vertical scroll; header controls and popups keep
  their own horizontal scrolling. Touchpad horizontal swipes on the body glow
  the matching Back or Forward header arrow only when releasing immediately
  would navigate that direction: the gesture is horizontal, in that active
  direction, at or above the 100 px threshold, and that history move is
  available. Below-threshold dead-zone travel, reversed travel back inside
  the dead zone and unavailable history directions keep the arrows unlit;
  reversal discards the aborted direction's travel, stop commits the same
  release decision, and stop, cancel, press, key, leave, focus loss or
  non-touchpad scroll clear the glow. Regression tests:
  `tinshell-files/src/app/tests.rs::touchpad_swipe_glow_tracks_direction_reversal_and_clears_on_stop`,
  `tinshell-files/src/app/tests.rs::non_swipe_inputs_do_not_glow_history_arrows`, and
  `tinshell-files/src/render/tests.rs::swipe_glow_lights_only_corresponding_history_arrow`.
  The preview
  stores the decoded `Rc<ImageSurface>` keyed on
  the entry's path, size and modification time, so frames reuse it without a
  PNG encode or decode and a changed entry replaces it. Animated GIF and WebP
  previews decode frames through `tinshell_media::animated::AnimatedPlayer`,
  paint the current frame through `try_paint_rgba_gpu` with a cached
  premultiplied CPU fallback surface, and schedule animation deadlines only
  while the preview is visible and focused; hidden or unfocused windows pause,
  teardown clears the animation, corrupt or oversized animations fall back to
  the placeholder note, and live animations replace the first-frame detail note
  with `animated`. Files windows snapshot
  view state on change with a 200 ms debounced atomic write and sample geometry
  through the shared placement tracker; restore uses stable `files-<n>` keys
  and unique XDG titles, clamps missing outputs and workspaces, prunes missing
  paths and restores active registry focus without compositor focus theft.
  A persisted `nextWindowId` high-water keeps fresh window ids above every
  saved, restored or retired id, so a recycled title never matches a lingering
  Hyprland restore rule, and fresh tracked windows dispatch to the live active
  workspace while restored windows keep their saved workspace. On-demand lazy
  mounts create only the requested window without replaying saved windows;
  startup restore and claim retries restore them. Explicit user close removes
  the record; lazy unmount and restart preserve it.
  Large directories cache column widths and visible row layouts in bounded
  caches keyed by row identity, and timezone parsing is cached by file
  identity, so scroll frames lay out only newly visible rows while
  `window_bindings_revision` stays stable across scroll. One column sort caret
  in fixed reduced neutral ink sits beside the active sorted column's centred
  title, absent on inactive columns, with only its direction toggling; the
  path edit box uses symmetric inner padding so text, caret and selection stay
  clear of the rounded border. Clicking, wheeling or touching outside an active
  path edit or inline rename blurs it first (path edit closes, rename cancels),
  returns keyboard focus to the listing, and lets the other element handle the
  interaction.
  The listing overlays the interactive shared thin-strip scrollbar in the
  right gutter flush against the preview divider or window edge on overflow
  using the notes auto-retractible proximity and scroll activity behaviour,
  hidden when rows fit and without overlapping modified column content or
  changing layout. Scrollbar hit bands sit above the divider strip, support
  thumb drag and track clicks with clamping, and preview details use the same
  interactive component. Preview details start with a lowercase name row carrying the
  entry display name, followed by dimensions/megapixels, size, modified, type
  and note in order; the label column uses a fixed canonical width (Name through
  note, with a fixed minimum value reserve on narrow panels) independent of the
  current row text, so the value column keeps one indentation across entries
  and the longest labels fit without ellipsis on normal panels. The breadcrumb sibling popup overlays the shared
  horizontal scrollbar only when entries overflow, tracking dx wheel, track
  clicks and thumb drags with clamped offsets and a capped popup width.
  Address edit and inline rename complete via tinshell-ui::path_autofill Tab
  cycling with Right acceptance and Enter navigation/commit. Confirmations
  (trash and rename collisions) use the shared content-sized confirmation
  popup with glowing glyph cancel/confirm actions and never overwrite existing
  files until confirmed. Delete and trash operate on the whole picked
  selection: a multi-row confirmation shows the item count and up to three
  names, confirmation attempts every selected path, missing paths are skipped,
  and failures are reported after removing what succeeded. The confirmation popup focuses Confirm by default:
  holding Enter arms the focused action glow without committing, releasing
  Enter commits Confirm (or toggled Cancel) only when that press is still armed
  on the same popup, and Tab/Left/Right clears the armed glow while moving
  focus. Escape cancels, and pointer press, pointer leave, focus loss, cancel
  or popup close clear hover and press glow before any fade copy. Breadcrumb menus and confirmation popups retain a
  closing copy with the shared `PopupFade` timeline so close, cancel, confirm
  and navigation all fade out over the popup duration; active hit regions and
  interaction clear immediately, opacity advances on window ticks, and the
  closing copy is dismissed at the fade deadline. Regression tests:
  `tinshell-files/src/browser/tests.rs::breadcrumb_menu_close_fades_out_then_dismisses_and_releases_input`
  and `tinshell-files/src/browser/tests.rs::confirmation_popup_cancel_and_confirm_fade_out_then_dismiss`.
  The breadcrumb path bar uses the shared `tinshell_ui::path_navigator`
  geometry, paint and hit boxes (Files keeps its per-window segment-width cache)
  and scrolls horizontally on overflow with edge chevrons, drag and wheel input
  and auto-scroll to the current directory; breadcrumb sibling popups use the
  shared `path_navigator` popup layout, frosted paint, hit rows, scroll, fade
  deadlines and keyboard routing, toggle on release with symmetric glow padding,
  and meta column values reserve dedicated left and right cell inset. Files
  divider split/paint and drag state use the shared `tinshell_ui::preview_divider`
  component.
  Files header controls and the bottom status bar render and hit-test through
  the shared `tinshell_ui::chrome` header and status primitives while keeping
  the exact current visuals and interactions. Path edit and inline status
  rename use the shared borderless text-field painter and caret pulse, and
  column separators use the shared resizable header/separator component. Audio previews call the shared `tinshell_media::load_cover_art`
  helper off the UI thread (embedded artwork first, then folder cover files)
  and cache the decoded RGBA cover per path/size/mtime; the cover renders in
  the preview pane while the entry's details keep the media-open note.
- Shared media preview state syncs across processes and windows through the
  store watcher: external file writes update open Files, Media and Portal
  windows, and divider drags in one window update sibling windows.
- Media: the GStreamer backend initializes once and disables the NVIDIA
  decoder factories through runtime registry feature ranks, so decode stays
  off the dGPU without mutating the process environment. `open` loads exactly
  the named file; `ring` is the only folder ring;
  refused targets build no window and add no queue entry. Window titles stay
  `media` or `media-N` matching the cascade rule; natural artwork size does not
  resize the window. A blank media window (`empty`) and a loaded viewer render
  the bottom-left footer through `tinshell_ui::chrome` status primitives: `no
  media` when empty and the loaded file name when a viewer has content. The
  footer is focusable with a hover glow and grab cursor; clicking it opens one
  XDG desktop portal `org.freedesktop.portal.FileChooser.OpenFile` request for
  that window through the session-bus client in `tinshell-services::portal`,
  with single-file selection, media MIME filters and no parent window id (the
  stack has no xdg-foreign export handle). The worker wakes the host loop when
  the response or failure arrives. The picked file loads through the normal
  deferred load path: empty loads it, a loaded window replaces its content,
  cancel and portal errors leave state unchanged, non-media files are refused,
  and duplicate clicks while a request is open, including from another media
  window, focus and reuse that chooser through
  `FileChooserPrompt::focus_existing` instead of spawning another. An empty
  media window's first frame paints its static card and `no media` footer
  immediately with no app-level opacity ramp or reveal delay; a loading window
  paints the shared placeholder on its first frame, and window animation stays
  with the compositor. No bottom-left path entry field or inline filename
  editing remains; transport controls, viewer zoom/dims and other window status
  stay unchanged.
  Video, album-art and animated frames try `try_paint_rgba_gpu` before the CPU
  premultiply path; CPU fallback caches one
  premultiplied ARGB32 surface per slot (video, art, current animation frame)
  keyed by frame identity and cleared when frames are replaced.
- Media viewport pan and zoom: `zoom::picture_rect` centres the picture in the
  window and adds a logical-pixel `PanOffset` clamped to half the picture
  overflow on each axis. `Zoom::Fit` centres the fitted rectangle and resets
  pan; `Zoom::Scaled(scale)` is physical screen pixels per image pixel, divided
  by the output device scale (the render scale reported by the host, adopted by
  `render_window_surface`). The render fingerprint includes exact zoom bits, pan
  bits and device scale. Zoom steps, `100` and Fit reset or re-clamp pan through
  `zoom_pan_for_anchor`; wheel scroll and touchpad `ScrollAxis` zoom about the
  pointer, while keys, commands and the footer zoom button zoom about the
  viewport centre so the image point in view stays put. Wheel notches and
  touchpad smooth pixels each accumulate 15 logical pixels per zoom step, and
  the touchpad axis stop frame clears the partial accumulator. When the zoomed
  picture overflows the window, primary pointer drag and one-finger touch drag
  pan it with Grab/Grabbing cursor roles and no file drag-out; at Fit or when
  the picture fits both axes, primary pointer drag still starts the file
  drag-out as before. Touch contacts carry their `wl_touch` id: one contact
  scrubs in the transport region or pans a zoomed picture, two contacts pinch
  continuously about the start midpoint image point and follow midpoint
  movement without starting a drag or clicking footer controls, and lifting a
  pinch finger suppresses the remaining contact until release. Touch footer
  button taps defer to release and a second contact cancels them. Configure
  resizes, image changes, mode switches, ring steps and restore re-clamp or
  reset pan. Regression tests:
  `tinshell-media/src/app_tests.rs::pointer_drag_pans_zoomed_viewer_and_clamps_at_edges`,
  `tinshell-media/src/app_tests.rs::wheel_and_touchpad_axis_zoom_anchor_at_pointer_and_reset_accumulator`,
  `tinshell-media/src/app_tests.rs::touch_pinch_scales_and_pans_and_cancels_pending_button_tap`,
  `tinshell-media/src/app_tests.rs::single_touch_drag_pans_zoomed_viewer_within_bounds`,
  `tinshell-media/src/app_tests.rs::configure_resize_reclamps_pan_and_fingerprint_tracks_pan_and_scale`,
  `tinshell-media/src/window_tests.rs::scaled_pan_clamps_resets_on_fit_and_reclamps_on_resize`,
  `tinshell-media/src/window_tests.rs::zoom_at_keeps_the_anchor_point_and_key_steps_keep_the_view_center`,
  `tinshell-media/src/window_tests.rs::pinch_state_scales_about_midpoint_pans_and_resets_on_new_image`,
  `tinshell-media/src/render_tests.rs::scaled_zoom_boxes_center_oversized_boxes_and_pan_clamps_to_edges`
  and
  `tinshell-media/src/zoom.rs::zoom_anchor_keeps_the_image_point_under_the_cursor`.
- Media stills use `paint_image_with_matrix` with the Gtk f32 scale/origin
  matrix, and the CPU fallback uses the same Cairo matrix and filter. Media
  windows snapshot on change and restore paused at the saved position, never
  auto-playing; restored transport uses a paused backend load with saved
  playlist position, volume, mute and speed. Fit mode keeps contain scaling
  (`(view_w / img_w).min(view_h / img_h)`) so the whole artwork shows, since
  embedded cover artwork with baked black strips would be cropped by cover
  fill, while reopen-last snapshots the live
  backend position on close and restores paused at that position after
  GStreamer preroll applies the queued seek. Restored media windows map as
  loading placeholders and defer decode, restore workers and backend init off
  the host loop; lazy media skips saved-window restore on demand, MPRIS is
  claimed only when the active transport has media loaded and its bus socket
  wakes the service immediately. Missing local paths and playlist
  entries are pruned, ring indexes clamp, saved animation frame indexes restore
  when valid, and restored windows keep stable unique titles and keys.
  Explicit close removes the record; lazy unmount, restart and teardown
  preserve it.
- Media drag-and-drop: media windows act as drag sources and drop targets
  through the shared window DnD events. Dragging from loaded media content
  requests the host drag with the current local file path, offered as a
  `text/uri-list` `file://` URI; stream URLs start no drag. Dropping a local
  media file replaces the file in the target window through the open-path
  transition, cancelling filename editing and clearing stale transport
  playlist and title state when replacing with a still; non-media, missing or
  empty drops leave state unchanged. A drop with no open media window opens
  one for the first valid media path.
- Annotate: every open maps one window and registers one editor; every close
  path restores the registry and window list; invalid paths mount nothing.
  Editor windows adopt `WindowEvent::Configure` width and height in place for
  rendering, layout, hit testing and popovers while keeping the pinned card
  window spec stable. Save-as uses the portal SaveFile chooser and the colour
  popover is an in-window shared frosted Cairo popup. Annotate windows persist
  source/working image paths, strokes, redo
  stack, unified undo/redo history steps (strokes and image replacements),
  active tool, colour, line width, dirty flag, tool scroll and live size
  with geometry/output/workspace through the shared session and placement
  tracker. New strokes scale the chosen tool width by the shorter image side
  against a 1080 px reference, so the same chosen width covers the same
  fraction of small and large images; strokes persist image-space pixel
  widths, so existing state and legacy absolute-width strokes render
  unchanged. Restored unsaved editors keep strokes and redo intact and dirty;
  transient save-as prompts and the colour popover never restore. Restore falls back
  to an existing working target as a clean image, clamps missing outputs to
  primary and missing workspaces to current, and gives unique titles and stable
  `annotate-<n>` keys. Colour swatches, recent chips and the toolbar colour
  well paint as compact circles with blue selection or white hover glow and no
  rectangular highlight; the colour popover and sibling width/text popovers
  use the shared frosted popup surface with opening/closing fade timelines and
  retained closing copy with no arrow/notch, and every header glyph control
  paints glow only with no rectangular pressed or hover fill. The
  status file name uses the shared file-picker footer and opens a portal
  OpenFile chooser to load or replace the editor image, while save-as uses the
  portal SaveFile chooser with PNG/GIF filters instead of a custom Cairo save
  dialog. Loading dots use the shared viewport call-site size.
  Explicit user close removes the record from `windows`
  and pushes the editor payload plus its sampled geometry/workspace/output onto
  the top of the `closed` stack (in-memory documents skipped); lazy unmount,
  restart and teardown preserve open records and never add to the closed stack.
  Explicit close snapshots the full editor payload: exact undo and redo history
  steps (strokes and image replacements, with freehand drag updates kept in
  sync with their history stroke), strokes, working/source/image paths, dirty
  flag, tool/colour/width state and tool scroll; the payload round-trips
  through `state.json` and reopen-last rehydrates every field.
  `annotate reopen-last` (and the app's reopen-or-blank path) pops the newest
  restorable closed entry, pruning entries whose source, image and working
  paths are all gone, maps a placeholder then re-decodes the image on a
  background worker (falling back to an existing working target as a clean
  image), restores the editor's strokes, undo/redo history, working path, dirty
  flag, tool/colour/width state, title and live size, resolves missing
  outputs to the primary output and missing unnamed workspaces to the current
  one while keeping a saved missing named workspace on its own id, registers
  the window map rule before mapping, dispatches workspace focus, and maps the
  editor on that saved workspace. An empty closed stack falls back to a normal
  blank editor window; `annotate open` remains the open-a-window path for a
  chosen image or an empty editor. Ctrl+V with no text popover pastes
  clipboard image data or the first still image in a file URI list as an
  in-memory document, replacing the active editor's image and clearing strokes
  and history without binding the source path; the text popover keeps text
  paste, missing or undecodable clipboard images flash without changing the
  document, and in-memory documents are skipped by session snapshots. Path
  opens from a command or cold-start argument, clipboard image/GIF pastes,
  dropped image paths, session restores and `reopen-last` map the editor window
  immediately with the shared `tinshell_ui::loading` three-dot placeholder
  centred in the body viewport while image/GIF data decodes on a background
  worker; the host wakes on the loading frame deadline only while a load is
  active and goes idle once all editors finish. While an editor is loading
  every pointer, touch, key, scroll, drop, tool, popover, header and status
  interaction is ignored, while close, configure and focus still work; the
  decoded surface, saved history/tool/colour/width/path/dirty state and unique
  title are applied when ready. Paste and drop failures restore the existing
  document and flash the existing refusal wording; restore failures prune the
  placeholder; path-open decode failures surface in the editor without
  dropping the window. `open_resolved` stays synchronous for direct callers. Cursor mode deselects the active tool when the
  already-selected tool is clicked again or Escape is pressed with no popover
  open (Escape still closes an open popover first); with a tool selected plain
  drag draws strokes, while cursor mode plain drag on the canvas starts the
  shared Wayland drag source for the current file-backed image (working path,
  else source path), carrying its `text/uri-list` path and no plain-text
  payload; Ctrl+drag remains a harmless fallback, and in-memory, empty or
  loading documents start no drag. The canvas shows Grab/Grabbing cursor roles
  in cursor mode. Dropping an image file onto an editor replaces that window's
  image as one undoable history step: undo restores the previous image, strokes,
  working path, source path, in-memory flag and dirty state, and redo returns
  to the dropped clean file-backed image. Non-image or missing drops are
  refused with a flash without changing the document. Image-replacement steps
  and the surrounding strokes share one ordered history and persist for
  file-backed snapshots, with a strokes-only fallback when a snapshot is
  in-memory or undecodable.
  Annotate's header is built on the shared `tinshell_ui::chrome` header
  primitives, matching Files' 45 px bar, 32x34 glyph controls with 2 px gaps,
  14 px bold glyphs, hover glow, active blue glyph/glow, disabled dimming and
  shared hairline while keeping its own tools, colour well, undo/redo, clear,
  copy, save-as and save actions and hit routing. Tool controls are flat: they
  paint no rectangular selection or pressed fill in any state (selected,
  active, pressed, held, hover or resting), keeping the white hover glow when
  unselected and the selection-colour blue glyph plus blue glow when selected.
  Its bottom status bar uses the shared chrome status component with the
  current file name first, followed by the zoom percentage and optional
  `unsaved`/flash detail spans; the file-name segment is hoverable with the
  shared glow and clicking it opens the Save-as chooser. Header controls show a
  delayed (350 ms) non-interactive tooltip naming the hovered control using the
  Files tooltip styling (11 px text, dark rounded box, 6 px gap, clamped and
  flipped inside the window); tooltips add no hit regions and clear on pointer
  leave, press, key input, focus loss, tool-row scroll and close. All eleven leading
  controls fit at the 520 px card minimum width so the tool row no longer
  scrolls. GIFs opened, dropped or pasted decode all frames off the UI thread
  through `tinshell_media::animated::decode_gif` and edit the first frame
  statically for save/export; the canvas preview animates decoded frames on
  annotate window frame deadlines with their clamped delays while the window is
  presented and focused, compositing the shared strokes over the displayed
  frame under the fit transform, and pauses on unfocus or hidden/destroyed
  windows. Static images and single-frame GIFs schedule no animation deadline,
  and non-first preview frames premultiply lazily into one cached surface until
  the frame changes. Saving a GIF source derives `<stem><suffix>.gif` by
  default, Save-as honours `.gif` and `.png` (PNG bytes are never written under
  a `.gif` name), and Ctrl+C writes an animated GIF copied as `image/gif`
  while stills stay PNG. `DecodedAnimation.loop_count` carries `None` when
  absent, `Some(0)` infinite and a finite count otherwise; per-frame delays
  round trip clamped to the 20 ms media floor; animations are capped at 300
  frames, 4096 px per edge and 64 MP total with clear refusals; GIF frames stay
  in undo snapshots through shared `Arc` frames, path-backed GIFs restore by
  re-decoding, and pasted GIFs remain in-memory and absent from session
  snapshots.

Greeter:

- Login runs in its own compositor on VT 1 as the greeter user. `start_session`
  provides `XDG_SESSION_TYPE` and `XDG_CURRENT_DESKTOP`. Refused credentials,
  expired password, locked account, stack failure, session start failure and
  caps lock map to their documented messages; retry is a new submit. Every
  greetd submit that does not start a session sends `CancelSession` before
  clearing busy, because greetd 0.10.3 keeps its single configuring slot after
  an auth error; no automatic retry runs (faillock remains the system policy).
  Login and lock share `LoginCardState`, layout, render, input and `AuthOutcome`:
  login uses the greetd transport adapter, lock uses `PamAuthenticator::lock()`
  on `astal-auth` with `AccountCheck::Skip` (`pam_authenticate` only). One
  `cards` map stores the login card and per-output lock cards; the lock surface
  maps through `ext-session-lock-v1` per output at that output's scale after
  `ack_configure`, with independent card state; hotplug adds and removes cards.
  Preview mode is a development mode accepting `1`, `login` and `lock`; there
  is no greetd, PAM or session lock in preview.
- The greeter strip mounts the shared dock applet engine
  (`tinshell_dock::applet_engine::AppletEngine`): `DockRow` strip layout,
  `LiveState`/`LiveModels`, shared samples, panel animation, pointer drags,
  step actions and the `DockScene` painter. `tinshell-greeter/src/strip.rs`
  supplies only the permission/session adapter: `greeter_backend` registers
  battery, scoped brightness (`ScopedBrightnessDomain` reporting logind
  write refusals), cpu, system, power-profile, tlp, power-supply-events,
  `ScopedVolumeDomain` (sink allowed for lock/preview, no sink before login),
  `ScopedFsDomain` (system reads and cap writes, owner user files denied),
  `PowerDomain` with `LogindPowerProvider` reporting logind action refusals,
  and `RemoteDomain` proxies for `mpris`/`media-window` over the session
  applets socket. Applets are the mounted greeter subset (`battery`,
  `performance`, `media`, `volume`, `brightness`, `power`) ordered by the
  greeter config `dock.applets` default, and the strip always sits bottom-centre
  with dock config appearance/layout and the greeter bottom margin. Volume
  follows media; battery, performance and brightness stay parked until a real
  sample exists; media and volume stay parked while no player or socket
  reading exists; power is always visible. The login layer carries the strip's
  pill-shaped blur region. Greeter clock ticks align to wall time and recover
  from wall jumps. Deploy seeds an absent greeter config and preserves an
  existing file unless forced. The lock wallpaper is decoded once per source
  identity (path, length, modification time) into a bounded per-thread surface
  cache of 4 entries or 64 MiB and reused across login and lock frames and
  outputs. Both screens paint the same full-screen wallpaper background and
  glass fallback; login resolves the username currently typed in the box
  (falling back to last/default user) and lock resolves the process owner.
  Lock start queries awww, publishes the displayed image into the owner's
  user keyed path when permissions allow, and falls back to the existing user
  copy, then `wallpaper.png`, then solid glass. `greeter.lua` keeps painting the
  machine fallback at boot and preview fixtures keep using `wallpaper.png`.
- Login and lock fields paint through `tinshell_ui::draw_text_input` with a
  shared `TextCaretPulse` that re-arms on key, focus and pointer edits and feeds
  the greeter poll deadline; the card has no custom text/caret layout code.
  Pointer press/motion/release selects by dragging, host key repeat drives
  hold-to-delete and arrow movement, and field styles disable OpenType
  ligatures through the shared font-feature policy.
- `scripts/greeter/templates/tinshell-greeter-lock.sh` embeds the checkout
  root at install time. It prefers `TINSHELL_GREETER_BIN`, then a
  `TINSHELL_HOME` release binary, then the workspace binary when the deployed
  `/etc/greetd/tinshell-greeter.sh.stamp.json` differs from the workspace build
  stamp; a stale deploy with no workspace binary refuses with exit 127.
  `install-greeter.sh` deploys the lock script rendered, creates the `users`
  wallpaper directory on a live host and install-root adds the session user to
  `tinshell-greeter` alongside the greeter user.
- The greeter applet strip routes hover and pointer or touch presses through
  the shared engine's dock capture geometry, hover enter delay, leave grace,
  panel animation, step snapping, live commit throttling and release settle.
  Opening grows linearly over `timing.pillAnim`, closing eases in with the
  dock's cubic curve, and a reopened panel resumes from its current growth; a
  switch retires the old panel through the same close timeline. Battery
  threshold uses the shared store-authoritative model and sysfs heal; power
  action options return the disc to its resting slot after the action; action
  refusals (volume/brightness writes, profile/power actions) surface in
  `stripError` and roll back optimistic continuous state. The strip advertises
  its next frame or poll deadline so the greeter loop repaints while animating
  and goes idle when settled. Regression tests:
  `tinshell-greeter/src/strip_tests.rs::strip_visibility_gates_samples_and_follows_media_with_power_kept`,
  `tinshell-greeter/src/strip_tests.rs::strip_panel_animates_and_pointer_opens_brightness_drag`,
  `tinshell-greeter/src/strip_tests.rs::brightness_error_rolls_back_instead_of_lying`,
  `tinshell-greeter/src/strip_tests.rs::power_action_error_is_reported`,
  `tinshell-greeter/src/strip_tests.rs::scoped_brightness_reports_writer_results`,
  `tinshell-greeter/src/strip_tests.rs::step_action_result_surfaces_power_and_profile_refusals`,
  `tinshell-greeter/src/app_tests.rs::strip_pointer_open_animates_panel_and_leave_grace_closes_it`,
  `tinshell-greeter/src/app_tests.rs::window_pointer_events_drive_strip_panels_and_keep_card_clicks`,
  `tinshell-greeter/src/render_tests.rs::greeter_strip_uses_the_shared_dock_scene_painter`
  and
  `tinshell-greeter/src/render_tests.rs::shared_engine_exposes_dock_parity_samples_for_greeter_applets`.
  Additional regressions cover the mounted subset filter, login backend
  permission denials, battery store/sysfs fallback and config reload layout.
- Login success kills the greeter compositor tree in order so the last frame
  stays until the session paints.

Dock and applets:

- Dock: one layer window per monitor with band height equal to
  `layout.pillHeight`, applet row, backdrop pill, per-pill layer blur region,
  input region, panel overlays,
  placement edges and margins, move mode, touch and tablet handling. Finger tap
  opens a panel with touch origin; hover enter waits 60 ms and a press cancels
  it; a touch sample never updates cursor position; an emulated leave is
  ignored. Touch enter and motion emit no route hover events, so touch motion
  neither cancels panel leave nor reopens a closing panel as pointer-origin
  hover. Press inside and release outside closes the panel; release never
  opens; touch auto-close restarts on touch and selection. Touch hold suspends
  panel and disc auto-close deadlines while a finger stays down and rearms the
  close span on release. The pill layer
  geometry follows the settled visible band so its configured size and
  committed buffer agree. The router pins the union of every overflow mode's
  full reveal envelope as the band allocation floor, so settling, mode changes
  and moves keep the preallocated pill extent instead of shrinking to the
  resting width on the first reveal. The allocation band excludes currently
  deactivated tablet-only entries; growth applies immediately while shrink is
  deferred until reveal or collapse/hide animations settle, then refreshes
  layer extents, router band, bindings revision and scene fingerprints. The
  painted pill backdrop (`live_strip_span`) and input `strip_span` skip
  suppressed zero-appearance entries and collapse completion applies compact
  offsets before pending-visible restore, so the painted backdrop, caps and
  input region shrink to the settled remaining applet row while the layer
  keeps its preallocated reveal envelope. Closed menu and corner layers carry explicit empty
  input regions. The pill input region is the union of the painted pill strip
  band with its rounded caps and the open panel stadiums; gaps, disc corners
  and band caps inside the painted strip absorb pointer and touch events as
  no-ops while square corners outside the painted strip, invisible reveal
  entries and backdrop outside the pill remain click-through, and pointer,
  hover, press/release, touch, panel-drag and move-mode drag hit tests use only
  the circle and stadium geometry. `dock debug
  focus` reports live mapped, focus and keymode state. Closed menu and corner layers are skipped by per-window dirty tracking;
  fingerprints cover only painted fields of the pill, menu and corner. Opening a
  second panel retires the first with its close animation and re-entry reopens
  it; opening growth spans about 300 ms of frame-paced deadlines. Step selection
  keeps the open panel; wifi, bluetooth and capture panels stay pinned while
  their menu is open and the menu closing animates the panel closed; capture
  step actions use the same `panel_open` guard, capture still and video steps
  switch the menu mode without closing it, reselecting the active mode closes
  through `close_menu`, and settings step 3 closes through `close_menu`;
  overflow mode steps stay open while move mode animates the panel closed;
  selecting Show or Auto from Hide, or Hide from Show or Auto, queues the
  overflow transition without force-closing the overflow panel or revealing
  fan; it waits for the user's normal close path to settle the overflow applet
  before movement and input blocking begin.
  Escape or corner cancel,
  touch or tablet auto-close, leave grace and applet switching run the same
  cubic ease-in close timeline. Deactivating a tablet-mode applet while overflow
  is revealed defers its removal so currently visible entries keep their
  existing slots and the pill extent stays stable until overflow collapses;
  the shared per-applet overflow transition then removes them with the rest of
  the fan. In laptop-to-tablet restoration, the overflow clock and restored
  applets start on the same shared timeline: the pill grows and the overflow
  disc sweeps so restored applets reveal under the eclipse mask at full
  opacity with no fade. Deactivation
  changes grow the pill allocation and layer spec first and stage the restore
  animation until the configured pill extent matches the requested layer size;
  pending-visible entries stay deferred while overflow stays revealed or a pill
  resize is pending, and collapsed tablet toggles still hide and show normally. Live step panels fade option glyphs in with
  panel growth under a clip shaped to the rounded leading pill cap, so the
  leading option crossfades with the applet's own fading glyph while the legacy
  reference path keeps the flat reveal edge. Live panel rings retract
  and expand with panel growth even when the selected circle stays on option 0
  or the continuous target equals the dock origin; the same-glyph option 0 keeps
  its glyph opaque while the ring animates, and the legacy reference path
  keeps the old fill. Step animation draws the moving disc and ring while the
  applet glyph stays anchored at its resting closed slot with the normal glyph
  fill crossfade. Applet option selection animates through the shared step
  timeline: clicks and drags settle with quad-in-out snap over
  `timing.stepSnap`, backend-driven option changes and an off scan snap-back
  glide over `timing.externalChange`, a pending external target waits for a
  snap commit and then glides from the committed option, and pointer drags
  cancel an in-flight step animation. Regression tests:
  `tinshell-dock/src/host/tests.rs::all_applet_option_steps_animate_with_the_shared_eased_timeline`,
  `tinshell-dock/src/host/tests.rs::pending_external_target_glides_after_snap_commit_and_drag_cancels_animation`
  and
  `tinshell-dock/src/host/tests.rs::bluetooth_and_wifi_off_to_scan_glide_back_instead_of_snapping`.
  Clock tick cross-fades
  composite layer shadows and colours without an idle underlay on lit ticks.
  External openers, notifiers, route calls and hyprctl calls go through an
  injected runner, which tests replace with a recording fake. Status-driven
  applet hides and unhides use the same shared per-applet overflow transition as
  reveal and collapse: the applet moves between its dock slot and parked
  overflow slot through the shared grow and eclipse sweep on
  `timing.pillAnim` scaled by `OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR`, and the
  layer band settles back to the painted row when the timeline completes. The
  pill layer anchors the row axis at its start edge and
  places the band with the live start margin on every placement. A band resize
  keeps the old buffer and margin for the resize commit and applies the new
  margin with the configured-size buffer, so overflow reveal keeps its content
  anchor without a stale-buffer frame. Reveal fan-out and collapse use that same
  slowed timeline, with collapse reversing the slot direction at full opacity;
  while the fan expands or contracts the overflow disc masks applet paint with
  the shared even-odd complement occluder so overlapping applets paint
  underneath and the overflow applet paints on top. Applets never fade opacity
  during overflow expansion or contraction: row entries carry no opacity fade
  state or fade deadlines, stay fully opaque while visible, and appear or
  disappear only through the eclipse disc mask; this applies to the reveal and
  collapse fan, visibility transitions, mode transitions and the shared
  dock/greeter `DockScene` painter. Output rotation and
  flipped transforms recompute logical row, menu and overlay geometry from the
  swapped output extents; live rotation finishes in-flight reveal and
  transition animations and reapplies offsets for the new screen, clears stale hover and
  touch-press state, and persists the dock position unchanged. Every move-mode
  exit path (touch or pointer drag-drop commit, touch double-press or pointer
  double-click cancel, timeout, corner or Escape cancel, and overflow mode
  toggle) synchronously clears move and parked overflow state, switches the
  overflow applet to the clock face immediately, rearms the clock tick deadline
  and repaints without waiting for a clock tick, reappear delay or fade timer.
  Closing an overflow panel clears the router hover target, `cursor_in_overflow`
  and every row cursor keeper, and hover-target replacement emits leave. Touch
  enter and motion never update hover targets, cursor keepers or
  `cursor_in_overflow`, so touching overflow during its temporary caret display
  cannot latch clock hover; the clock re-arms and returns after collapse even
  while the pointer stays over overflow.
- Media applet progress ticks only while playing and visible: closed applets
  quantize the progress ring to 0.5% steps on a 1 s cadence, open panels keep
  the 50 ms smooth cadence with exact progress, and applets hidden in overflow
  arm no progress timer. A position error of at least 1.5 s past expected
  playback drift starts a directional ring sweep: backward for previous or
  seek backward, forward for next or seek forward, and each scrub jump
  retargets the sweep from the current animated value. The sweep eases with
  the dock cubic-out curve over 240 ms on frame deadlines, shares the same
  model and deadline in the greeter strip, and clears its motion and
  deadline once complete or hidden while paused seeks still sweep. A no-player
  reading schedules one hide deadline `MEDIA_HIDE_GRACE_MS` (1 s) later instead
  of hiding immediately, so a skip gap keeps the applet visible; returning
  player state cancels the pending hide, repeated no-player readings keep the
  first deadline, and genuine player removal hides at that deadline. The dock
  and greeter strip share the same deadline and timer. Steady
  playback, play/pause states and sample-only dock refresh rules are unchanged. Sample-only dock
  refreshes bump `bindings_revision` only when layer-spec or input-region
  inputs change.
- Closed applet ring and readout easing starts only when a polled raw value
  changes; identical polls do not start or keep easing, and status-hidden applets
  arm no easing deadlines (their safety polls clamp to 1 Hz after the first
  poll). Panel-open applets remain visible for animation. Clock transient holds
  expire on their own deadline instead of driving 60 fps after smoothing settles.
- A changed available volume device class arms the overflow clock transient
  with the new `volumeByType` colour so the notch ring cross-fades and clears
  with the hold alongside the readout glyph.
- Backend-driven volume and brightness changes on the closed applets crossfade
  the glyph to the value readout and back over `timing.fadeAnim` with
  `timing.fadeEasing`, holding for `appearance.clock.transientHoldMs` through
  the shared `ElementFade` and frame-deadline helpers. Polled or pushed reading
  changes arm the transient; identical polls, pointer-drag display, drag writes
  and open panels do not. A new backend change during the hold updates the
  readout digits and extends the hold without restarting the fade. The shared
  dock applet engine schedules fade and hold deadlines so the dock and greeter
  strip paint the same transient and return idle after it settles.
- Overflow panels route clicks and drags to applet steps; volume and brightness
  panels commit clicks and drags through their applet set commands. Pointer
  motion updates volume and brightness display and targets immediately while
  live backend writes are throttled to one pending value per key at 33 ms on a
  single background writer thread; rapid drags coalesce to the latest value
  and release commits the final value last. Slider release eases to the settled
  value. Overflow auto mode closes after leave grace, panel close animation and
  overflow idle delay, and closing a hidden applet panel opened from an
  auto-revealed band re-arms that collapse deadline.
- Applet domains publish updates through `Backend::poll_updates`: volume,
  brightness, MPRIS, tablet, workspaces, Wi-Fi, Bluetooth, battery store and
  screengrab watchers or background workers queue events and set the shared
  wake flag. Periodic safety probes (volume, workspaces, MPRIS, TLP, power
  profile, Wi-Fi, Bluetooth) run on background worker threads with cached
  values, request coalescing and completion notification so host ticks do not
  wait on subprocesses. `build_media_service` seeds `MediaApp::now_ms` from the
  service runtime monotonic clock at mount and refreshes it before every IPC
  command, so the first media window's placement poll deadline lands in the
  future instead of firing synchronously with stale zero time. Wi-Fi and Bluetooth mutation calls return pending
  immediately and deliver final results through action-result events;
  `setBluetoothEnabled` queues each toggle on the Bluetooth worker and reports
  `bluetoothActionResult` with `action: "setEnabled"`, the requested `enabled`
  value and the provider result. BlueZ agent registration and the Wi-Fi scan
  cache run on background workers. Screengrab publishes recording and
  show-dock state, `startRecording` returns a bool result, and dock reports
  start failure and restores its visibility.
- Bluetooth toggles: selecting the on or off step holds the intended power
  state while the background mutation is in flight, ignores stale cached
  status polls and mismatched pushed status events until a matching pushed
  status confirms the new state, and rolls back to the real backend state with
  the mutation error on failure; rapid repeated toggles queue as separate
  mutations and settle on the last selection.
- Bluetooth throughput sampling reads the first controller's `HCIGETDEVINFO`
  `byte_rx` and `byte_tx` counters on the `bluetoothRate` member. The tracker
  treats an upper-half to lower-half counter drop as 32-bit wrap, re-seeds the
  baseline on reset, scales rates against a 100 kbps floor and 30 s windowed
  maximum, and returns zero rates when the ioctl is unavailable without logging.
  Counters cover aggregate controller traffic, not only audio payload. The closed
  Bluetooth icon draws its connected glyph in
  `appearance.ringColours.volumeByType.bluetooth`; disabled and idle states keep
  the default glyph ink. Connected, idle and disabled states paint no throughput
  rings when throughput is zero, and idle or disabled states never paint them;
  connected rings draw blue download and violet upload overlap rings from
  `appearance.ringColours.bluetoothRate`. Wi-Fi and Bluetooth rate rings use
  the shared ring smoother with zero readings so they ease down to zero on
  frame deadlines when throughput returns to zero, retracting over multiple
  frames instead of clearing on the sample frame; settled zero paints nothing
  and arms no deadline, and zero-to-nonzero ramps start on the next frame.
- Ring values use the shared `tinshell_draw::RingSmoother` optional reading
  default. A `None` reading keeps the ring angle visible and eases it to zero
  on frame deadlines, then hides it; a returning reading grows back from zero.
  Performance CPU, RAM, dGPU usage and VRAM rings pass each reading through it,
  so telemetry loss from suspend, resuming, clientless probes, null fields or
  failed probes fades the dGPU/VRAM rings before the chase spinner starts
  without probing during the fade, and CPU/RAM rings retract and return the
  same way. The greeter shared engine paints the same models and ring layers;
  media progress rings and clock notch layers keep their direct and cross-fade
  drawing where values stay present.
- Overflow mode changes end an active reveal session without opacity fading:
  fan-out entries stay fully opaque and the mode transition waits for the
  normal close and collapse path before its shared movement starts.
  Every overflow transition shares one parametrized implementation in
  `crates/tinshell-dock/src/row/transition.rs` (`OverflowTransition`): the six
  mode changes between Hide, Auto and Show, single or multiple applets
  leaving or returning overflow in Auto, and tablet applet activation and
  deactivation in Auto and Show. Mode transitions choose the revealed applet
  subset (all Show-visible applets for Show; only Auto-visible applets for
  Auto, leaving dial, auto-hidden and tablet-deactivated applets hidden),
  applet visibility transitions run the same grow, migration and eclipse sweep
  for the changed applet subset; after the deferred wait tablet activation
  reveals changed applets under the disc while deactivation hides them at
  their slots before parking them in overflow.
  Reverse transitions evaluate the same geometry and curves backward in time.
  The request persists the target
  `overflowMode` immediately. If the overflow panel or hide reveal fan is open
  or animating, the request queues while the dock stays interactive so the
  user's normal close path (Escape, corner cancel, outside press, panel toggle
  or close, auto-close) closes and settles the overflow applet; no forced
  panel close or fan collapse runs. Once closed and settled, input is blocked
  on the pill, menu and corner layers, hover, touch, panel and overflow
  deadlines clear, and motion starts immediately. Forward reveal phase 1
  grows the pill toward the target layout with a quartic ease-out curve
  (`timing.pillAnim`, skipped at zero distance): Hide transitions move the
  a-edge from the hide slot toward the target a-edge with the b-edge fixed,
  while Auto<->Show and applet visibility transitions grow both pill edges to
  the target layout without moving existing applets faster than the expanded
  edges, and migrate staying applets until the pill stops growing. For
  Auto->Show and applet reveals overflow first reaches the a-most empty slot
  while hidden applets wait there, so an edge can expand empty before its slot
  is revealed. The grown empty area paints as the pill backdrop. Phase 2 sweeps overflow with a cubic ease-out curve; when
  the target puts overflow trailing it starts at the target a-edge and moves
  toward its trailing slot, and when the target is end-aligned Auto with
  overflow leading at the a-edge phase 1 holds overflow at the hide b-side
  while the a-edge grows, then phase 2 sweeps back toward the leading overflow
  slot. Applets taking a dock slot or leaving one stay stationary at their
  final slot while the overflow applet moves across the sweep: expansion
  reveals each stationary applet under the eclipse mask as the disc passes its
  slot, and contraction hides each one under the disc as the disc sweeps back,
  at full opacity with no opacity fade state while painted. Changed applets stay hidden
  through phase 1 and appear on the first sweep frame after the disc passes
  their slot; contraction hides them as the disc passes them, so visual
  activity follows the painted entry: a contracting applet stays active until
  the disc hides it at its slot, and an expanding applet stays paused while
  hidden then resumes on the first painted sweep frame. The pill b-edge stays fixed until overflow reaches it, then tracks
  flush to the target b-edge, and the dock becomes interactive on the final
  flush frame with no synthetic activation. The overflow applet paints on top
  as an occluding moon: each non-overflow applet renders unclipped into an
  isolated group and the group's paint is masked to the complement of the
  overflow disc circle (`icon_size / 2` centred on the overflow box), so the
  portion of any applet underneath the overflow applet is not drawn while the
  overflow applet stays fully painted. No applet pixels or slot lift-hole paint
  inside the disc; the backdrop subtracts each slot hole as a union so
  overlapping eclipse slots cannot toggle an even-odd fill back on. Glyph
  antialias and placement stay those of the unmasked applet. Reverse
  transitions (Show -> Hide, Auto -> Hide) start on the settled target frame
  without an eclipse mask, then move the overflow applet and grow the pill
  edges backward with the same curves and eclipse mask as the reveal, so every
  interior reverse frame matches its mirrored forward frame at 1x and 2x, and
  they settle to Hide. Free applet visibility changes (Auto overflow
  leave/return, tablet activation and deactivation) wait until the overflow
  applet is closed and the reveal fan is fully contracted: while overflow is
  open, expanding or contracting, or another transition is active, the new
  visibility state queues with its pre-change layout baseline, repeated or
  reverted triggers merge, and the shared transition starts after contraction
  settles or from the settling tick flush; interruptions settle immediately
  and clear the queue. Input locks when the deferred movement starts and
  unlocks on settle. The dock and the greeter's
  shared strip painter both draw through this `DockScene` path. Phase durations
  are `timing.pillAnim` per phase through the
  `OVERFLOW_TRANSITION_EVAL_SPEED_FACTOR` constant in
  `crates/tinshell-dock/src/row.rs`, currently 2.0 for half speed; reveal
  expansion and contraction phases, free applet movement and overflow caret
  rotation scale by the same factor, and every transition still advances on
  host frame deadlines at the configured output refresh rate. During reveal
  expansion and contraction the live pill scene arms the overflow disc
  occluder, so applets overlap under the shared even-odd complement mask while
  the overflow applet paints on top; every visible applet paints at full opacity
  through both phases. Direction `a` is the row
  start side and `b` the row end side derived from live `DockGeometry`, so
  horizontal and vertical placements and screen rotation need no hardcoded
  axes. Selecting another mode while a transition request is queued cancels
  the request and applies that mode. Interruptions (config reload, output
  rotation or resize, dock hide, tablet deactivation change, capture change,
  debug or IPC request) settle immediately to the pending or active target
  mode and clear the request and block. Every active overflow transition
  blocks dock input: mode transitions and applet visibility transitions
  (single and multiple overflow moves, and tablet activation or deactivation
  in Auto and Show) block the pill, menu and corner layers, clear hover,
  touch-hold, panel auto-close and pointer-drag state, and close open menus
  when motion starts; input resumes on the settling frame with no synthetic
  activation. Visibility transitions keep syncing live model updates while
  mode transitions keep them deferred. The greeter's shared strip engine also
  blocks pointer and touch-origin input while its entry movement animations
  run, clears the same hover and touch state, and resumes when the strip
  entries settle.
  Regression tests:
  `tinshell-dock/src/row/tests.rs::hide_to_show_grows_pill_a_then_sweeps_overflow_b_with_crescent_occlusion`,
  `tinshell-dock/src/row/tests.rs::hide_to_show_zero_distance_phase_skip_and_start_end_alignment`,
  `tinshell-dock/src/row/tests.rs::hide_to_show_reveals_stationary_applets_under_occluding_disc_and_catches_up_b_edge`,
  `tinshell-dock/src/row/tests.rs::overflow_contraction_hides_stationary_applets_as_the_disc_passes`,
  `tinshell-dock/src/row/tests.rs::overflow_expansion_matches_reverse_frames_with_stationary_applets`,
  `tinshell-dock/src/row/tests.rs::free_applet_movement_waits_for_overflow_panel_close_and_contraction`,
  `tinshell-dock/src/row/tests.rs::visibility_trigger_during_active_movement_defers_and_interruption_clears_it`,
  `tinshell-dock/src/host/tests.rs::free_applet_movement_waits_for_overflow_close_and_unlocks_on_settle`,
  `tinshell-dock/src/row/tests.rs::overflow_transition_activity_stays_active_until_contracted_and_resumes_on_expansion`,
  `tinshell-dock/src/row/tests.rs::overflow_transitions_settle_idle_across_positions`,
  `tinshell-dock/src/row/tests.rs::hide_to_show_blocks_hits_and_handles_orientation_and_interruptions`,
  `tinshell-dock/src/row/tests.rs::hide_to_show_waits_for_reveal_fan_settle_without_force_close`,
  `tinshell-dock/src/row/tests.rs::hide_to_auto_reveals_only_auto_subset_with_swapped_curves`,
  `tinshell-dock/src/row/tests.rs::reverse_transitions_match_forward_frames_with_swapped_curves`,
  `tinshell-dock/src/host/tests.rs::hide_to_show_waiting_queues_until_user_close_then_blocks_input`,
  `tinshell-dock/src/host/tests.rs::hide_to_show_pending_request_cancels_when_hide_reselected`,
  `tinshell-dock/src/host/tests.rs::hide_to_show_resize_interrupt_settles_show_and_clears_block`,
  `tinshell-dock/src/host/tests.rs::auto_and_reverse_transitions_wait_for_overflow_close_and_interrupt_to_target`,
  `tinshell-dock/src/host/tests.rs::auto_to_show_waits_for_overflow_close_then_blocks_and_settles`,
  `tinshell-dock/src/host/tests.rs::applet_visibility_movement_blocks_pointer_touch_wheel_and_click_until_settle`,
  `tinshell-dock/src/host/tests.rs::tablet_applet_visibility_movement_blocks_input_in_auto_and_show`,
  `tinshell-greeter/src/app_tests.rs::strip_visibility_movement_blocks_pointer_and_touch_until_settle`,
  `tinshell-dock/src/host/tests.rs::overflow_transitions_advance_at_output_refresh_rate_at_2x_evaluation_speed`,
  `tinshell-dock/src/row/tests.rs::auto_to_show_grows_both_edges_symmetrically_and_eases_cubic_sweep`,
  `tinshell-dock/src/row/tests.rs::auto_to_show_expands_empty_edges_away_from_staying_applet`,
  `tinshell-dock/src/row/tests.rs::auto_show_reverse_frames_match_forward_across_positions_and_rotation`,
  `tinshell-dock/src/row/tests.rs::multiple_auto_applet_leaves_and_returns_stay_still_under_eclipse`,
  `tinshell-dock/src/row/tests.rs::tablet_applet_activation_and_deactivation_use_shared_transition_in_auto_and_show`,
  `tinshell-dock/src/host/tests.rs::hide_to_show_live_paints_only_uncovered_crescent_at_first_reveal_and_halfway`,
  `tinshell-dock/src/host/tests.rs::overflow_expansion_and_contraction_live_scenes_mask_applets_under_overflow_disc`,
  `tinshell-dock/src/row/tests.rs::reveal_and_collapse_share_single_applet_animation_timeline`,
  `tinshell-dock/src/render.rs::overflow_expansion_and_contraction_paint_full_opacity_outside_eclipse_mask`,
  `tinshell-dock/src/render.rs::hide_to_show_frames_paint_growing_pill_and_crescent_reveal`,
  `tinshell-dock/src/render.rs::crescent_occluder_masks_applet_progression_at_1x_and_2x`,
  `tinshell-dock/src/render.rs::hide_to_show_eclipse_mask_draws_only_uncovered_crescent_at_1x_and_2x`,
  `tinshell-dock/src/render.rs::hide_to_show_crescent_occluder_tracks_disc_at_1x_and_2x`
  and
  `tinshell-dock/src/render.rs::four_overflow_transitions_match_reversed_frames_and_eclipse_at_1x_and_2x`,
  `tinshell-dock/src/render.rs::overflowed_applets_eclipse_under_disc_with_overflow_on_top_at_1x_and_2x`,
  `tinshell-dock/src/render.rs::auto_show_transitions_match_reversed_frames_and_expand_applets_at_1x_and_2x`.
- Applet visual activity follows rendered row visibility (`DockRow::applet_activity_visible`,
  `LiveModels::sync_activity_visibility` and `LiveState::sync_activity_visibility`).
  An applet moving into hiding keeps its visual animation, easing and frame or
  progress deadlines until its row entry is hidden, then pauses with no model
  or live deadlines; an applet leaving overflow stays paused while hidden and
  resumes activity and deadlines on the frame it becomes painted. Mode
  transitions, single and multiple overflow moves, and tablet activation and
  deactivation share this gating in the dock host and the shared greeter
  engine, while background backend polling and state updates stay active.
  Regression tests:
  `tinshell-dock/src/row/tests.rs::transition_activity_follows_visibility_for_mode_paths`,
  `tinshell-dock/src/row/tests.rs::transition_activity_follows_visibility_for_applet_moves_and_tablet`,
  `tinshell-dock/src/host/tests.rs::mode_transition_gates_visual_activity_by_entry_visibility`
  and
  `tinshell-greeter/src/app_tests.rs::strip_activity_pauses_only_when_applets_finish_hiding_and_resumes_when_visible`.
- Move mode uses absolute pointer reconstruction for drag and incremental touch
  motion; position and overflow mode persist in the state store. Exiting move
  mode clears any overflow panel growth, restores the overflow entry slot and
  requests the restored pill extent through the layer bridge. A layer
  `Configure` only clears `awaiting_resize` and updates the dock's configured
  pill extent when its size matches the current binding, so a stale collapsed
  configure cannot clear the wait or present the expanded band early.
  Regression test:
  `tinshell-dock/src/host/tests.rs::move_exit_waits_for_configured_pill_extent_before_presenting_larger_band`. Pointer and
  touch double presses inside 400 ms cancel move mode; a motion past the drag
  dead zone clears the press for both inputs. Cancelling in place re-arms the
  router so the applet under the stationary cursor opens immediately instead
  of waiting for a leave and re-entry.
- Pointer motion crossing applet slots opens the new target immediately, while
  a bare enter still waits the 60 ms tap guard; a circular capture-region gap
  delivers leave then enter, and a pointer moved between applets within
  `SWEEP_GAP_MS` (250 ms) opens the new applet immediately like motion. A fast
  sweep across the row activates each crossed applet. Continuous sliders track
  the raw drag value
  in display while the committed target stays quantized by the applet step;
  volume and brightness drags keep fractional display, subpixel pill and icon
  geometry, and quantized readouts and commands under pointer control, with
  backend readings blocked from starting an external glide during the drag;
  unchanged polls do not reset a drag target, battery release keeps its local
  cap target instead of reading stale sysfs, and workspace polls use the live
  dock config. Volume and brightness readouts and the clock transient dial use
  `Canvas::draw_digits` to centre on a fixed tabular cell measured from a
  same-length zero reference, so digit ink width changes do not move the
  readout between values; other glyphs keep Cairo ink centring. Regression
  test: `tinshell-draw/src/lib.rs::digit_readout_origin_stays_equal_across_glyph_ink_widths`.
  The volume domain resolves the sink class from the sink node's `device.id`
  and `wpctl inspect <id>` properties (`device.bus`, `device.form-factor`),
  falling back to the node properties, so Bluetooth sinks map to
  `volumeByType.bluetooth` blue instead of the speaker green.
- Screengrab settings option rows carry the hovered row flag for every clickable
  row, so row highlight and muted right-hand status labels track the same row
  hit geometry as clicks; hovered non-active rows paint muted status labels in
  the menu text colour, active rows keep their active paint, and inline entry
  rows brighten only their right-aligned value. Inline entry labels such as
  Save folder paint at the menu font size; the `~/Pictures/ScreenCaptures`
  capture directory expands a leading `~/` against the app env home. A wifi,
  bluetooth or capture panel
  pinned by its open menu ignores hover switching to another applet until that
  menu closes; hover routing still updates the hovered applet and closing the
  menu clears the stale hover target and pointer sample so the next motion
  opens it without a leave and re-enter.
- Dock menus scroll with the wheel and paint the shared thin
  `ScrollbarSpec::dock_menu` overflow-only proximity strip in the gutter without
  a wider rectangle, track or overlay cue; the spec is non-interactive so clicks
  and wheel routing stay on row hit geometry and fitting or closed menus stay
  idle. Their
  right-hand values align on one logical advance edge across status labels and
  inline entries. Touchpad scroll samples feed the shared flick engine while
  wheel notches stay discrete, and a panel backed by a menu or option visit
  stays pinned through leave grace until the visit settles or the menu closes
  deliberately. The menu layer stays a fixed centred
  `MenuShellGeometry` shell; open menus paint their measured panel inside it
  and sync the panel input region, and closed or empty menus clear the input
  region. Dock menus fade in from transparent to full and fade out before their
  layer clears, over `timing.menuFade` with the dock ease-out curve and
  frame-deadline scheduling; reopening or switching mid-fade starts from the
  current opacity, logical close state and the input region clear immediately
  when closing starts while the closing ghost stays painted, and the fade
  settles idle when complete. Regression tests:
  `tinshell-dock/src/host/tests.rs::menu_fade_in_and_out_follow_configured_timing`,
  `tinshell-dock/src/host/tests.rs::menu_fade_reopen_and_switch_keep_current_opacity`,
  `tinshell-dock/src/host/tests.rs::menu_fade_schedules_frame_deadlines_and_settles_idle`,
  `tinshell-dock/src/host/tests.rs::menu_fade_input_region_and_pointer_clicks_follow_open_and_close`,
  `tinshell-dock/src/host/tests.rs::all_menu_kinds_render_fade_opacity_and_settle_blank`,
  and
  `tinshell-dock/src/menu/tests.rs::menu_render_scales_alpha_with_opacity_and_suppresses_zero`.
  Panel sync updates the input region and `window_content_generation`
  together.
- The screengrab disc follows option selection like Wi-Fi and Bluetooth: a click
  or drag snaps the disc to the selected option briefly and then glides back to
  its resting slot. Its resting slot is the default slot after an action option
  click, the recording glyph while recording is active, and the settings slot
  while `ScreengrabSettings` is open; closing the menu returns it to the
  recording or default slot. Dock lockSession and power action clicks leave the
  step disc at its default slot, while the active lockSession inhibit glyph
  stays on slot 0. All step applets route pointer drags through the shared
  `StepLive::drag_to` / `start_snap` path; resting-slot sync is skipped while a
  drag is active, so Power and lockSession discs follow the pointer without
  mid-drag snap-back, commit the rounded selected action on release and glide
  back to slot 0 afterward. LockSession Sleep selection toggles the inhibit glyph
  optimistically and holds the desired state until a matching pushed
  `isInhibitActive` confirms it; stale polls and mismatched pushes are ignored
  while pending, a failed acquire rolls back to the confirmed state, and rapid
  repeat toggles keep the latest intent.
- Dock output events recompute pill row offsets, layer specs, capture region
  and menu or overlay geometry from logical output size, including rotated and
  flipped transforms, while keeping the persisted dock position unchanged.
  Move mode resets drag and snap offsets to the current placement when the
  logical screen size changes. Output selection prefers the layout origin, then
  largest logical area, then lowest id, and falls back on removal. Vertical dock
  positions stack the screengrab overlay buttons vertically inside the logical
  screen. Fractional-scale arithmetic uses `logical_output_size_at_scale` when
  a fractional scale is available; `OutputInfo.scale` is still integer-only.
- `ValueTick` and `RingSmoother` advance one eased frame per host tick and
  rebase after a missed frame deadline
  instead of catching up multiple steps in one tick. A 40 to 70 walk takes 143
  frames and a 70 to 50 walk 127 frames at 60 fps.
- Workspace applet has ten steps covering workspaces 1 to 11; dispatch fires
  once on release; the event stream line carries the workspace id and skips
  `hyprctl`.
- Battery: the machine charge cap is observed across greeter and dock; drift
  heal reapplies intent; an explicit set writes the intent file; a denied read
  never seeds 100. The low-battery warning latch raises a notification on
  descent past threshold and resets; the fully charged counter resumes from the
  machine stamp.
- Applets socket accepts only the typed framing, denies unauthenticated and
  wrong-member access, keeps owner-only mutators except brightness write, and
  fails closed on an unresolved member.
- Media applet and volume applet read MPRIS and WirePlumber state; backup
  hardware sources include sysfs and proc for battery, CPU, RAM, temperature,
  brightness, uptime and GPU state; NetworkManager D-Bus, BlueZ D-Bus, UPower
  power profiles, TLP, logind inhibit and power actions, tablet helper reading
  `EVIOCGSW`, and uevents for power supply and backlight. The dock clock reads
  local wall time from the system TZif offset (`tinshell-app::localtime`) and
  renders 24-hour HH/MM digits with no date; notch and text cross-fades, record
  blinks in parked overflow and menu spinners run on frame deadlines. Clock
  notch layers scale each layer's shadow with its fade alpha and paint idle
  ticks only where the incoming run is unlit, and the overflow icon applies its
  passed clock fade once.
- The CPU domain reports `cpuUtilization` as the interval between consecutive
  `/proc/stat` samples and seeds its baseline on the first call, so performance
  rings reflect live load rather than the since-boot average.
- External tools used: `grim`, `slurp`, `wf-recorder`, `wl-paste`, `wl-copy`,
  `qalc`, `notify-send`, `hyprctl`, `systemctl`, `systemd-run`, `loginctl`,
  `brightnessctl`, `ydotool`, `wtype`, `yad`, `zenity`, `sudo`, `python3` and
  `awww`.

Boot splash:

- Missing or failed splash falls through to the systemd console agent; a masked
  splash unit starts the text prompt fallback; frame and mark placement match
  the config. Prerequisite checks report missing assets instead of falling
  through silently.

Keyboard and installer:

- `keyboard.enabled` defaults to false in config defaults and the keyboard gate
  starts disabled. On enabled mount the keyboard app adopts `layout` and
  `showMode` from state, migrates the legacy config keys, and prunes them from
  config so reload succeeds under the closed schema.
- The keyboard app consumes the shared tablet helper stream, wakes the host on
  each helper line, and releases its subscription when disabled. Keyboard resize
  bindings keep the input region on the currently configured surface until
  Configure settles a new frame height, then anchor the region to the
  configured panel; taller configured surfaces offset pointer and touch
  coordinates by the panel top.
- The installer runs `loginctl enable-linger` for the session user so the boot
  warm service runs at login.

## Build, test and checks

```bash
cargo fmt --all -- --check
cargo clippy --offline --all-targets -- -D warnings
cargo check --offline --workspace --all-targets
cargo test --offline --workspace --no-fail-fast
cargo llvm-cov --offline --workspace --lcov --output-path coverage/lcov.info
cargo llvm-cov report --summary-only
bash scripts/check-scripts.sh
bash scripts/tests/run.sh
python3 scripts/check-paths.py
bash scripts/check-hypr-rules.sh --target /tmp/tinshell-rules-check
bash scripts/check-builds.sh
bash scripts/build-all.sh --dry-run
bash scripts/check-builds.sh --dry-run
bash scripts/check-palette.sh
```

`scripts/build-all.sh` takes an exclusive lock at `target/.build-all.lock`
while building and writing the release stamp and binary artifacts;
`scripts/check-builds.sh` without `--dry-run` requires that stamp to match the
current sources. Run `scripts/build-all.sh` before installing. Release
binaries are stale when their stamp no longer matches the tree.
`scripts/check-paths.py` checks tracked text files for checkout location and
portability hits and reports stale allowlist entries. Development builds use
`[profile.dev] debug = "line-tables-only"` with
`[profile.dev.package."*"] debug = false`; the eight `tinshell-cli` binaries set
`test = false`; `scripts/check-scripts.sh` runs shellcheck in bounded parallel
batches of eight with deterministic script-order reporting; and
`scripts/build_stamp.py` also stamps `.cargo/config.toml` and the invoking
user's cargo config as `user-cargo-config.toml` when present.

`scripts/check-palette.sh` runs `tinshell-palette` from `TINSHELL_BIN_DIR`,
target/release or target/debug; it exits 2 when no binary exists.
`scripts/check-hypr-rules.sh` renders the fragments to a target directory and
fails on duplicate keys or stale fragments.

The CI `coverage` job installs `cargo-llvm-cov` and writes `coverage/lcov.info`
and `coverage/summary.txt` artifacts without repository secrets. The eight
`tinshell-cli` binaries set `test = false`, so cargo skips their unit targets;
the integration suite builds and runs them and their sources stay in the lcov
report. `.github/workflows/release.yml` runs on matching `v*` tags, repeats the
checks and release build, packages the release binaries with checksums and
creates the GitHub Release from `CHANGELOG.md`.

## Writing style

Write plain, short sentences. One idea per sentence. In docs, contractions are
fine. In code comments, state what the code does or one non-obvious reason or
trap. Do not write a comment longer than about three lines; move the rest to
this file or the owning crate's documentation. Do not restate a function name
in a comment.

Do not use inflated labels for important pieces, joinery metaphors for
connections, claims that one place is the only authority, intensifiers that
justify a choice, bug-group phrasing, ALL-CAPS emphasis, bold labels inside
comments, or long em-dash chains. Name
parts of the system by what they do. Do not put a manifesto at the top of a
file. Comments and docs state what exists and how it works; they do not record
history, dates or removed code.

Use Canadian English: colour, behaviour, favour, honour, neighbour, centre,
grey, cancelled, labelled, dialogue, catalogue, defence, licence; use -ize
endings, never -ise. Write "artifact". Keep API names, protocol names, CSS and
GTK keys, and identifiers exactly as their owners define them.

Write the project name lowercase as `tinshell` in prose, UI labels, window
titles and docs. Keep uppercase only for environment variables and identifiers
as their owners define them, such as `TINSHELL_*` variables and protocol keys.
Right: `tinshell annotate`. Wrong: `TINSHELL Annotate`.

Commit messages use `type(scope): lowercase imperative subject`, at most 100
columns, no trailing period. The body explains why the change is needed in
terms of the code. One trailer only: `Co-Authored-By: deepseek-flash`. Never
include a date, home path, hostname, credential or how the problem was found.

## Code quality goals

These are goals and suggestions for new code and refactors, not strict rules.
Use judgement when a case does not fit. Existing behaviour contracts in this
file still define what the shell does.

Clarity and ownership:

- Prefer clear code over clever code. A reader should be able to tell what a
  function does from its name and types without tracing unrelated modules.
- Give each type and function one clear responsibility. A function that needs
  "and" in its name, or has to coordinate several unrelated layers, is a
  candidate to split at a tested seam.
- Keep functions readable and short where practical. When a parameter list
  grows, pass a small options struct or introduce a named state type instead
  of adding more booleans and flags. A boolean that changes behaviour is often
  clearer as an enum with named variants.
- Put shared code in the crate that owns the behaviour. If two apps need the
  same directory rule or drawing helper, move it into the shared crate they
  already depend on. An adapter is appropriate at a real external boundary,
  such as another process, D-Bus or an FFI library, not as a facade that keeps
  old call sites unchanged or mirrors another owner's interface.
- Keep user-visible behaviour consistent across apps and surfaces. Reuse the
  shared UI components and house conventions before adding a local variant.
  Preserve deliberate reference paths, such as the GTK/Pango/Cairo comparison
  renderer and `v1_reference_glyphs`, because they anchor parity checks.
- Prefer deleting dead code and unused dependencies over keeping them for
  possible future use. Avoid speculative abstractions for implementations or
  callers that do not exist. Before adding a dependency, check whether the
  standard library, an existing workspace crate or a few lines of code covers
  the need. Keep dependencies minimal and patched; check for advisories and
  stale versions when touching the lockfile.

State and boundaries:

- Make invalid states hard to represent. Parse config, saved state and IPC
  payloads into validated types at the edge, then let domain code work with
  values that already satisfy their invariants. Avoid passing raw strings,
  sentinel numbers or loosely related booleans deep into the core.
- Validate at trust boundaries: file paths, config and state files, clipboard
  and drop payloads, IPC frames, D-Bus calls and external command output.
  Handle errors explicitly with the error category and exit code the caller
  expects. Do not discard a fallible result silently; an ignored error needs a
  comment saying why the failure is harmless or an explicit fallback path.
- Keep side effects and external services behind small traits or injected
  values where tests need to substitute them. The host runner, timer queue and
  service traits already show the pattern: tests pass fakes or explicit
  timestamps rather than touching the live desktop.
- Encapsulate `unsafe` behind a safe abstraction in the crate that owns the
  dependency. Keep each block narrow, uphold its pointer, lifetime and thread
  invariants, and write an accurate `// SAFETY:` comment that names the
  guarantee. Ordinary application code should not need `unsafe` to reach the
  same behaviour.
- Suppress a lint rarely, and only after fixing the code shape. If a platform
  constraint forces an exception, scope the `#[allow(...)]` to the smallest
  item and explain why in a comment. Splitting a function or passing a struct
  is usually better than adding a suppression such as
  `#[allow(clippy::too_many_arguments)]`.

Verification and performance:

- Write deterministic tests that pin observable behaviour, not implementation
  details. Use temp directories, injected clocks and event timestamps, fake
  runners and explicit deadlines instead of sleeps and wall-clock races; a
  timing assertion that depends on machine speed is likely to flake.
- Add a regression test with each behaviour fix, named for the behaviour it
  protects, as the existing `tinshell-files` and `tinshell-dock` tests do. For
  visual changes, include a headless render or layout check that confirms
  geometry, colours and text metrics at 1x and 2x where relevant.
- Measure before optimizing. Keep idle paths event-driven and idle-cheap: wake
  on input, service events or real deadlines rather than polling on a timer,
  and avoid arming frame deadlines when nothing is animating. Use the GPU path
  only where its output stays pixel-identical to Cairo, keep caches bounded and
  key them on every input that changes the result, including size, scale and
  modification time.
- Keep docs and contracts in sync with behaviour. When a config key, state
  field, IPC command, layout rule or interaction changes, update this file, the
  crate's defaults and schema, help text and tests in the same change.
- Run the repository's real checks locally before pushing: formatting, clippy,
  workspace tests, script checks, path checks and the relevant build or palette
  gates from Build, test and checks. A successful compile is not the whole gate.
