// Renders promptd dialog states with the tinshell v1 Prompt component under
// gtk4-broadwayd and Gsk.CairoRenderer. Polkit prompts use the same component
// because the v1 polkit agent asks promptd for its password dialog.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import { createRoot } from "ags"
import theme from "@common/shell/theme.css"
import Prompt, { promptControl } from "@apps/promptd/Prompt"
import style from "@apps/promptd/style.css"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "askpass-default"

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1promptd",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const provider = new Gtk.CssProvider()
provider.load_from_string(`${theme}\n${style}`)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

let win: any
createRoot(() => {
  win = Prompt()
})
const control = promptControl()
if (!control) throw new Error("promptd control was not created")
prepareHeadlessWindow(win)
try {
  app.add_window(win)
} catch (e) {
  print(`add_window: ${e}`)
}

function findEntries(widget: any, out: any[] = []): any[] {
  if (widget instanceof Gtk.Entry) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findEntries(child, out)
    child = child.get_next_sibling()
  }
  return out
}

function findClass(widget: any, cls: string, out: any[] = []): any[] {
  if (widget.has_css_class?.(cls)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findClass(child, cls, out)
    child = child.get_next_sibling()
  }
  return out
}

const FIXED_SECONDS = 1767268800 // 2026-01-01T12:00:00Z
const AUTH_TITLE = "Authentication required"
const AUTH_BODY = "A program wants to change system settings. Authenticate to continue."

switch (scenario) {
  case "askpass-default":
  case "askpass-button-hover":
  case "askpass-focus-input":
    void control.ask({ mode: "masked", title: "Password required", body: "Enter the password." })
    break
  case "askpass-typed":
    void control.ask({ mode: "masked", title: "Password required", body: "Enter the password." })
    break
  case "wrong-password":
    void control.ask({ mode: "masked", title: "Password required", body: "Wrong password" })
    break
  case "input-default":
  case "input-button-hover":
  case "input-focus-input":
    void control.ask({ mode: "text", title: "Input", body: "Enter a value." })
    break
  case "input-typed":
    void control.ask({ mode: "text", title: "Input", body: "Enter a value." })
    break
  case "approve-default":
  case "approve-typed":
  case "approve-button-hover":
  case "approve-focus-input":
    void control.approve({
      title: "Approve as root?",
      commands: [
        { command: "pacman -Syu", justification: "Update installed packages" },
        { command: "systemctl restart sshd" },
      ],
      justification: "Allow this request to run as root?",
      cacheValid: false,
    })
    break
  case "approve-cached":
    void control.approve({
      title: "Approve as root?",
      commands: [{ command: "pacman -Syu", justification: "Update installed packages" }],
      justification: "Allow this request to run as root?",
      cacheValid: true,
    })
    break
  case "confirm-default":
  case "confirm-button-hover":
    void control.askConfirm({
      title: "Confirm action",
      body: "Run the fixture action?",
      okLabel: "Run",
      cancelLabel: "Cancel",
    })
    break
  case "choice-default":
  case "choice-button-hover":
    void control.askChoice({
      title: "Choose an option",
      body: "Pick one fixture item.",
      options: ["First option", "Second option", "Third option"],
    })
    break
  case "form-default":
  case "form-typed":
  case "form-button-hover":
  case "form-focus-input":
    void control.askForm({
      title: "Edit values",
      body: "Fill in the fixture fields.",
      fields: [
        { key: "name", label: "Name" },
        { key: "secret", label: "Secret", masked: true },
        { key: "path", label: "Path" },
      ],
    })
    break
  case "choice-empty":
    void control.askChoice({
      title: "Choose an option",
      body: "No fixture items.",
      options: [],
    })
    break
  case "long-body-scroll":
    void control.approve({
      title: "Approve as root?",
      commands: Array.from({ length: 12 }, (_, i) => ({
        command: `fixture command ${String(i + 1).padStart(2, "0")}`,
        justification: i % 2 === 0 ? "Fixture justification line" : undefined,
      })),
      justification: "Allow this request to run as root?",
      cacheValid: false,
    })
    break
  case "polkit-approval-pending":
    void control.ask({ mode: "masked", title: AUTH_TITLE, body: AUTH_BODY })
    break
  case "polkit-password-masked":
    void control.ask({ mode: "masked", title: AUTH_TITLE, body: AUTH_BODY })
    break
  case "polkit-approval-error":
    void control.ask({ mode: "masked", title: AUTH_TITLE, body: AUTH_BODY })
    break
  default:
    throw new Error(`unknown promptd scenario ${scenario}`)
}

const loop = GLib.MainLoop.new(null, false)
let done = false
GLib.timeout_add(GLib.PRIORITY_DEFAULT, 200, () => {
  try {
    win.visible = true
    const entries = findEntries(win)
    const primary = entries[0]
    if (scenario === "askpass-typed" || scenario === "polkit-password-masked") {
      primary?.set_text("fixture-password")
    } else if (scenario === "wrong-password") {
      primary?.set_text("wrong-password")
      primary?.add_css_class("prompt-entry-error")
    } else if (scenario === "input-typed") {
      primary?.set_text("fixture value")
    } else if (scenario === "approve-default") {
      primary?.set_text("fixture-password")
    } else if (scenario === "approve-typed") {
      primary?.set_text("fixture value")
      primary?.grab_focus()
    } else if (scenario === "form-default") {
      entries[0]?.set_text("fixture note")
      entries[1]?.set_text("fixture secret")
      entries[2]?.set_text("/tmp/fixture/note.txt")
    } else if (scenario === "form-typed") {
      entries[0]?.set_text("fixture value")
      entries[0]?.grab_focus()
    } else if (scenario === "long-body-scroll") {
      GLib.timeout_add(GLib.PRIORITY_DEFAULT, 80, () => {
        const scroller = findClass(win, "prompt-commands-scroll")[0]
        const adj = scroller?.get_vadjustment?.()
        if (adj) adj.set_value(120)
        win.queue_draw()
        return GLib.SOURCE_REMOVE
      })
    } else if (scenario === "polkit-approval-error") {
      primary?.set_text("wrong-password")
      primary?.add_css_class("prompt-entry-error")
      const notes = findClass(win, "prompt-note")
      if (notes[0]) {
        notes[0].label = "Authentication failed — try again"
        notes[0].add_css_class("warn")
        notes[0].visible = true
      }
    }
    void FIXED_SECONDS
    win.queue_draw()
    win.get_child()?.queue_draw()
    const settleMs = Number(
      GLib.getenv("TINSHELL_HARNESS_SETTLE_MS") ?? (scenario === "long-body-scroll" ? "300" : "150"),
    )
    if (scenario.endsWith("-button-hover")) {
      const actions = findClass(win, "prompt-action")
      const primary = actions[actions.length - 1]
      if (!primary) throw new Error("prompt action glyph not found")
      const model = primary.observe_controllers?.()
      let hovered = false
      for (let i = 0; i < (model?.get_n_items?.() ?? 0); i++) {
        const controller = model.get_item(i)
        if (controller instanceof Gtk.EventControllerMotion) {
          controller.emit("enter", 12, 12)
          hovered = true
          break
        }
      }
      if (!hovered) throw new Error("prompt action glyph has no motion controller")
    } else if (scenario.endsWith("-focus-input") && primary) {
      primary.grab_focus()
    }
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, settleMs, () => {
      snapshotWindow(win, (error) => {
        if (error) print(`FAILED ${String(error)}`)
        else done = true
        win.destroy()
        loop.quit()
      })
      return GLib.SOURCE_REMOVE
    })
    return GLib.SOURCE_REMOVE
  } catch (error) {
    print(`FAILED ${String(error)}`)
    done = true
    win.destroy()
    loop.quit()
    return GLib.SOURCE_REMOVE
  }
})
loop.run()
if (!done) throw new Error("snapshot failed")
