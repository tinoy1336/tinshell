# AGENTS.md — notifications

The notification centre, the popup overlay, and the daemon that owns
`org.freedesktop.Notifications`. A real standalone app: inside the shell in
production, island `notifications` (`io.Astal.notifications`) in development.
Read the root [`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `notifications` (`io.Astal.notifications`) |
| Unit | none; production is `tinshell-shell.service` |
| One-owner name | `org.freedesktop.Notifications` — never the shell and the island at once |
| Layer namespaces | `notifications-popup` (a full-screen overlay whose input region is the card column) and `notifications-centre`, both under the `notifications-` prefix, owned by `identity.ts` |
| Compositor rule | blur `notifications-.*` (`ignore_alpha 0.2`) in `hypr-rules.ts`; the frost is the `backdrop-filter` line in `style.ts` |
| Keybind | `SUPER + TAB` → `tinshell-route notifications toggle-centre` |
| Router | `notifications=shell,notifications` |

## The daemon

`Notifd.ts` owns the daemon. Importing the module claims nothing: the name is
claimed on the first `get_default()`, and the app's mount calls `initNotifd()`.
The dock's screengrab menu imports `notifyWithAction` from this module, so a
module-scope claim would take the desktop name from an app that is not hosting
notifications.

`ignore_timeout` is set, so expiry is driven here from config, tiered by urgency:

| Config key | Default | Meaning |
| --- | --- | --- |
| `popup.timeout` | 10 | seconds a normal popup stays |
| `popup.timeoutLow` | 5 | seconds a low-urgency popup stays |
| `popup.timeoutCritical` | 0 | critical popups stay until dismissed |

Two reactive lists carry the whole surface contract: `notifications` (unresolved,
newest first — what the popups render) and `history` (every notification seen this
session, each flagged `live` while the daemon still holds it — what the centre
lists). Resolution marks an entry `live: false`; it never removes it.

Removal has two kinds. `dismiss(id)` takes a notification off the screen and
leaves its history entry standing. `forget(id)` dismisses it and drops the entry.
`closeAll()` dismisses every live one and wipes the history.

The inhibitor set holds app ids that suppress popups while listed. Two surfaces
reach it: the request API and the centre's own inhibitor widget.

## Sources

- `Notifd.ts` — daemon wiring, DND, history, inhibitors, in-process action
  handlers.
- `Popups.tsx` — one full-screen overlay, cards stacked newest-first, each in a
  `Gtk.Revealer` slot.
- `Centre.tsx` — the 500×600 layer surface, layer TOP, keymode EXCLUSIVE while
  open. Its list is the history.
- `NotificationCard.tsx` — the imperative card factory: the ✕, the swipe, the
  sender artwork, the action row.
- `commands.ts`, `config.ts`, `style.ts`, `log.ts` — request surface, store
  facade, CSS builder, logger.

## Command surface

All prefixed `["notifications", …]`:

| Path | Answers |
| --- | --- |
| `notifications ping` | `pong` |
| `notifications toggle-centre`, `show-centre`, `hide-centre` | centre visibility |
| `notifications dnd get`, `dnd set on\|off` | do-not-disturb |
| `notifications dismiss <id>` | off the screen, history entry kept |
| `notifications forget <id>` | off the screen and out of the history |
| `notifications close-all` | dismiss every live entry and wipe the history |
| `notifications invoke <id> [action]` | run an entry's action |
| `notifications history` | the current entries |
| `notifications inhibitor add\|remove\|clear\|get <app-id>` | the inhibitor set |
| `notifications debug centre`, `debug dump` | introspection |

## Config

`popup.*` carries the expiry tiers and the popup width, `centre.*` the geometry
(`centre.width` fixed, `centre.minHeight` and `centre.maxHeight` bounding a height
that follows the content), `grouping.enabled` the grouping, `code.*` the code-copy
gate, `appearance.*` the colours and sizes, `behaviour.hideOnAction` the centre
closing on an action, and `timing.*` the animations.

DND is a runtime mode, not configuration. It has no config key:
`notifications config set dnd.enabled …` answers `unknown config path`. Use
`notifications dnd set`.

A key this build no longer declares is PRUNED from the live file by the app's own
migration (`pruneRemovedKeys`, called from the app's mount): `centre.height`, and
`appearance.bodyImageWidth`/`appearance.bodyImageHeight`. The prune is idempotent
and writes nothing when the keys are absent. It exists because the root schema is
closed (`additionalProperties: false`): one leftover key makes
`notifications config reload` refuse the whole file, so a file an older build
wrote is unreadable until the prune has run. A new key that the running code
actually writes belongs in the schema instead.

## Gotchas

- A critical notification never expires. Marking a routine message critical
  leaves it on screen until it is dismissed by hand, so send a routine heads-up at
  normal urgency.
- Critical is the one class that reaches the screen through DND or an inhibitor,
  and an open centre suppresses every popup.
- `AstalNotifd` gir 0.1 has no `notify()` on the daemon. Build
  `new AstalNotifd.Notification()`, add `new AstalNotifd.Action({ id, label })`,
  then call `send_notification(n, cb)`. The action constructor takes a properties
  object — positional arguments throw
  `should be a plain JS object with properties to set`, and the throw aborts the
  whole notification.
- An in-process notification cannot be actioned through `n.invoke()`: the round
  trip reaches a sender that no longer exists. `registerActionHandler` intercepts
  `invokeAction` instead, one handler per declared action, so several buttons on
  one notification are several handlers rather than several notifications.
- The centre's scroller is capped by `applyViewport()` at `centre.maxHeight` minus
  the list's bottom padding. Without the cap the scroller reports its child's full
  natural height, the layer surface is sized from its widget, and a long history
  stretches the centre past the screen and clips the list instead of scrolling
  it. The cap cannot be computed from a measured height: the scroller reports 0
  until layout, and every pass that could react runs before the first frame.
- The centre installs no scroll controller. A non-gesture controller prepended to
  a `Gtk.ScrolledWindow` stops dispatch at the first controller that returns
  TRUE, which latches GTK's kinetic scrolling off for the whole gesture. The wheel,
  the trackpad delta and the momentum are the widget's.
- The list's rows are keyed. gnim's `For` re-runs its callback on every change and
  keys by object identity when given no id, while every history mutation builds
  fresh entry objects — so an unkeyed list rebuilds every card on every arrival,
  and gnim's default cleanup is a no-op, leaving the replaced widgets and icon
  textures resident (measured 1.5–5.5 MB per notification unkeyed, about 4 kB
  keyed).
- A multi-entry group's header is a `Gtk.Box`, not a `Gtk.Button`: a button claims
  every press inside its box, so the trailing clear glyph would never see its own
  click.
- A swipe is grouped with the card's click, and the group call runs after both
  controllers are attached. Grouping early raises
  `gtk_gesture_group: assertion … failed` per card, and leaving them ungrouped
  makes the swipe dead.
- A removal reflows. The slot's transition must be a slide type; a crossfade slot
  hides the card but keeps the vacated height, and the stack snaps when the spent
  slot is dropped. Never force a repaint by hiding and re-showing the popup window:
  unmapping re-realizes the survivors and replays their entry animation.
- No piece of artwork is painted twice on one card. `noti.image` has one surface
  per variant — the centre's 48 px slot, or a popup card's body thumbnail — and a
  notification with no sender image gets no slot, because a slot resolved from
  `app_icon` drew the app icon a second time beneath the header indicator.
- Every paintable bound from a file is wrapped in `NullIntrinsicPaintable`.
  `Gtk.Picture` takes its natural size from the paintable, so a raw sender texture
  grows the card to the file's own pixel size. A theme icon lookup needs no
  wrapper, because an `IconPaintable`'s intrinsic size is the size it was looked
  up with.
- Body text is escaped with `GLib.markup_escape_text`, then only `<b>`, `<u>` and
  `<i>` are re-enabled. `GLib.Markup` does not exist in gjs — a call on it throws,
  and the fallback renders the body as plain text with its tags visible.
- `notify-send --action` implies `--wait`, so it blocks until the action is
  clicked. That is the tool's behaviour, not a hang.
- The daemon persists unresolved notifications in gsettings (`io.astal.notifd`).
  That is its own behaviour and not something to fight; expiry is popup-side by
  design.
