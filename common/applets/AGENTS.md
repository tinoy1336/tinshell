# AGENTS.md — the applet substrate

The shared applet machinery: the applets, the binding they mount on, the row
renderer, and the OS-domain contract behind them. Read the root
[`AGENTS.md`](../../AGENTS.md) first.

Two hosts mount this: the dock's layer-shell band (`apps/dock`) and the greeter
strip (`apps/greeter/strip`). They differ only in their substrate port, never in
the applets, the binding or the renderer. Per-applet code stays in
`common/applets/<key>/`.

## What owns what

| Path | Owns |
| --- | --- |
| `types.ts` | the contract: `AppletContext` (`port`, `hooks`, `config`, `store`, `backend`), `AppletMount`, `DrawIcon`, `Panel`, `PanelHandle`, `Dial` |
| `applet-window.ts` | the binding the applets see (`AppletWindow`, `AppletRowLike`, `AppletGeometry`) and the substrate-independent state machine `createAppletBinding` |
| `surface/` | the shared row renderer. `surface.ts` is the entry table, band engine, backdrop paint, input region and geometric pointer router; `host.ts` is the only substrate seam; `applet.ts` is `createSurfaceApplet`, the one per-applet binding factory |
| `shared/` | the drawing and lifecycle machinery: `create-applet-core`, the continuous and step applet factories, `draw-utils`, the battery colour and status policies, the eased value and value tick, the elapsed formatter |
| `utils/` | UI-only helpers: `row-region` (the capture region, compiled into both the wl_surface input region and the router's point test), `appear`, `smoother`, `drag`, `reactive`, `geo-log` |
| `domains/` | one module per OS domain. Bound in process by the dock and by the pre-login greeter; every other host reaches them through a client |
| `host/` | the hostable backend the dock mounts: request namespace, in-process binder, transport, unix socket |
| `backend-client.ts`, `backend-socket-client.ts`, `backend-protocol.ts`, `socket-protocol.ts` | the transports a host that does not own the backend uses |
| `config.ts`, `config.schema.ts` | the applet config contract and the schema slice the owning app composes. This file reads no config of its own |
| `panel-framework.tsx`, `panel-hub.ts`, `backdrop.ts`, `layout.ts`, `panel-auto-close.ts`, `hooks.ts`, `render-state.ts` | panel machinery, the single-open hub, the backdrop painter, dock geometry, tablet and touch auto-close, host-policy hooks, render state |

## An applet

`common/applets/<key>/index.ts` default-exports one mount,
`export default function mount(ctx: AppletContext): void`, and the directory name
is the applet's config and manifest key. Every piece of per-instance state lives
in the closure that mount creates, so one module serves the dock and the greeter
independently.

A directory may hold the applet's own modules beside `index.ts`: `menu.tsx` for
its GUI, `commands.ts` for its request surface, and `<module>.probe.ts` for a
probe beside the module it proves.

Most applets come from a factory: `createContinuousApplet` for a slider applet
(volume, brightness, battery, workspaces) and `createStepApplet` for a
step-selector applet (wifi, bluetooth, power, performance, lockSession,
screengrab, media). Both wrap `shared/create-applet-core.ts`, which owns the hover
open, the grace close, the reopen in place, the icon↔panel reparenting, the
single-open hub and the icon's draw.

The applet set of this machine, in dock order, is the `applets` default in
`apps/dock/config.defaults.json`: performance, battery, media, volume,
brightness, screengrab, wifi, bluetooth, workspaces, keyboard, lockSession,
power.

## The draw path

The core installs the icon's draw function. It reads the applet's render state
(`render-state.ts`, where an unset field stays `undefined` so each reader's
fallback keeps its own resting value) and paints the applet's `drawIcon` straight
into the frame, so what is on screen is the state the applet just read.

The birth intro is an alpha on the whole composition: while the intro is under 1
the core draws into a Cairo group and paints that with the alpha, and at 1 it
paints without the group.

Cross-fades are declared, never implicit. An applet says which of its elements may
cross-fade through `createElementFade(port, config, "<element>")` and paints that
element through the returned fade. While a transition runs the painter is called
twice in the same paint — the outgoing state at (1 − eased t) and the incoming one
at eased t — so a frame carries moving values rather than a replay. `timing.fadeAnim`
of 0 disables it, and a settled element holds no frame source. Battery, volume,
wifi and bluetooth declare fades; every other applet paints its changes at once.

A number an applet paints is walked by a value tick (`shared/value-tick.ts`), one
per readout, created in the mount and disposed on unmount. It walks only past its
own deadband and only while the applet reports itself visible; the first reading
is adopted, not walked, and `timing.tickAnim` of 0 paints the new reading at once.

## Row, panels, pointer

`surface/surface.ts` is the one row renderer: the entry table, the band engine
(`provisionSlot` to extend, `settle` to shrink, `collapseToSlot` and
`setBandFrozen` for move mode), the segmented backdrop, the input region and the
geometric pointer router.

"Is the pointer over this applet" is the router's answer, never a latch. The core
asks `pointerOver(name)` for every close decision, because a gesture holds the
sequence: motion stops at the widget boundary and the compositor's implicit grab
keeps the pointer focus on the surface, so a press inside with the release outside
can deliver no leave at all — and a latched "cursor inside" then keeps the panel
open with nothing left to close it. `release` is therefore a first-class routed
event: it re-runs the crossing at the release point and replays a leave from that
geometry. It never opens a panel. That sample carries whether it came from the
screen, because the close path tests it: a finger's lift is `TOUCH_END`, so a
touch predicate that stopped at `TOUCH_UPDATE` filed the finger as a resting
cursor and the auto-close timer could never close anything.

The router drops a screen sample rather than storing it beside the cursor's.
`pointerOver` answers from the cursor alone, so a real cursor parked on the
applet holds a touch-opened panel open while a finger alone never does. Two rules
make that hold when a finger drags (the drag arrives as emulated pointer events,
classified by the device) and when the finger lifts (GDK emulates a leave, which
the router ignores for the same reason).

A panel a screen touch opened, and any panel with tablet mode on, is closed by the
host's `startPanelAutoClose({ tablet, tabletCloseMs, touchCloseMs })`, which
simulates a cursor-leave after `timing.tabletCloseMs` or `timing.touchCloseMs`.
Without it a touch-opened panel has no cursor to leave it.

The span follows the finger, not the open: every touch restarts it
(`noteTouchInteraction`), and a touch panel restarts it instead of closing when
an option inside it is picked — both through the panel's own close request (the
core's `panelClose`, which the applet's `onSelect` receives) and at the drag
release that commits the selection, where the leave-grace test would otherwise
read "the pointer is outside" because a finger's lift moves no cursor. The
handle's `close` (a host-side close such as a menu dismissal) still closes at
once. The same absence of hover is why a finger landing on a retracting panel
revives it in place (`reopen(true)`) rather than falling through the "already
closing" guard — an ignored tap left a half-closed panel that still answered
presses as though it were open.

## Backends

The applets never reach for a bound global. The host supplies `config`, `store`
and `backend`. `volume` is the one optional domain, because it is session-bound:
the greeter binds it in process for the lock screen, and a process with no session
would report no sink rather than a reading.

The dock binds the domains in process and hosts both surfaces — the `applets`
request namespace and the `/run/tinshell/applets.sock` socket the pre-login
greeter reads. The greeter binds the domains that need no session itself (battery,
brightness, cpu, system, power-profile, tlp, and a deliberately narrow `fs`) and
reads the session domains over the socket.

Every argument on the request surface is `base64(JSON)`, one token each, because
the request splits on whitespace. Every reply is one envelope,
`{"ok":true,"value":…}` or `{"ok":false,"error":{"kind":…,"message":…}}`, and the
kinds are `unknown-path`, `bad-arg`, `call-failed` and `no-sample`. A failed OS
call answers the structured error, never a bare null.

The socket serves the `tinshell-greeter` group. `fs` is unreachable for every
peer, store writes and every mutator are owner-only, and a member token that does
not resolve fails closed. The one deliberate exception is
`brightness setScreenBrightness`, which a group peer may call because the login
screen's own slider goes through its logind session.

Process-bound state dies with the dock process: the logind inhibit fd, the D-Bus
subscriptions and the tablet helper child. The dock's mount re-arms the tablet
watchdog and re-applies the persisted inhibit at every start, so a dock restart
resumes the machine-wide ingest and the sleep lock without a host remount.

## Gotchas

- The connection states of the socket server cannot be exercised from a probe
  process: the read loop resumes through a promise, and importing its module graph
  stops promise continuations draining outside the AGS application runtime, so a
  probe answers the first line and then reads nothing. Probe the transport's
  member resolution instead, and treat the connection states as live-only.
- `battery-status` is the one place a sysfs status is read as a charger state:
  `isPluggedIdle` for `Full` and `Not charging`, and `batteryAcState` returning
  null for a status it cannot place, so a consumer of a transition never fires on a
  firmware blip. The ring, the counter, the low-warning latch and the overflow
  dial all ask it.
- `battery-colour` is the one battery colour policy and the one segmentation: a
  reading splits at the machine's charge limit into the level band, the reserved
  span up to the limit, and the over-cap span in the charging colour.
- The charge cap is machine-level at `/var/lib/tinshell/charge-cap`, because the
  pre-login greeter runs as another user and cannot read the session user's state
  dir. It is written through scoped `sudo tee` rules, and the store observes the
  file so a cap set on the lock screen reaches the session host.
- One applet module serving two hosts means no module-scope state. Two applets in
  one process collide before any user notices the first one.
