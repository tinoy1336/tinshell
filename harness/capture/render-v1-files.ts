// Renders reference files browser window states through gtk4-broadwayd and
// Gsk.CairoRenderer. Directory content, modification times and free space come
// from the fixed tmpfs fixture provided by the capture runner.

import Gdk from "gi://Gdk?version=4.0"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import app from "ags/gtk4/app"
import { filesCss, mountFiles } from "@apps/files/mount"
import { openPath, getBrowser } from "@apps/files/window"
import { setShowHidden } from "@apps/files/state"
import { setPreviewEnabled, setPreviewMode } from "@common/media/preview"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

function env(name: string): string {
  const value = GLib.getenv(name)
  if (!value) throw new Error(`missing environment variable ${name}`)
  return value
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
      resolve()
      return GLib.SOURCE_REMOVE
    })
  })
}

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "files-listing"
const listingDir = env("TINSHELL_HARNESS_FILES_DIR")
const emptyDir = env("TINSHELL_HARNESS_FILES_EMPTY")
const errorDir = env("TINSHELL_HARNESS_FILES_ERROR")

try {
  app.register(null)
} catch (e) {
  print(`app register: ${e}`)
}
Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const provider = new Gtk.CssProvider()
provider.load_from_string(filesCss)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)
mountFiles()

let target = listingDir
switch (scenario) {
  case "files-listing":
  case "files-row-selected":
  case "files-row-hover":
  case "files-path-edit":
  case "files-scrolled":
    target = listingDir
    break
  case "files-empty":
    target = emptyDir
    break
  case "files-error":
    target = errorDir
    break
  case "files-preview-side":
    setPreviewMode("pane")
    setPreviewEnabled(true)
    break
  case "files-preview-full":
    setPreviewMode("full")
    setPreviewEnabled(true)
    break
  case "files-hidden-shown":
    setShowHidden(true)
    break
  default:
    throw new Error(`unknown files scenario ${scenario}`)
}

openPath(target)
const browser = getBrowser()
if (!browser) throw new Error("browser window was not created")
const win = browser.frame.win
prepareHeadlessWindow(win)
win.present()

for (let i = 0; i < 40; i++) {
  await delay(100)
  if (win.get_mapped() && win.get_width() > 0) break
}
await delay(800)

function findAll(widget: any, predicate: (w: any) => boolean, out: any[] = []): any[] {
  if (predicate(widget)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findAll(child, predicate, out)
    child = child.get_next_sibling()
  }
  return out
}

async function warmSnapshot(): Promise<void> {
  win.queue_draw()
  await new Promise<void>((resolve, reject) => {
    snapshotWindow(win, (error) => {
      if (error) reject(error)
      else resolve()
    })
  })
}

await warmSnapshot()
await delay(150)
// Pin the breadcrumb scroller at its start; the v1 idle scroll races layout
// and can leave the bar part-way scrolled on short paths.
const pathScroller = findAll(
  win,
  (w) => w instanceof Gtk.ScrolledWindow && w.has_css_class("card-pathscroll"),
)[0]
const pathAdj = pathScroller?.get_hadjustment?.()
if (pathAdj) pathAdj.set_value(0)
await delay(1200)

if (scenario === "files-row-selected") {
  const view = findAll(win, (w) => w instanceof Gtk.ColumnView)[0]
  const model = view?.get_model?.()
  if (model) model.selected = 1
} else if (scenario === "files-scrolled") {
  const scroller = findAll(win, (w) => w instanceof Gtk.ScrolledWindow).find((s) =>
    s.has_css_class("files-scroll"),
  )
  const adj = scroller?.get_vadjustment?.()
  if (adj) adj.set_value(220)
} else if (scenario === "files-path-edit") {
  const stacks = findAll(win, (w) => w instanceof Gtk.Stack)
  const stack = stacks.find((s) => s.get_child_by_name("crumbs") && s.get_child_by_name("entry"))
  const entry = findAll(win, (w) => w instanceof Gtk.Entry)[0]
  if (!stack || !entry) throw new Error("path bar widgets not found")
  entry.set_text(browser.path)
  stack.set_visible_child_name("entry")
  entry.grab_focus()
  entry.select_region(0, -1)
}

await delay(500)
if (scenario === "files-row-hover") {
  const rows = findAll(win, (w) => w.get_css_name?.() === "row")
  const row = rows.find((r) =>
    findAll(r, (w) => w instanceof Gtk.Label && w.get_text?.() === "subdir").length > 0,
  )
  if (!row) throw new Error("first listing row not found")
  row.set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  await delay(100)
}
win.queue_draw()
await new Promise<void>((resolve, reject) => {
  snapshotWindow(win, (error) => {
    if (error) {
      print(`FAILED ${String(error)}`)
      reject(error)
    } else {
      resolve()
    }
  })
})
