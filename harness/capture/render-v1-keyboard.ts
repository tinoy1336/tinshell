// Renders the reference on-screen keyboard layouts with the Main component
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

function findAll(widget: any, predicate: (w: any) => boolean, out: any[] = []): any[] {
  if (predicate(widget)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findAll(child, predicate, out)
    child = child.get_next_sibling()
  }
  return out
}

function keyByLabel(label: string): any {
  const keycaps = findAll(win, (w) => w.has_css_class?.("keycap"))
  const found = keycaps.find((k) =>
    findAll(k, (w) => w instanceof Gtk.Label && w.get_text?.() === label).length > 0,
  )
  if (!found) throw new Error(`keyboard key not found: ${label}`)
  return found
}

function pressKey(key: any, release: boolean): void {
  const model = key.observe_controllers?.()
  if (!model) throw new Error("key has no controller model")
  let gesture: any = null
  for (let i = 0; i < model.get_n_items(); i++) {
    const controller = model.get_item(i)
    if (controller instanceof Gtk.GestureClick) gesture = controller
  }
  if (!gesture) throw new Error("key has no click gesture")
  gesture.emit("pressed", 1, 10, 10)
  if (release) gesture.emit("released", 1, 10, 10)
}

const settleMs = Number(GLib.getenv("TINSHELL_HARNESS_SETTLE_MS") ?? "600")
const isActionScenario =
  scenario === "keyboard-standard-shift" ||
  scenario === "keyboard-standard-caps" ||
  scenario === "keyboard-thumbs-shift" ||
  scenario === "keyboard-hover" ||
  scenario === "keyboard-pressed"
function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
      resolve()
      return GLib.SOURCE_REMOVE
    })
  })
}
function snapshotWindowAsync(): Promise<void> {
  return new Promise((resolve, reject) => {
    snapshotWindow(win, (error) => {
      if (error) {
        print(`FAILED ${String(error)}`)
        reject(error)
      } else resolve()
    })
  })
}
if (isActionScenario) {
  await delay(300)
  if (scenario === "keyboard-standard-shift" || scenario === "keyboard-thumbs-shift") {
    pressKey(keyByLabel("⇧"), true)
  } else if (scenario === "keyboard-standard-caps") {
    pressKey(keyByLabel("⇪"), true)
  } else if (scenario === "keyboard-hover") {
    keyByLabel("a").set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  } else if (scenario === "keyboard-pressed") {
    pressKey(keyByLabel("a"), false)
  }
  await delay(300)
  win.queue_draw()
  await delay(100)
  await snapshotWindowAsync()
} else {
  const loop = GLib.MainLoop.new(null, false)
  let done = false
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
}
