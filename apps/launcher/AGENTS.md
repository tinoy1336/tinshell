# AGENTS.md — launcher

The launcher: one layer surface, a query field, a result list, a bang catalogue and
an emoji grid. Inside the shell in production, island `launcher`
(`io.Astal.launcher`) in development. Read the root [`AGENTS.md`](../../AGENTS.md)
first.

## Identity

| | |
| --- | --- |
| Layer namespace | `launcher`, owned by `identity.ts` |
| Unit | none; production is `tinshell-shell.service` |
| Compositor rule | blur `launcher` (`ignore_alpha 0.2`) in `hypr-rules.ts` |
| Keybinds | `SUPER + Space` → `common/shell/ensure-launcher-toggle.sh`; `SUPER + period` → `common/shell/ensure-launcher-emoji.sh` |
| Router | `launcher=shell,launcher` |

The window is built once at mount and shown on demand, which is the pattern the
dock applets, the notification centre and the clipboard picker all mirror.

## Command surface

All prefixed `["launcher", …]`:

| Path | Answers |
| --- | --- |
| `launcher toggle`, `show`, `hide` | popup visibility |
| `launcher emoji` | the emoji keybind: opens emoji mode, closes it when already there, switches otherwise |
| `launcher emoji-insert <glyph>` | insert without the grid |
| `launcher emoji-debug` | table size, mode, typer, grid and recents |
| `launcher apps reload` | re-index desktop entries |
| `launcher debug activate`, `debug entry`, `debug preview`, `debug query <query>` | drive or read the live surface |
| `launcher debug scroll <wheel\|surface\|status> <delta> [list\|grid]` | apply or read one row surface's scroll |
| `launcher config get\|set\|reload` | live config |

The `debug` node carries no handler of its own. A handler on a namespace node
intercepts its own children, because dispatch takes the first node it finds with a
handler — so a `debug` catch-all would shadow `debug activate`, `debug query` and
the rest. Bare `debug` falls through to the registry's subcommand list.

## Sources and query rules

`Combiner.queryDidChange` decides which sources a query runs:

- An ordinary query runs applications, bangs, time, unit conversions and the bare
  typed shapes synchronously, plus calc asynchronously when the text looks like
  maths.
- A leading `!` is a bang query: time, emoji and calc are suppressed.
- Emoji mode, entered by `SUPER + period` or a leading `:`, suppresses every other
  source.
- A path-shaped query — starting with `/`, `~`, `./` or `../` — runs the path
  source only, so a typed directory produces one row and no app-search noise. A
  bare word is not a path even when a directory of that name exists.
- A URL-shaped query runs the URL source only.

A query change cancels the pending async kickoff before any early return. A
debounce is a closure over the earlier keystroke and reads the current query when
it fires, so an uncancelled one merges the earlier snapshot: the current query's
conversion and time rows disappear while an answer appears for a query the engine
was never meant to answer.

## Bangs

The catalogue lives in `apps/launcher/sources/` and covers about 60 names,
including `!p` (play a path or URL), `!a` (annotate a still), `!code`, `!def`,
`!epoch`, `!enc`, `!sha`, `!uuid`, `!rgb`, `!wc`, `!json`, `!jwt`, `!q`, `!g`,
`!b`, `!wiki`, `!yt`, `!n`, `!f`, `!c`, `!clip`, `!kill`, `!port`, `!man`, `!t`,
`!w`, `!j`, `!m`.

A bang that names a file path resolves it through the shared path helpers and
refuses a bad argument with a visible row, so nothing invalid reaches the router.
`!p` accepts any media kind or a URL; `!a` keeps only still images. `!def` takes a
greedy argument.

## Config

`window.width`, `window.maxWidth` and `listHeight` (rows shown before the list
scrolls, default 5), `sources.*` (including `units` and `emoji`), `calc.debounceMs`
and `calc.timeoutMs`, `currency.*`, `bangs.browserFirefox`, `bangs.browserChromium`
and `bangs.searchUrl`, `grid.columns`, `grid.glyphSize` and `grid.visibleRows`,
`insert.*` (mode, typer, delay, clipboard restore, terminal classes),
`recents.max` and `recents.limit`, and `appearance.*` for the emoji grid tokens.

Emoji recents live in the shared usage store under
`~/.local/state/tinshell/apps/emoji/state.json`, which the emoji layer owns.

## Gotchas

- One press sequence activates a row once. Return is consumed by the entry's
  capture-phase controller, a row's click gesture ignores `n_press > 1`, and a real
  activation hides the card synchronously so a double-click's second press cannot
  reach the row again.
- The card is centred vertically in the surface box, not top-aligned. The surface
  is anchored NONE and a mapped layer surface does not reliably shrink, so a
  top-aligned card paints above the monitor centre as soon as the results shrink.
- The result list and the emoji grid hand every continuous delta to their scroller.
  An app-side controller that consumed it would latch GTK's kinetic scrolling off
  for the whole gesture, so a `surface` scroll debug delta answers
  `consumed:false` — the hand-over is the behaviour.
- The emoji grid wrap is hidden rather than empty while the row rests: an empty
  container still lays out its padding and leaves a dead gap under the search row.
- Insertion degrades to copy-only when neither `wtype` nor `ydotool` is available,
  and the copy path runs first and unconditionally. An uncertain target must never
  receive a synthetic keystroke, so the `targetAfter === targetBefore` check stays.
- A terminal needs Ctrl+Shift+V, which `insert.terminalClasses` selects.
- The clipboard restore runs `insert.restoreDelayMs` after injection; restoring
  earlier races the target's paste.
- An app row carries no file, so a file-requiring entry cannot be started from the
  app search. Annotate's `open` rejects an empty path on purpose: "TINSHELL
  Annotate" lists, and activating it opens nothing. The file arrives through a typed
  path or the `!a` bang.
- A conversion the curated table answered never also reaches qalc, so one
  conversion is one row. A qalc answer whose result is a compound unit the question
  never named is qalc decomposing an unknown word, and an expression it could not
  finish comes back echoed unchanged; both are dropped rather than shown.
- The `prime-run` button clears the Vulkan ICD and EGL pins before spawning
  (`env -u VK_ICD_FILENAMES -u __EGL_VENDOR_LIBRARY_FILENAMES prime-run <cmd>`),
  which the NVIDIA driver needs.
