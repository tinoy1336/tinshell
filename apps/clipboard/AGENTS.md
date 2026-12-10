# AGENTS.md — clipboard

The cliphist capture loop and the clipboard picker. A real standalone app: inside
the shell in production, island `clipboard` (`io.Astal.clipboard`) in development.
Read the root [`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `clipboard` (`io.Astal.clipboard`) |
| Unit | none; production is `tinshell-shell.service` |
| Layer namespace | `clipboard-picker`, owned by `identity.ts` |
| Compositor rule | blur `clipboard-picker` (`ignore_alpha 0.2`) in `hypr-rules.ts` |
| Keybind | `SUPER + SHIFT + V` → `tinshell-route clipboard toggle` |
| Router | `clipboard=shell,clipboard` |

## Sources

- `capture.ts` — the resident capture loop, gated on `clipboard.capture`. It reads
  the offered flavours in `probeOrder`: text first, because a text copy is the
  common case, but a selection offering an `image/*` and no `text/plain` is read
  as the image. Firefox's "Copy Image" offers `image/png` beside a `text/html`
  whose payload is only an `<img src=…>` tag, so a text-first read stored markup
  instead of the picture. A GIF is read ahead of the PNG beside it, because a PNG
  of an animation is its first frame.
- `store.ts` — history, pins, visibility, and the payload-size measurement the
  request surface reports. Storage lives under `~/.local/share/clipboard`:
  `history.jsonl`, `img/<id>.png`, `thumbs/<id>.png`, `pinned.json`.
- `thumbs.ts` — cached 96 px thumbnails. The picker never decodes a full image:
  one 2880×1800 screenshot costs about 47 ms to decode, which is about 740 ms to
  open the picker with 35 image entries and about 20 ms to hide it.
- `Picker.tsx` — the popup: searchable history, pin and delete controls, the
  persist-images toggle, and the shared popup dismissal (Escape, click-outside,
  focus-loss).
- `commands.ts`, `preview.ts`, `config.ts`, `style.ts`, `log.ts` — the request
  surface, the preview route, the store facade, the CSS builder and the logger.
- Probes beside their modules: `store.probe.ts`, `commands.probe.ts`,
  `preview.probe.ts`, `capture.probe.ts`, `style.probe.ts`.

## Command surface

All prefixed `["clipboard", …]`.

| Path | Answers |
| --- | --- |
| `clipboard toggle`, `show`, `hide` | picker visibility |
| `clipboard focus-search` | focus the search entry |
| `clipboard history [<limit>]` | entry metadata, newest first, default 20 |
| `clipboard entry <id> [--reveal]` | one entry's metadata; `--reveal` adds that entry's payload |
| `clipboard clear` | clear all entries; pins survive |
| `clipboard delete <id>` | delete one entry |
| `clipboard pin <id>`, `unpin <id>` | pin state |
| `clipboard debug` | capture-loop state and entry and pin counts |
| `clipboard dump-heap <absolute-path>` | write a gjs heap snapshot |
| `clipboard config get\|set\|reload` | live config through the store |

## The request contract

The app holds everything copied on this machine, so the surface is shaped so that
no caller can read payloads by accident.

- A metadata line is `<ISO ts> <id> <mime> <payload bytes> <pinned>`. It never
  carries content. The size is a text entry's UTF-8 byte length or an image
  entry's PNG size, and 0 when the blob is missing.
- `history`, `entry <id>` and `debug` answer that shape only.
- The one route to content is `clipboard entry <id> --reveal`. It names one entry
  and prints that entry alone: text verbatim, or an image entry's absolute PNG
  path. Nothing bulk reveals, and `history --reveal` is refused rather than
  silently ignored.
- Parsing is strict on every path. An undeclared token — an unknown flag, an extra
  argument, a non-numeric or zero limit — answers
  `error: usage: <that path's usage>` and does nothing else. A masking flag that
  silently does not apply is worse than no flag.
- A refusal is the first line of the reply and writes nothing. `ags … request`
  exits 0 for an `error:` reply too, so a caller that needs an exit code maps that
  prefix.

## Config

| Key | Purpose |
| --- | --- |
| `capture` | the resident capture loop; read at startup, so a change needs a restart |
| `maxEntries` | history cap, default 100 |
| `persistImages` | keep image blobs across reboots |
| `window.width`, `window.maxWidth`, `window.maxHeight` | the card is bounded, and the list scrolls past the cap |
| `appearance.*` | colours and radius |

The bound is not decoration: a card sized to the natural height of every entry is
an impossible layer surface — shm reports `too big` and the Mesa GL renderer
segfaults.

## Gotchas

- Duplicate matching is an exact content hash. No trimming, no whitespace
  normalization. An exact hash already in history moves that row to the front with
  its own id and blob, and the incoming duplicate's blob is dropped. A hash-less
  image row stops being a duplicate candidate, because re-deriving its hash would
  re-read the PNG on every lookup.
- Capture drops a selection within 500 ms of the previous one, as an own-echo
  backstop. A genuine re-copy inside that window is skipped.
- Rows are keyed by entry id. The store hands back freshly parsed objects on every
  read, so by reference every row would be new on every refresh and every open
  would rebuild and retain the whole list.
- GDK cannot put an image on the clipboard here: `new_for_bytes("image/png", …)`
  plus `set_content` leaves no selection owner and `wl-paste --list-types` lists
  nothing. Images go out through `wl-copy -t image/png < file`.
- Enter copies and dismisses, Delete removes, Ctrl+P toggles the pin, Escape
  dismisses. All of them are handled by the search entry's capture-phase key
  controller, which consumes the press, so a binding without a modifier on a
  printable character makes that character untypable.
- The preview control sends `media new <absolute png>`, not `media open`: `new`
  always builds another window, so a second preview adds a window instead of
  retargeting the first.
