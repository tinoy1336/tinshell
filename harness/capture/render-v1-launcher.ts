// Renders the reference launcher states with the Launcher component under
// gtk4-broadwayd and Gsk.CairoRenderer. Application rows come from the
// generated fixture desktop entries in the isolated XDG data directory. Bang
// preview states replace the Soup session with a fixed payload.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import Soup from "gi://Soup"
import { createRoot } from "ags"
import theme from "@common/shell/theme.css"
import Launcher, { launcherControl } from "@apps/launcher/Launcher"
import { buildLauncherEmojiCss } from "@apps/launcher/emoji-style"
import { reload as appsReload } from "@apps/launcher/sources/apps"
import { recordGlyph } from "@common/emoji/recency"
import style from "@apps/launcher/style.css"
import { createFrameDriver } from "./frame-driver.ts"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "launcher-empty"
const FIXED_MS = 1767268800000
const FIXED_MONO_US = 1_000_000_000
Date.now = () => FIXED_MS

const WIKI_TINSHELL_RESPONSE = JSON.stringify({
  batchcomplete: "",
  query: {
    pages: {
      "1": {
        pageid: 1,
        ns: 0,
        title: "Tinshell",
        index: 1,
        extract: "Tinshell is a fixture desktop shell used for deterministic harness captures.",
      },
    },
  },
})

function installSoupStub(pending: boolean): void {
  class FakeMessage {
    url: string
    request_headers = { append: (_name: string, _value: string) => {} }
    constructor(url: string) {
      this.url = url
    }
    get_status(): number {
      return 200
    }
  }
  class FakeSession {
    user_agent = ""
    timeout = 0
    bytes: any = null
    send_and_read_async(
      msg: any,
      _priority: number,
      _cancellable: any,
      callback: (session: FakeSession, result: any) => void,
    ): void {
      if (pending) return
      const payload = String(msg?.url ?? "").includes("en.wikipedia.org/w/api.php")
        ? WIKI_TINSHELL_RESPONSE
        : '{"batchcomplete":""}'
      this.bytes = GLib.Bytes.new(payload)
      GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
        callback(this, null)
        return GLib.SOURCE_REMOVE
      })
    }
    send_and_read_finish(_result: any): any {
      return this.bytes
    }
  }
  ;(Soup as any).Session = FakeSession
  ;(Soup as any).Message = {
    new: (_method: string, url: string) => new FakeMessage(url),
  }
}

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1launcher",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const provider = new Gtk.CssProvider()
provider.load_from_string(`${theme}\n${style}\n${buildLauncherEmojiCss()}`)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

if (scenario === "launcher-bang-search" || scenario === "launcher-bang-preview") {
  installSoupStub(scenario === "launcher-bang-search")
}
const bangSearchFrameDriver =
  scenario === "launcher-bang-search" ? createFrameDriver(FIXED_MONO_US) : null

let win: any
createRoot(() => {
  win = Launcher()
})
prepareHeadlessWindow(win)
try {
  app.add_window(win)
} catch (e) {
  print(`add_window: ${e}`)
}
const control = launcherControl()
if (!control) throw new Error("launcher control was not created")

function writeExtraApps(count: number): void {
  if (count === 0) return
  const dir = GLib.build_filenamev([GLib.get_user_data_dir(), "applications"])
  GLib.mkdir_with_parents(dir, 0o755)
  for (let i = 1; i <= count; i++) {
    const n = String(i).padStart(2, "0")
    const body = [
      "[Desktop Entry]",
      "Type=Application",
      `Name=Harness Term ${n}`,
      "GenericName=Terminal",
      `Comment=Fixture term application ${n}`,
      "Exec=/usr/bin/true",
      "Icon=utilities-terminal",
      "Terminal=true",
      "Categories=System;TerminalEmulator;",
      `Keywords=term;fixture${n};`,
      "",
    ].join("\n")
    GLib.file_set_contents(GLib.build_filenamev([dir, `harness-term-${n}.desktop`]), body)
  }
}

const extraApps =
  scenario === "launcher-scroll-results"
    ? 11
    : scenario === "launcher-keyboard-navigation" || scenario === "launcher-row-hover"
      ? 2
      : 0
writeExtraApps(extraApps)
appsReload()

function findEntries(widget: any, out: any[] = []): any[] {
  if (widget instanceof Gtk.Entry) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findEntries(child, out)
    child = child.get_next_sibling()
  }
  return out
}

let query: string | null = ""
control.show()
if (scenario === "launcher-empty") query = ""
else if (scenario === "launcher-results-apps" || scenario === "launcher-querying") query = "term"
else if (scenario === "launcher-keyboard-navigation" || scenario === "launcher-scroll-results") {
  query = "term"
} else if (scenario === "launcher-row-hover") query = "term"
else if (scenario === "launcher-results-empty") query = "zzzzzz"
else if (scenario === "launcher-units") query = "10 km in mi"
else if (scenario === "launcher-url") query = "https://example.invalid/"
else if (scenario === "launcher-calculator") query = "12*(3+4)"
else if (scenario === "launcher-emoji-grid") {
  query = ":face"
} else if (scenario === "launcher-emoji-recents") {
  query = null
  recordGlyph("🐱", 50)
  recordGlyph("🚀", 50)
  control.emoji()
} else if (scenario === "launcher-bang-search" || scenario === "launcher-bang-preview") {
  query = "!w tinshell"
} else {
  throw new Error(`unknown launcher scenario ${scenario}`)
}
if (query !== null) {
  const entry = findEntries(win)[0]
  if (entry) entry.set_text(query)
}

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
      resolve()
      return GLib.SOURCE_REMOVE
    })
  })
}

const settleMs = Number(
  GLib.getenv("TINSHELL_HARNESS_SETTLE_MS") ?? (scenario === "launcher-calculator" ? "1500" : "700"),
)
function findAll(widget: any, predicate: (w: any) => boolean, out: any[] = []): any[] {
  if (predicate(widget)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findAll(child, predicate, out)
    child = child.get_next_sibling()
  }
  return out
}

function keyControllers(widget: any): any[] {
  const model = widget.observe_controllers?.()
  if (!model) return []
  const out: any[] = []
  for (let i = 0; i < model.get_n_items(); i++) {
    const c = model.get_item(i)
    if (c instanceof Gtk.EventControllerKey) out.push(c)
  }
  return out
}

await delay(settleMs)

if (scenario === "launcher-bang-search" && bangSearchFrameDriver) {
  // Settle the card height and pin the busy spinner at one full turn.
  bangSearchFrameDriver.pump(FIXED_MONO_US + 2_500_000)
  await delay(100)
} else if (scenario === "launcher-keyboard-navigation") {
  const entry = findEntries(win)[0]
  const key = entry ? keyControllers(entry)[0] : null
  if (!key) throw new Error("launcher entry has no key controller")
  for (let i = 0; i < 2; i++) key.emit("key-pressed", Gdk.KEY_Down, 0, 0)
  await delay(200)
} else if (scenario === "launcher-row-hover") {
  const rows = findAll(win, (w) => w.has_css_class?.("match"))
  if (rows.length < 2) throw new Error("launcher has fewer than two result rows")
  rows[1].set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  await delay(100)
} else if (scenario === "launcher-scroll-results") {
  const scroller = findAll(win, (w) => w instanceof Gtk.ScrolledWindow).find((s) => {
    const adj = s.get_vadjustment?.()
    return adj && adj.get_upper() > adj.get_page_size()
  })
  const adj = scroller?.get_vadjustment?.()
  if (!adj) throw new Error("launcher result scroller has no scrollable adjustment")
  adj.set_value(240)
  await delay(150)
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
