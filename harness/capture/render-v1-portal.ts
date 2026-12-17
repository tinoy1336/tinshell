// Renders the tinshell v1 portal file chooser states with the chooser window
// component under gtk4-broadwayd and Gsk.CairoRenderer. Listings come from the
// generated fixture directory in the isolated scratch tree.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import { cardAppCss } from "@common/card/app-css"
import { hexToRgba } from "@common/colour"
import { get as getConfig } from "@apps/portal/config"
import { createChooserWindow } from "@apps/portal/window"
import style from "@apps/portal/style.css"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

function env(name: string): string {
  const value = GLib.getenv(name)
  if (!value) throw new Error(`missing environment variable ${name}`)
  return value
}

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "portal-listing"
GLib.setenv("TINSHELL_HARNESS_TARGET", "window", true)
const fixtureDir = env("TINSHELL_HARNESS_PORTAL_DIR")
const emptyDir = env("TINSHELL_HARNESS_PORTAL_EMPTY")

function portalCss(): string {
  const appearance = getConfig("appearance") as {
    cardColour: string
    cardAlpha: number
    textColour: string
    accentColour: string
    selectionColour: string
    hoverColour: string
    fontSize: number
  }
  const listIconSize = Math.round(appearance.fontSize + 6)
  const listMetaSize = Math.max(appearance.fontSize - 3, 10)
  const cardSolid = hexToRgba(appearance.cardColour, 1)
  return cardAppCss({
    app: "portal",
    style,
    appearance,
    extra: ({ ink, text, icon, muted, dim }) => `
window.portal entry { color: ${ink}; background: transparent; border: 1px solid ${dim}; border-radius: 8px; padding: 4px 8px; }
window.portal entry selection { background: ${appearance.selectionColour}; }
window.portal .chooser-view row { background: transparent; border-radius: 8px; margin: 0 2px; }
window.portal .chooser-view row:hover { background: ${appearance.hoverColour}; }
window.portal .chooser-view row:selected { background: ${appearance.selectionColour}; box-shadow: inset 3px 0 0 ${appearance.accentColour}; }
window.portal .chooser-view row:selected:hover { background: ${appearance.selectionColour}; }
window.portal .chooser-view row:focus { outline: none; }
window.portal .chooser-view row.chooser-picked,
window.portal .chooser-view cell.chooser-picked { background: ${appearance.selectionColour}; box-shadow: inset 3px 0 0 ${appearance.accentColour}; }
window.portal .chooser-view > header button > box > arrow { color: ${dim}; }
window.portal .chooser-view > header label { color: ${muted}; }
window.portal .chooser-icon { color: ${icon}; font-size: ${listIconSize}px; }
window.portal .chooser-name { color: ${appearance.textColour}; font-size: ${appearance.fontSize}px; }
window.portal .chooser-meta { color: ${text}; font-size: ${listMetaSize}px; }
window.portal .chooser-empty { color: ${muted}; font-size: 14px; }
window.portal .chooser-hidden { color: ${dim}; }
window.portal .chooser-places > row:hover { background: ${appearance.hoverColour}; }
window.portal .chooser-places > row:selected,
window.portal .chooser-places > row:selected:hover { background: ${appearance.selectionColour}; }
window.portal .chooser-places > row:focus { box-shadow: none; outline: none; }
window.portal .chooser-place-label { color: ${ink}; }
window.portal .chooser-place-icon { color: ${icon}; }
window.portal dropdown > button,
window.portal dropdown > button:hover,
window.portal dropdown > button:active,
window.portal dropdown > button:checked,
window.portal dropdown > button:focus {
  background-color: transparent;
  background-image: none;
  border-color: transparent;
  border-radius: 8px;
  padding: 2px 8px;
  box-shadow: none;
  outline: none;
  color: ${ink};
}
window.portal dropdown > button:hover { background-color: ${appearance.hoverColour}; }
window.portal dropdown > button:active { background-color: ${appearance.selectionColour}; }
window.portal dropdown > button > box > arrow { color: ${dim}; }
window.portal dropdown > button > box > stack,
window.portal dropdown row,
window.portal dropdown row:hover,
window.portal dropdown row:selected,
window.portal dropdown row:focus {
  background-color: transparent;
  background-image: none;
  box-shadow: none;
  outline: none;
}
window.portal dropdown > button { padding: 4px 8px; }
tooltip { background-color: ${cardSolid}; border-radius: 8px; box-shadow: none; }
tooltip label { color: ${ink}; }
window.portal popover > contents { background: ${cardSolid}; border-radius: 10px; box-shadow: none; }
window.portal popover list,
window.portal popover listview { background: transparent; padding: 4px 0; }
window.portal popover row {
  background: transparent;
  color: ${ink};
  border-radius: 6px;
  margin: 1px 3px;
  padding: 4px 6px;
}
window.portal popover row:hover { background: ${appearance.hoverColour}; }
window.portal popover row:selected { background: ${appearance.selectionColour}; }
window.portal popover row:focus { box-shadow: none; outline: none; }
`,
  })
}

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1portal",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const provider = new Gtk.CssProvider()
provider.load_from_string(portalCss())
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

let handle: any
if (scenario === "portal-listing") {
  handle = createChooserWindow("open", {
    title: "Open File",
    acceptLabel: "Open",
    currentFolder: fixtureDir,
    filters: [],
  })
} else if (scenario === "portal-empty") {
  handle = createChooserWindow("open", {
    title: "Open File",
    acceptLabel: "Open",
    currentFolder: emptyDir,
    filters: [],
  })
  // Navigate to an empty generated directory after listing settles is not
  // needed: the listing fixture folder is the pinned content.
} else if (scenario === "portal-error") {
  handle = createChooserWindow("open", {
    title: "Open File",
    acceptLabel: "Open",
    currentFolder: "/root",
    filters: [],
  })
} else if (scenario === "portal-save") {
  handle = createChooserWindow("save", {
    title: "Save File",
    acceptLabel: "Save",
    currentFolder: fixtureDir,
    currentName: "fixture-output.txt",
    filters: [["Text files", [[0, "*.txt"]]]],
  })
} else if (scenario === "portal-accept-enabled" || scenario === "portal-accept-disabled") {
  handle = createChooserWindow("open", {
    title: "Open File",
    acceptLabel: "Open",
    currentFolder: fixtureDir,
    currentFile: scenario === "portal-accept-enabled" ? GLib.build_filenamev([fixtureDir, "b-second.png"]) : undefined,
    filters: [["PNG images", [[0, "*.png"]]]],
  })
} else if (
  scenario === "portal-selected" ||
  scenario === "portal-path-edit" ||
  scenario === "portal-cancel-hover"
) {
  handle = createChooserWindow("open", {
    title: "Open File",
    acceptLabel: "Open",
    currentFolder: fixtureDir,
    filters: [],
  })
} else {
  throw new Error(`unknown portal scenario ${scenario}`)
}
prepareHeadlessWindow(handle.win)
handle.present()

// Awaiting inside the module lets gjs drain promise jobs between listing steps.
function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
      resolve()
      return GLib.SOURCE_REMOVE
    })
  })
}
for (let i = 0; i < 8; i++) await delay(100)

function findAll(widget: any, predicate: (w: any) => boolean, out: any[] = []): any[] {
  if (predicate(widget)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findAll(child, predicate, out)
    child = child.get_next_sibling()
  }
  return out
}

if (scenario === "portal-selected") {
  const view = findAll(handle.win, (w) => w instanceof Gtk.ColumnView)[0]
  const model = view?.get_model?.()
  if (model?.set_selected) model.set_selected(1)
  else if (model?.select_item) model.select_item(1, true)
  await delay(250)
} else if (scenario === "portal-path-edit") {
  const stacks = findAll(handle.win, (w) => w instanceof Gtk.Stack)
  const stack = stacks.find((s) => s.get_child_by_name("crumbs") && s.get_child_by_name("entry"))
  const entry = findAll(handle.win, (w) => w instanceof Gtk.Entry)[0]
  if (!stack || !entry) throw new Error("path bar widgets not found")
  entry.set_text(fixtureDir)
  stack.set_visible_child_name("entry")
  entry.grab_focus()
  entry.select_region(0, -1)
  await delay(250)
} else if (scenario === "portal-cancel-hover") {
  const cancel = findAll(
    handle.win,
    (w) => w instanceof Gtk.Button && w.has_css_class("card-action") && w.get_label?.() === "Cancel",
  )[0]
  if (!cancel) throw new Error("cancel button not found")
  cancel.set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  await delay(250)
}

await new Promise<void>((resolve, reject) => {
  snapshotWindow(handle.win, (error) => {
    if (error) {
      print(`FAILED ${String(error)}`)
      reject(error)
    } else {
      resolve()
    }
  })
})
