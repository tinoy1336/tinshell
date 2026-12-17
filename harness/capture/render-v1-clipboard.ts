// Renders the clipboard picker states with the reference Picker component
// under gtk4-broadwayd and Gsk.CairoRenderer. History entries come from the
// generated fixture samples written into the isolated XDG data directory.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import { createRoot } from "ags"
import theme from "@common/shell/theme.css"
import Picker, { pickerControl } from "@apps/clipboard/Picker"
import { buildClipboardCss } from "@apps/clipboard/style"
import style from "@apps/clipboard/style.css"
import { imagePath, storageDir } from "@apps/clipboard/store"
import { ensureThumb } from "@apps/clipboard/thumbs"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

function env(name: string): string {
  const value = GLib.getenv(name)
  if (!value) throw new Error(`missing environment variable ${name}`)
  return value
}

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "clipboard-history"
const samplesPath = env("TINSHELL_HARNESS_CLIPBOARD_SAMPLES")
const fixtureImage = env("TINSHELL_HARNESS_FIXTURE_IMAGE")
const FIXED_MS = 1767268800000 // 2026-01-01T12:00:00Z
const RealDate = Date
;(globalThis as any).Date = class extends RealDate {
  constructor(...args: any[]) {
    if (args.length === 0) super(FIXED_MS)
    else super(...(args as [any]))
  }
  static now(): number {
    return FIXED_MS
  }
}

const [ok, bytes] = GLib.file_get_contents(samplesPath)
if (!ok) throw new Error(`cannot read clipboard samples ${samplesPath}`)
const samplesDoc = JSON.parse(new TextDecoder().decode(bytes))
const samples: any[] = samplesDoc.entries
const sampleById = (id: string): any => {
  const found = samples.find((s) => s.id === id)
  if (!found) throw new Error(`unknown clipboard sample ${id}`)
  return found
}

function writeFixture(entries: any[], pinned: string[]): void {
  const dir = storageDir()
  const imgDir = GLib.build_filenamev([dir, "img"])
  const thumbDir = GLib.build_filenamev([dir, "thumbs"])
  GLib.mkdir_with_parents(imgDir, 0o755)
  GLib.mkdir_with_parents(thumbDir, 0o755)
  const lines: string[] = []
  for (const sample of entries) {
    const ts = FIXED_MS - Number(sample.age_seconds ?? 0) * 1000
    const id = sample._id ?? sample.id
    if (sample.kind === "image") {
      const [imgOk, imgBytes] = GLib.file_get_contents(fixtureImage)
      if (!imgOk) throw new Error(`cannot read fixture image ${fixtureImage}`)
      GLib.file_set_contents(imagePath(id, "png"), imgBytes as any)
      ensureThumb(id, "png")
      lines.push(
        JSON.stringify({ id, ts, mime: "image", imagePath: `${id}.png`, imageExt: "png" }),
      )
    } else {
      lines.push(JSON.stringify({ id, ts, mime: "text", text: sample.text }))
    }
  }
  GLib.file_set_contents(GLib.build_filenamev([dir, "history.jsonl"]), `${lines.join("\n")}\n`)
  GLib.file_set_contents(
    GLib.build_filenamev([dir, "pinned.json"]),
    JSON.stringify(pinned),
  )
}

let scenarioEntries: any[] = []
let pinned: string[] = []
switch (scenario) {
  case "clipboard-empty":
    break
  case "clipboard-history":
    scenarioEntries = [sampleById("text-short"), sampleById("text-long"), sampleById("image")]
    break
  case "clipboard-pinned":
    scenarioEntries = [sampleById("text-short"), sampleById("text-long"), sampleById("image")]
    pinned = ["text-long"]
    break
  case "clipboard-image-entry":
    scenarioEntries = [sampleById("image")]
    break
  case "clipboard-search-query":
    scenarioEntries = [sampleById("text-short"), sampleById("text-long"), sampleById("image")]
    break
  case "clipboard-search-empty":
    scenarioEntries = [sampleById("text-short"), sampleById("text-long"), sampleById("image")]
    break
  case "clipboard-row-selected":
  case "clipboard-row-hover":
    scenarioEntries = [sampleById("text-short"), sampleById("text-long")]
    break
  case "clipboard-scrolled":
    scenarioEntries = Array.from({ length: 16 }, (_, i) => {
      const sample = sampleById(i % 2 === 0 ? "text-short" : "text-long")
      return { ...sample, _id: `${sample.id}-${i}`, age_seconds: Number(sample.age_seconds) + i * 60 }
    })
    break
  default:
    throw new Error(`unknown clipboard scenario ${scenario}`)
}
writeFixture(scenarioEntries, pinned)

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1clipboard",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const provider = new Gtk.CssProvider()
provider.load_from_string(`${theme}\n${style}\n${buildClipboardCss()}`)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

let win: any
createRoot(() => {
  win = Picker()
})
prepareHeadlessWindow(win)
try {
  app.add_window(win)
} catch (e) {
  print(`add_window: ${e}`)
}
const control = pickerControl()
if (!control) throw new Error("clipboard control was not created")

function findEntries(widget: any, out: any[] = []): any[] {
  if (widget instanceof Gtk.Entry) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findEntries(child, out)
    child = child.get_next_sibling()
  }
  return out
}

function findAll(widget: any, predicate: (w: any) => boolean, out: any[] = []): any[] {
  if (predicate(widget)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findAll(child, predicate, out)
    child = child.get_next_sibling()
  }
  return out
}

control.show()
if (scenario === "clipboard-search-query") {
  const entry = findEntries(win)[0]
  entry?.set_text("fixture")
} else if (scenario === "clipboard-search-empty") {
  const entry = findEntries(win)[0]
  entry?.set_text("no-match")
} else if (scenario === "clipboard-row-selected") {
  GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
    const entry = findEntries(win)[0]
    const model = entry?.observe_controllers?.()
    if (!model) throw new Error("clipboard entry has no controller model")
    for (let i = 0; i < model.get_n_items(); i++) {
      const controller = model.get_item(i)
      if (controller instanceof Gtk.EventControllerKey) {
        controller.emit("key-pressed", Gdk.KEY_Down, 0, 0)
        break
      }
    }
    win.queue_draw()
    return GLib.SOURCE_REMOVE
  })
} else if (scenario === "clipboard-scrolled") {
  GLib.timeout_add(GLib.PRIORITY_DEFAULT, 250, () => {
    const scroller = findAll(win, (w) => w instanceof Gtk.ScrolledWindow)[0]
    const adj = scroller?.get_vadjustment?.()
    if (!adj) throw new Error("clipboard scroller has no adjustment")
    adj.set_value(120)
    win.queue_draw()
    return GLib.SOURCE_REMOVE
  })
}

const loop = GLib.MainLoop.new(null, false)
let done = false
const settleMs = Number(GLib.getenv("TINSHELL_HARNESS_SETTLE_MS") ?? "400")
GLib.timeout_add(GLib.PRIORITY_DEFAULT, settleMs, () => {
  if (scenario === "clipboard-row-hover") {
    const row = findAll(win, (w) => w.has_css_class?.("row") && !w.has_css_class("empty"))[0]
    if (!row) throw new Error("clipboard row not found for hover")
    row.set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  }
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
