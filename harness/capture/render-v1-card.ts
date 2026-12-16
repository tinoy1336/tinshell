// Captures the tinshell v1 files card header and action bar through GTK's
// widget snapshot. The widget builders and CSS emitters come from the tinshell
// v1 tree unchanged.
//
// TINSHELL_HARNESS_RENDERER=cairo runs under gtk4-broadwayd with Gsk.CairoRenderer.
// TINSHELL_HARNESS_RENDERER=gl runs under a Wayland display with Gsk.GLRenderer.

import Gtk from "gi://Gtk?version=4.0"
import Gdk from "gi://Gdk?version=4.0"
import Gsk from "gi://Gsk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import { cardAppCss } from "@common/card/app-css"
import { createCardHeader, GLYPH, headerButton } from "@common/card/header"
import filesStyle from "@apps/files/style.css"

function env(name: string): string {
  const value = GLib.getenv(name)
  if (!value) throw new Error(`missing environment variable ${name}`)
  return value
}

const configPath = env("TINSHELL_HARNESS_CONFIG")
const outPath = GLib.getenv("TINSHELL_HARNESS_OUT")
const rawOutPath = GLib.getenv("TINSHELL_HARNESS_RAW_OUT")
const metaOutPath = GLib.getenv("TINSHELL_HARNESS_META_OUT")
if (!outPath && !rawOutPath) throw new Error("set TINSHELL_HARNESS_OUT or TINSHELL_HARNESS_RAW_OUT")
const rendererMode = env("TINSHELL_HARNESS_RENDERER")
if (rendererMode !== "cairo" && rendererMode !== "gl") {
  throw new Error(`unknown renderer ${rendererMode}`)
}
const outScale = Number(GLib.getenv("TINSHELL_HARNESS_SCALE") ?? "1")
const decorated = GLib.getenv("TINSHELL_HARNESS_DECORATED") !== "0"

const [ok, bytes] = GLib.file_get_contents(configPath)
if (!ok) throw new Error(`cannot read config fixture ${configPath}`)
const config = JSON.parse(new TextDecoder().decode(bytes))

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1card",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)

const provider = new Gtk.CssProvider()
provider.load_from_string(
  cardAppCss({
    app: "files",
    style: filesStyle,
    appearance: config.appearance,
  }),
)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

const title = new Gtk.Label({ label: "harness", hexpand: true, xalign: 0 })
title.add_css_class("card-path")
const header = createCardHeader({
  leading: [
    headerButton(GLYPH.back, "back"),
    headerButton(GLYPH.fwd, "forward"),
  ],
  title,
  trailing: [
    headerButton(GLYPH.reload, "reload"),
    headerButton(GLYPH.eye, "preview"),
  ],
})
const statusLabel = new Gtk.Label({ label: "3 items", hexpand: true, xalign: 0 })
statusLabel.add_css_class("card-status")
const statusbar = new Gtk.Box({ orientation: Gtk.Orientation.HORIZONTAL, spacing: 0 })
statusbar.add_css_class("card-statusbar")
statusbar.append(statusLabel)
const cancel = new Gtk.Button({ label: "Cancel" })
cancel.add_css_class("card-action")
const open = new Gtk.Button({ label: "Open" })
open.add_css_class("card-primary")
const actionbar = new Gtk.Box({ orientation: Gtk.Orientation.HORIZONTAL, spacing: 8 })
actionbar.add_css_class("card-actionbar")
actionbar.set_halign(Gtk.Align.END)
actionbar.append(cancel)
actionbar.append(open)

const root = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 0, hexpand: true, vexpand: true })
root.append(header)
root.append(statusbar)
root.append(actionbar)

const win = new Gtk.Window({ title: "harness" })
win.set_titlebar(null)
win.add_css_class("files")
win.set_child(root)
win.set_default_size(320, 165)
win.set_size_request(320, 165)
win.set_decorated(decorated)
app.add_window(win)
win.present()

const loop = GLib.MainLoop.new(null, false)
let attempts = 0
let done = false

function snapshot(renderer: any): void {
  const width = win.get_width()
  const height = win.get_height()
  const paintable = new Gtk.WidgetPaintable({ widget: win })
  const snap = new Gtk.Snapshot()
  if (outScale !== 1) snap.scale(outScale, outScale)
  paintable.snapshot(snap, width, height)
  const node = snap.to_node()
  if (!node) throw new Error("snapshot produced no render node")
  const realized = renderer.realize_for_display(display)
  if (!realized) throw new Error("renderer could not be realized")
  const texture = renderer.render_texture(node, null)
  if (!texture) throw new Error("renderer produced no texture")
  const texWidth = texture.get_width()
  const texHeight = texture.get_height()
  if (rawOutPath) {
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
    if (!metaOutPath) throw new Error("TINSHELL_HARNESS_META_OUT is required with raw output")
    GLib.file_set_contents(
      metaOutPath,
      JSON.stringify({ width: texWidth, height: texHeight, stride }),
    )
  }
  if (outPath) texture.save_to_png(outPath)
  renderer.unrealize()
  print(
    `rendered ${outPath ?? rawOutPath} ${texWidth}x${texHeight} logical=${width}x${height} scale=${win.get_scale_factor()} renderer=${rendererMode}`,
  )
}

GLib.timeout_add(GLib.PRIORITY_DEFAULT, 120, () => {
  if (done) return GLib.SOURCE_REMOVE
  attempts += 1
  const mapped = win.get_mapped()
  const width = win.get_width()
  const height = win.get_height()
  if (!mapped || width < 1 || height < 1) {
    if (attempts >= 80) {
      print(`FAILED to map window mapped=${mapped} width=${width} height=${height}`)
      loop.quit()
    }
    return GLib.SOURCE_CONTINUE
  }
  try {
    const renderer =
      rendererMode === "gl" ? new Gsk.GLRenderer() : new Gsk.CairoRenderer()
    snapshot(renderer)
    done = true
  } catch (error) {
    print(`FAILED ${String(error)}`)
    done = true
    win.destroy()
    loop.quit()
    return GLib.SOURCE_REMOVE
  }
  const holdMs = Number(GLib.getenv("TINSHELL_HARNESS_HOLD_MS") ?? "0")
  if (holdMs > 0) {
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, holdMs, () => {
      win.destroy()
      loop.quit()
      return GLib.SOURCE_REMOVE
    })
    return GLib.SOURCE_REMOVE
  }
  win.destroy()
  loop.quit()
  return GLib.SOURCE_REMOVE
})
loop.run()
if (!done) throw new Error("snapshot failed")
