# AGENTS.md — media

The player and image viewer. One window is one media surface, and its kind picks
the mode. An on-demand app: lazy inside the shell, a standalone island in
development. Read the root [`AGENTS.md`](../../AGENTS.md) first.

## Identity

| | |
| --- | --- |
| Instance / bus | in shell: inside `shell`; dev island: `media` (`io.Astal.media`) |
| Unit | none, by design. It quits with its last window |
| Window class | `io.Astal.media`, from the `identity.ts` constant |
| Window title | `media` for the first instance, `media-N` after that |
| MPRIS name | `org.mpris.MediaPlayer2.player` — the player role, deliberately not renamed: media keys, `playerctl` and the dock's media applet depend on it |
| Window rule | `media-float` in `hypr-rules.ts`: float, size from `window.width` and `window.height` (default 670×380), plus one cascade rule per instance, matched by title |
| Keybind | none. Every trigger goes through `ensure-open.sh` and the router |
| Router | `media=shell,media` |
| Log | `/tmp/tinshell-media-debug.log` |

The cascade is a rule rather than window placement because GTK4 cannot position a
window after it is mapped and the compositor centres every float on the same spot,
so instances two and up would stack invisibly. The title stays `media-N` and never
the file name, or the window would stop matching its own rule.

## Modes

One window is one surface, and the file's kind picks the mode.

- **Viewer** — a still decoded into a texture and bound to a picture. No pipeline,
  no MPRIS, no transport. An animated GIF or WebP keeps its motion: the frames are
  decoded through GdkPixbuf and handed to the same picture as its paintable, so
  zoom, pan and chrome are unchanged and the clock stops when the file changes,
  the mode switches or the window closes. `media debug viewer` reports
  `{mode, path, frames}`, which is the headless answer to whether an animation is
  advancing.
- **Transport** — audio or video on this window's own playbin3 pipeline,
  created by the shared `createMediaPipeline({ pollIntervalMs })`. Video renders
  through `gtk4paintablesink`, which needs `gst-plugin-gtk4` from the extra repo:
  audio works without it and video shows a placeholder until it is installed.

Opening a different kind of file in a window switches its mode in place. The
window has no header and no toolbar; the only chrome is the viewer's overlay
footer, whose filename and zoom readouts are buttons.

## Launch path

Every trigger routes `media …` through the shared router:
`ensure-open.sh` opens by default and passes `--new` for the desktop entry, so a
file handed over by `xdg-open` never retargets a running window. There is no
keybind.

The launcher's `!p` bang and `tinshell-media.desktop` both come through that
wrapper. A cold start forwards argv and loads the requested media directly, so the
app must not also send a bus request — the media would open twice.

Each window's close handler shuts down its own pipeline. The unmount path stops
MPRIS, destroys every surface and drops the decoded-still cache; that is both the
lazy unload and the island's quit teardown.

## Request surface

| Command | Answers |
| --- | --- |
| `media ping` | `pong` |
| `media open [path-or-url]` | `ok`, focus the most recent window or create one. A path loads into it and switches mode by kind. No path means focus only and never clobbers the current media |
| `media new [path-or-url]` | `ok`, always another window |
| `media ring <path-or-dir>` | `ok`, or `error: no still images at <arg>`. The explicit multi-file load: a directory's stills, name-sorted, starting at the named entry |
| `media append <path-or-url>` | queue and play; with no transport window it opens the first one |
| `media close` | `ok`, or `error: no window` |
| `media toggle`, `play`, `pause` | transport state |
| `media seek <+sec\|-sec\|sec\|pct%>` | position |
| `media volume <0-100\|+N\|-N>`, `mute` | level |
| `media next`, `prev` | the active viewer's next or previous ring still while it holds a ring, else the transport queue |
| `media zoom fit\|in\|out\|100` | the active surface's zoom, in either mode |
| `media playlist` | JSON entries `{filename,title,current,playing}` |
| `media play <idx>` | playlist jump; `play` with no argument resumes |
| `media remove <idx>`, `clear`, `shuffle` | queue edits |
| `media speed <x>` | playback rate |
| `media status` | JSON `{timePos,duration,title,pause,volume,mute,speed,playlist}`, or `error: no media window open (…)` |
| `media preview on\|off\|toggle\|mode pane\|full\|width <px>\|status` | the shared preview preference |
| `media debug viewer`, `debug-unload` | the current viewer's mode and frame count; force a lazy unload cycle |
| `media config get\|set\|reload`, `config all` | live config |

`open`, `new` and `append` refuse an argument that is not a readable regular file,
with `error: no such file or directory: <path>`, `error: is a directory: <path> (…)`,
`error: not a regular file: <path>` or `error: cannot read <path>: <msg>`. The
argument is expanded and made absolute first, so a window is never built to show
nothing and no queue entry the pipeline could never load is stored.

`preview` is the only write path for the shared preview preference. That preference
lives in its own state store, `~/.local/state/tinshell/apps/media-preview/state.json`,
and is off when nothing is stored. The files browser and the portal chooser read
it; `status` is side-effect free.

## Config

`window.width` and `window.height` are the pinned map size.
`timing.pollIntervalMs` sets the position poll and `timing.autoHideMs` the
auto-hide delay. `appearance.*` carries the card, ink and accent colours. The pane
and instrument overlays read the same palette.

## Gotchas

- Do not add a unit. The app quits with its last window by design.
- The window rule matches the anchored app_id for the float and the title for the
  cascade. Changing the title scheme breaks the cascade silently: the windows all
  land on the same spot.
- Every transport paintable is wrapped in `NullIntrinsicPaintable`. `Gtk.Picture`
  measures its natural size from the paintable's intrinsic size even with
  `can-shrink` set, which only zeroes the minimum — so a raw video or album-art
  paintable resizes the toplevel from 670×380 to the artwork's own size after map.
- `Gtk.MediaFile` is not usable on this GTK build: there is no media-file backend
  and constructing one aborts the process. Use the shared animated player and the
  playbin3 pipeline.
- Decoded stills are held in a per-app cache and dropped on unmount. A dropped
  texture is not reclaimed without an explicit collection.
- `open` loads exactly one file. A sibling ring comes only from `ring`, and the
  next and previous commands fall back to the transport queue when the viewer holds
  no ring.
- Every decoded image enters the window through the shared decode path, not
  `Gdk.Texture.download()`, which returns without throwing and yields an empty
  surface.
