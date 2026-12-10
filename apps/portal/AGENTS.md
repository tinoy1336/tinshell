# AGENTS.md — portal

The `xdg-desktop-portal` FileChooser backend. Portal-aware apps — Firefox,
Chromium, Electron, anything going through `GtkFileChooserNative` — get their
open and save dialogs from a tinshell-styled window instead of the reference GTK
backend. Read the root [`AGENTS.md`](../../AGENTS.md) first.

## Identity and buses

| Thing | Value |
| --- | --- |
| Astal instance | in shell: inside `shell`; dev island: `portal` (`io.Astal.portal`) |
| Backend id | `tinshell-portal`, the `.portal` filename |
| D-Bus impl name | `org.freedesktop.impl.portal.desktop.tinshell-portal`, owned by `dbus.ts` |
| Interface | `org.freedesktop.impl.portal.FileChooser` at `/org/freedesktop/portal/desktop` |
| Request object | `org.freedesktop.impl.portal.Request` at the exact handle path of that call |
| Unit | `tinshell-portal.service`, installed for development and not enabled |
| Window | a custom `Gtk.Window` on the card substrate, app id `io.Astal.portal` |

The two names are separate on purpose: `io.Astal.portal` is the control surface
for requests, and the impl name is what the portal frontend talks to.

## Residency

In production the portal is an eager member of the shell, so the impl name is
owned from session start, before the frontend probes the backend at its own
startup. The app does not quit after the last dialog.

Two things follow, and both are load-bearing:

- The name is claimed before Gtk init — `ownName()` runs from `mount.ts` at module
  top level — so Gtk init stays fast even when the frontend restarts mid-session.
- There is deliberately no session-bus activation file for the impl name. "The
  name is momentarily unowned" is exactly the state at login while the shell is
  still starting, so an activation file lets D-Bus spawn a second claimant racing
  the shell. dbus-broker then abandons the frontend's `StartServiceByName` reply
  and the whole session stalls for the full 25 s D-Bus timeout, because every Gtk
  app's `org.freedesktop.portal.Settings` call queues behind it. With no
  activation file the name has exactly one possible owner, and a stopped host
  answers a fast `ServiceUnknown` instead of hanging.

Do not revert the residency or the pre-Gtk claim without re-testing a frontend
restart.

## Protocol

`OpenFile`, `SaveFile` and `SaveFiles` take `osssa{sv}` — handle, app id, parent
window, title, options — and answer `ua{sv}`: response code and results.

- The method reply carries the result inline. There is no backend Response
  signal. The reply is deferred until the dialog finishes, and it must be sent
  exactly once per request: a leaked invocation or a second reply hangs or crashes
  the calling app.
- `results a{sv}` requires `uris as` (file URIs). Nested variants must be explicit
  `GLib.Variant` objects.
- Response codes: 0 success, 1 cancelled, 2 ended another way.
- The request object exports one method, `Close()`, with no arguments and no
  return. `Close()` is the caller aborting: close the chooser and let the response
  path answer 1.
- `parent_window` is empty for a Wayland-native caller, so the dialog is a plain
  toplevel, and `modal` is best effort.

## Request surface

`portal ping` answers `pong (impl name org.freedesktop.impl.portal.desktop.tinshell-portal)`.
That is the whole tree: the backend speaks D-Bus, and the router's empty-request
probe needs one servable node to match `portal=shell,portal`.

## Modules

| File | Role |
| --- | --- |
| `app.ts` | the entry; owns `io.Astal.portal` and calls `ownName()` before Gtk |
| `dbus.ts` | claims the impl name, registers FileChooser and the per-request objects, holds the deferred reply |
| `window.tsx` | the chooser: card header with the path bar, a places rail beside a `Gtk.Paned` of listing and preview pane, the status bar, and an actionbar with the file-type dropdown, save-name entry, preview toggle and Cancel/Accept |
| `chooser.ts` | maps the inbound options to window options |
| `config.ts` | the store facade: `window.defaultWidth`/`defaultHeight` and `appearance.*` |
| `style.css` | the chooser's structure at `window.portal` scope |
| `run.sh` | the manual per-app entry; no activation file names it |
| `tinshell-portal.portal` | the backend id and interfaces |

The listing is the shared card listing (`common/card/dir-list`) fed by the files
app's own backend (`@apps/files/fs`), so the chooser supplies only what is its
own: the row class, the column text, the order policy, filter matching from the
caller's `filters` and `current_filter`, the places rail, the save-name entry, the
overwrite and save-many collision guards, multi-selection, directory selection and
the keyboard flow.

The chooser does not use `Gtk.FileChooserWidget`: its 609 px minimum width leaves
no room for the preview pane.

## Preview pane

The pane is the shared media pane, and the dialog's actionbar glyph flips this
dialog only. The stored preference is the last applied setting a NEW dialog starts
from; it lives in the preview module's own state store, never in this app's
config. There is no portal-side write path — the stored values are written through
`media preview …`.

- The pane displaces the listing. Switching the preview on narrows the listing in
  place and the window keeps its size.
- The pane always takes the side slot, whatever `mode` the preference holds. A
  dialog whose listing is hidden cannot pick anything, so only the width follows
  the shared preference.
- Dragging the divider persists the measured width, so the chooser and the files
  browser keep one width between them.
- A drag is held at `PREVIEW_MIN_WIDTH` (200 px) and only folds the pane shut
  below `PREVIEW_SNAP_SHUT_WIDTH` (100 px). A fold writes no width.
- The pane follows the listing's current selection, carrying a
  `(path, size, mtime)` identity so an in-place overwrite re-decodes and an
  unchanged selection does not.
- The pane's open action accepts the item it holds, re-read at click time, so a
  moved selection cannot accept the wrong file.
- Cleanup is one idempotent path: the response, the window's destroy signal and
  the handle's `destroy()` converge on it, so a decoded still is released once.

## Gotchas

- Inbound options arrive variant-wrapped, and `deep_unpack()` does not unwrap them
  recursively. Unpacking `(osssa{sv})` yields an object whose values are still
  `GLib.Variant`, and `typeof` answers `"object"` for those, so every option
  silently reads as absent. `parseOptions` unwraps each value with
  `.deep_unpack()` — not `.unpack()`, which turns `ay` into a keyed object instead
  of a `Uint8Array`. Without that step the dialog loses the suggested filename,
  the starting folder, the active filter and the `directory`, `multiple` and
  `modal` flags, with no error anywhere.
- `Gtk.MultiSelection` does not select on a click in this GTK. The chooser keeps a
  `SingleSelection` for the cursor and owns the multi-selection itself: a set of
  picked paths, a capture-phase `Gtk.GestureClick` per cell reading the modifier
  state from `Gdk.Keyboard.get_modifier_state()` (a gesture's current-event
  accessor is not bound), and a `chooser-picked` class for the visuals, because
  `row:selected` is painted from the model and the model only ever holds the
  cursor.
- Ctrl+A is claimed by the list view at its own node, so the window key table
  never sees it. It rides a capture-phase key controller on the listing, the same
  reason the path bar's entry handles Return at capture.
- A widget has exactly one parent. The preview toggle lives in the actionbar only:
  adding it to the header as well fails with
  `gtk_box_append: assertion 'gtk_widget_get_parent (child) == NULL' failed` and
  the second button silently never appears.
- The file-type dropdown needs its own skin in two pieces. Its toggle button keeps
  Adwaita's filled background, and its popover is a separate surface that inherits
  nothing — so both are styled explicitly, and the popover gets the card colour at
  full alpha, because translucent shows the actionbar buttons through the list.
- `register_object` takes five arguments, and nested `GLib.Variant` children
  inside a tuple must be passed as plain JS objects with explicit values, or gjs
  throws `Invalid GVariant signature for type TUPLE`.

## Integration

`setup.sh` installs the `.portal` file, the unit (left disabled) and the
`portals.conf` `[preferred]` line, and does not install an activation file.
`apps/portal/hypr-rules.ts` renders the `portal-float` window rule: class
`io.Astal.portal`, float, pinned size. Rounding and border belong to the session
config, so the rule does not pin them.

## Testing

```bash
systemctl --user restart xdg-desktop-portal
zenity --file-selection --title="portal test"
zenity --file-selection --save
zenity --file-selection --directory
hyprctl clients | grep io.Astal.portal
```

Re-run these after any chooser change, each through the frontend: a filter
(`--file-filter='PNG images | *.png'`), save with `--filename` (the name is
pre-filled, and accepting an existing file asks first), select-folder, multiple
(Ctrl+A or Ctrl/Shift click, several URIs returned), and Escape cancelling without
an answer.

`SaveFiles` answers the `files aay` names from the request, each joined to the
folder the dialog shows, with every existing one checked before the reply. The
caller-side `Response` signal is unicast, so `dbus-monitor` cannot watch it —
assert it with a subscribing client or a browser.
