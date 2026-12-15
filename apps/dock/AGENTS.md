# AGENTS.md — dock

The dock band: one layer surface per monitor, hosting the applet row, and the
user session's applet OS-call backend. Inside the shell in production, island
`dock` (`io.Astal.dock`) in development. Read the root
[`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Layer namespaces | `dock-pill` (one per monitor), `dock-menu`, `dock-menu-scrim`, `dock-corner`, all owned by `identity.ts` |
| Units | none; production is `tinshell-shell.service` |
| Compositor rules | blur on `dock-.*` and `dock-pill` (`ignore_alpha 0.05`), no animation on `dock-.*`, in `hypr-rules.ts` |
| Keybinds in this fragment | `Print` → `common/shell/ensure-screengrab.sh`; `SUPER + 0` / `SUPER + MINUS` focus workspaces 10 and 11 and their `SUPER + SHIFT` variants move a window there |
| Router | `dock=shell,dock` |

The workspace keys exist because the workspaces applet renders ten steps, so the
surface that dictates the number declares the keys. The dock declares no direct
summon bind — it is always visible.

## One surface per monitor

`DockSurface.tsx` is one layer window per monitor hosting the whole row in a
`Gtk.Fixed`: applet icons are drawing areas at slot positions, and open panels are
overlays at their applet's slot. That gives one GL renderer, one blur chain and
one commit per frame.

The renderer is shared code (`common/applets/surface`): the entry table, band
engine, backdrop paint, input region, geometric routing and panel placement. The
applet mounts live in `common/applets/<key>/` and see an `AppletWindow` bound to
that surface. The greeter strip mounts the same renderer and differs only in its
substrate.

Geometry: the window's grow-axis extent is `layout.pillHeight` and constant, so
opening a panel never resizes the surface. The backdrop paints `iconSize` thick
flush at the icons' grow edge, with its length tracked per frame from the live slot
union, so the strip glides instead of snapping. It absorbs mouse events across the
whole band; the spare band above the icons stays click-through.

The row axis grows eagerly and shrinks lazily: a slide calls `provisionSlot`
before it animates, and `settle()` applies pending shrinks at completion. A
per-frame resize re-evaluates the compositor's pointer target and swallows clicks.

A flush-end dock carries its row position in the end edge's margin. A layer
surface's margin is applied a commit before its new size lands, so a moving start
margin on a row-start anchor made the window walk.

## The applet backend

`dockMount()` calls `mountAppletsBackend()`, which registers one handler per domain
under the `applets` request namespace, binds `/run/tinshell/applets.sock` for the
pre-login greeter, arms the machine-wide tablet watchdog and re-applies the
persisted sleep inhibit.

The namespace has no route-map entry and no cold-start target: a brightness keybind
must never spawn a dock. It lives in whichever instance hosts the dock.

Everything the backend holds dies with the dock process: the logind inhibit fd,
the D-Bus subscriptions, the tablet helper child and the applet state stores. A
dock restart re-arms the watchdog and re-applies the stored inhibit. The helper
child is refcounted per request within a process, so a shell hosting the keyboard
runs one poll loop for the machine switch.

## Config

| Section | Purpose |
| --- | --- |
| `applets` | the enabled applets in order |
| `layout` | icon size, pill height, spacing, margins |
| `fonts` | family and sizes |
| `timing` | framerate, animations, panel close timers, per-applet polls |
| `appearance` | disc, ring, glyph, text and backdrop colours, the clock, battery ring colours, thresholds |
| `screengrab` | directory, format, codec, quality, name template, cursor and audio, capture mode |

The dock's PLACEMENT is not configuration. `layout.position` is set by dragging
the band, so it lives in the app's runtime state store
(`~/.local/state/tinshell/apps/dock/state.json`, keys `position` and
`overflowMode`) beside the overflow mode: `apps/dock/state.ts` owns both, and
`dockPosition()` is the one read. The config document is a record of durable
preferences, and a save writes only the paths that document already carries plus
the paths the session set — never the merged live tree, which would put every
shipped default into the file the first time any other value is saved.

A live config file whose `layout.position` predates the state store is read once
into the store and the key is then pruned from the file (`migrateLegacyPosition`,
called from the dock's mount). The prune exists because the schema is closed: a
leftover key makes `dock config reload` refuse the whole file. The migration is
idempotent — the store's own value wins, and a file with no position key is left
untouched.

`appearance.thresholds` carries the percentages the rings and warnings use, and
`appearance.ringColours.battery` carries the charging, plugged, ok, warn, low and
cap tokens the shared battery policy picks between. `plugged` is AC present but
idle — sysfs `Full` or `Not charging` — and a config without it falls back to the
level colour.

The config's tier metadata decides whether a change rebuilds or only redraws, and
that response is dock-side: it fires only on the dock's own subtree. A committed
drag rebuilds through `rebuildDocks()` directly, because no config change is
announced for it.

## Events and polls

Every applet reads an event source where one exists, plus a low-frequency safety
poll, because signal delivery across suspend and resume is not something to trust:
MPRIS, BlueZ and NetworkManager signals for media, bluetooth and wifi, the
Hyprland socket2 stream for workspaces, kernel uevents for battery status, the
charge threshold and brightness. The workspace event line itself names the
workspace id, so a switch updates the applet without spawning `hyprctl`; the
fetch stays for a line carrying no numeric id and for the safety poll.

Polling stays for what has no event source: cpu, ram, temperature, auto-profile,
TLP drift and uptime. Battery values must never migrate to UPower:
`DisplayDevice`'s `PropertiesChanged` is a payload-less ping every 30 s, which is
four events per two minutes against 36 real sysfs changes — a poller wearing an
event hat.

The charge cap is machine state, not applet state. The dock's backend and the
greeter's strip bind the same store, which observes
`/var/lib/tinshell/charge-cap`, so a cap set on the lock screen reaches the session
host instead of being healed against as a stale value. The writing process stays
authoritative: a monitor event that arrives during its own write is ignored.

## Touch

A finger is not a hovering cursor. GTK delivers a touch through two doors: the
touch itself as `TOUCH_BEGIN`/`_UPDATE`/`_END`/`_CANCEL`, and everything else as
EMULATED pointer events. `EventControllerMotion` only ever emits for
`GDK_MOTION_NOTIFY` and crossings, so a finger's enter and drag reach the router
as a mouse's would, indistinguishable by event type.

Detection therefore lives in one place, the shared pointer wiring in
`common/applets/surface/host.ts`, and it keys on the DEVICE: the emulated events
are built from the same logical device the touch events carry, so a device that
produced a touch event is the screen's for the rest of the process, whatever type
its later events arrive as, and a real touchscreen device is known by its source.
Three consequences the router depends on:

- Learning a device retracts the position samples it already delivered, because
  they were filed as the cursor's and they are its emulated pointer.
- A touch sample never writes the cursor's position, so a finger alone cannot
  hold a touch-opened panel open.
- A leave carrying `fromTouch` is ignored: GDK emulates one when the finger lifts,
  the cursor never moved, and treating it as a departure cleared a real cursor's
  position — which closed panels under a cursor the user had parked on them.

- A tap is the only thing that opens a panel from a finger. Every hover-driven
  open path goes through one gate: no open unless a real pointer moved onto the
  applet. Hovering re-arms after a pointer press and after the touch window
  (2500 ms).
- An enter arrives 5–10 ms before a tap's press. Opening on it gave the first tap
  after a shell start a panel owned by a phantom pointer that the lift closed, so
  the enter-open is deferred by 60 ms and a press cancels it.
- A touch press opens with origin `touch`, which arms `timing.touchCloseMs`
  (5000). A finger-opened panel ignores leave events, because the lift is pointer
  bookkeeping rather than the cursor walking away.
- A touch press clears the pointer-inside flags, or the overflow reveal would
  never collapse.
- A press inside with the release outside still closes the panel: the close is the
  leave-grace evaluation, and it reads the router's live pointer position rather
  than a latched flag. A release is never an open.
- Move mode uses absolute reconstruction for a pointer drag, but per-event
  increments for a finger: a touch reports motion relative to the surface it is
  moving, and the absolute form fed its own window movement back in — 12 px of
  finger travel became 330 px of dock travel.

## Command surface

All prefixed `["dock", …]`, identical in the shell and the island:

| Path | Purpose |
| --- | --- |
| `dock config get\|set\|reload\|update` | live config |
| `dock debug geo\|gc\|windows\|toplevels\|state\|redraw\|menu\|wifi\|overflow\|region\|focus` | geometry, collection, applet list, the toplevel census by label, the state store, menu state, wifi scan, overflow info, the single-surface band dump, and layer-window keyboard state |
| `dock menu wifi\|bluetooth\|close\|screengrab-capture\|screengrab-settings` | open and close menus |
| `dock screengrab capture still\|video fullscreen\|window\|select` | the applet's own capture pipeline, which is the Print keybind's path |
| `dock tablet set\|get` | manual tablet-mode override |
| `dock quit` | fade the surfaces out and quit, but only when the process is the dock's own |

The `wifi` and `screengrab` debug probes are applet-declared: their handlers live
in `common/applets/<name>/commands.ts` and are registered under these paths.

`dock quit` fades the surfaces and then quits only when the process is the dock's
own island. In a host that mounts the dock among other apps — the production
shell, a combination — the fade is the whole teardown and the request never ends
the host.

A capture started anywhere but the hosting instance raises notification buttons
that go nowhere, because the Annotate and Preview actions are in-process handlers.
That is why the Print key routes into the live instance hosting the screengrab
applet rather than cold-starting a bundle.

A still captures without the pointer unless `screengrab.cursor` asks for it. A
screencopy leaves the hardware cursor out on its own; software cursors are drawn
into the scene and land in every still, which is why the session keeps the
hardware cursor plane on (`cursor:no_hardware_cursors = false`). With software
cursors a region selection bakes the selection reticle in at the corner the drag
ended on, and neither grim's `-c` nor the compositor's `cursor:invisible` can take
it back out.

## Gotchas

- The band takes keymode NONE except while a panel is open, and a layer surface
  that takes the keyboard takes every key. There is no selective pass-through.
- The backdrop is the fixed's first child, so it sits at the bottom of the z
  order. Adding a widget before it hides the glass.
- `dock debug toplevels` is how a surviving window is told from a destroyed
  window's residue: every toplevel the process still holds is listed by label, and
  a closed card window must not appear.
- A second dock is a duplicate claim on the layer namespaces and on the applet
  backend. The duplicate-host guard is what prevents it.
