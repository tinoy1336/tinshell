// Renders the tinshell v1 on-screen keyboard layouts with the Main component
// under gtk4-broadwayd and Gsk.CairoRenderer. The Hyprland monitor read is
// answered by the pinned hyprctl fixture stub in the capture environment.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import { createRoot } from "ags"
import theme from "@common/shell/theme.css"
import Main from "@apps/keyboard/Main"
import { buildDynamicCss } from "@apps/keyboard/style"
import style from "@apps/keyboard/style.css"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "keyboard-standard"
const layout = scenario.includes("thumbs") ? "thumbs" : "standard"

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1keyboard",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const staticProvider = new Gtk.CssProvider()
staticProvider.load_from_string(`${theme}\n${style}`)
Gtk.StyleContext.add_provider_for_display(
  display,
  staticProvider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)
const dynamicProvider = new Gtk.CssProvider()
dynamicProvider.load_from_string(buildDynamicCss())
Gtk.StyleContext.add_provider_for_display(
  display,
  dynamicProvider,
  Gtk.STYLE_PROVIDER_PRIORITY_USER,
)

let win: any
createRoot(() => {
  win = Main()
})
prepareHeadlessWindow(win)
try {
  app.add_window(win)
} catch (e) {
  print(`add_window: ${e}`)
}
win.setLayout(layout)
// The production window anchors left and right across the monitor; broadway
// maps a plain toplevel, so pin the anchored width explicitly.
win.set_size_request(1440, -1)
win.show()

const loop = GLib.MainLoop.new(null, false)
let done = false
const settleMs = Number(GLib.getenv("TINSHELL_HARNESS_SETTLE_MS") ?? "600")
GLib.timeout_add(GLib.PRIORITY_DEFAULT, settleMs, () => {
  win.queue_draw()
  snapshotWindow(win, (error) => {
    if (error) print(`FAILED ${String(error)}`)
    else done = true
    loop.quit()
  })
  return GLib.SOURCE_REMOVE
})
loop.run()
if (!done) throw new Error("snapshot failed")
