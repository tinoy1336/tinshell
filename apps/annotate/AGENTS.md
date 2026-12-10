# AGENTS.md — annotate

The screenshot annotation editor. An on-demand app: lazy inside the shell, a
standalone island in development. Read the root [`AGENTS.md`](../../AGENTS.md)
first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `annotate` (`io.Astal.annotate`) |
| Unit | none, by design. It quits with its last window |
| Window class | `io.Astal.annotate`, from the `identity.ts` constant |
| Window rule | `annotate-float` in `hypr-rules.ts`: float, size from `window.defaultWidth` and `window.defaultHeight` (630×450). No position, no decoration |
| Layer rule | none — an XDG window, not a layer surface |
| Router | `annotate=shell,annotate` |
| Log | `/tmp/tinshell-annotate-debug.log` |

The float rule pins the map size, because a fresh float can lose the start-up race
and GTK4 cannot resize a mapped window. Position is the app's own cascade, applied
by a per-open runtime rule registered from `window.tsx`.

## Launch path

Two entries, both through `ensure-open.sh`, which routes
`annotate open <path>` through the shared router:

- The dock's still-capture notification action. The dock sends it in process
  through the shell's notifd with an `annotate` action, and a registered action
  handler spawns the wrapper. The action must be in-process: a shelled-out
  notification dies with its sender, so its action could never invoke.
- The launcher's `!a <path>` bang, handing over a path it already resolved. `open`
  requires a path, so an empty argument offers no row rather than a row that opens
  nothing.

A cold start forwards argv, so the requested image opens directly and the app must
not also send a bus request — the image would open twice.

## Request surface

| Command | Answers |
| --- | --- |
| `annotate ping` | `pong` |
| `annotate open <image-path>` | `ok`, a new editor window. Every call mounts its own window. A path that is not a decodable image file answers `error: no such file or directory: <abs>`, `error: is a directory: <abs>`, `error: not a regular file: <abs>` or `error: not a still image: <abs>`, and mounts nothing |
| `annotate save` | `ok: <path>`, saving image and strokes of the most recently opened window to `<base>-annotated.png`, then notifying |
| `annotate close` | `ok`, closes every editor window |
| `annotate config get\|set\|reload`, `config all` | live config |

`open` is warm-path only; a cold start opens the image through argv.

## Windows

One window per open. Re-presenting a shared window would swap the image and the
stroke stack out from under an annotation in progress.

Every close path tears down first and destroys second:
`win.connect("close-request", …)` calls the teardown, then destroys. `close`,
the `close` request and the lazy unmount all run the teardown before destroying.
The teardown is idempotent and removes only its own handle, arming the lazy unload
when it was the last.

The placement chain re-checks membership in the open registry before and after its
own awaits. A window closed while the chain was waiting on a compositor call must
not be presented.

## Config

`tools.lineWidth`, `tools.fontSize`, `tools.colours` and `export.suffix` are live,
read at use time. `export.copyToClipboard` decides whether a save also copies.
`appearance.*` and `window.*` are restart-tier, because the dynamic CSS block is
assembled at startup.

## Colour history

The colour picker's list is not config. It lives in the app's state store at
`~/.local/state/tinshell/apps/annotate/state.json`, so it survives a window close,
the lazy unload grace that resets module scope, and a restart.

- The list holds the last six used colours, most recent first, deduplicated. A
  re-used colour moves to the front.
- An empty history is primed from `tools.colours`, deduplicated and capped, so a
  first run shows six chips instead of nothing. The seed is written only when a
  colour is used.
- The configured defaults are deduplicated before they seed, case-insensitively,
  keeping the first spelling. A repeated entry collapses instead of rendering
  twice.
- The most recent colour is the preselected ink, so consecutive annotations keep
  the same pen. With no history the ink falls back to `tools.colours[0]`.
- A chip click, a custom pick, and the initial ink a window mounts with all record
  a colour. Re-using the current ink writes nothing, so opening windows cannot
  churn the file.

## Files

- `app.ts` — entry; the file sink is set in `mount.ts`.
- `mount.ts` — the CSS assembly, the log sink, and the user-priority provider that
  carries the header overrides.
- `window.tsx` — the editor window factory and the multi-window registry, the
  gestures, the popovers, the decode and export path, and the cascade placement.
- `tools.ts` — the tool and stroke types and `renderStroke`, the one render path
  shared by canvas and export.
- `state.ts` — the colour history.
- `commands.ts`, `config.ts`, `style.css`, `run.sh`, `ensure-open.sh`,
  `tinshell-annotate.desktop`, `window.probe.ts`.

`tinshell-annotate.desktop` is a launcher entry with no `MimeType`, on purpose:
annotating is an explicit action, so a double-clicked image belongs to the viewer.

## Gotchas

- Do not add a unit. The app quits with its last window by design. `setup.sh`
  needs both scripts in its chmod list and the float-rule check.
- The window rule matches the anchored app_id `^(io\.Astal\.annotate)$`. A bare
  `annotate` class matches nothing.
- The `destroy` signal is not a cleanup hook. In gjs the JS handle keeps the
  window alive through `gtk_window_destroy`, so dispose may never run and the
  signal was observed never to fire. A handle left behind points at a destroyed
  window: the next `present()` re-shows it as a zombie that no close removes.
  Never treat `destroy` as the close handler, and never present a window you
  cannot prove is still in the registry.
- A rapid open and close once stranded six windows: the placement chain's
  compositor awaits outlived the windows they were placing. `window.probe.ts`
  pins the contract — one open maps one window and registers one editor, and every
  close path leaves the registry and the application's window list at their
  pre-open state. Run it with `TINSHELL_SHELL=1`, which keeps the app resident;
  as an island it would quit with its last window and end the probe early.
- Cairo from gjs is camelCase only, the context is `new Cairo.Context(surface)`,
  and `ImageSurface.createFromPNG` exists while `createForData` and `getData` do
  not. `common/media/decode` goes texture → temporary PNG → `createFromPNG`,
  memoized on the still.
- `Gdk.Texture.download()` returns without throwing and yields an empty surface.
  It is not a decode path.
- Decoded images ride the shared deferred collection on close. A dropped texture
  is not reclaimed on its own.
- Multi-word request arguments join with spaces, so a path containing spaces
  breaks the tokenizer — an accepted limitation.
