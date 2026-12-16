// Renders tinshell v1 note window states through gtk4-broadwayd and
// Gsk.CairoRenderer. Note text and size are pinned fixtures written into the
// isolated XDG directories by the capture runner.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import app from "ags/gtk4/app"
import { notesCss } from "@apps/notes/mount"
import { set as setConfig } from "@apps/notes/config"
import { createNote } from "@apps/notes/Note"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "notes-editing"

try {
  app.register(null)
} catch (e) {
  print(`app register: ${e}`)
}
Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const provider = new Gtk.CssProvider()
provider.load_from_string(notesCss)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

const LONG_TEXT = Array.from({ length: 40 }, (_, i) => {
  const line = String(i + 1).padStart(2, "0")
  return `line ${line} fixture note text`
}).join("\n")

let contents = ""
let width = 250
let height = 250
let scrollY = 0
switch (scenario) {
  case "notes-empty":
    contents = ""
    break
  case "notes-editing":
  case "notes-window-small":
    contents = "fixture note"
    break
  case "notes-window-large":
    contents = "fixture note"
    width = 520
    height = 420
    break
  case "notes-scroll":
    contents = LONG_TEXT
    scrollY = 240
    break
  default:
    throw new Error(`unknown notes scenario ${scenario}`)
}

if (width !== 250 || height !== 250) {
  setConfig("window.width", width)
  setConfig("window.height", height)
}
// Refresh the dynamic sheet after a size change has no visual effect; the
// sheet reads only appearance and padding.
const note = createNote("fixture-note.md", contents, undefined, { grabFocus: true })
prepareHeadlessWindow(note.win)
note.win.present()
note.reveal()

function findScrolled(widget: any, out: any[] = []): any[] {
  if (widget instanceof Gtk.ScrolledWindow) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findScrolled(child, out)
    child = child.get_next_sibling()
  }
  return out
}

const loop = GLib.MainLoop.new(null, false)
let done = false
let tries = 0
GLib.timeout_add(GLib.PRIORITY_DEFAULT, 200, () => {
  tries += 1
  if (!note.win.get_mapped() || note.win.get_width() < 1) {
    if (tries > 30) {
      print("FAILED window did not map")
      loop.quit()
    }
    return GLib.SOURCE_CONTINUE
  }
  if (scrollY > 0) {
    const scrollers = findScrolled(note.win)
    const adj = scrollers[0]?.get_vadjustment?.()
    if (adj) adj.set_value(scrollY)
  }
  note.win.queue_draw()
  const settleMs = Number(GLib.getenv("TINSHELL_HARNESS_SETTLE_MS") ?? "350")
  GLib.timeout_add(GLib.PRIORITY_DEFAULT, settleMs, () => {
    snapshotWindow(note.win, (error) => {
      if (error) print(`FAILED ${String(error)}`)
      else done = true
      loop.quit()
    })
    return GLib.SOURCE_REMOVE
  })
  return GLib.SOURCE_REMOVE
})
loop.run()
if (!done) throw new Error("snapshot failed")
