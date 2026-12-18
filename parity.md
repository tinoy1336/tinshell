# Parity checklist

This checklist covers the behaviour of tinshell v1 that tinshell v2 must
provide. Each row has a status. Start every row at `not-started`; change it only
with the feature test name and, for rendered items, the pixel comparison
result. Status values are `not-started`, `in-progress`, `done` and `blocked`.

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
differing pixels and no tolerances.

## Milestone 5 audit evidence

The manifest has 525 scenarios: 369 have committed reference captures and 156
remain `scaffold`. All 369 captured scenarios were rendered from the current
workspace binaries with `FONTCONFIG_FILE=harness/fixtures/fonts/fonts.conf` and
an isolated `XDG_CACHE_HOME`, then compared with `harness/target/debug/pixdiff`
against `harness/expected/v1/`. The run reported 369 PASS, zero differing
pixels and exact manifest dimensions. The three milestone 5 captures are
`applet-screengrab-hover-1`, `launcher-bang-search` and
`launcher-bang-preview`. The 156 scaffold rows have no reference image and each
row is classified by its reference-behaviour or capture-limit reason in
`harness/README.md`. No row in this checklist is marked `done`: the full
525-scenario matrix is not captured, real compositor validation has not run,
and host installation and switchover have not run. `in-progress` means code and
crate tests exist and, where rendered, the captured scenarios in that area
pass; row-specific proof is not recorded for every item.

| Family | Captured rows | Total rows | Render entry | Pixel result |
| --- | --- | --- | --- | --- |
| dock, applets and slice clocks | 239 | 304 | `dock-render`, `tinshell-slice render` | 239/239 zero diff |
| annotate | 11 | 14 | `annotate-render` | 11/11 zero diff |
| clipboard | 9 | 17 | `clipboard-render` | 9/9 zero diff |
| files | 11 | 12 | `files-render`, `tinshell-slice render` for `files-card-default` | 11/11 zero diff |
| greeter | 6 | 14 | `greeter-render` | 6/6 zero diff; strip unit test passes |
| keyboard | 7 | 24 | `keyboard-render` | 7/7 zero diff |
| launcher | 13 | 30 | `launcher-render` | 13/13 zero diff |
| media | 4 | 11 | `media-render` | 4/4 zero diff |
| notes | 5 | 9 | `notes-render` | 5/5 zero diff |
| notifications | 26 | 37 | `notifications-render` | 26/26 zero diff |
| polkit | 3 | 5 | `promptd-render` | 3/3 zero diff |
| portal | 11 | 12 | `portal-render` | 11/11 zero diff |
| promptd | 24 | 36 | `promptd-render` | 24/24 zero diff |

Verification run results: `cargo fmt --all -- --check` exit 0;
`cargo clippy --offline --all-targets -- -D warnings` exit 0;
`cargo check --offline --workspace --all-targets` exit 0;
`cargo test --offline --workspace --no-fail-fast` exit 0 with 1423 tests
passed across 81 suites; `cargo test --offline --manifest-path harness/Cargo.toml`
exit 0 with 3 tests passed; `harness/tests/smoke.sh --v1-root <old tree>`
passed with 23 zero-diff family captures and both failure-path checks;
`scripts/check-scripts.sh` exit 0 with 59 scripts; `scripts/tests/run.sh` exit 0
with all shell checks and 16 Python tests passed; `python3 scripts/check-paths.py`
exit 0 with 0 hits in 605 tracked text files;
`scripts/check-hypr-rules.sh --target /tmp/tinshell-rules-check` exit 0 with 14
fragments; `scripts/build-all.sh` exit 0 and `scripts/check-builds.sh` exit 0
with current release binaries and source stamp over 415 source files;
`scripts/build-all.sh --dry-run` and `scripts/check-builds.sh --dry-run` exit 0;
`scripts/check-palette.sh` exit 0 with carriers current at revision 2575377;
`scripts/check-emoji.sh` exits 2 without `--source`;
`scripts/check-boot-splash.sh` exits 1 because `/efi/grub/bgrt-splash.bmp` is
missing on this host and exits 0 with a prepared `TINSHELL_SYSROOT`. Isolated
staging rehearsal passed `install-user.sh --skip-xdg`, `install-root.sh
--no-boot`, `switchover.sh apply --user-only` and `switchover.sh rollback`
with scratch HOME, sysroot and fake tool wrappers; no host unit, package,
compositor or installed config path was touched.

Live host validation ran in an isolated environment: private fake Wayland
compositor socket `v2-probe`, private `dbus-daemon`, private `HOME`,
`XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME` and
`XDG_RUNTIME_DIR`, development instance `v2probe`, and no production display or
bus. `tinshell-host internal-serve --set dock,notifications,promptd,portal
--name v2probe` mapped three dock layer windows (394x140 pill, 560x296 menu,
160x160 corner) with committed buffers; `tinshell-route --no-start dock ping`
answered `pong`; `notifications show-centre` mapped the centre and a fake seat
Escape key destroyed the window; `promptd input` mapped the dialog, fake
keyboard events typed `abc` and Return replied `abc`; a private-Bus `OpenFile`
call mapped the portal XDG window, pointer hover and double click selected
`alpha.txt` and replied code 0 with its file URI. The run exposed a host stall:
`SessionBus::set_read_timeout` passed a zero duration to the socket, which
Linux treats as a blocking read, so notifications daemon polling blocked the
host before its Wayland queue was served. Zero timeouts now use non-blocking
reads; test `zero_read_timeout_returns_would_block_without_blocking`. Portal
chooser pointer input now routes through `WindowApplication`: hit testing for
header buttons, breadcrumbs, places, rows, preview divider, action buttons and
modal buttons, hover rendering, row selection and double-click accept, scroll
and divider drag. Integration tests: `portal_window_routes_pointer_hover_selection_and_accept`
and `portal_pointer_clicks_header_toggle_and_cancel_button`. Portal touch
events route through the same bridge: touch down hit-tests and presses, touch
motion drags only an active preview divider, touch up ends a drag and cancel
resets hover and drag state; tests
`touch_tap_selects_and_double_tap_accepts_file_through_bridge` and
`touch_drags_preview_divider_and_cancel_ends_drag_through_bridge` pass.

Known gaps: the 156 uncaptured scenarios cover dock hover, press and move
states, additional dock menu and applet variants, launcher and notification
extras, promptd variants, keyboard layouts, portal loading, media video states,
greeter preview and strip, and lazy app edge states; each row carries its
reason in `harness/README.md`. Live validation used a fake Wayland compositor,
so real compositor configure, layer-shell keyboard interactivity, XDG
popup/parent behaviour and libinput/tablet/touch delivery remain unverified. The
host marks every bridged window dirty each loop and the fake compositor recorded
dock redraws at loop cadence. Host installation, compositor reload and host
switchover have not run; the isolated staging rehearsal passed. External host
inputs remain absent: the Unicode emoji-test source and CLDR annotations,
`/efi/grub/bgrt-splash.bmp` and `/etc/pam.d/astal-auth`. No tracked build
artifacts or scratch files remain in the tree.

## Surfaces, apps and modes

| Item | Required behaviour | Status |
| --- | --- | --- |
| Dock layer window | One window per monitor, band height equal to `layout.pillHeight`, applet row, backdrop pill, input region, panel overlays, placement edges and margins, move mode, touch and tablet handling. | in-progress |
| Launcher window | Layer window with query entry, result list, preview row, emoji grid, centred vertical placement, scroll handover, insertion path and clipboard restore. | in-progress |
| Notification popup overlay | Full-screen overlay whose input region is the card column; newest-first stack, urgency tiers, default popup timeouts of 15 s normal and 8 s low, critical visibility, DnD and inhibitor suppression, card actions, swipe and close, artwork and body markup. | in-progress |
| Notification centre | Width 500 with content height between 220 and 600 following content; history list, grouping, clear, inhibitors control, scroll cap at `centre.maxHeight`, keymode exclusive while open, blur and close behaviour. | in-progress |
| Notification daemon | Own `org.freedesktop.Notifications`, ignore client timeout, resolve and forget entries, history memory, action handlers, persistence of unresolved entries in gsettings. | in-progress |
| Keyboard window | `keyboard-main` layer window, standard and thumbs layouts, key scale, repeat, modifiers, shift and caps state, show modes, touch and tablet behaviour, key injection through ydotool. | in-progress |
| Keyboard gate | `keyboard.enabled` read at startup; default is false in tinshell v2 as an approved divergence from the tinshell v1 effective default of true; disabled mode registers only the stub reply and imports no keyboard code. | in-progress |
| Clipboard capture loop | Resident capture gated on `clipboard.capture`, `wl-paste` probes with timeout, flavour selection order, GIF before PNG, own-echo 500 ms filter, content hash duplicate promotion, image and thumbnail storage. | in-progress |
| Clipboard picker | Searchable history, pinned rows, pin and delete controls, preview route, persist-images toggle, Escape and outside-click dismissal, keyboard bindings in capture phase. | in-progress |
| Promptd dialog | Single reused centred layer window; ask, approve, input, confirm, choice and form kinds; focus on map; Return and Escape; path autofill; scrolling lists; spinner and lock during validation; cancel and error handling, including visible approve payload `error` text. | in-progress |
| Promptd sudo approval | `cacheValid` handling, local `sudo -n -v` fallback, password validation through libpam using the `astal-auth` service, cache re-check lock, red mask and error message, three attempts then `auth-failed`, 0600 password file with newline. | in-progress |
| Polkit agent | Register and unregister on system bus, `unix-session` subject with active graphical session id from both status and register replies, held `BeginAuthentication` reply, PAM helper socket conversation at `/run/polkit/agent-helper.socket`, cancel and failure replies, one auth at a time, no password logging. | in-progress |
| Portal FileChooser | Own impl name, `OpenFile`, `SaveFile` and `SaveFiles` with deferred inline reply, Request `Close`, option unpacking, shared card listing, places rail, preview pane, multi-select, save-name and overwrite guards, `SaveFiles` collision check. | in-progress |
| Portal `.portal` and `portals.conf` | Install backend id `tinshell-portal`, prefer `FileChooser=tinshell-portal` without clobbering other keys, no session-bus activation file for the impl name. | in-progress |
| Notes windows | One frameless window per note, auto-save debounce, Ctrl+S save target, Ctrl+Shift+S save-as, Ctrl+Shift+T reopen, Ctrl+Z and Ctrl+Y history, title rules, storage cap prune by real mtime, session restore with geometry and workspace. | in-progress |
| Notes session store | Persist open notes, closed-note stack with geometry and per-note save targets in `notes/state.json`; per-note history files; restore gating and ownership. | in-progress |
| Files browser windows | Multi-window browser with per-window navigation, listing generation and cancellable loads, directory monitors, sorting, hidden filter, view columns, path bar, preview pane, mkdir, rename, trash, reveal, open-with-default. | in-progress |
| Annotate windows | One window per open image, image decode, canvas zoom and pan, tool selection, strokes, text, colour history, popovers, save to suffix, copy to clipboard, multi-window registry, close teardown. | in-progress |
| Media windows | One window per media item or ring, viewer with zoom and animated GIF/WebP frames, playbin3 transport with audio and video, playlist, MPRIS player, status and debug reads, cascade titles, close teardown. | in-progress |
| Greeter login | Greetd login screen in its own compositor, user and session selection, last-user persistence, PAM submit and retry through the unchanged `/etc/pam.d/greetd` stack including `pam_gnome_keyring`, error message mapping, caps lock warning, handoff script on success, session environment through `start_session`. | in-progress |
| Greeter lock | In-session session lock through ext-session-lock protocol, PAM authentication of process owner through system libpam, unchanged PAM stack, no greetd or handoff, no last-user state file, same card UI and applet strip. | in-progress |
| Greeter preview | Windowed prototype for login and lock cards with the real applet strip, no greetd, PAM or session lock. Preview development mode accepts `1`, `login` and `lock`; the old harness mode is replaced by the Rust test and pixel harness. | in-progress |
| Greeter applet strip | Shared applet renderer on an embedded row, local domains for pre-session readings including volume and power-supply events, volume reports no sink before login, socket reads for session domains, charge cap shared with session, logind power actions. | in-progress |
| Session-transition overlay | Full-screen scrim for lock and logout transitions, compositor blur and no animation, held until the next surface paints. | in-progress |
| Boot screen | Initramfs passphrase screen: retained C program, external asset contract and prerequisites, committed images, fade steps and timing, LUKS ask-password integration, frame restore, mark reveal, fallback to text prompt. | in-progress |
| Desktop entries | Four entries installed with tree path substitution, mime types and `xdg-mime` defaults, markdown only for notes, directory only for files, no mime type for annotate, concrete media types. | in-progress |
| Launcher sources and bangs | App, path, URL, time, units, calculator, bangs, emoji sources; query dispatch rules; cancellation of pending async work; about 60 bangs; emoji mode, recents and ranking. | in-progress |

## Applets and dock row

| Item | Required behaviour | Status |
| --- | --- | --- |
| Dock row | Config-driven applet order, slot layout, eager grow and lazy shrink, segmented backdrop, input region, single-open panel hub, panel placement, panel close grace, reopen in place, deactivated applets. | in-progress |
| Dock pointer and touch | Geometric pointer router, device-based touch detection, touch-open origin, tablet auto-close timer, touch interaction span, release routing, no-hover behaviour, move mode drag increments. | in-progress |
| Dock applet crossing | Birth intro alpha, declared element cross-fades, value tick for numeric readouts, shared drawing helpers, Cairo draw path. | in-progress |
| Dock overflow | Overflow dial and clock, auto, show and hide modes, reveal fan-out, overflow idle timer, move-mode entry, deactivated applet gate. | in-progress |
| Clock | Analogue, clean and digital modes; stacked and one-line digital layout; tick dials; transient volume and brightness readouts; battery idle readout; reappear and hold timings; clock text and colours. | in-progress |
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
| Applet backend domains | Battery, bluetooth, brightness, CPU, fs, media window, MPRIS, network, power, power profile, power-supply events, screengrab, screengrab naming, system, tablet, TLP, volume, wifi and workspaces domains with the same members and error envelope. | in-progress |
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
| `<instance> debug frames` | Measure frame cadence on demand. | in-progress |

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
| `appearance.cardColour` | in-progress |
| `appearance.cardAlpha` | in-progress |
| `appearance.textColour` | in-progress |
| `appearance.accentColour` | in-progress |
| `appearance.selectionColour` | in-progress |
| `appearance.hoverColour` | in-progress |
| `window.defaultWidth` | in-progress |
| `window.defaultHeight` | in-progress |
| `tools.lineWidth` | in-progress |
| `tools.fontSize` | in-progress |
| `tools.colours` | in-progress |
| `export.suffix` | in-progress |
| `export.copyToClipboard` | in-progress |

### clipboard

| Key | Status |
| --- | --- |
| `capture` | in-progress |
| `maxEntries` | in-progress |
| `persistImages` | in-progress |
| `window.width` | in-progress |
| `window.maxWidth` | in-progress |
| `window.maxHeight` | in-progress |
| `appearance.cardRgb` | in-progress |
| `appearance.cardAlpha` | in-progress |
| `appearance.radius` | in-progress |
| `appearance.ink` | in-progress |
| `appearance.muted` | in-progress |
| `appearance.accent` | in-progress |
| `appearance.hoverBg` | in-progress |
| `appearance.focusBg` | in-progress |

### dock

| Key | Status |
| --- | --- |
| `applets` | in-progress |
| `layout.iconSize` | in-progress |
| `layout.pillHeight` | in-progress |
| `layout.spacing` | in-progress |
| `layout.marginTop` | in-progress |
| `layout.marginBottom` | in-progress |
| `layout.marginLeft` | in-progress |
| `layout.marginRight` | in-progress |
| `fonts.family` | in-progress |
| `fonts.iconSize` | in-progress |
| `fonts.labelSize` | in-progress |
| `fonts.degreeSize` | in-progress |
| `timing.framerate` | in-progress |
| `timing.clockTickMs` | in-progress |
| `timing.leaveGrace` | in-progress |
| `timing.pillAnim` | in-progress |
| `timing.externalChange` | in-progress |
| `timing.stepSnap` | in-progress |
| `timing.appearAnim` | in-progress |
| `timing.appearOutAnim` | in-progress |
| `timing.fadeAnim` | in-progress |
| `timing.fadeEasing` | in-progress |
| `timing.tickAnim` | in-progress |
| `timing.overflowIdle` | in-progress |
| `timing.moveModeTimeout` | in-progress |
| `timing.recordingBlink` | in-progress |
| `timing.menuFade` | in-progress |
| `timing.poll.tlp` | in-progress |
| `timing.poll.chargeThreshold` | in-progress |
| `timing.poll.batteryPower` | in-progress |
| `timing.poll.cpu` | in-progress |
| `timing.poll.ram` | in-progress |
| `timing.poll.temp` | in-progress |
| `timing.poll.brightness` | in-progress |
| `timing.poll.volume` | in-progress |
| `timing.poll.uptime` | in-progress |
| `timing.poll.wifi` | in-progress |
| `timing.poll.bluetooth` | in-progress |
| `timing.poll.autoProfile` | in-progress |
| `timing.poll.media` | in-progress |
| `timing.poll.wifiMenu` | in-progress |
| `timing.poll.bluetoothMenu` | in-progress |
| `timing.moveSnap` | in-progress |
| `timing.tabletCloseMs` | in-progress |
| `timing.touchCloseMs` | in-progress |
| `timing.workspacePoll` | in-progress |
| `timing.mediaIdleMs` | in-progress |
| `appearance.disc.rgb` | in-progress |
| `appearance.disc.alpha` | in-progress |
| `appearance.unfilled.rgb` | in-progress |
| `appearance.unfilled.alpha` | in-progress |
| `appearance.ringThickness` | in-progress |
| `appearance.backdrop.rgb` | in-progress |
| `appearance.backdrop.alpha` | in-progress |
| `appearance.debugFill` | in-progress |
| `appearance.textShadow.rgb` | in-progress |
| `appearance.textShadow.alpha` | in-progress |
| `appearance.textShadow.offset` | in-progress |
| `appearance.glyphColour.rgb` | in-progress |
| `appearance.glyphColour.alpha` | in-progress |
| `appearance.pctTextColour.rgb` | in-progress |
| `appearance.pctTextColour.alpha` | in-progress |
| `appearance.uptimeTextColour.rgb` | in-progress |
| `appearance.uptimeTextColour.alpha` | in-progress |
| `appearance.disabledDisc.rgb` | in-progress |
| `appearance.disabledDisc.alpha` | in-progress |
| `appearance.disabledGlyph.rgb` | in-progress |
| `appearance.disabledGlyph.alpha` | in-progress |
| `appearance.icons.volumeSilent` | in-progress |
| `appearance.icons.volumeLow` | in-progress |
| `appearance.icons.volumeHigh` | in-progress |
| `appearance.icons.brightness` | in-progress |
| `appearance.icons.batteryIdle` | in-progress |
| `appearance.icons.sleepBlocked` | in-progress |
| `appearance.icons.sleepAllowed` | in-progress |
| `appearance.icons.autoProfile` | in-progress |
| `appearance.icons.powerSaver` | in-progress |
| `appearance.icons.balanced` | in-progress |
| `appearance.icons.performanceProfile` | in-progress |
| `appearance.icons.hibernate` | in-progress |
| `appearance.icons.restart` | in-progress |
| `appearance.icons.shutdown` | in-progress |
| `appearance.icons.wifiDisabled` | in-progress |
| `appearance.icons.wifiScanningWeak` | in-progress |
| `appearance.icons.wifiScanningFair` | in-progress |
| `appearance.icons.wifiScanningGood` | in-progress |
| `appearance.icons.wifiScanningStrong` | in-progress |
| `appearance.icons.wifiConnectedWeak` | in-progress |
| `appearance.icons.wifiConnectedFair` | in-progress |
| `appearance.icons.wifiConnectedGood` | in-progress |
| `appearance.icons.wifiConnectedStrong` | in-progress |
| `appearance.icons.wifiNoInternetWeak` | in-progress |
| `appearance.icons.wifiNoInternetFair` | in-progress |
| `appearance.icons.wifiNoInternetGood` | in-progress |
| `appearance.icons.wifiNoInternetStrong` | in-progress |
| `appearance.icons.wifiOff` | in-progress |
| `appearance.icons.wifiOn` | in-progress |
| `appearance.icons.wifiReconnect` | in-progress |
| `appearance.icons.wifiOpen` | in-progress |
| `appearance.icons.bluetoothDisabled` | in-progress |
| `appearance.icons.bluetoothIdle` | in-progress |
| `appearance.icons.bluetoothConnected` | in-progress |
| `appearance.icons.bluetoothOff` | in-progress |
| `appearance.icons.bluetoothOn` | in-progress |
| `appearance.icons.bluetoothReconnect` | in-progress |
| `appearance.icons.bluetoothOpen` | in-progress |
| `appearance.icons.volumeMuted` | in-progress |
| `appearance.icons.mediaPlaying` | in-progress |
| `appearance.icons.mediaPaused` | in-progress |
| `appearance.icons.mediaPrev` | in-progress |
| `appearance.icons.mediaNext` | in-progress |
| `appearance.icons.mediaPause` | in-progress |
| `appearance.icons.lock` | in-progress |
| `appearance.icons.logout` | in-progress |
| `appearance.icons.sleep` | in-progress |
| `appearance.icons.overflow` | in-progress |
| `appearance.icons.overflowShowAll` | in-progress |
| `appearance.icons.overflowHideAll` | in-progress |
| `appearance.icons.menuWifiWeak` | in-progress |
| `appearance.icons.menuWifiFair` | in-progress |
| `appearance.icons.menuWifiGood` | in-progress |
| `appearance.icons.menuWifiStrong` | in-progress |
| `appearance.icons.menuLock` | in-progress |
| `appearance.icons.menuCheck` | in-progress |
| `appearance.icons.menuForget` | in-progress |
| `appearance.icons.menuBluetooth` | in-progress |
| `appearance.icons.menuAudio` | in-progress |
| `appearance.icons.menuKeyboard` | in-progress |
| `appearance.icons.menuMouse` | in-progress |
| `appearance.icons.menuPhone` | in-progress |
| `appearance.icons.menuWatch` | in-progress |
| `appearance.icons.menuHeadphones` | in-progress |
| `appearance.icons.overflowAuto` | in-progress |
| `appearance.icons.overflowMove` | in-progress |
| `appearance.icons.screengrabStill` | in-progress |
| `appearance.icons.screengrabVideo` | in-progress |
| `appearance.icons.screengrabFiles` | in-progress |
| `appearance.icons.screengrabSettings` | in-progress |
| `appearance.icons.screengrabRecording` | in-progress |
| `appearance.icons.screengrabFullscreen` | in-progress |
| `appearance.icons.screengrabIdle` | in-progress |
| `appearance.icons.screengrabWindow` | in-progress |
| `appearance.icons.screengrabSelect` | in-progress |
| `appearance.icons.screengrabCancel` | in-progress |
| `appearance.icons.menuSpinner` | in-progress |
| `appearance.icons.screengrabStorage` | in-progress |
| `appearance.icons.menuEye` | in-progress |
| `appearance.icons.menuEyeOff` | in-progress |
| `appearance.icons.mediaOpen` | in-progress |
| `appearance.icons.notifications` | in-progress |
| `appearance.icons.mediaReturn` | in-progress |
| `appearance.icons.keyboardShow` | in-progress |
| `appearance.icons.keyboardHide` | in-progress |
| `appearance.icons.keyboardCycle` | in-progress |
| `appearance.performanceTempColours.red.rgb` | in-progress |
| `appearance.performanceTempColours.red.alpha` | in-progress |
| `appearance.performanceTempColours.yellow.rgb` | in-progress |
| `appearance.performanceTempColours.yellow.alpha` | in-progress |
| `appearance.performanceTempColours.green.rgb` | in-progress |
| `appearance.performanceTempColours.green.alpha` | in-progress |
| `appearance.performanceTempColours.none.rgb` | in-progress |
| `appearance.performanceTempColours.none.alpha` | in-progress |
| `appearance.batteryWattColours.red.rgb` | in-progress |
| `appearance.batteryWattColours.red.alpha` | in-progress |
| `appearance.batteryWattColours.green.rgb` | in-progress |
| `appearance.batteryWattColours.green.alpha` | in-progress |
| `appearance.batteryWattColours.none.rgb` | in-progress |
| `appearance.batteryWattColours.none.alpha` | in-progress |
| `appearance.ringColours.volume.rgb` | in-progress |
| `appearance.ringColours.volume.alpha` | in-progress |
| `appearance.ringColours.brightness.rgb` | in-progress |
| `appearance.ringColours.brightness.alpha` | in-progress |
| `appearance.ringColours.battery.charging.rgb` | in-progress |
| `appearance.ringColours.battery.charging.alpha` | in-progress |
| `appearance.ringColours.battery.plugged.rgb` | in-progress |
| `appearance.ringColours.battery.plugged.alpha` | in-progress |
| `appearance.ringColours.battery.ok.rgb` | in-progress |
| `appearance.ringColours.battery.ok.alpha` | in-progress |
| `appearance.ringColours.battery.warn.rgb` | in-progress |
| `appearance.ringColours.battery.warn.alpha` | in-progress |
| `appearance.ringColours.battery.low.rgb` | in-progress |
| `appearance.ringColours.battery.low.alpha` | in-progress |
| `appearance.ringColours.battery.cap.rgb` | in-progress |
| `appearance.ringColours.battery.cap.alpha` | in-progress |
| `appearance.ringColours.cpu.low.rgb` | in-progress |
| `appearance.ringColours.cpu.low.alpha` | in-progress |
| `appearance.ringColours.cpu.mid.rgb` | in-progress |
| `appearance.ringColours.cpu.mid.alpha` | in-progress |
| `appearance.ringColours.cpu.high.rgb` | in-progress |
| `appearance.ringColours.cpu.high.alpha` | in-progress |
| `appearance.ringColours.ram.rgb` | in-progress |
| `appearance.ringColours.ram.alpha` | in-progress |
| `appearance.ringColours.wifiRate.down.rgb` | in-progress |
| `appearance.ringColours.wifiRate.down.alpha` | in-progress |
| `appearance.ringColours.wifiRate.up.rgb` | in-progress |
| `appearance.ringColours.wifiRate.up.alpha` | in-progress |
| `appearance.ringColours.media.rgb` | in-progress |
| `appearance.ringColours.media.alpha` | in-progress |
| `appearance.ringColours.volumeByType.bluetooth.rgb` | in-progress |
| `appearance.ringColours.volumeByType.bluetooth.alpha` | in-progress |
| `appearance.ringColours.volumeByType.usb.rgb` | in-progress |
| `appearance.ringColours.volumeByType.usb.alpha` | in-progress |
| `appearance.ringColours.volumeByType.speaker.rgb` | in-progress |
| `appearance.ringColours.volumeByType.speaker.alpha` | in-progress |
| `appearance.ringColours.volumeByType.headset.rgb` | in-progress |
| `appearance.ringColours.volumeByType.headset.alpha` | in-progress |
| `appearance.ringColours.mediaByPlayer.spotify.rgb` | in-progress |
| `appearance.ringColours.mediaByPlayer.spotify.alpha` | in-progress |
| `appearance.ringColours.mediaByPlayer.vlc.rgb` | in-progress |
| `appearance.ringColours.mediaByPlayer.vlc.alpha` | in-progress |
| `appearance.ringColours.mediaByPlayer.firefox.rgb` | in-progress |
| `appearance.ringColours.mediaByPlayer.firefox.alpha` | in-progress |
| `appearance.ringColours.mediaByPlayer.mpv.rgb` | in-progress |
| `appearance.ringColours.mediaByPlayer.mpv.alpha` | in-progress |
| `appearance.stepColours.performance` | in-progress |
| `appearance.stepColours.lockSession` | in-progress |
| `appearance.stepColours.power` | in-progress |
| `appearance.stepColours.wifi` | in-progress |
| `appearance.stepColours.bluetooth` | in-progress |
| `appearance.stepColours.media` | in-progress |
| `appearance.stepColours.overflow` | in-progress |
| `appearance.stepColours.screengrab` | in-progress |
| `appearance.stepColours.keyboard` | in-progress |
| `appearance.thresholds.batteryLow` | in-progress |
| `appearance.thresholds.batteryNotifyPct` | in-progress |
| `appearance.thresholds.batteryWarn` | in-progress |
| `appearance.thresholds.cpuHigh` | in-progress |
| `appearance.thresholds.cpuMid` | in-progress |
| `appearance.thresholds.dragDeadZone` | in-progress |
| `appearance.thresholds.volumeHigh` | in-progress |
| `appearance.wifi.floor` | in-progress |
| `appearance.wifi.window` | in-progress |
| `appearance.menu.width` | in-progress |
| `appearance.menu.maxWidth` | in-progress |
| `appearance.menu.cornerRadius` | in-progress |
| `appearance.menu.rowHeight` | in-progress |
| `appearance.menu.fontSize` | in-progress |
| `appearance.menu.emojiSize` | in-progress |
| `appearance.menu.maxRows` | in-progress |
| `appearance.menu.bg.rgb` | in-progress |
| `appearance.menu.bg.alpha` | in-progress |
| `appearance.menu.rowHighlight.rgb` | in-progress |
| `appearance.menu.rowHighlight.alpha` | in-progress |
| `appearance.menu.rowActive.rgb` | in-progress |
| `appearance.menu.rowActive.alpha` | in-progress |
| `appearance.menu.text.rgb` | in-progress |
| `appearance.menu.text.alpha` | in-progress |
| `appearance.menu.mutedText.rgb` | in-progress |
| `appearance.menu.mutedText.alpha` | in-progress |
| `appearance.menu.accent.rgb` | in-progress |
| `appearance.menu.accent.alpha` | in-progress |
| `appearance.menu.glowAlpha` | in-progress |
| `appearance.menu.danger.rgb` | in-progress |
| `appearance.menu.danger.alpha` | in-progress |
| `appearance.recordingColour.rgb` | in-progress |
| `appearance.recordingColour.alpha` | in-progress |
| `appearance.clock.enabled` | in-progress |
| `appearance.clock.reappearMs` | in-progress |
| `appearance.clock.transientHoldMs` | in-progress |
| `appearance.clock.minorTicksPerGap` | in-progress |
| `appearance.clock.mode` | in-progress |
| `appearance.clock.digitalLayout` | in-progress |
| `appearance.clock.text.rgb` | in-progress |
| `appearance.clock.text.alpha` | in-progress |
| `appearance.clock.hour.rgb` | in-progress |
| `appearance.clock.hour.alpha` | in-progress |
| `appearance.clock.minute.rgb` | in-progress |
| `appearance.clock.minute.alpha` | in-progress |
| `appearance.clock.second.rgb` | in-progress |
| `appearance.clock.second.alpha` | in-progress |
| `appearance.clock.centre.rgb` | in-progress |
| `appearance.clock.centre.alpha` | in-progress |
| `appearance.clock.dot.rgb` | in-progress |
| `appearance.clock.dot.alpha` | in-progress |
| `screengrab.dir` | in-progress |
| `screengrab.format` | in-progress |
| `screengrab.jpegQuality` | in-progress |
| `screengrab.codec` | in-progress |
| `screengrab.framerate` | in-progress |
| `screengrab.videoQuality` | in-progress |
| `screengrab.nameTemplate` | in-progress |
| `screengrab.audio` | in-progress |
| `screengrab.cursor` | in-progress |
| `screengrab.notify` | in-progress |
| `screengrab.showDock` | in-progress |
| `screengrab.overlayPos` | in-progress |
| `screengrab.overlayOffset` | in-progress |
| `screengrab.captureMode` | in-progress |
| `screengrab.hwEncode` | in-progress |
| `screengrab.vaapiDevice` | in-progress |

### files

| Key | Status |
| --- | --- |
| `appearance.cardColour` | in-progress |
| `appearance.cardAlpha` | in-progress |
| `appearance.textColour` | in-progress |
| `appearance.accentColour` | in-progress |
| `appearance.selectionColour` | in-progress |
| `appearance.hoverColour` | in-progress |
| `appearance.fontSize` | in-progress |
| `appearance.iconSize` | in-progress |
| `window.width` | in-progress |
| `window.height` | in-progress |
| `startup.dir` | in-progress |
| `view.sortDirsFirst` | in-progress |
| `view.showSize` | in-progress |
| `view.showModified` | in-progress |
| `timing.reloadDebounceMs` | in-progress |
| `trash.useTrash` | in-progress |
| `trash.confirm` | in-progress |

### greeter

| Key | Status |
| --- | --- |
| `defaultUser` | in-progress |
| `defaultSession` | in-progress |
| `appearance.timeFormat` | in-progress |
| `appearance.dateFormat` | in-progress |
| `appearance.clockVisible` | in-progress |
| `appearance.sessionPickerVisible` | in-progress |
| `appearance.userFieldVisible` | in-progress |
| `appearance.cardWidth` | in-progress |
| `appearance.fieldWidth` | in-progress |
| `dock.applets` | in-progress |
| `dock.marginBottom` | in-progress |

### greeter/boot

| Key | Status |
| --- | --- |
| `fade.steps` | in-progress |
| `fade.stepMs` | in-progress |
| `mark.top` | in-progress |
| `mark.height` | in-progress |
| `field.width` | in-progress |
| `field.height` | in-progress |
| `field.radius` | in-progress |
| `field.edge` | in-progress |
| `bullet.size` | in-progress |
| `frame.left` | in-progress |
| `frame.top` | in-progress |

### keyboard

| Key | Status |
| --- | --- |
| `keyScale` | in-progress |
| `repeat.delayMs` | in-progress |
| `repeat.rateHz` | in-progress |
| `appearance.panel.rgb` | in-progress |
| `appearance.panel.alpha` | in-progress |
| `appearance.key.rgb` | in-progress |
| `appearance.key.alpha` | in-progress |
| `appearance.keyAction.rgb` | in-progress |
| `appearance.keyAction.alpha` | in-progress |
| `appearance.keyPressed.rgb` | in-progress |
| `appearance.keyPressed.alpha` | in-progress |
| `appearance.text.rgb` | in-progress |
| `appearance.text.alpha` | in-progress |
| `enabled` | in-progress |
| `showMode` | in-progress |
| `autoTextApps` | in-progress |

`enabled` defaults to false in tinshell v2. This is an approved intentional
divergence from the tinshell v1 effective default of true.

### launcher

| Key | Status |
| --- | --- |
| `window.width` | in-progress |
| `window.maxWidth` | in-progress |
| `listHeight` | in-progress |
| `sources.applications` | in-progress |
| `sources.calc` | in-progress |
| `sources.time` | in-progress |
| `sources.units` | in-progress |
| `sources.bangs` | in-progress |
| `sources.emoji` | in-progress |
| `calc.debounceMs` | in-progress |
| `calc.timeoutMs` | in-progress |
| `currency.cacheMs` | in-progress |
| `currency.timeoutMs` | in-progress |
| `bangs.browserFirefox` | in-progress |
| `bangs.browserChromium` | in-progress |
| `bangs.searchUrl` | in-progress |
| `grid.columns` | in-progress |
| `grid.glyphSize` | in-progress |
| `grid.visibleRows` | in-progress |
| `insert.mode` | in-progress |
| `insert.typer` | in-progress |
| `insert.delayMs` | in-progress |
| `insert.restoreClipboard` | in-progress |
| `insert.restoreDelayMs` | in-progress |
| `insert.terminalClasses` | in-progress |
| `recents.max` | in-progress |
| `recents.limit` | in-progress |
| `appearance.accentColour` | in-progress |
| `appearance.selectionColour` | in-progress |
| `appearance.hoverColour` | in-progress |

### media

| Key | Status |
| --- | --- |
| `appearance.cardColour` | in-progress |
| `appearance.cardAlpha` | in-progress |
| `appearance.selectionColour` | in-progress |
| `appearance.textColour` | in-progress |
| `appearance.accentColour` | in-progress |
| `appearance.hoverColour` | in-progress |
| `window.width` | in-progress |
| `window.height` | in-progress |
| `timing.autoHideMs` | in-progress |
| `timing.pollIntervalMs` | in-progress |

### notes

| Key | Status |
| --- | --- |
| `appearance.cardColour` | in-progress |
| `appearance.cardAlpha` | in-progress |
| `appearance.textColour` | in-progress |
| `appearance.caretColour` | in-progress |
| `appearance.selectionColour` | in-progress |
| `appearance.fontSize` | in-progress |
| `window.width` | in-progress |
| `window.height` | in-progress |
| `window.padding` | in-progress |
| `storage.dir` | in-progress |
| `storage.maxFiles` | in-progress |
| `export.defaultDir` | in-progress |
| `timing.saveDebounceMs` | in-progress |
| `session.enabled` | in-progress |
| `session.pollMs` | in-progress |

### notifications

| Key | Status |
| --- | --- |
| `popup.width` | in-progress |
| `popup.timeout` | in-progress |
| `popup.timeoutLow` | in-progress |
| `popup.timeoutCritical` | in-progress |
| `popup.maxVisible` | in-progress |
| `popup.spacing` | in-progress |
| `centre.width` | in-progress |
| `centre.minHeight` | in-progress |
| `centre.maxHeight` | in-progress |
| `grouping.enabled` | in-progress |
| `code.apps` | in-progress |
| `code.keywords.strong` | in-progress |
| `code.keywords.weak` | in-progress |
| `code.keywords.context` | in-progress |
| `appearance.cardRgb` | in-progress |
| `appearance.cardAlpha` | in-progress |
| `appearance.cardAlphaCritical` | in-progress |
| `appearance.radius` | in-progress |
| `appearance.ink` | in-progress |
| `appearance.muted` | in-progress |
| `appearance.accent` | in-progress |
| `appearance.hoverBg` | in-progress |
| `appearance.focusBg` | in-progress |
| `appearance.closeBg` | in-progress |
| `appearance.closeBgHover` | in-progress |
| `appearance.actionBg` | in-progress |
| `appearance.iconSize` | in-progress |
| `appearance.thumbnailSize` | in-progress |
| `appearance.bodyImageRadius` | in-progress |
| `appearance.summaryFontSize` | in-progress |
| `appearance.bodyFontSize` | in-progress |
| `appearance.timeFontSize` | in-progress |
| `behaviour.hideOnAction` | in-progress |
| `timing.transitionMs` | in-progress |
| `timing.collapseMs` | in-progress |

`popup.timeout` defaults to 15 and `popup.timeoutLow` to 8. `centre.width` is
500, and the centre height follows content between `centre.minHeight` 220 and
`centre.maxHeight` 600.

### portal

| Key | Status |
| --- | --- |
| `appearance.cardColour` | in-progress |
| `appearance.cardAlpha` | in-progress |
| `appearance.textColour` | in-progress |
| `appearance.accentColour` | in-progress |
| `appearance.selectionColour` | in-progress |
| `appearance.hoverColour` | in-progress |
| `appearance.fontSize` | in-progress |
| `window.defaultWidth` | in-progress |
| `window.defaultHeight` | in-progress |

### promptd

No config keys; the closed empty schema rejects every write.


## State and data files

All config files are JSON objects. Every `state.json` below is a JSON object with
`version: 1` and the named keys. Values are validated on set and on load, and
invalid values are dropped. Writes are synchronous and atomic. A missing or
unparseable state file loads as an empty state.

| File | Format and owner | Status |
| --- | --- | --- |
| `~/.config/tinshell/annotate.json`, `~/.config/tinshell/clipboard.json`, `~/.config/tinshell/dock.json`, `~/.config/tinshell/files.json`, `~/.config/tinshell/keyboard.json`, `~/.config/tinshell/launcher.json`, `~/.config/tinshell/media.json`, `~/.config/tinshell/notes.json`, `~/.config/tinshell/notifications.json`, `~/.config/tinshell/portal.json`, `~/.config/tinshell/promptd.json` | Live user config, one JSON object per app, merged over the app's shipped defaults and schema. The root schema is closed except for annotate and notes, which are open at the root; map sections stay open. Saves write only keys already in the file plus keys the session set. promptd has an empty closed schema and rejects every write. | in-progress |
| `/etc/greetd/tinshell-greeter/config.json` | Greeter live config, seeded from `config.defaults.json` on first deploy and preserved when present. JSON object with the greeter config keys; never written by the greeter. | in-progress |
| `/etc/greetd/tinshell-greeter/dock/config.json` | Mirror of `~/.config/tinshell/dock.json` refreshed at greeter deploy when the live file is readable. JSON object with the dock config keys. | in-progress |
| `/etc/greetd/tinshell-greeter/config.defaults.json`, `/etc/greetd/tinshell-greeter/config.schema.json`, `/etc/greetd/tinshell-greeter/dock/config.defaults.json`, `/etc/greetd/tinshell-greeter/dock/config.schema.json` | Deployed copies of the greeter and dock defaults and generated schemas. JSON defaults and JSON schema. tinshell v2 replaces the generated schema artifact mechanism and reads the live config files in place; see `non-parity.md` and the resolved question Q14. | in-progress |
| `/usr/local/src/tinshell-splash/config.defaults.json`, `/usr/local/src/tinshell-splash/config.schema.json` | Deployed boot splash build-time defaults and generated schema. JSON; every key is baked at image build time and no live boot config file exists. | in-progress |
| `/usr/local/src/tinshell-splash/mark.svg`, `/efi/grub/bgrt-splash.bmp`, `/boot/grub/themes/house/theme.txt`, `/run/systemd/ask-password` | Boot splash external inputs and request directory: distribution mark, firmware frame, GRUB theme and the systemd ask-password socket directory read during boot. The image assets are not shipped in tinshell v1. See question Q12. | in-progress |
| `~/.local/state/tinshell/apps/dock/state.json` | Version 1; `position` one of `bottom-middle`, `bottom-left`, `bottom-right`, `top-middle`, `top-left`, `top-right`, `left-middle`, `left-top`, `left-bottom`, `right-middle`, `right-top`, `right-bottom` (default `top-right`) and `overflowMode` (`auto`, `show`, `hide`). Legacy `layout.position` config key migrates into `position` and is pruned. | in-progress |
| `~/.local/state/tinshell/apps/keyboard/state.json` | Version 1; `layout` is a name from the shipped layout set (`standard` or `thumbs`). Legacy `layout` config key migrates into the store and is pruned. | in-progress |
| `~/.local/state/tinshell/apps/files/state.json` | Version 1; `showHidden` boolean. Legacy `view.showHidden` config key migrates into the store; `view.showHidden` and `view.iconStyle` are pruned. | in-progress |
| `~/.local/state/tinshell/apps/annotate/state.json` | Version 1; `colours` array of up to six hex colour strings, most recent first. Empty history is seeded from `tools.colours`. | in-progress |
| `~/.local/state/tinshell/apps/notes/state.json` | Version 1; `notes` array of `{path, ws, x, y, w, h}` open-note entries; `closed` array of bare path strings or `{path, geometry?: {x, y, w, h}}`; `named` object mapping note path to save-target string. | in-progress |
| `~/.local/state/tinshell/apps/notes/history-<pathKey>.json` | Per-note edit chain: `{v: 1, path, base, steps: [{o, d, i, cb, ca, t}], at, folded, cursor, owner: {instance, pid}, updated}`. `pathKey` is a 12-hex FNV-1a digest of the note path. Files are pruned to 300 by mtime; a live owner pid makes the chain read-only. Bounds: 400 steps, 256 KiB log, 3000 chars per step and 256 KiB note snapshot. | in-progress |
| `~/.local/state/tinshell/apps/notifications/state.json` | Version 1; `dndEnabled` boolean. Legacy `dnd.enabled` config key migrates into the store and is pruned. | in-progress |
| `~/.local/state/tinshell/apps/emoji/state.json` | Version 1; `emoji` map of glyph to `{count, last}` with `last` in epoch milliseconds. | in-progress |
| `~/.local/state/tinshell/apps/media-preview/state.json` | Version 1; `enabled` boolean (default false), `mode` (`pane` or `full`, default `pane`), `width` integer at least 200 (default 260). | in-progress |
| `~/.local/state/tinshell/apps/battery/state.json` | Version 1; `lowBatteryWarned` boolean. | in-progress |
| `~/.local/state/tinshell/apps/power-profile/state.json` | Version 1; `autoProfile` boolean and `profile` (`performance`, `balanced` or `power-saver`). | in-progress |
| `~/.local/state/tinshell/apps/power/state.json` | Version 1; `sleepInhibit` boolean. | in-progress |
| `~/.local/state/tinshell/apps/bluetooth/state.json` | Version 1; `bluetoothEnabled` boolean. | in-progress |
| `/var/lib/tinshell/charge-cap` | Machine-level JSON with `version: 1` and `chargeThreshold` percent; world-readable, written through scoped sudo tee rules. | in-progress |
| `/var/lib/tinshell/plugged-since` | Machine-level JSON with `version: 1` and `pluggedSince` epoch seconds; world-readable, session user writes through sudo tee. | in-progress |
| `~/.local/share/clipboard/history.jsonl` | One JSON entry per line, newest first: `{id, ts, mime: "text"|"image", text?, imagePath?, imageExt?: "png"|"gif", hash?}`. `id` is a base-36 timestamp and `hash` is the payload MD5. | in-progress |
| `~/.local/share/clipboard/img/<id>.png` or `.gif` | Image payload blobs. | in-progress |
| `~/.local/share/clipboard/thumbs/<id>.png` | Cached 96 px thumbnails. | in-progress |
| `~/.local/share/clipboard/pinned.json` | JSON array of pinned entry ids. | in-progress |
| `~/.local/share/notes/*.md` | Default note storage directory from `storage.dir`; capped at `storage.maxFiles` by oldest mtime. | in-progress |
| `~/Notes/` | Default export directory from `export.defaultDir`. | in-progress |
| `~/.local/share/tinshell/local-index/wordnet-3.0/manifest.json`, `keys.idx`, `rows.dat` | Local index directory: JSON manifest (format `tinshell-local-index`, format version 2, entry count, file sizes and sha256, dataset descriptor) plus little-endian key and row files with magic headers and uint32 offset tables. | in-progress |
| `/etc/greetd/tinshell-greeter/last-user` | Last submitted username, one line with trailing newline; greeter user owns the file; `TINSHELL_GREETER_STATE_FILE` overrides the path for tests. | in-progress |
| `/etc/greetd/config.toml`, `/etc/greetd/greeter.lua`, `/etc/pam.d/greetd` | Deployed greetd, greeter compositor and PAM configuration. TOML, Lua and PAM stack text, always replaced from the templates with the superseded md5 reported. | in-progress |
| `/etc/greetd/tinshell-greeter/wallpaper.png` | Greeter compositor wallpaper asset read by `greeter.lua`. | in-progress |
| `$XDG_RUNTIME_DIR/tinshell/lazy-loaded.json` | Production shell loaded-set memory: `{loaded: string[], failCounts: Record<string, number>}`. Internal framework file with a tinshell v2 equivalent under a distinct development name. | in-progress |
| `$XDG_RUNTIME_DIR/tinshell/lazy-loaded-<instance>.json` | Per-instance loaded-set memory for other resident instances, same JSON shape. Internal framework file with a tinshell v2 equivalent under a distinct development name. | in-progress |
| `$XDG_RUNTIME_DIR/tinshell/restore-claim-<app>` | Exclusive restore claim JSON `{instance, pid}`; created exclusively, reclaimed when the pid is dead and released on unload. Internal framework file with a tinshell v2 equivalent under a distinct development name. | in-progress |
| `/run/tinshell/applets.sock` | Applets backend unix socket with new tinshell v2 typed framing, one request and reply per connection, group `tinshell-greeter`, mode 0660; `/run/tinshell` is mode 2750 owned by the session user with group `tinshell-greeter`. The old line protocol is replaced and no external software consumes it. | in-progress |
| `/tmp/tinshell-crashes.log` | Tee target for instance stderr, appended and re-emitted to stderr; value overridable by `TINSHELL_CRASH_LOG`. | in-progress |
| `/tmp/tinshell-route-<first>.lock` | Flock file for router cold start, keyed by the first app in the request. | in-progress |
| `/tmp/tinshell-<app>-debug.log` | Per-app text debug logs for annotate, files, media, notes, polkit and portal; dock, notifications, keyboard, clipboard and launcher append to `/tmp/tinshell-debug.log`. | in-progress |
| `~/.local/state/tinshell/frame-runs.tsv` | Frame cadence measurements, one TSV row per run with header `ts_iso window seconds frames fps mean_ms p50_ms p95_ms worst_ms missed_60hz missed_30hz`. | in-progress |
| `/tmp/greeter-compositor.log`, `/tmp/greeter-awww.log` | Greeter compositor and wallpaper daemon output logs written by the greeter templates. | in-progress |
| `~/.local/state/amdgpu-crashes.log` and `~/.local/state/amdgpu-devcoredumps/` | Watchdog log lines and `devcoredump-<timestamp>.bin` files from the amdgpu monitor service. | in-progress |
| `gsettings io.astal.notifd` | Persistent unresolved notification records in the `notifications` key, written by the tinshell v1 Astal daemon. | in-progress |

## Generated artifacts

| Artifact | Required result | Status |
| --- | --- | --- |
| Universal bundle | One self-contained build for every host shape, rebuilt from current sources, cached under the bundle store. | in-progress |
| Per-app bundles | One bundle per manifest app for island and fallback use, rebuilt from current sources. | in-progress |
| Greeter login bundle | Self-contained login bundle in `dist/` and deployed to `/etc/greetd/tinshell-greeter.sh` with stamp sidecar. | in-progress |
| Greeter lock bundle | Self-contained lock bundle in `dist/` with stamp sidecar. | in-progress |
| Deployed greeter config | Live seed, defaults, schema, dock trio, handoff script and PAM file under `/etc/greetd/` and `/etc/pam.d/greetd`. | in-progress |
| Greeter compositor files | `/etc/greetd/config.toml`, `/etc/greetd/greeter.lua` and `greeter-handoff.sh` deployed. | in-progress |
| Boot splash artifacts | Retained C splash program in `scripts/boot-splash/tinshell-splash.c`, refresh script `scripts/boot-splash/tinshell-boot-refresh`, its dracut module, units and drop-ins, raw mark, field, bullet and frame pixels, initramfs, unified kernel image, GRUB font and menu. External asset prerequisites are listed below. | in-progress |
| Config schemas | User app schemas and defaults are embedded in Rust config types. Greeter live config files keep their paths and keys; old generated greeter schema artifacts need not ship. The retained C boot splash keeps its build-time config defaults and schema inputs under `/usr/local/src/tinshell-splash/`. | in-progress |
| Emoji data table | Emoji entries, names and keywords generated from the pinned Unicode `emoji-test.txt` and CLDR inputs, with the digest and drift gates kept. | in-progress |
| Theme stylesheet carrier | Theme stylesheet carrier rendered from the pinned palette repository and revision, keeping exact colour and geometry token values, the record and the digest and drift gates. | in-progress |
| Token module carrier | Token module carrier rendered from the same pinned palette and revision, keeping exact token values, the record and the digest and drift gates. | in-progress |
| Hyprland rule fragments | Ordered fragments `00-placeholder.lua`, `005-shell.lua`, `010-dock.lua`, `020-launcher.lua`, `030-notifications.lua`, `040-keyboard.lua`, `050-clipboard.lua`, `060-promptd.lua`, `070-session.lua`, `080-notes.lua`, `090-files.lua`, `100-media.lua`, `110-portal.lua`, `120-annotate.lua` generated from identity and rule data. | in-progress |
| Installed desktop entries | Four rendered `.desktop` files under `~/.local/share/applications` and mime associations. | in-progress |
| Installed systemd units | Seven rendered user units under `~/.config/systemd/user` plus manifest dev units; only shell and warm enabled. | in-progress |
| Applets tmpfiles entry | `/etc/tmpfiles.d/tinshell-applets.conf` created and applied, `/run/tinshell` owned by session user with group `tinshell-greeter`. | in-progress |
| Development isolation | Development and test instances run with isolated XDG config, state, data, runtime and cache directories or explicit `TINSHELL_*` path overrides, use distinct IPC names, D-Bus names, layer namespaces and app ids, and never read or write live tinshell v1 files or machine-global paths. Only final switchover uses the installed paths and names. | in-progress |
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
| Shell host shape | One process hosting dock, launcher, notifications, keyboard, clipboard, promptd, portal and polkit plus lazy registrations for notes, files, annotate and media. | in-progress |
| Island host shape | One process per app for development, with its own IPC name and unit, managed by the mode tool. | in-progress |
| Combined host shape | Arbitrary comma-separated app set hosted by one instance with sorted instance name and all namespaces. | in-progress |
| Lazy app lifecycle | Load on first naming request, 60 s unload grace after last window, mount and teardown hooks, persistent CSS provider, failure handling. | in-progress |
| Lazy restore | Per-owner loaded set, durable `notes` session signal, exclusive claim, dead-pid reclaim, unload release, two-failure drop, island file-absent rule. | in-progress |
| Duplicate host guard | Refuse an app served by a live instance with exit 2, `--if-absent` no-op success, retire single-app shims for larger sets. | in-progress |
| Instance launch | Transient user unit `tinshell-<name>`, restart on failure, env union, crash log tee, extra argv forwarding, health probe. | in-progress |
| Instance stop and list | Stop sends instance quit then unit stop and reset-failed; list and status show live instances and served apps. | in-progress |
| Router | New CLI syntax and IPC; app to live instance routing in map order then live scan, cold start via lock and 15 s wait, equivalent `--no-start` exit 2, error prefix exit 1, envelope pass-through, and every in-repo caller updated. | in-progress |
| Mode tool | Status table, shell, island, island app and toggle commands with probes and up checks. | in-progress |
| Boot orchestrator | Warm, spawn foreground shell, 45 s probe window, healthy wait and exit propagation, unhealthy fallback fleet and exit 0. | in-progress |
| Fallback fleet | Shutdown-safe per-app units, manifest unit dispatch vs transient unit, no-double-spawn guard, restart exhaustion path after one probe window. | in-progress |
| Boot warm service | Oneshot warm of every artifact at boot; the installer runs `loginctl enable-linger` for the session user so the service runs at login. | in-progress |
| Router map | `dock`, `launcher`, `notifications`, `keyboard`, `clipboard`, `promptd`, `polkit`, `notes`, `files`, `media`, `annotate` and `portal` entries with shell first and island fallback; `applets` live-scan only. | in-progress |
| Keybind handlers | Print, SUPER+Space, SUPER+period, SUPER+TAB, SUPER+SHIFT+V, SUPER+N, SUPER+SHIFT+N, SUPER+SHIFT+B and workspace 10 and 11 focus and move binds. | in-progress |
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
| Dev tool coverage | Behavioural coverage from the 56 old probe files moves into Rust tests and the deterministic pixel harness. | in-progress |
| Reference capture harness | Headless or nested compositor capture and `gtk4-broadwayd` offscreen snapshots render tinshell v1 scenarios with fixed inputs; the canonical pixel reference is the GTK Cairo renderer capture baseline and the production GTK OpenGL renderer (`GSK_RENDERER=gl`) is not a reference; probes stay off the active workspace, use isolated environment directories and distinct names, and clean up by exact process id. | in-progress |

## Edge case tests

These tests state expected behaviour before implementation. They come from the
old specs and the matching code paths.

| Test | Expected outcome | Status |
| --- | --- | --- |
| Config save reconciliation | Saving a config writes only keys already in the file plus keys set this session; no defaults are added to a file that lacked them. | in-progress |
| Config prune on legacy key | A leftover removed key in dock, keyboard, files or notifications config is migrated where required and pruned so reload succeeds. | in-progress |
| Config closed schema | Setting an unknown path such as `notifications config set dnd.enabled true` answers an unknown path error and changes nothing. | in-progress |
| Config reload atomicity | An invalid key rejects the whole reload and leaves the live config untouched. | in-progress |
| Lazy unload timer clamp | A grace above uint32 clamps; zero or non-finite means never unload; arming never throws inside a close handler. | in-progress |
| Lazy unload promise | An unload promise lives outside the state map and repeated ensure-loaded calls do not recurse forever. | in-progress |
| Restore claim race | Two resident instances booting without memory: only one restores the app; a dead claim pid is reclaimed; a genuine unload releases the claim. | in-progress |
| Router exit mapping | Reply starting `error:` maps to exit 1; JSON envelope stays exit 0; `--no-start` miss exits 2; unknown app with no map entry exits 1 without spawning. | in-progress |
| Boot unhealthy exit | Unhealthy boot kills child, starts fleet and exits 0 so the unit becomes inactive and can be started again. | in-progress |
| Boot warm fallback | When universal bundling fails the fleet starts per-app bundles; healthy boot spawns only one universal host. | in-progress |
| Duplicate host guard | A live instance serving an app refuses another host with exit 2; `--if-absent` returns success; a single-app shim leaves for a larger set. | in-progress |
| Crash log tee | Foreground and transient unit spawns copy instance stderr to `TINSHELL_CRASH_LOG` and keep journal copy; greeter and bare dev runs are exempt. | in-progress |
| Clipboard reveal contract | `clipboard history` never contains payload content; `entry <id> --reveal` returns one entry only; unknown flags refused; `history --reveal` refused. | in-progress |
| Clipboard duplicate promotion | Exact content hash match moves the existing row to the front and drops the new blob; no trimming or normalisation. | in-progress |
| Clipboard capture echo | A capture within 500 ms of the previous selection is dropped. | in-progress |
| Notification expiry tiers | Normal popup expires at `popup.timeout`, low at `popup.timeoutLow`, critical never expires; DnD allows critical through; open centre suppresses all popups. | in-progress |
| Notification defaults and centre geometry | Popup defaults are 15 s normal and 8 s low. The centre is 500 wide with content height between 220 and 600. | in-progress |
| Notification action handler | In-process notification action invokes the registered handler rather than a dead sender round trip. | in-progress |
| Notification list keying | Adding a notification updates only the new row and keeps other cards and textures stable. | in-progress |
| Promptd password validation | Wrong password keeps window open with red mask; three attempts close with `auth-failed` and attempt count; validation uses libpam on the `astal-auth` service; successful validation locks window with spinner and resets state on next placement. | in-progress |
| Promptd approve cache | Caller-provided `cacheValid` chooses cache mode; absent value uses local `sudo -n -v`; cache mode hides password and commits directly; final cache re-check locks the dialog and blocks Escape. | in-progress |
| Promptd approve error text | Caller-provided approve payload `error` renders as visible error text; state clears it between dialogs. | in-progress |
| Promptd cancel reply | Cancel returns `error: cancelled` or the approve cancel object with exit code still reused by callers checking prefix. | in-progress |
| Polkit session resolution | Registered session is active graphical session from `loginctl show-user` fallback, never first `list-sessions` row. | in-progress |
| Polkit subject reply | Both `polkit status` and `polkit register` report subject kind `unix-session`. | in-progress |
| Polkit held reply | `BeginAuthentication` reply is held until PAM outcome; cancel or failure answers once with the matching polkit error. | in-progress |
| Portal deferred reply | Reply sent exactly once per request; `Close()` answers cancelled; SaveFiles checks collisions before reply. | in-progress |
| Portal option unwrap | Variant-wrapped options unpack deeply, preserving suggested name, folder, filters, directory, multiple and modal flags. | in-progress |
| Launcher query cancellation | Pending async kickoff is cancelled before early return; debounce reads current query when it fires. | in-progress |
| Launcher insertion fallback | Copy path runs first; uncertain target check keeps synthetic keystroke off; missing wtype and ydotool degrades to copy only; terminal paste uses Ctrl+Shift+V. | in-progress |
| Launcher bangs | Path-shaped, URL-shaped, bang, emoji and ordinary queries select the documented sources; calc answer rules drop echoed and decomposed results. | in-progress |
| Notes close teardown | Close path flushes and latches before destroy; a closed window leaves the registry and cannot become a zombie; rapid open and close leaves no window behind. | in-progress |
| Notes geometry restore | Note title at map time is basename; restore rule registered before map; session poll does not sample before restore applies. | in-progress |
| Files stale listing | Older async enumeration cannot overwrite a newer view; monitor cancelled on destroy; reveal selects after listing. | in-progress |
| Files hidden filter | `files config set view.showHidden` refuses; `files toggle-hidden` writes state store and re-filters every open window. | in-progress |
| Media one-file open | `open` loads exactly the named file; `ring` is the only folder ring; refused targets build no window and add no queue entry. | in-progress |
| Media cascade titles | Window title stays `media` or `media-N` and matches cascade rule; artwork natural size does not resize the window. | in-progress |
| Annotate open registry | Every open maps one window and registers one editor; every close path restores registry and window list; invalid path mounts nothing. | in-progress |
| Greeter auth failure text | Refused credentials, expired password, locked account, stack failure, session start failure and caps lock map to their documented messages; retry is a new submit. | in-progress |
| Greeter local domains | Volume and power-supply events bind locally in the greeter; volume reports no sink before login. | in-progress |
| Greeter config deploy | An absent `/etc/greetd/tinshell-greeter/config.json` seeds from defaults; an existing file stays unchanged unless forced. | in-progress |
| Greeter preview modes | Preview development mode accepts `1`, `login` and `lock`; no harness mode remains and the Rust test harness replaces it. | in-progress |
| Greeter PAM and lock | Lock authenticates through system libpam against the unchanged `/etc/pam.d/greetd` stack including `pam_gnome_keyring`; polkit keeps `/run/polkit/agent-helper.socket`. | in-progress |
| Greeter session env | `XDG_SESSION_TYPE` and `XDG_CURRENT_DESKTOP` come from greeter `start_session` call, not profile. | in-progress |
| Boot splash fallback | Missing or failed splash falls through to systemd console agent; masked splash unit starts text prompt fallback; frame and mark placement match config. | in-progress |
| Dock touch open | Finger tap opens panel with touch origin; hover enter waits 60 ms and a press cancels it; touch sample never updates cursor position; emulated leave ignored. | in-progress |
| Dock press and release | Press inside and release outside closes panel; release never opens; touch panel restarts auto-close on touch and selection. | in-progress |
| Dock move mode | Position drag uses absolute pointer reconstruction and incremental touch motion; position and overflow mode persist in state store. | in-progress |
| Workspace applet | Ten steps cover workspaces 1 to 11; dispatch fires once on release; event stream line carries workspace id and skips `hyprctl`. | in-progress |
| Battery charge cap | Machine-level cap store observed across greeter and dock; drift heal reapplies intent; an explicit set writes the intent file; a denied read never seeds 100. | in-progress |
| Battery low warning | Warning latch raises notification on descent past threshold and resets; fully charged counter resumes from machine stamp. | in-progress |
| Applets socket permissions | Group peer reads allowed domains, `fs` user files and stores are denied, mutators are owner-only except brightness write, unresolved member fails closed. | in-progress |
| Hyprland rule generation | Duplicate normalized keybind is a hard failure; fragments written atomically; wildcard require has placeholder; sizes read live config with defaults fallback. | in-progress |
| Palette gate | Drift exits 1, render failure exits 2, pinned palette mismatch fails; rendered carriers match hash and record. | in-progress |
| Emoji data gate | Emoji entries, names and keywords match the pinned Unicode and CLDR inputs; input drift fails the check. | in-progress |
| Keyboard default disabled | Tinshell v2 config defaults set `keyboard.enabled` to false and the keyboard gate starts disabled. | in-progress |
| Installer linger | The installer runs `loginctl enable-linger` for the session user so the boot warm service runs at login. | in-progress |
| Boot splash prerequisites | The retained C boot splash locates its external mark, frame, theme, palette and ask-password inputs and reports missing prerequisites instead of falling through silently. | in-progress |
| Applet socket new framing | The applets socket accepts only the tinshell v2 framing, denies unauthenticated and wrong-member access, keeps owner-only mutators, and every in-repo caller uses the new client. | in-progress |
| New CLI call sites | Every script, keybind, desktop action, promptd client, probe, unit and generated rule invokes the new router, host and mode CLI syntax and handles its replies and exit codes. | in-progress |
| Cairo/Pango raster match | Glyphs, strokes, gradients, rounded shapes and opacity from the Rust Cairo/Pango renderer match the GTK Cairo renderer capture baseline with zero differing pixels and no tolerances; the production GTK OpenGL renderer (`GSK_RENDERER=gl`) is not a reference. | in-progress |
| Path gate | No tracked file names the checkout location; stale allowlist entry reported. | in-progress |
| Development isolation | A development instance with isolated XDG directories and distinct names leaves live tinshell v1 config, state, runtime and data files and machine-global paths unchanged. | in-progress |
| Switchover user data read | Existing tinshell v1 config, state, clipboard, notes, local index, greeter config and last-user files load in place without conversion. | in-progress |

## Milestone 2 crate map and work packages

These rows track the milestone 2 crate scaffolds. A scaffold row says the
crate exists with config, state, command and runtime interfaces and
compile-time tests; the feature rows above stay `not-started` until each
behaviour has a passing feature test and, for rendered output, a zero-diff
pixel result.

| Work package | Crate and owned paths | Contract and tests |
| --- | --- | --- |
| Shared app runtime | `tinshell-app` | Calloop loop, timers, service events, IPC listener, command registry, shared config commands, deployment identity and paths, layer-shell and card window host. Tests: timer clamp and ordering, command prefix dispatch, config commands, service request handling, runtime event and timer delivery, IPC socket round trip. |
| Shared UI toolkit | `tinshell-ui` | Cairo/Pango text and icon drawing, buttons, rows, scroll state, menus, text input editing, popup placement, hit regions, input state routing and headless PNG rendering. Tests: hit test topmost and scroll target, hover and touch rules, press and click routing, focus and key routing, text input Unicode editing, scroll ranges, popup clamping, deterministic PNG bytes. |
| Dock host | `tinshell-dock` | Dock config, `position` and `overflowMode` state, dock command routes, applets namespace delegation. Downstream worker owns `src/app.rs`, `src/commands.rs`, dock row renderer and dock layer windows. |
| Dock applets | `tinshell-applets/src/applets/<key>.rs` | One file per applet: `performance`, `battery`, `media`, `volume`, `brightness`, `screengrab`, `wifi`, `bluetooth`, `workspaces`, `keyboard`, `lock_session`, `power`. Shared contract lives in `applet.rs` and `applets/mod.rs`; workers edit only their applet file. |
| Applet backend and domains | `tinshell-applets/src/backend.rs`, `src/socket.rs`, `src/domains/<domain>.rs` | Domain registry, `applets` namespace dispatch and typed socket frame handler. One file per domain: `battery`, `bluetooth`, `brightness`, `cpu`, `fs`, `media_window`, `mpris`, `network`, `power`, `power_profile`, `power_supply_events`, `screengrab`, `screengrab_naming`, `system`, `tablet`, `tlp`, `volume`, `wifi`, `workspaces`. Workers edit only their domain file unless a shared contract change is assigned. |
| Launcher | `tinshell-launcher` | Launcher config, emoji recents state, command routes and shared `LauncherSource` trait. One file per source under `src/sources/`: `applications`, `path`, `url`, `bangs`, `time`, `units`, `calc`, `emoji`, `history`. |
| Notifications | `tinshell-notifications` | Notifications config, DND state, live stack, history and inhibitor set, command routes. Shared entry types live in `notifd.rs`; downstream worker owns popups, centre and daemon transport. |
| Clipboard | `tinshell-clipboard` | Clipboard config, storage paths and metadata records, strict command argument rules, command routes. Downstream worker owns capture loop, store payload handling, thumbnails and picker. |
| Keyboard | `tinshell-keyboard` | Keyboard config with `enabled` default false, layout state, startup gate stub reply and command routes. Downstream worker owns layouts, key repeat, injection and keyboard window. |
| Promptd | `tinshell-promptd` | Closed config schema, prompt payload models and command routes. Downstream worker owns dialog window, validation, password file and client wrappers. |
| Polkit | `tinshell-polkit` | Agent registration state with `unix-session` subject kind, command routes and service names. Downstream worker owns D-Bus registration, held reply and helper socket conversation. |
| Portal | `tinshell-portal` | Portal config, FileChooser option model, impl name from service names and command routes. Downstream worker owns D-Bus interface, request objects and chooser window. |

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
  `set_keyboard_mode`, `set_visible` and `destroy_window`.
- Widgets draw through `UiStyle` and `tinshell-draw`, register interaction in
  `HitMap`, route events through `UiInput` and render deterministically
  through `HeadlessSurface`.

## Milestone 3 crate map and work packages

These rows track the milestone 3 lazy app and greeter scaffolds. A scaffold row
records the crate, config and state shapes, command routes and shared
interfaces present with compile-time tests. Feature rows above stay
`not-started` until each behaviour has a passing feature test and, for rendered
output, a zero-diff pixel result.

| Work package | Crate and owned paths | Contract and tests |
| --- | --- | --- |
| Shared card framework and editing primitives | `tinshell-ui/src/card/**`, `src/text_buffer.rs`, `src/input.rs`, `src/scroll.rs`, `src/text_input.rs` | Card frame, geometry, header controls, status bar, action bar, tri-state key bindings, path bar state and colour parsing. Focus cycle, multi-line text buffer, scroll visibility and text input selection and mask helpers. Tests: `header_slots_place_leading_title_and_trailing_controls`, `geometry_stacks_header_body_status_and_actions`, `tri_state_modifiers_and_first_match_win`, `edit_mode_prefills_the_path_and_returns_to_breadcrumbs`, `focus_cycle_wraps_through_focusable_regions`, `unicode_insert_delete_and_selection_work`, `line_navigation_and_splice_preserve_indices`, `ensure_visible_moves_the_minimum_offset`, `appearance_derives_ink_levels_and_card_alpha`. |
| Shared lazy lifecycle and restore | `tinshell-app/src/lazy.rs`, `src/hooks.rs`, `src/service.rs` | `LazyAppSpec`, `LazyHost`, `LoadedMemory`, `RestoreClaim`, restore plan and `ServiceHooks::with_loaded_apps`. Tests: `lazy_host_loads_clamps_grace_and_unloads_on_deadline`, `lazy_status_reports_loaded_apps_from_hooks`, `restore_claim_is_exclusive_reclaims_dead_pids_and_releases`, `restore_adopts_candidates_and_drops_after_two_failures`, `island_restore_skips_durable_signal_when_memory_file_exists_and_does_not_write_empty_file`, `loaded_memory_reports_missing_corrupt_and_valid_files`. |
| Shared greetd and authentication | `tinshell-services/src/greetd.rs`, `src/auth.rs` | greetd request and response wire types, native-endian length framing, one connection per request, `GreeterTransport`, `GreetdClient`, `GreetdSession`, `Authenticator`, `PamAuthenticator` and PAM service names. Tests: `json_shapes_match_the_greetd_wire_tags`, `frames_carry_native_endian_length_prefix`, `client_exchanges_one_frame_per_connection`, `missing_socket_and_oversized_length_are_errors`, `service_names_match_the_pam_stack`, `authenticator_trait_accepts_a_stub_backend`. |
| Notes | `crates/tinshell-notes/**` | Copied `config.defaults.json` and open-root `config.schema.json`; config tiers and bounds; style view; session state keys `notes`, `closed`, `named` with legacy closed-entry shapes; history model, constants and FNV path key; history file path; session tracker; note window descriptor; `notes` command routes with ping and config working. Tests: `defaults_match_shipped_notes_values`, `schema_is_open_at_root_and_enforces_bounds`, `notes_closed_and_named_round_trip`, `invalid_persisted_values_are_dropped_on_reload`, `path_key_is_twelve_hex_digits`, `history_model_round_trips_json_field_names`, `map_title_uses_basename_without_markdown_suffix`, `every_notes_route_is_registered_and_ping_config_work`. |
| Files | `crates/tinshell-files/**` | Copied closed-root config trio; defaults and tiers; style view; hidden-filter state with legacy `view.showHidden` read; entry model and sort policy; preview pane state; browser window descriptor; `files` command routes with ping, `toggle-hidden` and config working. Tests: `defaults_match_shipped_files_values`, `schema_is_closed_and_enforces_bounds`, `hidden_filter_persists_and_legacy_config_value_is_read`, `sort_policy_reads_config_and_orders_directories_first`, `toggling_off_clears_the_previewed_item`, `every_files_route_is_registered_and_basic_commands_work`. |
| Annotate | `crates/tinshell-annotate/**` | Copied open-root config trio; defaults and tiers; style view; colour history state with case-insensitive dedupe and six-colour cap; tool and stroke model; export path helper; editor window descriptor; `annotate` command routes with ping and config working. Tests: `defaults_match_shipped_annotate_values`, `schema_is_open_at_root_and_keeps_tiers`, `history_seeds_from_config_and_records_reused_colours`, `dedupe_is_case_insensitive_and_capped`, `tool_names_and_colours_match_expected_spellings`, `stroke_serializes_with_old_type_tags`, `export_path_replaces_extension_with_annotated_png`, `every_annotate_route_is_registered_and_basic_commands_work`. |
| Media | `crates/tinshell-media/**` | Copied closed-root config trio; defaults and timing bounds; style view; media-kind and still-image predicate; transport contracts and status shape; pipeline constants for playbin3, decoder ranks and poll clamp; animated frame timing and scaling; zoom arithmetic; MPRIS identity; cascade titles and pinned window descriptor; active transport selection; `media` command routes with ping and config working. Tests: `defaults_match_shipped_media_values`, `schema_is_closed_and_enforces_bounds`, `extensions_map_to_media_kinds`, `status_serializes_with_camel_case_keys`, `playlist_entry_omits_false_flags_and_absent_title`, `poll_period_clamps_to_the_minimum_and_reads_config`, `clock_tracks_frames_and_minimum_delay`, `scaled_size_fits_within_cap_without_upscaling`, `fit_and_steps_follow_the_old_model`, `titles_cascade_by_window_index`, `playback_status_maps_from_transport_state`, `playing_window_wins_over_focused_and_close_clears_both`, `every_media_route_is_registered_and_basic_commands_work`. |
| Greeter | `crates/tinshell-greeter/**` | Copied greeter config defaults and schema; deployed config store and dock config resolution; boot splash defaults and schema inputs; run modes; last-user state; login card state; greetd response steps and PAM notice precedence; PAM failure wording; lock surface fallback; strip local and session domains with logind power actions and no-sink volume policy; preview submission; theme palette; deployment seed rule; window descriptors; `greeter` ping and build report routes. Tests: `defaults_match_shipped_greeter_values`, `schema_is_closed_and_bounds_widths_and_applets`, `settings_read_live_config_over_defaults`, `dock_config_view_prefers_live_then_deployed_then_none`, `preview_accepts_one_login_and_lock_and_ignores_other_values`, `from_env_reads_mode_and_preview_variables`, `last_user_round_trips_and_empty_write_is_ignored`, `submission_validates_user_session_and_busy_state`, `auth_failure_sets_error_state_and_caps_lock_suffix`, `responses_map_to_card_steps`, `specific_pam_notice_survives_the_following_credential_line`, `card_failure_uses_minimal_surface_and_strip_failure_keeps_card`, `local_and_session_domains_are_split`, `power_actions_map_to_logind_methods`, `preview_message_names_session_and_user`, `login_layer_uses_greeter_namespace_overlay_and_exclusive_keyboard`, `lock_and_preview_descriptors_use_greeter_app_id`, `seed_preserves_existing_unless_forced`, `boot_defaults_match_shipped_values_and_schema_bounds`, `greeter_registers_ping_and_build_report`, `mirrored_defaults_match_the_dock_menu_tokens`, `credential_failures_use_retry_wording`, `expired_and_locked_accounts_get_actionable_lines`, `stack_failures_keep_raw_evidence_and_unknown_codes_stay_visible`. |

### Milestone 3 shared contracts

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

### Milestone 3 ownership boundaries

- One worker owns each app crate directory. Shared crate changes go through the
  lead rather than into an app worker's edit.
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

## Milestone 4 work packages

These rows track the machine integration work. Script, unit and generator
tests run in isolated temporary directories and dry-run mode. The workspace
binaries for the CLI launchers, boot orchestrator, greeter, rules, palette and
emoji commands exist and their unit and CLI integration tests pass. Release
binaries and the source stamp are current. No host install, unit start,
compositor reload or host switchover has run; user install, root install and
switchover apply and rollback passed in an isolated staging rehearsal.

| Work package | Owned paths | Contract and tests | Status |
| --- | --- | --- | --- |
| CLI launchers and handlers | `scripts/tinshell-*`, `scripts/ensure-*.sh`, `scripts/notify-failed.sh`, `scripts/restart-shell.sh`, `scripts/route-map.conf` | Token-based launcher dispatch, environment defaults and handler argument mapping. Tests: `scripts/tests/test_scripts.sh` launcher and handler checks. Required binaries are listed in `AGENTS.md`. | in-progress |
| Promptd client wrappers | `scripts/clients/**` | Installed names keep their contracts; requests use separate tokens and base64 payloads; cancel and fallback paths stay unchanged. Tests: `scripts/tests/test_scripts.sh` prompt, zenity and pinentry checks. | in-progress |
| Systemd, tmpfiles and pacman files | `systemd/**` | Shell, warm, fallback fleet, dev promptd, portal, polkit and amdgpu units; applets tmpfiles; session-log hook. Tests: rendered into an isolated HOME by `scripts/install-user.sh` in `test_scripts.sh`; shellcheck and `bash -n` through `scripts/check-scripts.sh`. | in-progress |
| Desktop entries and portal files | `desktop/**` | Four templates with tree and home tokens, mime types unchanged, portal file installed and `portals.conf` merged idempotently. Tests: `test_scripts.sh` user install checks. | in-progress |
| Hyprland rules and binds | `scripts/hypr-rules.json`, `scripts/gen-hypr-rules.py`, `scripts/gen-hypr-rules.sh`, `scripts/check-hypr-rules.sh` | Fixed three-digit fragment names, duplicate normalized key rejection, placeholder, local config size reader with defaults fallback, atomic writes and stale check. Tests: `scripts/tests/test_rules.py`. | in-progress |
| Palette and emoji gates | `scripts/palette/**`, `scripts/check-palette.sh`, `scripts/check-emoji.sh`, `scripts/lib/palette_pin_check.py` | Pin validation, exit codes 0, 1 and 2, input checks, wrapper argument forwarding. Rust `tinshell-palette` and `tinshell-emoji` generators and committed carriers exist; palette is current at revision 2575377. Emoji source data is external and absent on this host, so `check-emoji.sh` exits 2 without `--source`. Tests: `test_scripts.sh` gate checks and `test_tools.py` pin checks. | in-progress |
| Boot splash integration | `systemd/boot/**`, `scripts/boot-splash/**`, `scripts/check-boot-splash.sh`, `scripts/install-boot-splash.sh` | External asset checks, dracut module and unit deployment, ported C source and refresh script, source-directory contract. Tests: `test_scripts.sh` fake sysroot check, source presence check and C compile check; `check-scripts.sh` syntax and shellcheck. Refresh against boot images is not run by tests. | in-progress |
| Deploy config and installers | `setup.sh`, `scripts/install-*.sh`, `scripts/lib/**` | Seed, payload and line rules; user and root installers; greeter stamp refusal and config seed; boot splash deploy; linger plan. Tests: `test_scripts.sh` deploy rules, template rendering, user install and greeter deploy; setup dry-run writes nothing. | in-progress |
| Switchover and development isolation | `scripts/switchover.sh`, `scripts/snapshot.py`, `scripts/dev-env.sh` | Snapshot and restore of files, symlinks and absent paths; digest check; dry-run writes nothing; isolated XDG and names. Tests: `test_tools.py` snapshot checks and `test_scripts.sh` dev-env and switchover plan checks. | in-progress |
| Verification gates | `scripts/build-all.sh`, `scripts/build_stamp.py`, `scripts/check-builds.sh`, `scripts/check-scripts.sh`, `scripts/check-paths.py` | Source fingerprint with changed, added and removed names; required binary check; script lint; local path detector and allowlist. Tests: `test_tools.py` path and stamp checks; `check-scripts.sh`; `check-builds.sh --dry-run`. `scripts/check-paths.py` reports 0 hits in 605 tracked text files; `scripts/check-hypr-rules.sh --target ...` renders 14 fragments; `scripts/build-all.sh` and `scripts/check-builds.sh` pass with current release binaries and source stamp. | in-progress |
| Host bridge and palette write | `crates/tinshell-app/src/bridge.rs`, `crates/tinshell-cli/src/{host,greeter,palette}.rs`, `crates/tinshell-cli/assets/palette/**`, app window implementations across all app crates, `crates/tinshell-portal/src/pointer.rs` | Bridge tests `bridge::tests::sync_creates_dedupes_and_destroys_host_windows`, `events_route_by_key_and_present_only_configured_dirty_windows`, `close_event_destroys_the_window_and_unknown_events_are_ignored`, `input_region_is_applied_on_create_and_when_it_changes`, `output_event_reaches_app_and_marks_windows_dirty`; CLI tests `host_service_box_attaches_window_bindings_events_and_render`, `portal_window_routes_pointer_hover_selection_and_accept`, `portal_pointer_clicks_header_toggle_and_cancel_button`; portal crate tests `app::tests::pointer_filter_dropdown_opens_and_selects_option_through_bridge` and `app::tests::pointer_preview_open_button_accepts_selected_file_through_bridge`; palette tests `palette_write_renders_carriers_and_check_reads_them_back` and `palette_gate_maps_drift_and_render_failures_to_exit_codes`; unload tests `closing_the_last_window_signals_unload_and_windows_render` in files and media and `closing_the_last_editor_signals_unload_and_windows_render` in annotate; `dbus::tests::zero_read_timeout_returns_would_block_without_blocking`. Isolated fake-Wayland live validation mapped dock, notifications, promptd and portal windows and delivered key and pointer events. Gaps: real compositor configure path and popup/parent behaviour unverified; host redraws all bridged windows each loop. | in-progress |
