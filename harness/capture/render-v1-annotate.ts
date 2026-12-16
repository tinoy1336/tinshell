// Renders tinshell v1 annotate editor window states through gtk4-broadwayd and
// Gsk.CairoRenderer. The source image is a generated fixture copied into the
// isolated scratch directory.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import app from "ags/gtk4/app"
import { annotateCss, mountAnnotate } from "@apps/annotate/mount"
import { getEditor, openEditor } from "@apps/annotate/window"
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

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "annotate-empty"
const fixture = env("TINSHELL_HARNESS_ANNOTATE_IMAGE")

const dataHome = GLib.get_user_data_dir()
const sourceDir = GLib.build_filenamev([dataHome, "fixtures", "annotate"])
GLib.mkdir_with_parents(sourceDir, 0o755)
const sourceImage = GLib.build_filenamev([sourceDir, "sample.png"])
const [copyOk, copyBytes] = GLib.file_get_contents(fixture)
if (!copyOk) throw new Error(`cannot read annotate fixture ${fixture}`)
GLib.file_set_contents(sourceImage, copyBytes as any)

try {
  app.register(null)
} catch (e) {
  print(`app register: ${e}`)
}
Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const provider = new Gtk.CssProvider()
provider.load_from_string(annotateCss)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)
mountAnnotate()

const toolTips: Record<string, string> = {
  "annotate-tool-freehand": "pen",
  "annotate-tool-highlight": "highlighter",
  "annotate-tool-arrow": "arrow",
  "annotate-tool-rect": "rectangle",
  "annotate-tool-ellipse": "ellipse",
  "annotate-tool-text": "text (click to place)",
}

let imagePath: string | null = sourceImage
if (scenario === "annotate-empty" || scenario === "annotate-undo-disabled") imagePath = null

const handle = openEditor(imagePath)
if (!handle) throw new Error(`editor refused ${imagePath}`)
const win = handle.win
prepareHeadlessWindow(win)

for (let i = 0; i < 40; i++) {
  await delay(100)
  if (win.get_mapped() && win.get_width() > 0) break
}
await delay(500)

function findAll(widget: any, predicate: (w: any) => boolean, out: any[] = []): any[] {
  if (predicate(widget)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findAll(child, predicate, out)
    child = child.get_next_sibling()
  }
  return out
}

function buttonByTip(win: any, tip: string): any | null {
  return (
    findAll(win, (w) => w instanceof Gtk.Button).find((b) => b.get_tooltip_text?.() === tip) ??
    null
  )
}

function canvasArea(win: any): any | null {
  return findAll(win, (w) => w instanceof Gtk.DrawingArea && w.has_css_class("annotate-canvas"))[0] ?? null
}

function clickAt(canvas: any, x: number, y: number): void {
  const model = canvas.observe_controllers?.()
  if (!model) throw new Error("canvas has no controller model")
  const controllers: any[] = []
  for (let i = 0; i < model.get_n_items(); i++) controllers.push(model.get_item(i))
  const click = controllers.find((c) => c instanceof Gtk.GestureClick)
  if (!click) throw new Error("no click gesture on canvas")
  click.emit("released", 1, x, y)
}

function drawStroke(canvas: any, points: [number, number][]): void {
  const model = canvas.observe_controllers?.()
  if (!model) throw new Error("canvas has no controller model")
  const controllers: any[] = []
  for (let i = 0; i < model.get_n_items(); i++) controllers.push(model.get_item(i))
  const drag = controllers.find((c) => c instanceof Gtk.GestureDrag)
  if (!drag) throw new Error("no drag gesture on canvas")
  const [start, ...rest] = points
  drag.emit("drag-begin", start[0], start[1])
  for (const [x, y] of rest) drag.emit("drag-update", x - start[0], y - start[1])
  drag.emit("drag-end", 0, 0)
}

if (scenario in toolTips) {
  const button = buttonByTip(win, toolTips[scenario])
  if (!button) throw new Error(`tool button not found for ${scenario}`)
  button.emit("clicked")
  const canvas = canvasArea(win)
  if (canvas && scenario === "annotate-tool-text") {
    clickAt(canvas, 220, 150)
    await delay(150)
    const entry = findAll(win, (w) => w instanceof Gtk.Entry)[0]
    if (entry) {
      entry.set_text("fixture")
      entry.emit("activate")
    }
    await delay(150)
  } else if (canvas) {
    drawStroke(canvas, [
      [140, 110],
      [190, 140],
      [240, 170],
      [300, 190],
    ])
  }
} else if (scenario === "annotate-redo-enabled") {
  const canvas = canvasArea(win)
  if (canvas) {
    drawStroke(canvas, [
      [140, 110],
      [190, 140],
      [240, 170],
    ])
  }
  const undo = buttonByTip(win, "undo (Ctrl+Z)")
  if (!undo) throw new Error("undo button not found")
  undo.emit("clicked")
} else if (scenario === "annotate-saved") {
  const canvas = canvasArea(win)
  if (canvas) {
    drawStroke(canvas, [
      [140, 110],
      [190, 140],
      [240, 170],
      [300, 190],
    ])
  }
  await delay(100)
  const save = buttonByTip(win, "save (Ctrl+S)")
  if (!save) throw new Error("save button not found")
  save.emit("clicked")
} else if (scenario === "annotate-colour-picker") {
  const well = buttonByTip(win, "colour")
  if (!well) throw new Error("colour well not found")
  well.emit("clicked")
} else if (scenario === "annotate-line-width") {
  const width = buttonByTip(win, "stroke width")
  if (!width) throw new Error("width button not found")
  width.emit("clicked")
} else if (scenario === "annotate-row-hover") {
  const save = buttonByTip(win, "save (Ctrl+S)")
  if (!save) throw new Error("save button not found")
  save.set_state_flags(Gtk.StateFlags.PRELIGHT, false)
} else if (scenario === "annotate-empty" || scenario === "annotate-undo-disabled") {
  // Empty editor states are already built.
} else {
  throw new Error(`unknown annotate scenario ${scenario}`)
}

await delay(400)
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
