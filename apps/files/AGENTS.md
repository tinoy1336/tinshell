# AGENTS.md — files

The file browser. An on-demand app: inside the shell it is lazy, in development
it is a standalone island. Read the root [`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `files` (`io.Astal.files`) |
| Unit | none, by design. It quits with its last window |
| Window class | `io.Astal.files`, from the `identity.ts` constant |
| Window rule | `files-float` in `hypr-rules.ts`: float, size read from `window.width` and `window.height` (default 620×390) |
| Layer rule | none — an XDG window, not a layer surface |
| Keybind | none. The desktop entry opens it, so `xdg-open` on a folder lands here |
| Router | `files=shell,files` |
| Log | `/tmp/tinshell-files-debug.log` |

The float rule pins the size because a fresh float can lose the start-up race and
receive the compositor's half-monitor default configure, and GTK4 cannot resize a
mapped window. Rounding and border belong to the session config.

## Launch path

`xdg-open` on a folder runs `files/ensure-open.sh`, the desktop entry's `Exec`,
which routes `files new [path]` through the shared router. It always asks for a
new window, because an `xdg-open` request must not retarget the browser already
open.

`open` is the surfacing verb: it focuses the window a request acts on (the
compositor-activated one, else the newest) and navigates, creating a window only
when none is open. `new` always adds an independent window. Every window owns its
own widgets, listing state, directory monitor, config subscriptions and teardown.

A direct cold start forwards argv: `run.sh open <path>` opens that directory
itself and must not also send a bus request, or the directory opens twice. The
router path passes no argv — it boots the instance, which mounts no window, and
then delivers the request.

## Request surface

| Command | Answers |
| --- | --- |
| `files ping` | `pong` |
| `files open [path]` | `ok`, surface the browser and navigate. `~` expands |
| `files new [path]` | `ok`, another independent window at the startup dir when no path is given |
| `files navigate <path>` | `ok`, or an error when no window is open |
| `files up`, `back`, `forward`, `reload` | `ok` |
| `files close` | `ok`, closes the active window; other windows stay |
| `files toggle-hidden` | `hidden: on\|off`, re-filtering from the cached listing in every open window |
| `files mkdir <name>` | creates in the current directory |
| `files rename <new-name>` | renames the selected item |
| `files trash` | trashes the selected item |
| `files reveal <path>` | navigates to the parent and selects the item |
| `files config get\|set\|reload`, `config all` | live config |

Every per-window command addresses the active window. Multi-word arguments join
with spaces, so a path containing spaces breaks the tokenizer — an accepted
limitation.

`close` goes through the frame's close path and the window's `close-request`
handler, never a compositor window-close dispatch. In a pure-lazy island, closing
the last window also quits the app, which can cut the reply off.

## Config

`appearance.*`, `window.*` and `timing.reloadDebounceMs` are restart-tier.
`startup.dir` is baked. These are live, so a change applies without a restart:
`view.sortDirsFirst`, `view.showSize`, `view.showModified`, `trash.useTrash`,
`trash.confirm`.

The hidden-entries filter is not config. It lives in the app's state store at
`~/.local/state/tinshell/apps/files/state.json`, because the surface flips it
several times a session and persisting it in the config file dirtied a tracked
file on every toggle. `files config set view.showHidden …` answers
`unknown config path`; `files toggle-hidden` is its one write path.

At mount the app adopts a legacy `view.showHidden` value into the store when the
store holds none, then prunes the key from the live tree. That prune is required
rather than cosmetic: the root schema is closed, so a leftover key makes the next
`files config reload` refuse the file. The same pass drops `view.iconStyle`, which
has no reader.

The preview pane's switch and width are not config either. They live in the shared
preview state store.

## Files

- `app.ts` — entry and quit-on-last-window; the file sink is set in `mount.ts`.
- `window.tsx` — the window factory and the window registry: `openPath`,
  `newBrowserWindow`, `closeActiveBrowser`, `getBrowser`, `unmount`,
  `refreshBrowsers`.
- `preview.tsx` — the preview controller: the shared preference, the pane slot,
  the `(path, size, mtime)` item identity, and the open action routed back into
  the browser's row open.
- `fs.ts` — the Gio backend: async listing with a generation counter, monitors,
  mkdir, rename, trash, delete, open-with-default, free space, path resolution
  (tilde through the shared `expandTilde`), the navigable-directory gate, glyphs,
  sorting and the format helpers.
- `state.ts` — the state store: the hidden filter, its read and write API, the
  legacy adoption and the prune.
- `commands.ts`, `config.ts`, `style.css`, `run.sh`, `ensure-open.sh`,
  `tinshell-files.desktop`, `navigate-path.probe.ts`.

## Gotchas

- Do not add a unit. The app quits with its last window by design. `setup.sh`
  needs both scripts in its chmod list, the float-rule check, and the
  `inode/directory` association check.
- The window rule matches the anchored app_id `^(io\.Astal\.files)$`. A bare
  `files` class matches nothing.
- Gio async is callback-only in this binding: `enumerate_children_async` needs 5
  arguments, `next_files_async` 4, and `launch_default_for_uri_async` 4 with
  `launch_default_for_uri_finish` (not `..._async_finish`). A 4-argument
  enumerate call throws `At least 5 arguments required`.
- `GLib.dir_open` is not callable from gjs. Enumerate with Gio and close the
  enumerator in a `finally`: an enumerator left to the collector holds the
  directory's file descriptor, one per open and close cycle.
- `Gtk.Widget.toggle_css_class` does not exist — only add, remove and has — so a
  call is a bind-time crash on every row.
- gvfs is not installed, and `Gio.File.trash` still works through GLib's built-in
  local trash (ext4 puts the file under `~/.local/share/Trash/files/` with a
  `.trashinfo`). On tmpfs it fails with
  `Trashing on system internal mounts is not supported`, which surfaces in the
  status bar rather than crashing.
- A stale enumeration must never clobber a newer view: each window keeps a
  generation counter and a `Gio.Cancellable`, and monitors are re-created on
  navigate and cancelled on destroy.
- `reveal`'s selection lands after the asynchronous enumeration. A script that
  follows `reveal` with `rename` needs about half a second of settle, or rename
  sees nothing selected.
- `GFileMonitor` is unreliable on FUSE and network mounts. `reload` is the manual
  fallback; there is no periodic re-stat poll.
- Kill a stray gjs process by its exact pid. A pattern kill can hit another app's
  process.
