// Renders reference dock menu states through gtk4-broadwayd and
// Gsk.CairoRenderer. Wifi, bluetooth and screengrab menus mount their real
// menu components over fixed backend samples read from the scenario manifest.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import theme from "@common/shell/theme.css"
import dockStyle from "@apps/dock/style.css"
import { config } from "@apps/dock/config"
import { openBluetoothMenu } from "@common/applets/bluetooth/menu"
import {
  openScreenGrabCaptureMenu,
  openScreenGrabSettingsMenu,
} from "@common/applets/screengrab/menu"
import { openWifiMenu } from "@common/applets/wifi/menu"
import { createFrameDriver } from "./frame-driver.ts"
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

const FIXED_MS = 1767268800000 // 2026-01-01T12:00:00Z
const FIXED_US = 1_000_000_000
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
;(GLib.DateTime as any).new_now_local = () =>
  GLib.DateTime.new_from_iso8601("2026-01-01T12:00:00Z", null)
const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? ""
const manifestPath = env("TINSHELL_HARNESS_MANIFEST")
const [manifestOk, manifestBytes] = GLib.file_get_contents(manifestPath)
if (!manifestOk) throw new Error(`cannot read manifest ${manifestPath}`)
const manifest = JSON.parse(new TextDecoder().decode(manifestBytes))
const entry = manifest.scenarios.find((item: any) => item.id === scenario)
if (!entry) throw new Error(`unknown scenario ${scenario}`)
const values: Record<string, any> = entry.state?.values ?? {}
const menu = String(values.menu ?? "")
const state = String(values.state ?? "")
const fadePhaseMs = entry.state?.animation?.phase_ms
const fadeCapture = typeof fadePhaseMs === "number" && /^dock-menu-fade-/.test(scenario)
if (menu !== "screengrab-capture") GLib.get_monotonic_time = () => FIXED_US
const fadeDriver = fadeCapture ? createFrameDriver(FIXED_US) : null

const wifiNets = [
  { ssid: "FixtureNet", signal: 80, security: "WPA2", inUse: true },
  { ssid: "OfficeNet", signal: 55, security: "WPA2", inUse: false },
  { ssid: "GuestNet", signal: 30, security: "", inUse: false },
]

const wifiBackend: any = {
  wifiStatus: async () => ({ enabled: true, connected: true, signal: 80, connectivity: "full" }),
  activeWifiSsid: async () => "FixtureNet",
  scanWifiNetworks: async () => wifiNets,
  savedSsidList: async () => ["FixtureNet", "OfficeNet"],
  connectWifi: async () => ({ ok: false, error: "password required" }),
  disconnectWifi: async () => ({ ok: true }),
  forgetWifiNetwork: async () => ({ ok: true }),
  rescanWifi: async () => {},
  setWifiEnabled: async () => {},
}

const btDevices = [
  {
    path: "/org/bluez/hci0/dev_1",
    name: "Fixture Keyboard",
    icon: "input-keyboard",
    connected: true,
    paired: true,
    trusted: true,
  },
  {
    path: "/org/bluez/hci0/dev_2",
    name: "Fixture Phone",
    icon: "phone",
    connected: false,
    paired: false,
    trusted: false,
  },
]

const bluetoothBackend: any = {
  registerAgent: () => {},
  unregisterAgent: () => {},
  isBluetoothEnabled: async () => true,
  adapterDiscovering: async () => false,
  listBluetoothDevices: async () => btDevices,
  startDiscovery: async () => {},
  stopDiscovery: async () => {},
  bluetoothStatus: async () => ({ enabled: true, connected: false }),
  connectDevice: async () => ({ ok: true }),
  disconnectDevice: async () => ({ ok: true }),
  pairDevice: async () => ({ ok: true }),
  removeDevice: async () => ({ ok: true }),
}

const screengrabBackend: any = {
  syncShowDock: () => {},
  resolveGeometry: async () => ({ x: 0, y: 0, width: 640, height: 360 }),
  runCapture: async () => {},
}

const backend: any = {
  wifi: wifiBackend,
  bluetooth: bluetoothBackend,
  screengrab: screengrabBackend,
}

const store: any = {
  config,
  onConfigChanged: () => () => {},
  applyToLive: () => {},
  getDefaults: () => config,
  queueWrite: async () => true,
}

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1menu",
  flags: Gio.ApplicationFlags.NON_UNIQUE,
})
app.register(null)
const provider = new Gtk.CssProvider()
provider.load_from_string(`${theme}\n${dockStyle}`)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)

const mon = display.get_monitors().get_item(0)
if (!mon) throw new Error("no monitor")

let scanPending = false
let passwordEntry = false
let rowHover = entry.state?.hover === "row-0"
let btScanning = false

if (menu === "wifi") {
  if (state === "open" || state === "row-hover") {
    // Default connected menu with scan results.
  } else if (state === "connected") {
    wifiBackend.wifiStatus = async () => ({
      enabled: true,
      connected: true,
      signal: 80,
      connectivity: "full",
    })
    wifiBackend.scanWifiNetworks = async () => [wifiNets[0]]
    wifiBackend.savedSsidList = async () => []
  } else if (state === "scanning") {
    wifiBackend.wifiStatus = async () => ({
      enabled: true,
      connected: false,
      signal: 0,
      connectivity: "unknown",
    })
    wifiBackend.activeWifiSsid = async () => null
    wifiBackend.scanWifiNetworks = () => new Promise(() => {})
    wifiBackend.savedSsidList = () => new Promise(() => {})
    scanPending = true
  } else if (state === "empty") {
    wifiBackend.wifiStatus = async () => ({
      enabled: true,
      connected: false,
      signal: 0,
      connectivity: "unknown",
    })
    wifiBackend.activeWifiSsid = async () => null
    wifiBackend.scanWifiNetworks = async () => []
    wifiBackend.savedSsidList = async () => []
  } else if (state === "password-entry") {
    wifiBackend.wifiStatus = async () => ({
      enabled: true,
      connected: false,
      signal: 0,
      connectivity: "unknown",
    })
    wifiBackend.activeWifiSsid = async () => null
    wifiBackend.scanWifiNetworks = async () => [wifiNets[1]]
    wifiBackend.savedSsidList = async () => []
    passwordEntry = true
  } else {
    throw new Error(`state is not captured for wifi menu: ${scenario}`)
  }
  openWifiMenu(mon, config as any, backend)
} else if (menu === "bluetooth") {
  if (state === "open" || state === "row-hover") {
    // Paired keyboard plus an unpaired idle phone.
  } else if (state === "connected") {
    bluetoothBackend.listBluetoothDevices = async () => [
      {
        path: "/org/bluez/hci0/dev_3",
        name: "Fixture Headset",
        icon: "audio-headset",
        connected: true,
        paired: true,
        trusted: true,
      },
      {
        path: "/org/bluez/hci0/dev_4",
        name: "Fixture Speaker",
        icon: "audio-speakers",
        connected: false,
        paired: true,
        trusted: true,
      },
    ]
  } else if (state === "scanning") {
    bluetoothBackend.adapterDiscovering = async () => true
    bluetoothBackend.listBluetoothDevices = async () => []
    btScanning = true
  } else if (state === "off") {
    bluetoothBackend.isBluetoothEnabled = async () => false
    bluetoothBackend.listBluetoothDevices = async () => []
  } else {
    throw new Error(`state is not captured for bluetooth menu: ${scenario}`)
  }
  openBluetoothMenu(mon, config as any, backend)
} else if (menu === "screengrab-capture") {
  if (state !== "open") throw new Error(`state is not captured: ${scenario}`)
  openScreenGrabCaptureMenu({
    monitor: mon,
    mode: "still",
    config: config as any,
    store,
    backend,
  })
} else if (menu === "screengrab-settings") {
  if (!["open", "row-hover"].includes(state)) {
    throw new Error(`state is not captured for screengrab settings: ${scenario}`)
  }
  openScreenGrabSettingsMenu({
    monitor: mon,
    config: config as any,
    store,
    backend,
  })
} else {
  throw new Error(`menu is not captured: ${scenario}`)
}

function delayMs(): number {
  if (menu === "screengrab-capture") return 400
  if (scanPending || btScanning) return 700
  return 900
}

await delay(500)
let menuWin: any = null
for (let i = 0; i < 40; i++) {
  const toplevels: any = Gtk.Window.list_toplevels()
  const arr = Array.isArray(toplevels) ? toplevels : []
  for (const w of arr) {
    if (w.get_visible?.() && w.get_mapped?.() && w.get_width?.() > 0) menuWin = w
  }
  if (menuWin) break
  await delay(100)
}
if (!menuWin) throw new Error("menu window did not map")
prepareHeadlessWindow(menuWin)
await delay(delayMs())

function findAll(widget: any, predicate: (w: any) => boolean, out: any[] = []): any[] {
  if (predicate(widget)) out.push(widget)
  let child = widget.get_first_child?.() ?? null
  while (child) {
    findAll(child, predicate, out)
    child = child.get_next_sibling()
  }
  return out
}

function rowWidgets(win: any): any[] {
  const scroll = findAll(win, (w) => w instanceof Gtk.ScrolledWindow)[0]
  if (!scroll) return []
  let box = scroll.get_child()
  while (box && !(box instanceof Gtk.Box)) box = box.get_child?.()
  if (!box) return []
  const rows: any[] = []
  let child = box.get_first_child?.() ?? null
  while (child) {
    rows.push(child)
    child = child.get_next_sibling()
  }
  return rows
}

function controllersOf(widget: any): any[] {
  const model = widget.observe_controllers?.()
  if (!model) return []
  const out: any[] = []
  for (let i = 0; i < model.get_n_items(); i++) out.push(model.get_item(i))
  return out
}

if (passwordEntry) {
  const rows = rowWidgets(menuWin)
  const row = rows[0]
  if (!row) throw new Error("network row not found")
  const click = controllersOf(row).find((c) => c instanceof Gtk.GestureClick)
  if (!click) throw new Error("network row has no click gesture")
  click.emit("pressed", 1, 10, 10)
  await delay(500)
} else if (rowHover) {
  const rows = rowWidgets(menuWin)
  const row = rows[0]
  if (!row) throw new Error("menu row not found for hover")
  const motion = controllersOf(row).find((c) => c instanceof Gtk.EventControllerMotion)
  if (!motion) throw new Error("menu row has no motion controller")
  motion.emit("enter", 10, 10)
  await delay(50)
}

if (fadeDriver) {
  fadeDriver.pump(FIXED_US + Number(fadePhaseMs) * 1000)
  GLib.setenv("TINSHELL_HARNESS_TARGET", "window", true)
  await delay(80)
}

menuWin.queue_draw()
await new Promise<void>((resolve, reject) => {
  snapshotWindow(menuWin, (error) => {
    if (error) {
      print(`FAILED ${String(error)}`)
      reject(error)
    } else {
      resolve()
    }
  })
})
