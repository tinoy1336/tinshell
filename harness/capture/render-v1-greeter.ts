// Renders tinshell v1 greeter login and lock card states through
// gtk4-broadwayd and Gsk.CairoRenderer. The greeter config directory and the
// session list are generated fixtures mounted in a private namespace.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import theme from "@common/shell/theme.css"
import LoginCard from "@apps/greeter/login/card"
import { loadSessions } from "@apps/greeter/login/sessions"
import { makeEscapeController } from "@apps/greeter/login/window"
import greeterStyle from "@apps/greeter/style.css"
import { greeterThemeCss } from "@apps/greeter/theme"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "greeter-login-empty"

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1greeter",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const provider = new Gtk.CssProvider()
provider.load_from_string(`${theme}\n${greeterStyle}\n${greeterThemeCss()}`)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

const lockMode = scenario.startsWith("greeter-lock-")
const sessions = loadSessions()
const { widget, handle } = LoginCard(
  (_user: string, _pass: string, _session: any) => {},
  sessions,
  { lock: lockMode },
)

const win = new Gtk.Window({ title: "greeter" })
win.add_css_class(lockMode ? "greeter-lock" : "greeter")
win.set_default_size(1440, 900)
win.set_size_request(1440, 900)
win.set_child(widget)
win.add_controller(makeEscapeController(handle))
prepareHeadlessWindow(win)
app.add_window(win)
win.present()

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
      resolve()
      return GLib.SOURCE_REMOVE
    })
  })
}

for (let i = 0; i < 40; i++) {
  await delay(100)
  if (win.get_mapped() && win.get_width() > 0) break
}
await delay(400)

function setEntryText(entry: any, text: string): void {
  entry.set_text(text)
  entry.select_region(0, 0)
  entry.set_position(-1)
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

const entries = findAll(win, (w) => w instanceof Gtk.Entry)
const userEntry = entries.find((e) => e.get_placeholder_text?.() === "Username") ?? null
const passEntry = entries.find((e) => e.get_placeholder_text?.() === "Password") ?? null

switch (scenario) {
  case "greeter-login-empty":
  case "greeter-lock-prompt":
    break
  case "greeter-login-typing":
    if (userEntry) {
      setEntryText(userEntry, "fixture-user")
      userEntry.grab_focus()
      userEntry.select_region(0, 0)
    }
    break
  case "greeter-login-error":
    if (userEntry) setEntryText(userEntry, "fixture-user")
    if (passEntry) setEntryText(passEntry, "fixture-password")
    handle.authFailed("Authentication failed")
    if (passEntry) passEntry.select_region(0, 0)
    break
  case "greeter-lock-typing":
    if (passEntry) {
      setEntryText(passEntry, "fixture-password")
      passEntry.grab_focus()
      passEntry.select_region(0, 0)
    }
    break
  case "greeter-lock-error":
    if (passEntry) setEntryText(passEntry, "fixture-password")
    handle.authFailed("Wrong password")
    if (passEntry) passEntry.select_region(0, 0)
    break
  default:
    throw new Error(`unknown greeter scenario ${scenario}`)
}

const fixedTime = GLib.DateTime.new_local(2026, 1, 1, 12, 0, 0)
const timeText = fixedTime.format("%H:%M") ?? ""
const dateText = fixedTime.format("%a, %b %-e") ?? ""
const clockTime = findAll(win, (w) => w instanceof Gtk.Label && w.has_css_class("greeter-clock-time"))[0]
const clockDate = findAll(win, (w) => w instanceof Gtk.Label && w.has_css_class("greeter-clock-date"))[0]
const freezeClock = (): boolean => {
  if (clockTime) clockTime.label = timeText
  if (clockDate) clockDate.label = dateText
  return GLib.SOURCE_CONTINUE
}
freezeClock()
const clockTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 20, freezeClock)

await delay(150)
win.queue_draw()
await new Promise<void>((resolve, reject) => {
  snapshotWindow(win, (error) => {
    GLib.source_remove(clockTimer)
    if (error) {
      print(`FAILED ${String(error)}`)
      reject(error)
    } else {
      resolve()
    }
  })
})
