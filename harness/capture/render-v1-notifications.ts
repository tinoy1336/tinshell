// Renders notifications popup cards and the control centre with the tinshell
// v1 components under gtk4-broadwayd and Gsk.CairoRenderer.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import { createRoot } from "ags"
import { labelButtonRowCss } from "@common/css/card-chrome"
import theme from "@common/shell/theme.css"
import NotificationCard from "@apps/notifications/NotificationCard"
import Centre, { centreControl } from "@apps/notifications/Centre"
import { get as getConfig } from "@apps/notifications/config"
import { setDndEnabled, setHistory } from "@apps/notifications/Notifd"
import { buildDynamicCss } from "@apps/notifications/style"
import style from "@apps/notifications/style.css"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

function env(name: string): string {
  const value = GLib.getenv(name)
  if (!value) throw new Error(`missing environment variable ${name}`)
  return value
}

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "popup-normal"
const samplesPath = env("TINSHELL_HARNESS_NOTIFICATION_SAMPLES")
const imagePath = env("TINSHELL_HARNESS_FIXTURE_IMAGE")
const FIXED_MS = 1767268800000 // 2026-01-01T12:00:00Z
Date.now = () => FIXED_MS
const entrance = scenario.match(/^(?:popup-entrance|notification-popup-in-f\d+)-t(\d+)ms$/)
const FIXED_MONO_US = 1_000_000_000
let clockUs = FIXED_MONO_US
if (entrance) GLib.get_monotonic_time = () => clockUs

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1notifications",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const provider = new Gtk.CssProvider()
provider.load_from_string(`${theme}\n${style}\n${labelButtonRowCss}\n${buildDynamicCss()}`)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

const [ok, bytes] = GLib.file_get_contents(samplesPath)
if (!ok) throw new Error(`cannot read samples ${samplesPath}`)
const samplesDoc = JSON.parse(new TextDecoder().decode(bytes))
const samples: any[] = samplesDoc.entries

function buildNotification(sample: any, id: number): any {
  const urgency = sample.urgency === "critical" ? 2 : sample.urgency === "low" ? 0 : 1
  const actions = (sample.actions ?? []).map((a: any) => ({ id: a.id, label: a.label }))
  return {
    id,
    app_name: sample.app_name,
    app_icon: sample.app_icon,
    desktop_entry: sample.desktop_entry,
    summary: sample.summary,
    body: sample.body,
    urgency,
    time: FIXED_MS / 1000 - 120,
    actions,
    image: null,
    hints: null,
  }
}

function sampleById(id: string): any {
  const found = samples.find((s) => s.id === id)
  if (!found) throw new Error(`unknown notification sample ${id}`)
  return found
}

let win: any
let loop: any = null
let done = false
const cards: any[] = []

if (scenario.startsWith("popup-") || entrance) {
  win = new Gtk.Window()
  win.add_css_class("notifications-popup")
  prepareHeadlessWindow(win)
  app.add_window(win)
  const column = new Gtk.Box({ orientation: Gtk.Orientation.VERTICAL, spacing: 0 })
  column.add_css_class("popup-column")
  column.set_size_request(360, -1)
  column.set_halign(Gtk.Align.CENTER)
  column.set_valign(Gtk.Align.START)
  column.set_margin_top(8)
  win.set_child(column)

  let entries: any[] = []
  let image = false
  if (scenario === "popup-low") entries = [buildNotification(sampleById("low"), 2)]
  else if (scenario === "popup-live-no-icon") entries = [buildNotification(sampleById("live-notify-send"), 1)]
  else if (scenario === "popup-live-pi") entries = [buildNotification(sampleById("live-pi"), 1)]
  else if (scenario === "popup-live-desktop-icon") entries = [buildNotification(sampleById("live-desktop"), 1)]
  else if (scenario === "popup-live-app-icon") entries = [buildNotification(sampleById("live-appicon"), 1)]
  else if (scenario === "popup-live-actions") entries = [buildNotification(sampleById("live-actions"), 1)]
  else if (scenario === "popup-live-long") entries = [buildNotification(sampleById("live-long"), 1)]
  else if (scenario === "popup-live-many") entries = [buildNotification(sampleById("live-many"), 1)]
  else if (scenario === "popup-live-longsummary") entries = [buildNotification(sampleById("live-longsummary"), 1)]
  else if (scenario === "popup-live-image") {
    entries = [buildNotification(sampleById("live-image"), 1)]
    image = true
  } else if (scenario === "popup-live-hover-close") entries = [buildNotification(sampleById("live-notify-send"), 1)]
  else if (scenario === "popup-normal" || entrance) {
    entries = [buildNotification(sampleById("normal"), 1)]
  }
  else if (scenario === "popup-critical") entries = [buildNotification(sampleById("critical"), 3)]
  else if (scenario === "popup-image-normal") {
    entries = [buildNotification(sampleById("normal"), 1)]
    image = true
  } else if (scenario === "popup-image-critical") {
    entries = [buildNotification(sampleById("critical"), 3)]
    image = true
  } else if (scenario === "popup-actions-hover") {
    entries = [buildNotification(sampleById("normal"), 1)]
  } else if (scenario === "popup-stacked-two") {
    entries = [buildNotification(sampleById("normal"), 1), buildNotification(sampleById("low"), 2)]
  } else {
    throw new Error(`unknown notifications scenario ${scenario}`)
  }
  for (const noti of entries) {
    if (image) noti.image = imagePath
    const card = NotificationCard({ noti, variant: "popup" })
    card.set_margin_bottom(8)
    cards.push(card)
    column.append(card)
  }
  win.set_visible(true)
} else if (scenario.startsWith("centre-")) {
  createRoot(() => {
    win = Centre()
  })
  prepareHeadlessWindow(win)
  try {
    app.add_window(win)
  } catch (e) {
    print(`add_window: ${e}`)
  }
  const control = centreControl()
  if (!control) throw new Error("centre control was not created")
  if (scenario === "centre-empty") {
    control.showCentre()
  } else if (scenario !== "centre-empty") {
    let entries: any[] = [
      { noti: buildNotification(sampleById("normal"), 1), live: true },
      { noti: buildNotification(sampleById("low"), 2), live: true },
      { noti: buildNotification(sampleById("critical"), 3), live: true },
    ]
    if (scenario === "centre-dnd-on") {
      entries = [
        { noti: buildNotification(sampleById("normal"), 1), live: true },
        { noti: buildNotification(sampleById("low"), 2), live: true },
        { noti: buildNotification(sampleById("critical"), 3), live: true },
      ]
      setDndEnabled(true)
    } else if (scenario === "centre-dnd-off") {
      entries = [{ noti: buildNotification(sampleById("normal"), 1), live: true }]
      setDndEnabled(false)
    } else if (scenario === "centre-action-row" || scenario === "centre-row-hover") {
      entries = [
        { noti: buildNotification(sampleById("normal"), 1), live: true },
        { noti: buildNotification(sampleById("low"), 2), live: true },
        { noti: buildNotification(sampleById("critical"), 3), live: true },
      ]
      if (scenario === "centre-action-row") {
        entries = [{ noti: buildNotification(sampleById("normal"), 1), live: true }]
      }
    } else if (scenario === "centre-image-card") {
      const noti = buildNotification(sampleById("normal"), 1)
      noti.image = imagePath
      entries = [{ noti, live: true }]
    } else if (scenario === "centre-persisted-restored") {
      entries = [
        { noti: buildNotification(sampleById("normal"), 1), live: false },
        { noti: buildNotification(sampleById("critical"), 3), live: false },
      ]
    } else if (scenario === "centre-grouped-app") {
      entries = [
        { noti: buildNotification(sampleById("normal"), 1), live: true },
        { noti: buildNotification(sampleById("normal"), 4), live: true },
      ]
    } else if (scenario === "centre-scrolled") {
      const names = ["normal", "low", "critical"]
      entries = Array.from({ length: 12 }, (_, i) => ({
        noti: buildNotification(sampleById(names[i % names.length]), i + 1),
        live: true,
      }))
    } else if (!["centre-populated", "centre-row-selected"].includes(scenario)) {
      throw new Error(`unknown notifications scenario ${scenario}`)
    }
    setHistory(entries)
    control.showCentre()
    if (scenario === "centre-scrolled") {
      GLib.timeout_add(GLib.PRIORITY_DEFAULT, 600, () => {
        const scroller = findAll(win, (w) => w instanceof Gtk.ScrolledWindow)[0]
        const adj = scroller?.get_vadjustment?.()
        if (!adj) throw new Error("centre scroller has no adjustment")
        adj.set_value(160)
        win.queue_draw()
        return GLib.SOURCE_REMOVE
      })
    }
  } else {
    throw new Error(`unknown notifications scenario ${scenario}`)
  }
} else {
  throw new Error(`unknown notifications scenario ${scenario}`)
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

loop = GLib.MainLoop.new(null, false)
const settleMs = Number(GLib.getenv("TINSHELL_HARNESS_SETTLE_MS") ?? "800")
GLib.timeout_add(GLib.PRIORITY_DEFAULT, settleMs, () => {
  const rows = findAll(win, (w) => w.has_css_class?.("centre-row"))
  if (entrance) {
    // Advance the patched monotonic clock to the sampled entrance phase; the
    // card's own tick callback paints the frame opacity.
    const durMs = Number(getConfig("timing.transitionMs", 200))
    const phaseMs = Math.min(Number(entrance[1]), durMs === 0 ? 0 : durMs)
    const phase = durMs === 0 ? 1 : phaseMs / durMs
    const expected = 1 - (1 - phase) * (1 - phase)
    clockUs = FIXED_MONO_US + phaseMs * 1000
    const finish = (): void => {
      win.queue_draw()
      snapshotWindow(win, (error) => {
        if (error) print(`FAILED ${String(error)}`)
        else done = true
        loop.quit()
      })
    }
    const poll = (attempt = 0): void => {
      const opacity = cards[0] ? Number(cards[0].opacity) : expected
      if (Math.abs(opacity - expected) < 0.0001 || attempt >= 40) {
        finish()
        return
      }
      GLib.timeout_add(GLib.PRIORITY_DEFAULT, 50, () => {
        poll(attempt + 1)
        return GLib.SOURCE_REMOVE
      })
    }
    GLib.timeout_add(GLib.PRIORITY_DEFAULT, 50, () => {
      poll()
      return GLib.SOURCE_REMOVE
    })
    return GLib.SOURCE_REMOVE
  }
  // Settled popup state: the entry fade ends at full opacity.
  for (const card of cards) card.opacity = 1
  if (scenario === "popup-actions-hover") {
    const button = findAll(win, (w) => w instanceof Gtk.Button && w.has_css_class("action"))[0]
    if (button) button.set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  } else if (scenario === "popup-live-hover-close") {
    const button = findAll(win, (w) => w instanceof Gtk.Button && w.has_css_class("close"))[0]
    if (button) button.set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  } else if (scenario === "centre-row-hover") {
    if (rows[1]) rows[1].set_state_flags(Gtk.StateFlags.PRELIGHT, false)
  } else if (scenario === "centre-row-selected") {
    if (rows[1]) rows[1].add_css_class("selected")
  }
  if (GLib.getenv("TINSHELL_HARNESS_DUMP_LABELS") === "1") {
    for (const label of findAll(win, (w) => w instanceof Gtk.Label)) {
      let bounds = ""
      try {
        const r = label.compute_bounds(win)
        if (r && r[1]) bounds = `${r[1].get_x().toFixed(2)},${r[1].get_y().toFixed(2)} ${r[1].get_width().toFixed(2)}x${r[1].get_height().toFixed(2)}`
      } catch (e) {
        bounds = `bounds error ${e}`
      }
      print(`LABEL ${JSON.stringify(label.get_text())} alloc=${label.get_width()}x${label.get_height()} bounds=${bounds}`)
    }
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
