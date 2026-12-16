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

## Surfaces, apps and modes

| Item | Required behaviour | Status |
| --- | --- | --- |
| Dock layer window | One window per monitor, band height equal to `layout.pillHeight`, applet row, backdrop pill, input region, panel overlays, placement edges and margins, move mode, touch and tablet handling. | not-started |
| Launcher window | Layer window with query entry, result list, preview row, emoji grid, centred vertical placement, scroll handover, insertion path and clipboard restore. | not-started |
| Notification popup overlay | Full-screen overlay whose input region is the card column; newest-first stack, urgency tiers, default popup timeouts of 15 s normal and 8 s low, critical visibility, DnD and inhibitor suppression, card actions, swipe and close, artwork and body markup. | not-started |
| Notification centre | Width 500 with content height between 220 and 600 following content; history list, grouping, clear, inhibitors control, scroll cap at `centre.maxHeight`, keymode exclusive while open, blur and close behaviour. | not-started |
| Notification daemon | Own `org.freedesktop.Notifications`, ignore client timeout, resolve and forget entries, history memory, action handlers, persistence of unresolved entries in gsettings. | not-started |
| Keyboard window | `keyboard-main` layer window, standard and thumbs layouts, key scale, repeat, modifiers, shift and caps state, show modes, touch and tablet behaviour, key injection through ydotool. | not-started |
| Keyboard gate | `keyboard.enabled` read at startup; default is false in tinshell v2 as an approved divergence from the tinshell v1 effective default of true; disabled mode registers only the stub reply and imports no keyboard code. | not-started |
| Clipboard capture loop | Resident capture gated on `clipboard.capture`, `wl-paste` probes with timeout, flavour selection order, GIF before PNG, own-echo 500 ms filter, content hash duplicate promotion, image and thumbnail storage. | not-started |
| Clipboard picker | Searchable history, pinned rows, pin and delete controls, preview route, persist-images toggle, Escape and outside-click dismissal, keyboard bindings in capture phase. | not-started |
| Promptd dialog | Single reused centred layer window; ask, approve, input, confirm, choice and form kinds; focus on map; Return and Escape; path autofill; scrolling lists; spinner and lock during validation; cancel and error handling, including visible approve payload `error` text. | not-started |
| Promptd sudo approval | `cacheValid` handling, local `sudo -n -v` fallback, password validation through libpam using the `astal-auth` service, cache re-check lock, red mask and error message, three attempts then `auth-failed`, 0600 password file with newline. | not-started |
| Polkit agent | Register and unregister on system bus, `unix-session` subject with active graphical session id from both status and register replies, held `BeginAuthentication` reply, PAM helper socket conversation at `/run/polkit/agent-helper.socket`, cancel and failure replies, one auth at a time, no password logging. | not-started |
| Portal FileChooser | Own impl name, `OpenFile`, `SaveFile` and `SaveFiles` with deferred inline reply, Request `Close`, option unpacking, shared card listing, places rail, preview pane, multi-select, save-name and overwrite guards, `SaveFiles` collision check. | not-started |
| Portal `.portal` and `portals.conf` | Install backend id `tinshell-portal`, prefer `FileChooser=tinshell-portal` without clobbering other keys, no session-bus activation file for the impl name. | not-started |
| Notes windows | One frameless window per note, auto-save debounce, Ctrl+S save target, Ctrl+Shift+S save-as, Ctrl+Shift+T reopen, Ctrl+Z and Ctrl+Y history, title rules, storage cap prune by real mtime, session restore with geometry and workspace. | not-started |
| Notes session store | Persist open notes, closed-note stack with geometry and per-note save targets in `notes/state.json`; per-note history files; restore gating and ownership. | not-started |
| Files browser windows | Multi-window browser with per-window navigation, listing generation and cancellable loads, directory monitors, sorting, hidden filter, view columns, path bar, preview pane, mkdir, rename, trash, reveal, open-with-default. | not-started |
| Annotate windows | One window per open image, image decode, canvas zoom and pan, tool selection, strokes, text, colour history, popovers, save to suffix, copy to clipboard, multi-window registry, close teardown. | not-started |
| Media windows | One window per media item or ring, viewer with zoom and animated GIF/WebP frames, playbin3 transport with audio and video, playlist, MPRIS player, status and debug reads, cascade titles, close teardown. | not-started |
| Greeter login | Greetd login screen in its own compositor, user and session selection, last-user persistence, PAM submit and retry through the unchanged `/etc/pam.d/greetd` stack including `pam_gnome_keyring`, error message mapping, caps lock warning, handoff script on success, session environment through `start_session`. | not-started |
| Greeter lock | In-session session lock through ext-session-lock protocol, PAM authentication of process owner through system libpam, unchanged PAM stack, no greetd or handoff, no last-user state file, same card UI and applet strip. | not-started |
| Greeter preview | Windowed prototype for login and lock cards with the real applet strip, no greetd, PAM or session lock. Preview development mode accepts `1`, `login` and `lock`; the old harness mode is replaced by the Rust test and pixel harness. | not-started |
| Greeter applet strip | Shared applet renderer on an embedded row, local domains for pre-session readings including volume and power-supply events, volume reports no sink before login, socket reads for session domains, charge cap shared with session, logind power actions. | not-started |
| Session-transition overlay | Full-screen scrim for lock and logout transitions, compositor blur and no animation, held until the next surface paints. | not-started |
| Boot screen | Initramfs passphrase screen: retained C program, external asset contract and prerequisites, committed images, fade steps and timing, LUKS ask-password integration, frame restore, mark reveal, fallback to text prompt. | not-started |
| Desktop entries | Four entries installed with tree path substitution, mime types and `xdg-mime` defaults, markdown only for notes, directory only for files, no mime type for annotate, concrete media types. | not-started |
| Launcher sources and bangs | App, path, URL, time, units, calculator, bangs, emoji sources; query dispatch rules; cancellation of pending async work; about 60 bangs; emoji mode, recents and ranking. | not-started |

## Applets and dock row

| Item | Required behaviour | Status |
| --- | --- | --- |
| Dock row | Config-driven applet order, slot layout, eager grow and lazy shrink, segmented backdrop, input region, single-open panel hub, panel placement, panel close grace, reopen in place, deactivated applets. | not-started |
| Dock pointer and touch | Geometric pointer router, device-based touch detection, touch-open origin, tablet auto-close timer, touch interaction span, release routing, no-hover behaviour, move mode drag increments. | not-started |
| Dock applet crossing | Birth intro alpha, declared element cross-fades, value tick for numeric readouts, shared drawing helpers, Cairo draw path. | not-started |
| Dock overflow | Overflow dial and clock, auto, show and hide modes, reveal fan-out, overflow idle timer, move-mode entry, deactivated applet gate. | not-started |
| Clock | Analogue, clean and digital modes; stacked and one-line digital layout; tick dials; transient volume and brightness readouts; battery idle readout; reappear and hold timings; clock text and colours. | not-started |
| Applet: performance | CPU, RAM and temperature rings, auto profile, profile restore and TLP profile reading, uptime text, temperature colour policy, CPU and RAM thresholds. | not-started |
| Applet: battery | Charge percentage and ring, wattage readout, charging and plugged colour policy, charge limit segment, charge-threshold slider, sysfs drift heal, fully-charged counter, low-battery warning latch, plugged-since store. | not-started |
| Applet: media | MPRIS player and track readout, play/pause, previous and next controls, progress ring, player-colour selection, idle fallback and click-to-open. | not-started |
| Applet: volume | Default-sink level and mute, ring and percentage readout, drag and wheel control, per-device-type ring colour, no-sink state. | not-started |
| Applet: brightness | Screen backlight level, ring and percentage readout, drag and wheel control, writer through logind session on the greeter. | not-started |
| Applet: screengrab | Capture mode step, still, video and region selection, overlay controls, recording blink and stop, show-dock setting, capture settings menu, notification with annotate and preview actions, clipboard copy. | not-started |
| Applet: wifi | Connection state icon set, signal ring, rate rings, scan and connect menu, saved networks, forget, enable toggle, scan cache and menu polling. | not-started |
| Applet: bluetooth | Adapter power, connection state, device list, discovery start and stop, pair, connect, disconnect, remove, agent registration, persisted adapter power, device-type glyphs. | not-started |
| Applet: workspaces | Slider from workspace 1 to 11, workspace number in disc, active workspace tracking, drag hover number, Hyprland event stream, commit on release, poll fallback. | not-started |
| Applet: keyboard | Show-mode step, layout cycle step, on-screen keyboard toggle, disabled gate state. | not-started |
| Applet: lockSession | Sleep inhibit toggle with logind fd and restore, notifications toggle, lock, logout actions, step menu rows. | not-started |
| Applet: power | Uptime disc readout, sleep, hibernate, restart and shutdown step selector, logind confirmation and denial handling. | not-started |
| Applet backend domains | Battery, bluetooth, brightness, CPU, fs, media window, MPRIS, network, power, power profile, power-supply events, screengrab, screengrab naming, system, tablet, TLP, volume, wifi and workspaces domains with the same members and error envelope. | not-started |
| Applet backend socket | Unix socket `/run/tinshell/applets.sock` in `/run/tinshell` mode 2750, group `tinshell-greeter`, new tinshell v2 typed framing in place of the old line protocol, request ids and hello version equivalent, owner-only mutators and stores, member token resolution, group exception for brightness write, every in-repo caller updated. | not-started |

## Commands

Every path is registered in the old request registry. Tinshell v2 designs new
CLI syntax and IPC. Every in-repo caller, including scripts, keybinds,
clients, probes, unit files and generated rules, is updated to it. Each
operation, its arguments, reply data and error behaviour must exist. Status
applies to the equivalent tinshell v2 command and its tests.

### App commands

| Command | Behaviour | Status |
| --- | --- | --- |
| `annotate ping` | Reply `pong`. | not-started |
| `annotate open <image-path>` | Mount a new editor for a decodable still; refuse missing, directory, non-regular and non-image paths with the old errors. | not-started |
| `annotate save` | Save the newest editor image and strokes to `<base><suffix>.png`; notify; copy when configured. | not-started |
| `annotate close` | Close every editor window. | not-started |
| `annotate config get`, `set`, `reload`, `all` | Shared config command contract. | not-started |
| `clipboard toggle`, `show`, `hide` | Picker visibility. | not-started |
| `clipboard focus-search` | Focus the search entry. | not-started |
| `clipboard history [<limit>]` | Metadata rows newest first, default 20, strict argument check. | not-started |
| `clipboard entry <id> [--reveal]` | One metadata row; `--reveal` alone returns text or absolute image path; unknown flags refused. | not-started |
| `clipboard clear` | Clear entries, keep pins. | not-started |
| `clipboard delete <id>` | Delete one entry. | not-started |
| `clipboard pin <id>`, `unpin <id>` | Change pin state. | not-started |
| `clipboard debug` | Capture state and entry and pin counts. | not-started |
| `clipboard dump-heap <absolute-path>` | Write heap snapshot diagnostic. | not-started |
| `clipboard config get`, `set`, `reload` | Shared config command contract. | not-started |
| `dock config get`, `set`, `reload`, `update` | Dock config paths, atomic batch update, tier response and rebuild or redraw. | not-started |
| `dock debug geo` | Geometry log dump. | not-started |
| `dock debug gc` | Trigger collection diagnostic. | not-started |
| `dock debug windows` | Applet list debug. | not-started |
| `dock debug toplevels` | Toplevel census by label. | not-started |
| `dock debug state` | Dock state store dump. | not-started |
| `dock debug redraw` | Force redraw. | not-started |
| `dock debug menu` | Menu state dump. | not-started |
| `dock debug wifi` | Wifi status, scan and saved list with timings. | not-started |
| `dock debug screengrab` | Drive still or video capture in fullscreen, window or select mode, or stop recording. | not-started |
| `dock debug overflow` | Overflow info dump. | not-started |
| `dock debug region` | Single-window band region dump. | not-started |
| `dock debug focus` | Layer-window keyboard and focus state. | not-started |
| `dock menu wifi`, `bluetooth`, `close`, `screengrab-capture`, `screengrab-settings` | Open and close dock menus. | not-started |
| `dock screengrab capture still|video fullscreen|window|select` | Applet capture path used by Print and menu actions. | not-started |
| `dock tablet get`, `set` | Read or override tablet mode. | not-started |
| `dock quit` | Fade own dock; quit only when this process is the dock island. | not-started |
| `files ping` | Reply `pong`. | not-started |
| `files open [path]` | Surface browser and navigate, create when none open, expand tilde. | not-started |
| `files new [path]` | Open a new independent browser window. | not-started |
| `files navigate <path>` | Navigate active window; error when none. | not-started |
| `files up`, `back`, `forward`, `reload` | Navigation and reload on active window. | not-started |
| `files close` | Close active window through its close path; other windows stay. | not-started |
| `files toggle-hidden` | Toggle hidden filter in every window; reply `hidden: on|off`. | not-started |
| `files mkdir <name>` | Create directory in current directory. | not-started |
| `files rename <new-name>` | Rename selected item. | not-started |
| `files trash` | Trash selected item. | not-started |
| `files reveal <path>` | Navigate to parent and select item after listing. | not-started |
| `files config get`, `set`, `reload`, `all` | Shared config command contract. | not-started |
| `keyboard toggle`, `show`, `hide` | Keyboard visibility. | not-started |
| `keyboard ping` | Reply `pong`. | not-started |
| `keyboard rebuild` | Rebuild key rows after layout or scale change. | not-started |
| `keyboard status` | Layout, show mode, visibility, shift and caps state. | not-started |
| `keyboard key <key>` | Inject a key. | not-started |
| `keyboard repeat get` | Repeat state. | not-started |
| `keyboard layout get`, `set`, `next` | Layout state store read and write. | not-started |
| `keyboard show-mode get`, `set` | Show policy. | not-started |
| `keyboard tablet get`, `set` | Tablet-mode override. | not-started |
| `keyboard debug css`, `debug tree` | Introspection dumps. | not-started |
| `keyboard config get`, `set`, `reload`, `all` | Shared config command contract. | not-started |
| `launcher toggle`, `show`, `hide` | Launcher visibility. | not-started |
| `launcher emoji` | Open emoji mode; close when already emoji; switch otherwise. | not-started |
| `launcher emoji-insert <glyph>` | Insert glyph without opening grid. | not-started |
| `launcher emoji-debug` | Table size, mode, typer, grid and recents. | not-started |
| `launcher apps reload` | Re-index desktop entries. | not-started |
| `launcher debug activate`, `debug entry`, `debug preview`, `debug query <query>` | Drive or read the live launcher. | not-started |
| `launcher debug scroll <wheel|surface|status> <delta> [list|grid]` | Apply or read scroll position. | not-started |
| `launcher config get`, `set`, `reload`, `all` | Shared config command contract. | not-started |
| `media ping` | Reply `pong`. | not-started |
| `media open [path-or-url]` | Focus newest window or create; load one file and switch mode by kind; empty argument only focuses. | not-started |
| `media new [path-or-url]` | Always open another window. | not-started |
| `media ring <path-or-dir>` | Load directory stills sorted starting at named entry; refuse when none. | not-started |
| `media append <path-or-url>` | Queue and play; open transport when none. | not-started |
| `media close` | Close active window; error when none. | not-started |
| `media toggle`, `pause` | Transport state. | not-started |
| `media play` | Resume transport; with index, jump playlist. | not-started |
| `media seek <+sec|-sec|sec|pct%>` | Seek position. | not-started |
| `media volume <0-100|+N|-N>`, `mute` | Transport volume and mute. | not-started |
| `media next`, `prev` | Step active viewer ring or transport queue. | not-started |
| `media zoom fit|in|out|100` | Active surface zoom in viewer or transport. | not-started |
| `media playlist` | JSON entries with filename, title, current and playing. | not-started |
| `media play <idx>` | Jump to playlist index. | not-started |
| `media remove <idx>`, `clear`, `shuffle` | Queue edits. | not-started |
| `media speed <x>` | Playback rate. | not-started |
| `media status` | JSON transport status or no-window error. | not-started |
| `media preview on|off|toggle|mode pane|full|width <px>|status` | Shared preview state read and write. | not-started |
| `media debug viewer`, `debug-unload` | Viewer mode and frame count; force lazy unload cycle. | not-started |
| `media config get`, `set`, `reload`, `all` | Shared config command contract. | not-started |
| `notes ping` | Reply `pong`. | not-started |
| `notes fresh` | New empty note; never consult closed history. | not-started |
| `notes new` | Reopen most recent closed note with geometry, or fresh blank. | not-started |
| `notes open <name-or-path>` | Create or open note, focus when already open. | not-started |
| `notes close <name-or-path>` | Close window but keep file. | not-started |
| `notes list` | Note file names one per line. | not-started |
| `notes session` | Session tracking debug state. | not-started |
| `notes history` | Edit chains of open notes. | not-started |
| `notes config get`, `set`, `reload`, `all` | Shared config command contract. | not-started |
| `notifications ping` | Reply `pong`. | not-started |
| `notifications toggle-centre`, `show-centre`, `hide-centre` | Centre visibility. | not-started |
| `notifications dnd get`, `dnd set on|off` | Do-not-disturb state. | not-started |
| `notifications dismiss <id>` | Remove from screen, keep history row. | not-started |
| `notifications forget <id>` | Remove from screen and history. | not-started |
| `notifications close-all` | Dismiss live entries and wipe history. | not-started |
| `notifications invoke <id> [action]` | Run notification action. | not-started |
| `notifications history` | Current history entries. | not-started |
| `notifications inhibitor add|remove|clear|get <app-id>` | Inhibitor set. | not-started |
| `notifications debug centre`, `debug dump` | Introspection dumps. | not-started |
| `notifications config get`, `set`, `reload`, `all` | Shared config command contract. | not-started |
| `polkit status` | Agent bus state, session id, locale and active cookie. | not-started |
| `polkit register` | Register agent and return session subject. | not-started |
| `polkit unregister` | Unregister agent. | not-started |
| `polkit debug ping` | Reply `pong`. | not-started |
| `portal ping` | Reply `pong` with impl name. | not-started |
| `promptd ping` | Reply `pong`. | not-started |
| `promptd askpass <b64>` | Password prompt; password or cancelled. | not-started |
| `promptd approve <b64>` | Command approval payload with decision, password file, deny or auth failure. | not-started |
| `promptd input <b64>` | Masked, text or number input. | not-started |
| `promptd confirm <b64>` | Confirmation dialog with optional labels. | not-started |
| `promptd choice <b64>` | Option list dialog. | not-started |
| `promptd form <b64>` | Multi-field form returning JSON. | not-started |
| `promptd close` | Dismiss the open prompt. | not-started |
| `promptd config get`, `set`, `reload`, `all` | Config contract; schema rejects every key. | not-started |

### Coordinator commands

| Command | Behaviour | Status |
| --- | --- | --- |
| `lazy status` | List loaded lazy apps in the instance without loading any. | not-started |
| `<lazy-app> quit` | Unload a lazy app in a resident host and release its claim; never quit the host. | not-started |
| `<instance> quit` | Run teardown and quit the instance. | not-started |
| `<instance> debug build` | Report bundle and source stamp. | not-started |
| `<instance> debug frames` | Measure frame cadence on demand. | not-started |

### Applet backend requests

Each row is the `applets <domain> <member>` request and its socket equivalent.
Arguments travel base64-encoded JSON and replies use the `{ok,value}` or
`{ok:false,error}` envelope.

| Command | Behaviour | Status |
| --- | --- | --- |
| `applets battery batteryColour` | domain member. | not-started |
| `applets battery chargeThresholdStore.path` | state store method. | not-started |
| `applets battery chargeThresholdStore.get` | state store method. | not-started |
| `applets battery chargeThresholdStore.ready` | state store method. | not-started |
| `applets battery chargeThresholdStore.set` | state store method. | not-started |
| `applets battery chargeThresholdStore.reload` | state store method. | not-started |
| `applets battery chargeThresholdStore.dump` | state store method. | not-started |
| `applets battery pluggedSinceStore.path` | state store method. | not-started |
| `applets battery pluggedSinceStore.get` | state store method. | not-started |
| `applets battery pluggedSinceStore.ready` | state store method. | not-started |
| `applets battery pluggedSinceStore.set` | state store method. | not-started |
| `applets battery pluggedSinceStore.reload` | state store method. | not-started |
| `applets battery pluggedSinceStore.dump` | state store method. | not-started |
| `applets battery batteryState` | domain member. | not-started |
| `applets bluetooth bluetoothEnabledStore.path` | state store method. | not-started |
| `applets bluetooth bluetoothEnabledStore.get` | state store method. | not-started |
| `applets bluetooth bluetoothEnabledStore.ready` | state store method. | not-started |
| `applets bluetooth bluetoothEnabledStore.set` | state store method. | not-started |
| `applets bluetooth bluetoothEnabledStore.reload` | state store method. | not-started |
| `applets bluetooth bluetoothEnabledStore.dump` | state store method. | not-started |
| `applets bluetooth isBluetoothEnabled` | domain member. | not-started |
| `applets bluetooth setBluetoothEnabled` | domain member. | not-started |
| `applets bluetooth bluetoothStatus` | domain member. | not-started |
| `applets bluetooth subscribeBluetoothStatus` | stream member. | not-started |
| `applets bluetooth adapterExists` | domain member. | not-started |
| `applets bluetooth listBluetoothDevices` | domain member. | not-started |
| `applets bluetooth adapterDiscovering` | domain member. | not-started |
| `applets bluetooth startDiscovery` | domain member. | not-started |
| `applets bluetooth stopDiscovery` | domain member. | not-started |
| `applets bluetooth connectDevice` | domain member. | not-started |
| `applets bluetooth disconnectDevice` | domain member. | not-started |
| `applets bluetooth removeDevice` | domain member. | not-started |
| `applets bluetooth pairDevice` | domain member. | not-started |
| `applets bluetooth registerAgent` | domain member. | not-started |
| `applets bluetooth unregisterAgent` | domain member. | not-started |
| `applets brightness brightnessState` | domain member. | not-started |
| `applets brightness setScreenBrightness` | domain member. | not-started |
| `applets cpu cpuUtilization` | domain member. | not-started |
| `applets cpu cpuTemperature` | domain member. | not-started |
| `applets cpu ramUtilization` | domain member. | not-started |
| `applets fs readFile` | domain member. | not-started |
| `applets fs listDir` | domain member. | not-started |
| `applets fs readFileAsync` | domain member. | not-started |
| `applets fs writeFileAsync` | domain member. | not-started |
| `applets fs readUserFileAsync` | domain member. | not-started |
| `applets fs writeUserFileAsync` | domain member. | not-started |
| `applets media-window findMediaWindow` | domain member. | not-started |
| `applets mpris mprisState` | stream member. | not-started |
| `applets mpris playPause` | domain member. | not-started |
| `applets mpris next` | domain member. | not-started |
| `applets mpris previous` | domain member. | not-started |
| `applets network netState` | domain member. | not-started |
| `applets power executePowerAction` | domain member. | not-started |
| `applets power isInhibitActive` | domain member. | not-started |
| `applets power restoreInhibitState` | domain member. | not-started |
| `applets power-profile profileStore.path` | state store method. | not-started |
| `applets power-profile profileStore.get` | state store method. | not-started |
| `applets power-profile profileStore.ready` | state store method. | not-started |
| `applets power-profile profileStore.set` | state store method. | not-started |
| `applets power-profile profileStore.reload` | state store method. | not-started |
| `applets power-profile profileStore.dump` | state store method. | not-started |
| `applets power-profile readProfile` | domain member. | not-started |
| `applets power-profile writeProfile` | domain member. | not-started |
| `applets power-profile onProfileChanged` | stream member. | not-started |
| `applets power-supply-events onPowerSupplyEvent` | stream member. | not-started |
| `applets system gpuColour` | domain member. | not-started |
| `applets system systemUptime` | domain member. | not-started |
| `applets system systemTick` | domain member. | not-started |
| `applets tablet onTabletChange` | stream member. | not-started |
| `applets tablet startTabletWatchdog` | domain member. | not-started |
| `applets tablet setTabletOverride` | domain member. | not-started |
| `applets tablet tabletInfo` | domain member. | not-started |
| `applets tlp tlpProfile` | domain member. | not-started |
| `applets tlp tlpProfileColour` | domain member. | not-started |
| `applets volume sinkReady` | domain member. | not-started |
| `applets volume volumeState` | domain member. | not-started |
| `applets volume setVolume` | domain member. | not-started |
| `applets volume setMuted` | domain member. | not-started |
| `applets wifi wifiStatus` | domain member. | not-started |
| `applets wifi activeWifiSsid` | domain member. | not-started |
| `applets wifi subscribeWifiStatus` | stream member. | not-started |
| `applets wifi setWifiEnabled` | domain member. | not-started |
| `applets wifi scanWifiNetworks` | domain member. | not-started |
| `applets wifi connectWifi` | domain member. | not-started |
| `applets wifi rescanWifi` | domain member. | not-started |
| `applets wifi savedSsidList` | domain member. | not-started |
| `applets wifi forgetWifiNetwork` | domain member. | not-started |
| `applets wifi disconnectWifi` | domain member. | not-started |
| `applets workspaces fetchWorkspaceState` | stream member. | not-started |
| `applets workspaces jumpToWorkspace` | domain member. | not-started |
| `applets workspaces onWorkspaceEvents` | stream member. | not-started |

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
| `appearance.cardColour` | not-started |
| `appearance.cardAlpha` | not-started |
| `appearance.textColour` | not-started |
| `appearance.accentColour` | not-started |
| `appearance.selectionColour` | not-started |
| `appearance.hoverColour` | not-started |
| `window.defaultWidth` | not-started |
| `window.defaultHeight` | not-started |
| `tools.lineWidth` | not-started |
| `tools.fontSize` | not-started |
| `tools.colours` | not-started |
| `export.suffix` | not-started |
| `export.copyToClipboard` | not-started |

### clipboard

| Key | Status |
| --- | --- |
| `capture` | not-started |
| `maxEntries` | not-started |
| `persistImages` | not-started |
| `window.width` | not-started |
| `window.maxWidth` | not-started |
| `window.maxHeight` | not-started |
| `appearance.cardRgb` | not-started |
| `appearance.cardAlpha` | not-started |
| `appearance.radius` | not-started |
| `appearance.ink` | not-started |
| `appearance.muted` | not-started |
| `appearance.accent` | not-started |
| `appearance.hoverBg` | not-started |
| `appearance.focusBg` | not-started |

### dock

| Key | Status |
| --- | --- |
| `applets` | not-started |
| `layout.iconSize` | not-started |
| `layout.pillHeight` | not-started |
| `layout.spacing` | not-started |
| `layout.marginTop` | not-started |
| `layout.marginBottom` | not-started |
| `layout.marginLeft` | not-started |
| `layout.marginRight` | not-started |
| `fonts.family` | not-started |
| `fonts.iconSize` | not-started |
| `fonts.labelSize` | not-started |
| `fonts.degreeSize` | not-started |
| `timing.framerate` | not-started |
| `timing.clockTickMs` | not-started |
| `timing.leaveGrace` | not-started |
| `timing.pillAnim` | not-started |
| `timing.externalChange` | not-started |
| `timing.stepSnap` | not-started |
| `timing.appearAnim` | not-started |
| `timing.appearOutAnim` | not-started |
| `timing.fadeAnim` | not-started |
| `timing.fadeEasing` | not-started |
| `timing.tickAnim` | not-started |
| `timing.overflowIdle` | not-started |
| `timing.moveModeTimeout` | not-started |
| `timing.recordingBlink` | not-started |
| `timing.menuFade` | not-started |
| `timing.poll.tlp` | not-started |
| `timing.poll.chargeThreshold` | not-started |
| `timing.poll.batteryPower` | not-started |
| `timing.poll.cpu` | not-started |
| `timing.poll.ram` | not-started |
| `timing.poll.temp` | not-started |
| `timing.poll.brightness` | not-started |
| `timing.poll.volume` | not-started |
| `timing.poll.uptime` | not-started |
| `timing.poll.wifi` | not-started |
| `timing.poll.bluetooth` | not-started |
| `timing.poll.autoProfile` | not-started |
| `timing.poll.media` | not-started |
| `timing.poll.wifiMenu` | not-started |
| `timing.poll.bluetoothMenu` | not-started |
| `timing.moveSnap` | not-started |
| `timing.tabletCloseMs` | not-started |
| `timing.touchCloseMs` | not-started |
| `timing.workspacePoll` | not-started |
| `timing.mediaIdleMs` | not-started |
| `appearance.disc.rgb` | not-started |
| `appearance.disc.alpha` | not-started |
| `appearance.unfilled.rgb` | not-started |
| `appearance.unfilled.alpha` | not-started |
| `appearance.ringThickness` | not-started |
| `appearance.backdrop.rgb` | not-started |
| `appearance.backdrop.alpha` | not-started |
| `appearance.debugFill` | not-started |
| `appearance.textShadow.rgb` | not-started |
| `appearance.textShadow.alpha` | not-started |
| `appearance.textShadow.offset` | not-started |
| `appearance.glyphColour.rgb` | not-started |
| `appearance.glyphColour.alpha` | not-started |
| `appearance.pctTextColour.rgb` | not-started |
| `appearance.pctTextColour.alpha` | not-started |
| `appearance.uptimeTextColour.rgb` | not-started |
| `appearance.uptimeTextColour.alpha` | not-started |
| `appearance.disabledDisc.rgb` | not-started |
| `appearance.disabledDisc.alpha` | not-started |
| `appearance.disabledGlyph.rgb` | not-started |
| `appearance.disabledGlyph.alpha` | not-started |
| `appearance.icons.volumeSilent` | not-started |
| `appearance.icons.volumeLow` | not-started |
| `appearance.icons.volumeHigh` | not-started |
| `appearance.icons.brightness` | not-started |
| `appearance.icons.batteryIdle` | not-started |
| `appearance.icons.sleepBlocked` | not-started |
| `appearance.icons.sleepAllowed` | not-started |
| `appearance.icons.autoProfile` | not-started |
| `appearance.icons.powerSaver` | not-started |
| `appearance.icons.balanced` | not-started |
| `appearance.icons.performanceProfile` | not-started |
| `appearance.icons.hibernate` | not-started |
| `appearance.icons.restart` | not-started |
| `appearance.icons.shutdown` | not-started |
| `appearance.icons.wifiDisabled` | not-started |
| `appearance.icons.wifiScanningWeak` | not-started |
| `appearance.icons.wifiScanningFair` | not-started |
| `appearance.icons.wifiScanningGood` | not-started |
| `appearance.icons.wifiScanningStrong` | not-started |
| `appearance.icons.wifiConnectedWeak` | not-started |
| `appearance.icons.wifiConnectedFair` | not-started |
| `appearance.icons.wifiConnectedGood` | not-started |
| `appearance.icons.wifiConnectedStrong` | not-started |
| `appearance.icons.wifiNoInternetWeak` | not-started |
| `appearance.icons.wifiNoInternetFair` | not-started |
| `appearance.icons.wifiNoInternetGood` | not-started |
| `appearance.icons.wifiNoInternetStrong` | not-started |
| `appearance.icons.wifiOff` | not-started |
| `appearance.icons.wifiOn` | not-started |
| `appearance.icons.wifiReconnect` | not-started |
| `appearance.icons.wifiOpen` | not-started |
| `appearance.icons.bluetoothDisabled` | not-started |
| `appearance.icons.bluetoothIdle` | not-started |
| `appearance.icons.bluetoothConnected` | not-started |
| `appearance.icons.bluetoothOff` | not-started |
| `appearance.icons.bluetoothOn` | not-started |
| `appearance.icons.bluetoothReconnect` | not-started |
| `appearance.icons.bluetoothOpen` | not-started |
| `appearance.icons.volumeMuted` | not-started |
| `appearance.icons.mediaPlaying` | not-started |
| `appearance.icons.mediaPaused` | not-started |
| `appearance.icons.mediaPrev` | not-started |
| `appearance.icons.mediaNext` | not-started |
| `appearance.icons.mediaPause` | not-started |
| `appearance.icons.lock` | not-started |
| `appearance.icons.logout` | not-started |
| `appearance.icons.sleep` | not-started |
| `appearance.icons.overflow` | not-started |
| `appearance.icons.overflowShowAll` | not-started |
| `appearance.icons.overflowHideAll` | not-started |
| `appearance.icons.menuWifiWeak` | not-started |
| `appearance.icons.menuWifiFair` | not-started |
| `appearance.icons.menuWifiGood` | not-started |
| `appearance.icons.menuWifiStrong` | not-started |
| `appearance.icons.menuLock` | not-started |
| `appearance.icons.menuCheck` | not-started |
| `appearance.icons.menuForget` | not-started |
| `appearance.icons.menuBluetooth` | not-started |
| `appearance.icons.menuAudio` | not-started |
| `appearance.icons.menuKeyboard` | not-started |
| `appearance.icons.menuMouse` | not-started |
| `appearance.icons.menuPhone` | not-started |
| `appearance.icons.menuWatch` | not-started |
| `appearance.icons.menuHeadphones` | not-started |
| `appearance.icons.overflowAuto` | not-started |
| `appearance.icons.overflowMove` | not-started |
| `appearance.icons.screengrabStill` | not-started |
| `appearance.icons.screengrabVideo` | not-started |
| `appearance.icons.screengrabFiles` | not-started |
| `appearance.icons.screengrabSettings` | not-started |
| `appearance.icons.screengrabRecording` | not-started |
| `appearance.icons.screengrabFullscreen` | not-started |
| `appearance.icons.screengrabIdle` | not-started |
| `appearance.icons.screengrabWindow` | not-started |
| `appearance.icons.screengrabSelect` | not-started |
| `appearance.icons.screengrabCancel` | not-started |
| `appearance.icons.menuSpinner` | not-started |
| `appearance.icons.screengrabStorage` | not-started |
| `appearance.icons.menuEye` | not-started |
| `appearance.icons.menuEyeOff` | not-started |
| `appearance.icons.mediaOpen` | not-started |
| `appearance.icons.notifications` | not-started |
| `appearance.icons.mediaReturn` | not-started |
| `appearance.icons.keyboardShow` | not-started |
| `appearance.icons.keyboardHide` | not-started |
| `appearance.icons.keyboardCycle` | not-started |
| `appearance.performanceTempColours.red.rgb` | not-started |
| `appearance.performanceTempColours.red.alpha` | not-started |
| `appearance.performanceTempColours.yellow.rgb` | not-started |
| `appearance.performanceTempColours.yellow.alpha` | not-started |
| `appearance.performanceTempColours.green.rgb` | not-started |
| `appearance.performanceTempColours.green.alpha` | not-started |
| `appearance.performanceTempColours.none.rgb` | not-started |
| `appearance.performanceTempColours.none.alpha` | not-started |
| `appearance.batteryWattColours.red.rgb` | not-started |
| `appearance.batteryWattColours.red.alpha` | not-started |
| `appearance.batteryWattColours.green.rgb` | not-started |
| `appearance.batteryWattColours.green.alpha` | not-started |
| `appearance.batteryWattColours.none.rgb` | not-started |
| `appearance.batteryWattColours.none.alpha` | not-started |
| `appearance.ringColours.volume.rgb` | not-started |
| `appearance.ringColours.volume.alpha` | not-started |
| `appearance.ringColours.brightness.rgb` | not-started |
| `appearance.ringColours.brightness.alpha` | not-started |
| `appearance.ringColours.battery.charging.rgb` | not-started |
| `appearance.ringColours.battery.charging.alpha` | not-started |
| `appearance.ringColours.battery.plugged.rgb` | not-started |
| `appearance.ringColours.battery.plugged.alpha` | not-started |
| `appearance.ringColours.battery.ok.rgb` | not-started |
| `appearance.ringColours.battery.ok.alpha` | not-started |
| `appearance.ringColours.battery.warn.rgb` | not-started |
| `appearance.ringColours.battery.warn.alpha` | not-started |
| `appearance.ringColours.battery.low.rgb` | not-started |
| `appearance.ringColours.battery.low.alpha` | not-started |
| `appearance.ringColours.battery.cap.rgb` | not-started |
| `appearance.ringColours.battery.cap.alpha` | not-started |
| `appearance.ringColours.cpu.low.rgb` | not-started |
| `appearance.ringColours.cpu.low.alpha` | not-started |
| `appearance.ringColours.cpu.mid.rgb` | not-started |
| `appearance.ringColours.cpu.mid.alpha` | not-started |
| `appearance.ringColours.cpu.high.rgb` | not-started |
| `appearance.ringColours.cpu.high.alpha` | not-started |
| `appearance.ringColours.ram.rgb` | not-started |
| `appearance.ringColours.ram.alpha` | not-started |
| `appearance.ringColours.wifiRate.down.rgb` | not-started |
| `appearance.ringColours.wifiRate.down.alpha` | not-started |
| `appearance.ringColours.wifiRate.up.rgb` | not-started |
| `appearance.ringColours.wifiRate.up.alpha` | not-started |
| `appearance.ringColours.media.rgb` | not-started |
| `appearance.ringColours.media.alpha` | not-started |
| `appearance.ringColours.volumeByType.bluetooth.rgb` | not-started |
| `appearance.ringColours.volumeByType.bluetooth.alpha` | not-started |
| `appearance.ringColours.volumeByType.usb.rgb` | not-started |
| `appearance.ringColours.volumeByType.usb.alpha` | not-started |
| `appearance.ringColours.volumeByType.speaker.rgb` | not-started |
| `appearance.ringColours.volumeByType.speaker.alpha` | not-started |
| `appearance.ringColours.volumeByType.headset.rgb` | not-started |
| `appearance.ringColours.volumeByType.headset.alpha` | not-started |
| `appearance.ringColours.mediaByPlayer.spotify.rgb` | not-started |
| `appearance.ringColours.mediaByPlayer.spotify.alpha` | not-started |
| `appearance.ringColours.mediaByPlayer.vlc.rgb` | not-started |
| `appearance.ringColours.mediaByPlayer.vlc.alpha` | not-started |
| `appearance.ringColours.mediaByPlayer.firefox.rgb` | not-started |
| `appearance.ringColours.mediaByPlayer.firefox.alpha` | not-started |
| `appearance.ringColours.mediaByPlayer.mpv.rgb` | not-started |
| `appearance.ringColours.mediaByPlayer.mpv.alpha` | not-started |
| `appearance.stepColours.performance` | not-started |
| `appearance.stepColours.lockSession` | not-started |
| `appearance.stepColours.power` | not-started |
| `appearance.stepColours.wifi` | not-started |
| `appearance.stepColours.bluetooth` | not-started |
| `appearance.stepColours.media` | not-started |
| `appearance.stepColours.overflow` | not-started |
| `appearance.stepColours.screengrab` | not-started |
| `appearance.stepColours.keyboard` | not-started |
| `appearance.thresholds.batteryLow` | not-started |
| `appearance.thresholds.batteryNotifyPct` | not-started |
| `appearance.thresholds.batteryWarn` | not-started |
| `appearance.thresholds.cpuHigh` | not-started |
| `appearance.thresholds.cpuMid` | not-started |
| `appearance.thresholds.dragDeadZone` | not-started |
| `appearance.thresholds.volumeHigh` | not-started |
| `appearance.wifi.floor` | not-started |
| `appearance.wifi.window` | not-started |
| `appearance.menu.width` | not-started |
| `appearance.menu.maxWidth` | not-started |
| `appearance.menu.cornerRadius` | not-started |
| `appearance.menu.rowHeight` | not-started |
| `appearance.menu.fontSize` | not-started |
| `appearance.menu.emojiSize` | not-started |
| `appearance.menu.maxRows` | not-started |
| `appearance.menu.bg.rgb` | not-started |
| `appearance.menu.bg.alpha` | not-started |
| `appearance.menu.rowHighlight.rgb` | not-started |
| `appearance.menu.rowHighlight.alpha` | not-started |
| `appearance.menu.rowActive.rgb` | not-started |
| `appearance.menu.rowActive.alpha` | not-started |
| `appearance.menu.text.rgb` | not-started |
| `appearance.menu.text.alpha` | not-started |
| `appearance.menu.mutedText.rgb` | not-started |
| `appearance.menu.mutedText.alpha` | not-started |
| `appearance.menu.accent.rgb` | not-started |
| `appearance.menu.accent.alpha` | not-started |
| `appearance.menu.glowAlpha` | not-started |
| `appearance.menu.danger.rgb` | not-started |
| `appearance.menu.danger.alpha` | not-started |
| `appearance.recordingColour.rgb` | not-started |
| `appearance.recordingColour.alpha` | not-started |
| `appearance.clock.enabled` | not-started |
| `appearance.clock.reappearMs` | not-started |
| `appearance.clock.transientHoldMs` | not-started |
| `appearance.clock.minorTicksPerGap` | not-started |
| `appearance.clock.mode` | not-started |
| `appearance.clock.digitalLayout` | not-started |
| `appearance.clock.text.rgb` | not-started |
| `appearance.clock.text.alpha` | not-started |
| `appearance.clock.hour.rgb` | not-started |
| `appearance.clock.hour.alpha` | not-started |
| `appearance.clock.minute.rgb` | not-started |
| `appearance.clock.minute.alpha` | not-started |
| `appearance.clock.second.rgb` | not-started |
| `appearance.clock.second.alpha` | not-started |
| `appearance.clock.centre.rgb` | not-started |
| `appearance.clock.centre.alpha` | not-started |
| `appearance.clock.dot.rgb` | not-started |
| `appearance.clock.dot.alpha` | not-started |
| `screengrab.dir` | not-started |
| `screengrab.format` | not-started |
| `screengrab.jpegQuality` | not-started |
| `screengrab.codec` | not-started |
| `screengrab.framerate` | not-started |
| `screengrab.videoQuality` | not-started |
| `screengrab.nameTemplate` | not-started |
| `screengrab.audio` | not-started |
| `screengrab.cursor` | not-started |
| `screengrab.notify` | not-started |
| `screengrab.showDock` | not-started |
| `screengrab.overlayPos` | not-started |
| `screengrab.overlayOffset` | not-started |
| `screengrab.captureMode` | not-started |
| `screengrab.hwEncode` | not-started |
| `screengrab.vaapiDevice` | not-started |

### files

| Key | Status |
| --- | --- |
| `appearance.cardColour` | not-started |
| `appearance.cardAlpha` | not-started |
| `appearance.textColour` | not-started |
| `appearance.accentColour` | not-started |
| `appearance.selectionColour` | not-started |
| `appearance.hoverColour` | not-started |
| `appearance.fontSize` | not-started |
| `appearance.iconSize` | not-started |
| `window.width` | not-started |
| `window.height` | not-started |
| `startup.dir` | not-started |
| `view.sortDirsFirst` | not-started |
| `view.showSize` | not-started |
| `view.showModified` | not-started |
| `timing.reloadDebounceMs` | not-started |
| `trash.useTrash` | not-started |
| `trash.confirm` | not-started |

### greeter

| Key | Status |
| --- | --- |
| `defaultUser` | not-started |
| `defaultSession` | not-started |
| `appearance.timeFormat` | not-started |
| `appearance.dateFormat` | not-started |
| `appearance.clockVisible` | not-started |
| `appearance.sessionPickerVisible` | not-started |
| `appearance.userFieldVisible` | not-started |
| `appearance.cardWidth` | not-started |
| `appearance.fieldWidth` | not-started |
| `dock.applets` | not-started |
| `dock.marginBottom` | not-started |

### greeter/boot

| Key | Status |
| --- | --- |
| `fade.steps` | not-started |
| `fade.stepMs` | not-started |
| `mark.top` | not-started |
| `mark.height` | not-started |
| `field.width` | not-started |
| `field.height` | not-started |
| `field.radius` | not-started |
| `field.edge` | not-started |
| `bullet.size` | not-started |
| `frame.left` | not-started |
| `frame.top` | not-started |

### keyboard

| Key | Status |
| --- | --- |
| `keyScale` | not-started |
| `repeat.delayMs` | not-started |
| `repeat.rateHz` | not-started |
| `appearance.panel.rgb` | not-started |
| `appearance.panel.alpha` | not-started |
| `appearance.key.rgb` | not-started |
| `appearance.key.alpha` | not-started |
| `appearance.keyAction.rgb` | not-started |
| `appearance.keyAction.alpha` | not-started |
| `appearance.keyPressed.rgb` | not-started |
| `appearance.keyPressed.alpha` | not-started |
| `appearance.text.rgb` | not-started |
| `appearance.text.alpha` | not-started |
| `enabled` | not-started |
| `showMode` | not-started |
| `autoTextApps` | not-started |

`enabled` defaults to false in tinshell v2. This is an approved intentional
divergence from the tinshell v1 effective default of true.

### launcher

| Key | Status |
| --- | --- |
| `window.width` | not-started |
| `window.maxWidth` | not-started |
| `listHeight` | not-started |
| `sources.applications` | not-started |
| `sources.calc` | not-started |
| `sources.time` | not-started |
| `sources.units` | not-started |
| `sources.bangs` | not-started |
| `sources.emoji` | not-started |
| `calc.debounceMs` | not-started |
| `calc.timeoutMs` | not-started |
| `currency.cacheMs` | not-started |
| `currency.timeoutMs` | not-started |
| `bangs.browserFirefox` | not-started |
| `bangs.browserChromium` | not-started |
| `bangs.searchUrl` | not-started |
| `grid.columns` | not-started |
| `grid.glyphSize` | not-started |
| `grid.visibleRows` | not-started |
| `insert.mode` | not-started |
| `insert.typer` | not-started |
| `insert.delayMs` | not-started |
| `insert.restoreClipboard` | not-started |
| `insert.restoreDelayMs` | not-started |
| `insert.terminalClasses` | not-started |
| `recents.max` | not-started |
| `recents.limit` | not-started |
| `appearance.accentColour` | not-started |
| `appearance.selectionColour` | not-started |
| `appearance.hoverColour` | not-started |

### media

| Key | Status |
| --- | --- |
| `appearance.cardColour` | not-started |
| `appearance.cardAlpha` | not-started |
| `appearance.selectionColour` | not-started |
| `appearance.textColour` | not-started |
| `appearance.accentColour` | not-started |
| `appearance.hoverColour` | not-started |
| `window.width` | not-started |
| `window.height` | not-started |
| `timing.autoHideMs` | not-started |
| `timing.pollIntervalMs` | not-started |

### notes

| Key | Status |
| --- | --- |
| `appearance.cardColour` | not-started |
| `appearance.cardAlpha` | not-started |
| `appearance.textColour` | not-started |
| `appearance.caretColour` | not-started |
| `appearance.selectionColour` | not-started |
| `appearance.fontSize` | not-started |
| `window.width` | not-started |
| `window.height` | not-started |
| `window.padding` | not-started |
| `storage.dir` | not-started |
| `storage.maxFiles` | not-started |
| `export.defaultDir` | not-started |
| `timing.saveDebounceMs` | not-started |
| `session.enabled` | not-started |
| `session.pollMs` | not-started |

### notifications

| Key | Status |
| --- | --- |
| `popup.width` | not-started |
| `popup.timeout` | not-started |
| `popup.timeoutLow` | not-started |
| `popup.timeoutCritical` | not-started |
| `popup.maxVisible` | not-started |
| `popup.spacing` | not-started |
| `centre.width` | not-started |
| `centre.minHeight` | not-started |
| `centre.maxHeight` | not-started |
| `grouping.enabled` | not-started |
| `code.apps` | not-started |
| `code.keywords.strong` | not-started |
| `code.keywords.weak` | not-started |
| `code.keywords.context` | not-started |
| `appearance.cardRgb` | not-started |
| `appearance.cardAlpha` | not-started |
| `appearance.cardAlphaCritical` | not-started |
| `appearance.radius` | not-started |
| `appearance.ink` | not-started |
| `appearance.muted` | not-started |
| `appearance.accent` | not-started |
| `appearance.hoverBg` | not-started |
| `appearance.focusBg` | not-started |
| `appearance.closeBg` | not-started |
| `appearance.closeBgHover` | not-started |
| `appearance.actionBg` | not-started |
| `appearance.iconSize` | not-started |
| `appearance.thumbnailSize` | not-started |
| `appearance.bodyImageRadius` | not-started |
| `appearance.summaryFontSize` | not-started |
| `appearance.bodyFontSize` | not-started |
| `appearance.timeFontSize` | not-started |
| `behaviour.hideOnAction` | not-started |
| `timing.transitionMs` | not-started |
| `timing.collapseMs` | not-started |

`popup.timeout` defaults to 15 and `popup.timeoutLow` to 8. `centre.width` is
500, and the centre height follows content between `centre.minHeight` 220 and
`centre.maxHeight` 600.

### portal

| Key | Status |
| --- | --- |
| `appearance.cardColour` | not-started |
| `appearance.cardAlpha` | not-started |
| `appearance.textColour` | not-started |
| `appearance.accentColour` | not-started |
| `appearance.selectionColour` | not-started |
| `appearance.hoverColour` | not-started |
| `appearance.fontSize` | not-started |
| `window.defaultWidth` | not-started |
| `window.defaultHeight` | not-started |

### promptd

No config keys; the closed empty schema rejects every write.


## State and data files

All config files are JSON objects. Every `state.json` below is a JSON object with
`version: 1` and the named keys. Values are validated on set and on load, and
invalid values are dropped. Writes are synchronous and atomic. A missing or
unparseable state file loads as an empty state.

| File | Format and owner | Status |
| --- | --- | --- |
| `~/.config/tinshell/annotate.json`, `~/.config/tinshell/clipboard.json`, `~/.config/tinshell/dock.json`, `~/.config/tinshell/files.json`, `~/.config/tinshell/keyboard.json`, `~/.config/tinshell/launcher.json`, `~/.config/tinshell/media.json`, `~/.config/tinshell/notes.json`, `~/.config/tinshell/notifications.json`, `~/.config/tinshell/portal.json`, `~/.config/tinshell/promptd.json` | Live user config, one JSON object per app, merged over the app's shipped defaults and schema. The root schema is closed except for annotate and notes, which are open at the root; map sections stay open. Saves write only keys already in the file plus keys the session set. promptd has an empty closed schema and rejects every write. | not-started |
| `/etc/greetd/tinshell-greeter/config.json` | Greeter live config, seeded from `config.defaults.json` on first deploy and preserved when present. JSON object with the greeter config keys; never written by the greeter. | not-started |
| `/etc/greetd/tinshell-greeter/dock/config.json` | Mirror of `~/.config/tinshell/dock.json` refreshed at greeter deploy when the live file is readable. JSON object with the dock config keys. | not-started |
| `/etc/greetd/tinshell-greeter/config.defaults.json`, `/etc/greetd/tinshell-greeter/config.schema.json`, `/etc/greetd/tinshell-greeter/dock/config.defaults.json`, `/etc/greetd/tinshell-greeter/dock/config.schema.json` | Deployed copies of the greeter and dock defaults and generated schemas. JSON defaults and JSON schema. tinshell v2 replaces the generated schema artifact mechanism and reads the live config files in place; see `non-parity.md` and the resolved question Q14. | not-started |
| `/usr/local/src/tinshell-splash/config.defaults.json`, `/usr/local/src/tinshell-splash/config.schema.json` | Deployed boot splash build-time defaults and generated schema. JSON; every key is baked at image build time and no live boot config file exists. | not-started |
| `/usr/local/src/tinshell-splash/mark.svg`, `/efi/grub/bgrt-splash.bmp`, `/boot/grub/themes/house/theme.txt`, `/run/systemd/ask-password` | Boot splash external inputs and request directory: distribution mark, firmware frame, GRUB theme and the systemd ask-password socket directory read during boot. The image assets are not shipped in tinshell v1. See question Q12. | not-started |
| `~/.local/state/tinshell/apps/dock/state.json` | Version 1; `position` one of `bottom-middle`, `bottom-left`, `bottom-right`, `top-middle`, `top-left`, `top-right`, `left-middle`, `left-top`, `left-bottom`, `right-middle`, `right-top`, `right-bottom` (default `top-right`) and `overflowMode` (`auto`, `show`, `hide`). Legacy `layout.position` config key migrates into `position` and is pruned. | not-started |
| `~/.local/state/tinshell/apps/keyboard/state.json` | Version 1; `layout` is a name from the shipped layout set (`standard` or `thumbs`). Legacy `layout` config key migrates into the store and is pruned. | not-started |
| `~/.local/state/tinshell/apps/files/state.json` | Version 1; `showHidden` boolean. Legacy `view.showHidden` config key migrates into the store; `view.showHidden` and `view.iconStyle` are pruned. | not-started |
| `~/.local/state/tinshell/apps/annotate/state.json` | Version 1; `colours` array of up to six hex colour strings, most recent first. Empty history is seeded from `tools.colours`. | not-started |
| `~/.local/state/tinshell/apps/notes/state.json` | Version 1; `notes` array of `{path, ws, x, y, w, h}` open-note entries; `closed` array of bare path strings or `{path, geometry?: {x, y, w, h}}`; `named` object mapping note path to save-target string. | not-started |
| `~/.local/state/tinshell/apps/notes/history-<pathKey>.json` | Per-note edit chain: `{v: 1, path, base, steps: [{o, d, i, cb, ca, t}], at, folded, cursor, owner: {instance, pid}, updated}`. `pathKey` is a 12-hex FNV-1a digest of the note path. Files are pruned to 300 by mtime; a live owner pid makes the chain read-only. Bounds: 400 steps, 256 KiB log, 3000 chars per step and 256 KiB note snapshot. | not-started |
| `~/.local/state/tinshell/apps/notifications/state.json` | Version 1; `dndEnabled` boolean. Legacy `dnd.enabled` config key migrates into the store and is pruned. | not-started |
| `~/.local/state/tinshell/apps/emoji/state.json` | Version 1; `emoji` map of glyph to `{count, last}` with `last` in epoch milliseconds. | not-started |
| `~/.local/state/tinshell/apps/media-preview/state.json` | Version 1; `enabled` boolean (default false), `mode` (`pane` or `full`, default `pane`), `width` integer at least 200 (default 260). | not-started |
| `~/.local/state/tinshell/apps/battery/state.json` | Version 1; `lowBatteryWarned` boolean. | not-started |
| `~/.local/state/tinshell/apps/power-profile/state.json` | Version 1; `autoProfile` boolean and `profile` (`performance`, `balanced` or `power-saver`). | not-started |
| `~/.local/state/tinshell/apps/power/state.json` | Version 1; `sleepInhibit` boolean. | not-started |
| `~/.local/state/tinshell/apps/bluetooth/state.json` | Version 1; `bluetoothEnabled` boolean. | not-started |
| `/var/lib/tinshell/charge-cap` | Machine-level JSON with `version: 1` and `chargeThreshold` percent; world-readable, written through scoped sudo tee rules. | not-started |
| `/var/lib/tinshell/plugged-since` | Machine-level JSON with `version: 1` and `pluggedSince` epoch seconds; world-readable, session user writes through sudo tee. | not-started |
| `~/.local/share/clipboard/history.jsonl` | One JSON entry per line, newest first: `{id, ts, mime: "text"|"image", text?, imagePath?, imageExt?: "png"|"gif", hash?}`. `id` is a base-36 timestamp and `hash` is the payload MD5. | not-started |
| `~/.local/share/clipboard/img/<id>.png` or `.gif` | Image payload blobs. | not-started |
| `~/.local/share/clipboard/thumbs/<id>.png` | Cached 96 px thumbnails. | not-started |
| `~/.local/share/clipboard/pinned.json` | JSON array of pinned entry ids. | not-started |
| `~/.local/share/notes/*.md` | Default note storage directory from `storage.dir`; capped at `storage.maxFiles` by oldest mtime. | not-started |
| `~/Notes/` | Default export directory from `export.defaultDir`. | not-started |
| `~/.local/share/tinshell/local-index/wordnet-3.0/manifest.json`, `keys.idx`, `rows.dat` | Local index directory: JSON manifest (format `tinshell-local-index`, format version 2, entry count, file sizes and sha256, dataset descriptor) plus little-endian key and row files with magic headers and uint32 offset tables. | not-started |
| `/etc/greetd/tinshell-greeter/last-user` | Last submitted username, one line with trailing newline; greeter user owns the file; `TINSHELL_GREETER_STATE_FILE` overrides the path for tests. | not-started |
| `/etc/greetd/config.toml`, `/etc/greetd/greeter.lua`, `/etc/pam.d/greetd` | Deployed greetd, greeter compositor and PAM configuration. TOML, Lua and PAM stack text, always replaced from the templates with the superseded md5 reported. | not-started |
| `/etc/greetd/tinshell-greeter/wallpaper.png` | Greeter compositor wallpaper asset read by `greeter.lua`. | not-started |
| `$XDG_RUNTIME_DIR/tinshell/lazy-loaded.json` | Production shell loaded-set memory: `{loaded: string[], failCounts: Record<string, number>}`. Internal framework file with a tinshell v2 equivalent under a distinct development name. | not-started |
| `$XDG_RUNTIME_DIR/tinshell/lazy-loaded-<instance>.json` | Per-instance loaded-set memory for other resident instances, same JSON shape. Internal framework file with a tinshell v2 equivalent under a distinct development name. | not-started |
| `$XDG_RUNTIME_DIR/tinshell/restore-claim-<app>` | Exclusive restore claim JSON `{instance, pid}`; created exclusively, reclaimed when the pid is dead and released on unload. Internal framework file with a tinshell v2 equivalent under a distinct development name. | not-started |
| `/run/tinshell/applets.sock` | Applets backend unix socket with new tinshell v2 typed framing, one request and reply per connection, group `tinshell-greeter`, mode 0660; `/run/tinshell` is mode 2750 owned by the session user with group `tinshell-greeter`. The old line protocol is replaced and no external software consumes it. | not-started |
| `/tmp/tinshell-crashes.log` | Tee target for instance stderr, appended and re-emitted to stderr; value overridable by `TINSHELL_CRASH_LOG`. | not-started |
| `/tmp/tinshell-route-<first>.lock` | Flock file for router cold start, keyed by the first app in the request. | not-started |
| `/tmp/tinshell-<app>-debug.log` | Per-app text debug logs for annotate, files, media, notes, polkit and portal; dock, notifications, keyboard, clipboard and launcher append to `/tmp/tinshell-debug.log`. | not-started |
| `~/.local/state/tinshell/frame-runs.tsv` | Frame cadence measurements, one TSV row per run with header `ts_iso window seconds frames fps mean_ms p50_ms p95_ms worst_ms missed_60hz missed_30hz`. | not-started |
| `/tmp/greeter-compositor.log`, `/tmp/greeter-awww.log` | Greeter compositor and wallpaper daemon output logs written by the greeter templates. | not-started |
| `~/.local/state/amdgpu-crashes.log` and `~/.local/state/amdgpu-devcoredumps/` | Watchdog log lines and `devcoredump-<timestamp>.bin` files from the amdgpu monitor service. | not-started |
| `gsettings io.astal.notifd` | Persistent unresolved notification records in the `notifications` key, written by the tinshell v1 Astal daemon. | not-started |

## Generated artifacts

| Artifact | Required result | Status |
| --- | --- | --- |
| Universal bundle | One self-contained build for every host shape, rebuilt from current sources, cached under the bundle store. | not-started |
| Per-app bundles | One bundle per manifest app for island and fallback use, rebuilt from current sources. | not-started |
| Greeter login bundle | Self-contained login bundle in `dist/` and deployed to `/etc/greetd/tinshell-greeter.sh` with stamp sidecar. | not-started |
| Greeter lock bundle | Self-contained lock bundle in `dist/` with stamp sidecar. | not-started |
| Deployed greeter config | Live seed, defaults, schema, dock trio, handoff script and PAM file under `/etc/greetd/` and `/etc/pam.d/greetd`. | not-started |
| Greeter compositor files | `/etc/greetd/config.toml`, `/etc/greetd/greeter.lua` and `greeter-handoff.sh` deployed. | not-started |
| Boot splash artifacts | Retained C splash program in `scripts/boot-splash/tinshell-splash.c`, refresh script `scripts/boot-splash/tinshell-boot-refresh`, its dracut module, units and drop-ins, raw mark, field, bullet and frame pixels, initramfs, unified kernel image, GRUB font and menu. External asset prerequisites are listed below. | in-progress |
| Config schemas | User app schemas and defaults are embedded in Rust config types. Greeter live config files keep their paths and keys; old generated greeter schema artifacts need not ship. The retained C boot splash keeps its build-time config defaults and schema inputs under `/usr/local/src/tinshell-splash/`. | not-started |
| Emoji data table | Emoji entries, names and keywords generated from the pinned Unicode `emoji-test.txt` and CLDR inputs, with the digest and drift gates kept. | not-started |
| Theme stylesheet carrier | Theme stylesheet carrier rendered from the pinned palette repository and revision, keeping exact colour and geometry token values, the record and the digest and drift gates. | in-progress |
| Token module carrier | Token module carrier rendered from the same pinned palette and revision, keeping exact token values, the record and the digest and drift gates. | in-progress |
| Hyprland rule fragments | Ordered fragments `00-placeholder.lua`, `005-shell.lua`, `010-dock.lua`, `020-launcher.lua`, `030-notifications.lua`, `040-keyboard.lua`, `050-clipboard.lua`, `060-promptd.lua`, `070-session.lua`, `080-notes.lua`, `090-files.lua`, `100-media.lua`, `110-portal.lua`, `120-annotate.lua` generated from identity and rule data. | not-started |
| Installed desktop entries | Four rendered `.desktop` files under `~/.local/share/applications` and mime associations. | not-started |
| Installed systemd units | Seven rendered user units under `~/.config/systemd/user` plus manifest dev units; only shell and warm enabled. | not-started |
| Applets tmpfiles entry | `/etc/tmpfiles.d/tinshell-applets.conf` created and applied, `/run/tinshell` owned by session user with group `tinshell-greeter`. | not-started |
| Development isolation | Development and test instances run with isolated XDG config, state, data, runtime and cache directories or explicit `TINSHELL_*` path overrides, use distinct IPC names, D-Bus names, layer namespaces and app ids, and never read or write live tinshell v1 files or machine-global paths. Only final switchover uses the installed paths and names. | not-started |
| Switchover data compatibility | Existing tinshell v1 user config, state and data files are read in place with the same paths, keys and formats. Internal framework files are replaced with tinshell v2 equivalents under distinct development names. | not-started |
| Hyprland session-log redirect | `/usr/local/lib/hyprland-session-redirect.sh` and pacman hook installed and applied to the wayland session entry. | not-started |
| Machine root files | `input` group membership, `asus_nb_wmi tablet_mode_sw=2`, charge-threshold udev rule, charge-cap and plugged-since files, scoped sudoers rules. | not-started |
| Promptd client wrappers | Installed names `prompt`, `zenity`, `pinentry-promptd`, `ssh-askpass-promptd`, `sudo-approve-askpass`, `sudo-approve-password-cat` linked into `~/.local/bin`. | not-started |
| Portal backend files | Installed `.portal` file and `portals.conf` preference line. | not-started |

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
| Island host shape | One process per app for development, with its own IPC name and unit, managed by the mode tool. | not-started |
| Combined host shape | Arbitrary comma-separated app set hosted by one instance with sorted instance name and all namespaces. | not-started |
| Lazy app lifecycle | Load on first naming request, 60 s unload grace after last window, mount and teardown hooks, persistent CSS provider, failure handling. | in-progress |
| Lazy restore | Per-owner loaded set, durable `notes` session signal, exclusive claim, dead-pid reclaim, unload release, two-failure drop, island file-absent rule. | not-started |
| Duplicate host guard | Refuse an app served by a live instance with exit 2, `--if-absent` no-op success, retire single-app shims for larger sets. | not-started |
| Instance launch | Transient user unit `tinshell-<name>`, restart on failure, env union, crash log tee, extra argv forwarding, health probe. | not-started |
| Instance stop and list | Stop sends instance quit then unit stop and reset-failed; list and status show live instances and served apps. | not-started |
| Router | New CLI syntax and IPC; app to live instance routing in map order then live scan, cold start via lock and 15 s wait, equivalent `--no-start` exit 2, error prefix exit 1, envelope pass-through, and every in-repo caller updated. | not-started |
| Mode tool | Status table, shell, island, island app and toggle commands with probes and up checks. | not-started |
| Boot orchestrator | Warm, spawn foreground shell, 45 s probe window, healthy wait and exit propagation, unhealthy fallback fleet and exit 0. | not-started |
| Fallback fleet | Shutdown-safe per-app units, manifest unit dispatch vs transient unit, no-double-spawn guard, restart exhaustion path after one probe window. | not-started |
| Boot warm service | Oneshot warm of every artifact at boot; the installer runs `loginctl enable-linger` for the session user so the service runs at login. | not-started |
| Router map | `dock`, `launcher`, `notifications`, `keyboard`, `clipboard`, `promptd`, `polkit`, `notes`, `files`, `media`, `annotate` and `portal` entries with shell first and island fallback; `applets` live-scan only. | not-started |
| Keybind handlers | Print, SUPER+Space, SUPER+period, SUPER+TAB, SUPER+SHIFT+V, SUPER+N, SUPER+SHIFT+N, SUPER+SHIFT+B and workspace 10 and 11 focus and move binds. | not-started |
| Hyprland socket and rules | Hyprland socket2 workspace events, client queries, dispatchers, runtime window rules for notes and annotate, static cascade rules for media, layer blur rules and no-animation rules. | not-started |
| Notification service name | Claim `org.freedesktop.Notifications` once in the host that mounts notifications. | not-started |
| Portal service name | Claim `org.freedesktop.impl.portal.desktop.tinshell-portal` before window toolkit init; no activation file. | not-started |
| Polkit service names | Register agent on system bus at `/org/freedesktop/PolicyKit1/AuthenticationAgent` for `org.freedesktop.PolicyKit1.AuthenticationAgent`. | not-started |
| MPRIS name | Own `org.mpris.MediaPlayer2.player` in media transport. | not-started |
| Greetd service | Run greeter in separate compositor on VT 1 as greeter user; PAM file with gnome-keyring lines; DM switch keeping plasmalogin rollback. | not-started |
| Greeter handoff | Kill greeter compositor tree in order on login success so last frame stays until session paints. | not-started |
| Session-log redirect | Pacman hook and script rewrite the hyprland wayland session Exec line to the runtime log path. | not-started |
| Applet OS sources | Sysfs and proc for battery, CPU, RAM, temperature, brightness, uptime, GPU state; NetworkManager D-Bus; BlueZ D-Bus; UPower power profiles; TLP; logind inhibit and power actions; MPRIS; WirePlumber sink; tablet helper reading `EVIOCGSW`; uevents for power supply and backlight. | not-started |
| External tools | grim, slurp, wf-recorder, wl-paste, wl-copy, qalc, notify-send, hyprctl, systemctl, systemd-run, loginctl, brightnessctl, ydotool, wtype, yad fallback, zenity fallback, sudo, python3 tablet helper and awww. | not-started |
| Machine bootstrap | Idempotent installer installing packages, font check, scripts, desktop entries, units, portal files, root settings, greeter files and boot splash files with the same ordering rules. | not-started |
| Dev tool coverage | Behavioural coverage from the 56 old probe files moves into Rust tests and the deterministic pixel harness. | not-started |
| Reference capture harness | Headless or nested compositor capture and `gtk4-broadwayd` offscreen snapshots render tinshell v1 scenarios with fixed inputs; the canonical pixel reference is the GTK Cairo renderer capture baseline and the production GTK OpenGL renderer (`GSK_RENDERER=gl`) is not a reference; probes stay off the active workspace, use isolated environment directories and distinct names, and clean up by exact process id. | not-started |

## Edge case tests

These tests state expected behaviour before implementation. They come from the
old specs and the matching code paths.

| Test | Expected outcome | Status |
| --- | --- | --- |
| Config save reconciliation | Saving a config writes only keys already in the file plus keys set this session; no defaults are added to a file that lacked them. | not-started |
| Config prune on legacy key | A leftover removed key in dock, keyboard, files or notifications config is migrated where required and pruned so reload succeeds. | not-started |
| Config closed schema | Setting an unknown path such as `notifications config set dnd.enabled true` answers an unknown path error and changes nothing. | not-started |
| Config reload atomicity | An invalid key rejects the whole reload and leaves the live config untouched. | not-started |
| Lazy unload timer clamp | A grace above uint32 clamps; zero or non-finite means never unload; arming never throws inside a close handler. | not-started |
| Lazy unload promise | An unload promise lives outside the state map and repeated ensure-loaded calls do not recurse forever. | not-started |
| Restore claim race | Two resident instances booting without memory: only one restores the app; a dead claim pid is reclaimed; a genuine unload releases the claim. | not-started |
| Router exit mapping | Reply starting `error:` maps to exit 1; JSON envelope stays exit 0; `--no-start` miss exits 2; unknown app with no map entry exits 1 without spawning. | not-started |
| Boot unhealthy exit | Unhealthy boot kills child, starts fleet and exits 0 so the unit becomes inactive and can be started again. | not-started |
| Boot warm fallback | When universal bundling fails the fleet starts per-app bundles; healthy boot spawns only one universal host. | not-started |
| Duplicate host guard | A live instance serving an app refuses another host with exit 2; `--if-absent` returns success; a single-app shim leaves for a larger set. | not-started |
| Crash log tee | Foreground and transient unit spawns copy instance stderr to `TINSHELL_CRASH_LOG` and keep journal copy; greeter and bare dev runs are exempt. | not-started |
| Clipboard reveal contract | `clipboard history` never contains payload content; `entry <id> --reveal` returns one entry only; unknown flags refused; `history --reveal` refused. | not-started |
| Clipboard duplicate promotion | Exact content hash match moves the existing row to the front and drops the new blob; no trimming or normalisation. | not-started |
| Clipboard capture echo | A capture within 500 ms of the previous selection is dropped. | not-started |
| Notification expiry tiers | Normal popup expires at `popup.timeout`, low at `popup.timeoutLow`, critical never expires; DnD allows critical through; open centre suppresses all popups. | not-started |
| Notification defaults and centre geometry | Popup defaults are 15 s normal and 8 s low. The centre is 500 wide with content height between 220 and 600. | not-started |
| Notification action handler | In-process notification action invokes the registered handler rather than a dead sender round trip. | not-started |
| Notification list keying | Adding a notification updates only the new row and keeps other cards and textures stable. | not-started |
| Promptd password validation | Wrong password keeps window open with red mask; three attempts close with `auth-failed` and attempt count; validation uses libpam on the `astal-auth` service; successful validation locks window with spinner and resets state on next placement. | not-started |
| Promptd approve cache | Caller-provided `cacheValid` chooses cache mode; absent value uses local `sudo -n -v`; cache mode hides password and commits directly; final cache re-check locks the dialog and blocks Escape. | not-started |
| Promptd approve error text | Caller-provided approve payload `error` renders as visible error text; state clears it between dialogs. | not-started |
| Promptd cancel reply | Cancel returns `error: cancelled` or the approve cancel object with exit code still reused by callers checking prefix. | not-started |
| Polkit session resolution | Registered session is active graphical session from `loginctl show-user` fallback, never first `list-sessions` row. | not-started |
| Polkit subject reply | Both `polkit status` and `polkit register` report subject kind `unix-session`. | not-started |
| Polkit held reply | `BeginAuthentication` reply is held until PAM outcome; cancel or failure answers once with the matching polkit error. | not-started |
| Portal deferred reply | Reply sent exactly once per request; `Close()` answers cancelled; SaveFiles checks collisions before reply. | not-started |
| Portal option unwrap | Variant-wrapped options unpack deeply, preserving suggested name, folder, filters, directory, multiple and modal flags. | not-started |
| Launcher query cancellation | Pending async kickoff is cancelled before early return; debounce reads current query when it fires. | not-started |
| Launcher insertion fallback | Copy path runs first; uncertain target check keeps synthetic keystroke off; missing wtype and ydotool degrades to copy only; terminal paste uses Ctrl+Shift+V. | not-started |
| Launcher bangs | Path-shaped, URL-shaped, bang, emoji and ordinary queries select the documented sources; calc answer rules drop echoed and decomposed results. | not-started |
| Notes close teardown | Close path flushes and latches before destroy; a closed window leaves the registry and cannot become a zombie; rapid open and close leaves no window behind. | not-started |
| Notes geometry restore | Note title at map time is basename; restore rule registered before map; session poll does not sample before restore applies. | not-started |
| Files stale listing | Older async enumeration cannot overwrite a newer view; monitor cancelled on destroy; reveal selects after listing. | not-started |
| Files hidden filter | `files config set view.showHidden` refuses; `files toggle-hidden` writes state store and re-filters every open window. | not-started |
| Media one-file open | `open` loads exactly the named file; `ring` is the only folder ring; refused targets build no window and add no queue entry. | not-started |
| Media cascade titles | Window title stays `media` or `media-N` and matches cascade rule; artwork natural size does not resize the window. | not-started |
| Annotate open registry | Every open maps one window and registers one editor; every close path restores registry and window list; invalid path mounts nothing. | not-started |
| Greeter auth failure text | Refused credentials, expired password, locked account, stack failure, session start failure and caps lock map to their documented messages; retry is a new submit. | not-started |
| Greeter local domains | Volume and power-supply events bind locally in the greeter; volume reports no sink before login. | not-started |
| Greeter config deploy | An absent `/etc/greetd/tinshell-greeter/config.json` seeds from defaults; an existing file stays unchanged unless forced. | not-started |
| Greeter preview modes | Preview development mode accepts `1`, `login` and `lock`; no harness mode remains and the Rust test harness replaces it. | not-started |
| Greeter PAM and lock | Lock authenticates through system libpam against the unchanged `/etc/pam.d/greetd` stack including `pam_gnome_keyring`; polkit keeps `/run/polkit/agent-helper.socket`. | not-started |
| Greeter session env | `XDG_SESSION_TYPE` and `XDG_CURRENT_DESKTOP` come from greeter `start_session` call, not profile. | not-started |
| Boot splash fallback | Missing or failed splash falls through to systemd console agent; masked splash unit starts text prompt fallback; frame and mark placement match config. | not-started |
| Dock touch open | Finger tap opens panel with touch origin; hover enter waits 60 ms and a press cancels it; touch sample never updates cursor position; emulated leave ignored. | not-started |
| Dock press and release | Press inside and release outside closes panel; release never opens; touch panel restarts auto-close on touch and selection. | not-started |
| Dock move mode | Position drag uses absolute pointer reconstruction and incremental touch motion; position and overflow mode persist in state store. | not-started |
| Workspace applet | Ten steps cover workspaces 1 to 11; dispatch fires once on release; event stream line carries workspace id and skips `hyprctl`. | not-started |
| Battery charge cap | Machine-level cap store observed across greeter and dock; drift heal reapplies intent; an explicit set writes the intent file; a denied read never seeds 100. | not-started |
| Battery low warning | Warning latch raises notification on descent past threshold and resets; fully charged counter resumes from machine stamp. | not-started |
| Applets socket permissions | Group peer reads allowed domains, `fs` user files and stores are denied, mutators are owner-only except brightness write, unresolved member fails closed. | not-started |
| Hyprland rule generation | Duplicate normalized keybind is a hard failure; fragments written atomically; wildcard require has placeholder; sizes read live config with defaults fallback. | not-started |
| Palette gate | Drift exits 1, render failure exits 2, pinned palette mismatch fails; rendered carriers match hash and record. | in-progress |
| Emoji data gate | Emoji entries, names and keywords match the pinned Unicode and CLDR inputs; input drift fails the check. | not-started |
| Keyboard default disabled | Tinshell v2 config defaults set `keyboard.enabled` to false and the keyboard gate starts disabled. | not-started |
| Installer linger | The installer runs `loginctl enable-linger` for the session user so the boot warm service runs at login. | not-started |
| Boot splash prerequisites | The retained C boot splash locates its external mark, frame, theme, palette and ask-password inputs and reports missing prerequisites instead of falling through silently. | not-started |
| Applet socket new framing | The applets socket accepts only the tinshell v2 framing, denies unauthenticated and wrong-member access, keeps owner-only mutators, and every in-repo caller uses the new client. | not-started |
| New CLI call sites | Every script, keybind, desktop action, promptd client, probe, unit and generated rule invokes the new router, host and mode CLI syntax and handles its replies and exit codes. | not-started |
| Cairo/Pango raster match | Glyphs, strokes, gradients, rounded shapes and opacity from the Rust Cairo/Pango renderer match the GTK Cairo renderer capture baseline with zero differing pixels and no tolerances; the production GTK OpenGL renderer (`GSK_RENDERER=gl`) is not a reference. | not-started |
| Path gate | No tracked file names the checkout location; stale allowlist entry reported. | in-progress |
| Development isolation | A development instance with isolated XDG directories and distinct names leaves live tinshell v1 config, state, runtime and data files and machine-global paths unchanged. | not-started |
| Switchover user data read | Existing tinshell v1 config, state, clipboard, notes, local index, greeter config and last-user files load in place without conversion. | not-started |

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
  Files and media read it from that store. Portal still carries its own copy
  and is due to adopt the shared store.
- Greeter dock config resolution prefers the live dock config once that file is
  readable and otherwise uses the deployed dock directory under
  `paths.greeter_dir`; neither present omits the strip.

## Milestone 4 work packages

These rows track the machine integration scaffold. Tests cover the script and
unit files in isolated temporary directories and dry-run mode. Runtime
behaviour that needs the compiled binaries remains in progress. Binary
integration is pending for the CLI launchers, boot orchestrator, greeter,
rules, palette and emoji commands, and the launcher bang call sites.

| Work package | Owned paths | Contract and tests | Status |
| --- | --- | --- | --- |
| CLI launchers and handlers | `scripts/tinshell-*`, `scripts/ensure-*.sh`, `scripts/notify-failed.sh`, `scripts/restart-shell.sh`, `scripts/route-map.conf` | Token-based launcher dispatch, environment defaults and handler argument mapping. Tests: `scripts/tests/test_scripts.sh` launcher and handler checks. Required binaries are listed in `AGENTS.md`. | in-progress |
| Promptd client wrappers | `scripts/clients/**` | Installed names keep their contracts; requests use separate tokens and base64 payloads; cancel and fallback paths stay unchanged. Tests: `scripts/tests/test_scripts.sh` prompt, zenity and pinentry checks. | in-progress |
| Systemd, tmpfiles and pacman files | `systemd/**` | Shell, warm, fallback fleet, dev promptd, portal, polkit and amdgpu units; applets tmpfiles; session-log hook. Tests: rendered into an isolated HOME by `scripts/install-user.sh` in `test_scripts.sh`; shellcheck and `bash -n` through `scripts/check-scripts.sh`. | in-progress |
| Desktop entries and portal files | `desktop/**` | Four templates with tree and home tokens, mime types unchanged, portal file installed and `portals.conf` merged idempotently. Tests: `test_scripts.sh` user install checks. | in-progress |
| Hyprland rules and binds | `scripts/hypr-rules.json`, `scripts/gen-hypr-rules.py`, `scripts/gen-hypr-rules.sh`, `scripts/check-hypr-rules.sh` | Fixed three-digit fragment names, duplicate normalized key rejection, placeholder, local config size reader with defaults fallback, atomic writes and stale check. Tests: `scripts/tests/test_rules.py`. | in-progress |
| Palette and emoji gates | `scripts/palette/**`, `scripts/check-palette.sh`, `scripts/check-emoji.sh`, `scripts/lib/palette_pin_check.py` | Pin validation, exit codes 0, 1 and 2, input checks, wrapper argument forwarding. Tests: `test_scripts.sh` gate checks and `test_tools.py` pin checks. Rust generators and pinned inputs are pending. | in-progress |
| Boot splash integration | `systemd/boot/**`, `scripts/boot-splash/**`, `scripts/check-boot-splash.sh`, `scripts/install-boot-splash.sh` | External asset checks, dracut module and unit deployment, ported C source and refresh script, source-directory contract. Tests: `test_scripts.sh` fake sysroot check, source presence check and C compile check; `check-scripts.sh` syntax and shellcheck. Refresh against boot images is not run by tests. | in-progress |
| Deploy config and installers | `setup.sh`, `scripts/install-*.sh`, `scripts/lib/**` | Seed, payload and line rules; user and root installers; greeter stamp refusal and config seed; boot splash deploy; linger plan. Tests: `test_scripts.sh` deploy rules, template rendering, user install and greeter deploy; setup dry-run writes nothing. | in-progress |
| Switchover and development isolation | `scripts/switchover.sh`, `scripts/snapshot.py`, `scripts/dev-env.sh` | Snapshot and restore of files, symlinks and absent paths; digest check; dry-run writes nothing; isolated XDG and names. Tests: `test_tools.py` snapshot checks and `test_scripts.sh` dev-env and switchover plan checks. | in-progress |
| Verification gates | `scripts/build-all.sh`, `scripts/build_stamp.py`, `scripts/check-builds.sh`, `scripts/check-scripts.sh`, `scripts/check-paths.py` | Source fingerprint with changed, added and removed names; required binary check; script lint; local path detector and allowlist. Tests: `test_tools.py` path and stamp checks; `check-scripts.sh`; `check-builds.sh --dry-run`. `scripts/check-paths.py` reports no hits in scripts, units, desktop entries, setup, docs or the owned crates; 9 remaining hits stay in jane-owned notifications, portal and ui and in unowned `tinshell-state`. | in-progress |
| Host bridge and palette write | `crates/tinshell-app/src/bridge.rs`, `crates/tinshell-cli/src/{host,greeter,palette}.rs`, `crates/tinshell-cli/assets/palette/**`, app window implementations in notes, files, annotate, media, dock and keyboard | Bridge tests `bridge::tests::sync_creates_dedupes_and_destroys_host_windows`, `events_route_by_key_and_present_only_configured_dirty_windows`, `close_event_destroys_the_window_and_unknown_events_are_ignored`, `input_region_is_applied_on_create_and_when_it_changes`, `output_event_reaches_app_and_marks_windows_dirty`; CLI test `host_service_box_attaches_window_bindings_events_and_render`; palette tests `palette_write_renders_carriers_and_check_reads_them_back` and `palette_gate_maps_drift_and_render_failures_to_exit_codes`; unload tests `closing_the_last_window_signals_unload_and_windows_render` in files and media and `closing_the_last_editor_signals_unload_and_windows_render` in annotate. Gaps: clipboard and portal have no window application implementation; portal still duplicates the media-preview store; jane-owned path gate hits remain. | in-progress |
