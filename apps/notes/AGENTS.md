# AGENTS.md — notes

Floating desktop notes: frameless windows, one per note, with auto-save. An
on-demand app. Read the root [`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | `notes` (`io.Astal.notes`); inside the shell it is lazy, in development it is a standalone island |
| Unit | none, by design. It quits with its last window |
| Window class | `io.Astal.notes`, set per window from the `identity.ts` constant through `common/window/app-id` |
| Compositor rule | `notes-float` in `hypr-rules.ts`: float, pinned size from the app's live config |
| Keybinds | `SUPER + N` → `apps/notes/ensure-new.sh fresh`; `SUPER + SHIFT + N` → `apps/notes/ensure-new.sh new` |
| Router | `notes=shell,notes` |
| Log | `/tmp/tinshell-notes-debug.log` |

The app_id matters: a GTK4 window's app_id defaults to the shell's
`io.Astal.shell` in the merged instance, so a window without the override matches
no per-app rule and lands tiled.

## Launch path

Both keys go through `ensure-new.sh`, a thin wrapper over the router, which
reaches the live instance hosting notes or cold-starts one. The cold start
reaches the app before the press's forwarded request does, so the instance's own
default window would open a second note. The default is therefore deferred
(`COLD_START_GRACE_MS`) and cancelled by the first window-opening action, so one
press yields one window of the action it asked for.

A start nobody asks a window of — `tinshell-host start notes`,
`tinshell-mode island notes`, `run.sh notes` — lets the default fire and opens one
fresh empty note. `run.sh notes open foo` opens `foo` directly without arming it.

The app quits when the last note window closes, immediately. In the shell the app
is lazy, so the process stays and the app unloads about 60 s after the last window
closed; `unmount` runs the one close path for every open note and then resets
module state.

## Request surface

| Command | Answers |
| --- | --- |
| `notes ping` | `pong` |
| `notes fresh` | `ok`, a brand-new empty note. The closed-note history is never consulted |
| `notes new` | `ok`, reopens the most recently closed note at the position and size it was closed at, or a fresh blank note when nothing is restorable |
| `notes open <name-or-path>` | `ok` or `error: <msg>`. Create-or-open: a missing note is created. A name resolves inside the storage dir with `.md` appended; a path with `/` is used as-is; `~` expands. An already-open note is focused, never duplicated |
| `notes close <name-or-path>` | `ok` or `error: <msg>`. Closes the window; the file stays on disk |
| `notes list` | note file names, one per line |
| `notes session` | session-tracking state |
| `notes history` | the open notes' edit chains |
| `notes config get\|set\|reload`, `config all` | live config |

## Config

`storage.dir` (default `~/.local/share/notes`) and `storage.maxFiles` (default
200, oldest pruned), `export.defaultDir` (default `~/Notes`),
`timing.saveDebounceMs`, `session.enabled` and `session.pollMs`, plus `window.*`
and `appearance.*`.

CSS is assembled at startup from the static sheet and a dynamic block, so an
appearance or window change needs a restart.

## Files

- `app.ts` — entry and dynamic CSS; the file sink is set up in `mount.ts`.
- `Note.tsx` — the window factory: Ctrl+S save to the named file, Ctrl+Shift+S
  save-as, Ctrl+Shift+T reopen, Ctrl+Z and Ctrl+Y over the loaded chain,
  auto-save, title. Its teardown is one flush followed by a latch that makes every
  later write a no-op.
- `notes.ts` — the open-note registry, quit-on-last-window wiring, the
  closed-note history with close geometry, and `closeWindow`, the one close path:
  teardown, registry drop, destroy.
- `commands.ts`, `store.ts`, `session.ts`, `history.ts`, `history-store.ts`,
  `config.ts`, `style.css`, `run.sh`, `ensure-new.sh`, `ensure-open.sh`,
  `tinshell-notes.desktop`.

`session.ts` persists the open set, the closed-note stack and each note's Ctrl+S
save target in `~/.local/state/tinshell/apps/notes/state.json`.

`history.ts` is the pure edit-history model behind undo and redo: the splice log,
replay, coalescing, folding at the caps and re-anchoring. `history-store.ts` is
the file side, with the owner guard and the retention prune. Both have probes:
`history.probe.mjs` under plain Node, `history-store.probe.ts` under gjs with
`XDG_STATE_HOME` pointed at a scratch directory.

## Gotchas

- Notes is not a layer-shell app. No `Astal.Window`, no layer rule — a plain
  `Gtk.Window`. The blur layer rules belong to the dock, launcher and promptd
  surfaces.
- Do not add a unit. The app quits with its last window by design.
- The window rule matches the app_id, anchored: `^(io\.Astal\.notes)$`. A bare
  `notes` class matches nothing, and the pattern is built from the constant rather
  than spelled.
- The close path is synchronous, before the destroy. gjs's reference to the window
  keeps the GObject alive through `gtk_window_destroy()`, so a `destroy` handler
  may never run and the default close only hides the window. A handle left in the
  open registry makes the window a zombie: the next `present()` re-shows a
  destroyed window, GTK logs `shown after destroyed`, it writes its stale buffer
  to the `.md` on the next close, and neither the app's close nor a session quit
  removes the surface. Only a shell restart clears it.
- Restored windows are matched to their compositor clients by title, and a note's
  title at map time is always the basename: the initial buffer assignment happens
  before the changed handler is connected. A restore rule matching the first line
  silently misses every note with content, and those notes restore at the default
  spot. Notes sharing a title fall back to order, so geometry can swap between
  them.
- The session poll must not sample a note's geometry before its saved entry has
  been applied. Sampling a just-restored window records the compositor's default
  placement and clobbers the saved entry before the apply runs.
- The storage cap's mtime must come from a requested `time::modified`.
  `Gio.FileInfo` carries only the attributes the enumeration asked for, and
  `standard::time-modified` is not an attribute name at all — reading it answers 0
  for every file, so an "oldest by mtime" sort would delete arbitrary notes. The
  prune queries `standard::name,standard::type,time::modified`, treats an
  unreadable mtime as never a victim, and names its victims in the log.
- The text view collapses to nothing unless `hexpand` and `vexpand` are set at
  every level — the pad box, the scroller and the view. The symptom is typed text
  that never appears while the buffer and auto-save still work. Focus has the same
  shape: `grab_focus` must run on the window's `map` signal, not at creation.
- No backtick inside the dynamic CSS template literal in `mount.ts`. One backtick
  in a CSS comment terminates the template, and the bundle then fails silently at
  cold start: the key does nothing and only `ags bundle` shows the error.
- After killing the app by hand, wait for `io.Astal.notes` to release before
  relaunching. A relaunch inside about 2 s can lose the register race and die. The
  router path is immune because it cold-starts only when nothing live serves the
  namespace, and that start is locked.
- The gjs child outlives the `run.sh` wrapper by about 2 seconds while it releases
  the bus, so a request landing in that tail misses the exiting instance. Kill a
  stray process by its exact pid, never by a pattern that could hit another app.
- `tinshell-notes.desktop` claims `text/markdown` only. It deliberately does not
  claim `text/plain`, because content sniffing reports `.go`, `.sql`, `.yaml`,
  `.toml`, `.lua`, `.ini` and `.txt` as `text/plain`, which would open source
  files in a notes app.
