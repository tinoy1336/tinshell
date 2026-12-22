// Snapshots a mapped GTK window through Gsk.CairoRenderer into a raw
// premultiplied BGRA buffer. The capture pipeline converts the buffer to PNG
// with Cairo so the reference uses Cairo's PNG convention.

import Gdk from "gi://Gdk?version=4.0"
import GLib from "gi://GLib"
import Gio from "gi://Gio"
import Gsk from "gi://Gsk?version=4.0"
import Gtk from "gi://Gtk?version=4.0"

function env(name: string): string {
  const value = GLib.getenv(name)
  if (!value) throw new Error(`missing environment variable ${name}`)
  return value
}

export function prepareHeadlessWindow(win: any): void {
  // Layer-shell windows have no compositor titlebar; broadway maps the Astal
  // window as a CSD window unless the decoration is removed.
  win.set_titlebar(null)
  win.set_decorated(false)
}

function snapshotOnce(win: any, attempt: number): boolean {
  const rawOutPath = env("TINSHELL_HARNESS_RAW_OUT")
  const metaOutPath = env("TINSHELL_HARNESS_META_OUT")
  const outScale = Number(GLib.getenv("TINSHELL_HARNESS_SCALE") ?? "2")
  const target = GLib.getenv("TINSHELL_HARNESS_TARGET") === "window" ? win : (win.get_child?.() ?? win)
  const width = target.get_width()
  const height = target.get_height()
  if (width < 1 || height < 1) {
    throw new Error(`window has no size: ${width}x${height}`)
  }
  const display = Gdk.Display.get_default()
  if (!display) throw new Error("no Gdk display")
  const paintable = new Gtk.WidgetPaintable({ widget: target })
  const snap = new Gtk.Snapshot()
  if (outScale !== 1) snap.scale(outScale, outScale)
  paintable.snapshot(snap, width, height)
  const node = snap.to_node()
  if (!node) {
    // Give the headless window a few frames to paint before accepting the
    // transparent frame an entrance t0 state produces.
    if (GLib.getenv("TINSHELL_HARNESS_ALLOW_EMPTY") !== "1" || attempt < 30) return false
    // A fully transparent widget paints no render node; record its zeroed
    // premultiplied BGRA frame at the scaled size.
    const texWidth = Math.round(width * outScale)
    const texHeight = Math.round(height * outScale)
    const stride = texWidth * 4
    const rawFile = Gio.File.new_for_path(rawOutPath)
    rawFile.replace_contents(
      new Uint8Array(stride * texHeight),
      null,
      false,
      Gio.FileCreateFlags.REPLACE_DESTINATION,
      null,
    )
    GLib.file_set_contents(metaOutPath, JSON.stringify({ width: texWidth, height: texHeight, stride }))
    print(`rendered empty ${rawOutPath} ${texWidth}x${texHeight} logical=${width}x${height}`)
    return true
  }
  const renderer = new Gsk.CairoRenderer()
  const realized = renderer.realize_for_display(display)
  if (!realized) throw new Error("renderer could not be realized")
  const texture = renderer.render_texture(node, null)
  if (!texture) throw new Error("renderer produced no texture")
  const texWidth = texture.get_width()
  const texHeight = texture.get_height()
  const downloader = Gdk.TextureDownloader.new(texture)
  downloader.set_format(Gdk.MemoryFormat.B8G8R8A8_PREMULTIPLIED)
  const [bytes, stride] = downloader.download_bytes()
  const rawFile = Gio.File.new_for_path(rawOutPath)
  rawFile.replace_contents(
    bytes.toArray(),
    null,
    false,
    Gio.FileCreateFlags.REPLACE_DESTINATION,
    null,
  )
  GLib.file_set_contents(
    metaOutPath,
    JSON.stringify({ width: texWidth, height: texHeight, stride }),
  )
  renderer.unrealize()
  print(`rendered ${rawOutPath} ${texWidth}x${texHeight} logical=${width}x${height} win=${win.get_width()}x${win.get_height()} scale=${win.get_scale_factor()}`)
  return true
}

// Gtk.WidgetPaintable returns an empty node until the broadway client has
// swapped a frame for the latest state. Retry on a timer rather than guessing
// a fixed delay.
export function snapshotWindow(win: any, onDone: (error: Error | null) => void, attempt = 0): void {
  try {
    if (snapshotOnce(win, attempt)) {
      onDone(null)
      return
    }
  } catch (error) {
    onDone(error as Error)
    return
  }
  if (attempt >= 60) {
    onDone(new Error("snapshot produced no render node after retries"))
    return
  }
  GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
    snapshotWindow(win, onDone, attempt + 1)
    return GLib.SOURCE_REMOVE
  })
}
