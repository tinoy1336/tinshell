// Renders tinshell v1 dock applet states and dock row states through
// gtk4-broadwayd and Gsk.CairoRenderer. Applets mount on the shared surface
// with fixed backend samples read from the scenario manifest values.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import { createRoot } from "gnim"
import theme from "@common/shell/theme.css"
import dockStyle from "@apps/dock/style.css"
import { config } from "@apps/dock/config"
import { dockGeometry } from "@common/applets/layout"
import type { AppletSurfaceHost } from "@common/applets/surface/host"
import { createAppletSurface } from "@common/applets/surface/surface"
import { createSurfaceApplet } from "@common/applets/surface/applet"
import { createDockRow } from "@apps/dock/dock-row"
import OverflowApplet from "@apps/dock/Overflow"
import mountBattery from "@common/applets/battery"
import mountBluetooth from "@common/applets/bluetooth"
import mountBrightness from "@common/applets/brightness"
import mountKeyboard from "@common/applets/keyboard"
import mountLockSession from "@common/applets/lockSession"
import mountMedia from "@common/applets/media"
import mountPerformance from "@common/applets/performance"
import mountPower from "@common/applets/power"
import mountScreenGrab from "@common/applets/screengrab"
import mountVolume from "@common/applets/volume"
import mountWifi from "@common/applets/wifi"
import mountWorkspaces from "@common/applets/workspaces"
import { prepareHeadlessWindow, snapshotWindow } from "./snapshot-window.ts"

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

function makeSink<T>(initial: T): {
  peek: () => T
  subscribe: (cb: () => void) => () => void
  set: (v: T) => void
} {
  let cur = initial
  const listeners = new Set<() => void>()
  return {
    peek: () => cur,
    subscribe: (cb: () => void) => {
      listeners.add(cb)
      return () => listeners.delete(cb)
    },
    set: (v: T) => {
      cur = v
      for (const cb of listeners) cb()
    },
  }
}

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? ""
const manifestPath = env("TINSHELL_HARNESS_MANIFEST")
const [manifestOk, manifestBytes] = GLib.file_get_contents(manifestPath)
if (!manifestOk) throw new Error(`cannot read manifest ${manifestPath}`)
const manifest = JSON.parse(new TextDecoder().decode(manifestBytes))
const entry = manifest.scenarios.find((item: any) => item.id === scenario)
if (!entry) throw new Error(`unknown scenario ${scenario}`)
const values: Record<string, any> = entry.state?.values ?? {}

const rowScenario = scenario.startsWith("dock-")
const applet: string = values.applets?.[0] ?? ""
const singleApplet = !rowScenario

if (singleApplet) {
  if (scenario.includes("-panel-opening") || scenario.includes("-panel-closing")) {
    throw new Error(`mid-animation panel state is not captured: ${scenario}`)
  }
  if (values.ringFill === 0 || values.readout === true || values.available === false) {
    throw new Error(`transient readout variant is not captured: ${scenario}`)
  }
  if (applet === "workspaces" && values.tablet === false) {
    throw new Error(`deactivated workspace variant is not captured: ${scenario}`)
  }
  const simpleVariant =
    (applet === "volume" && scenario.startsWith("applet-volume-variant-")) ||
    (applet === "brightness" && scenario.startsWith("applet-brightness-variant-")) ||
    (applet === "workspaces" && /^applet-workspaces-(\d+-\d+|variant-11)$/.test(scenario))
  if (
    scenario !== `applet-${applet}-resting` &&
    scenario !== `applet-${applet}-panel-open` &&
    !simpleVariant
  ) {
    throw new Error(`state variant is not captured: ${scenario}`)
  }
} else {
  const supported =
    scenario.endsWith("-closed") ||
    scenario.endsWith("-overflow-revealed") ||
    scenario.endsWith("-expanded") ||
    scenario === "dock-move-idle" ||
    scenario === "dock-move-handle-collapsed" ||
    scenario === "dock-move-snapped-resting"
  if (!supported) throw new Error(`row state is not captured: ${scenario}`)
}

const panelOpen = !rowScenario && values.panel === applet && values.panel_phase === "open"
const valueStates = values.values ?? {}

const volumeState = makeSink({
  available: true,
  volume: Number(values.volume ?? valueStates.volume ?? 72),
  muted: Boolean(values.muted ?? false),
  kind: String(values.kind ?? "speaker"),
})
const brightnessState = makeSink({ screen: Number(values.value ?? valueStates.brightness ?? 60) })
const batteryState = makeSink({ percentage: 60, status: "Discharging", wattage: 8 })
const workspace = Number(values.workspace ?? valueStates.workspace ?? 3)
const tabletActive = values.tablet !== false

const backend: any = {
  volume: {
    volumeState: () => volumeState,
    setVolume: (v: number) => {
      const prev = volumeState.peek()
      volumeState.set({ ...prev, volume: v })
    },
  },
  brightness: {
    brightnessState: () => brightnessState,
    setScreenBrightness: (v: number) => brightnessState.set({ screen: v }),
  },
  battery: {
    batteryState: () => batteryState,
    pluggedSinceStore: { get: () => 0, set: () => {} },
    chargeThresholdStore: { get: () => 80, set: () => {}, reload: () => {} },
  },
  tlp: { tlpProfile: () => makeSink("balanced"), tlpProfileColour: () => "none" },
  powerSupplyEvents: { onPowerSupplyEvent: () => () => {} },
  fs: {
    available: false,
    readFile: () => "",
    readFileAsync: async () => "",
    writeFileAsync: async () => false,
    listDir: () => [],
    readUserFileAsync: async () => ({ ok: false, contents: "" }),
    writeUserFileAsync: async () => false,
  },
  cpu: {
    cpuUtilization: () => makeSink(35),
    ramUtilization: () => makeSink(60),
    cpuTemperature: () => makeSink(52),
  },
  powerProfile: {
    profileStore: {
      get: (k: string) => (k === "autoProfile" ? false : k === "profile" ? "balanced" : null),
      set: () => {},
    },
    readProfile: async () => "balanced",
    writeProfile: async () => {},
    onProfileChanged: () => () => {},
  },
  mpris: {
    mprisState: (cb: (state: any) => void) => {
      cb({
        noPlayer: false,
        playing: false,
        player: "fixture",
        title: "Fixture Track",
        artist: "Fixture Artist",
        positionUs: 30_000_000,
        lengthUs: 120_000_000,
        sampledAtUs: GLib.get_monotonic_time(),
      })
      return { stop: () => {}, safetyRefresh: () => {} }
    },
    playPause: () => {},
    previous: () => {},
    next: () => {},
  },
  mediaWindow: { findMediaWindow: () => null },
  workspaces: {
    fetchWorkspaceState: (cb: (s: { active: number }) => void) => cb({ active: workspace }),
    onWorkspaceEvents: () => () => {},
    jumpToWorkspace: () => {},
  },
  tablet: {
    onTabletChange: (cb: (active: boolean) => void) => {
      cb(tabletActive)
      return () => {}
    },
  },
  power: {
    isInhibitActive: () => false,
    executePowerAction: async () => {},
  },
  system: {
    systemUptime: async () => 3661,
    systemTick: () => makeSink({ gpuStatus: null }),
    gpuColour: (status: string | null) =>
      status === "active" ? "red" : status === "suspended" ? "green" : "none",
  },
  wifi: {
    wifiStatus: async () => ({ enabled: true, connected: true, signal: 80, connectivity: "full" }),
    subscribeWifiStatus: () => () => {},
    rescanWifi: async () => {},
    setWifiEnabled: async () => {},
  },
  network: { netState: () => makeSink({ downRing: 20, upRing: 10 }) },
  bluetooth: {
    bluetoothEnabledStore: { get: () => true, set: () => {} },
    bluetoothStatus: async () => ({ enabled: true, connected: false }),
    subscribeBluetoothStatus: () => () => {},
    adapterExists: async () => true,
    adapterDiscovering: async () => false,
    isBluetoothEnabled: async () => true,
    setBluetoothEnabled: async () => {},
    startDiscovery: async () => {},
    stopDiscovery: async () => {},
  },
  screengrab: {
    isRecording: () => false,
    recordingStartUs: () => 0,
    stopRecording: () => {},
    subscribeRecording: () => () => {},
    subscribeShowDock: () => () => {},
    dockVisibleEffective: () => true,
    expandTilde: (p: string) => p,
  },
}

const mountTable: Record<string, (ctx: any) => void> = {
  performance: mountPerformance,
  battery: mountBattery,
  media: mountMedia,
  volume: mountVolume,
  brightness: mountBrightness,
  screengrab: mountScreenGrab,
  wifi: mountWifi,
  bluetooth: mountBluetooth,
  workspaces: mountWorkspaces,
  keyboard: mountKeyboard,
  lockSession: mountLockSession,
  power: mountPower,
}
if (singleApplet && !mountTable[applet]) throw new Error(`applet is not captured: ${scenario}`)

Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const app = new Gtk.Application({
  application_id: "dev.tinshell.harness.v1dock",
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

const iconSize = config.layout.iconSize
const position = String(values.position ?? "bottom-middle")
const dg = dockGeometry(position, config as any)
const win = new Gtk.Window({ title: "dock" })
win.add_css_class("dock-pill")
prepareHeadlessWindow(win)
let winWidth = iconSize
let winHeight = config.layout.pillHeight
const host: AppletSurfaceHost = {
  window: win as any,
  mountRow: (row) => {
    win.set_child(row)
  },
  setExtent: (row, grow) => {
    const w = dg.growAxis === "y" ? row : grow
    const h = dg.growAxis === "y" ? grow : row
    winWidth = w
    winHeight = h
    win.set_default_size(w, h)
    win.set_size_request(w, h)
  },
  setRowStart: () => {},
  setInputRegion: () => true,
  bounds: () => ({ w: winWidth, h: winHeight }),
  connectPointer: () => {},
  repaint: () => win.queue_draw(),
  captureBand: false,
}
const surface = createAppletSurface({ geometry: dg, config: config as any, host })
const store: any = {
  config,
  onConfigChanged: () => () => {},
  applyToLive: () => {},
  getDefaults: () => ({}),
  queueWrite: async () => true,
}
const hooks: any = {
  setAppletHidden: () => {},
  setAppletDeactivated: () => {},
  setAppletAttention: () => {},
  setDockVisible: () => {},
}
const singleRow: any = {
  setAppletHidden: () => {},
  setAppletDeactivated: () => {},
  isMoveMode: () => false,
  cursorEnter: () => {},
  cursorLeave: () => {},
  noteInteraction: () => {},
  setPanelOpen: () => {},
}

let disposeRoot: (() => void) | null = null
let dockRow: any = null
createRoot((dispose) => {
  disposeRoot = dispose
  if (singleApplet) {
    const aw = createSurfaceApplet(surface, applet)
    aw.row = singleRow
    surface.setSlot(applet, 0)
    mountTable[applet]({ port: aw, hooks, config: config as any, store, backend })
    return
  }
  const row = createDockRow(null, dg, 1440, 900, surface)
  dockRow = row
  const rowHooks: any = {
    setAppletHidden: (n: string, h: boolean) => row.setAppletHidden(n, h),
    setAppletDeactivated: (n: string, v: boolean) => row.setAppletDeactivated(n, v),
    setAppletAttention: (n: string, v: boolean) => row.setAppletAttention(n, v),
    setDockVisible: (v: boolean) => row.setDockVisible(v),
  }
  for (const name of (config as any).applets) {
    const aw = createSurfaceApplet(surface, name)
    aw.row = row
    row.addWindow(name, aw)
    mountTable[name]({ port: aw, hooks: rowHooks, config: config as any, store, backend })
  }
  const overflow = createSurfaceApplet(surface, "overflow")
  overflow.row = row
  row.setOverflowWindow(overflow)
  OverflowApplet(overflow, backend)
  row.initialLayout()
})
app.add_window(win)
win.present()

for (let i = 0; i < 40; i++) {
  await delay(100)
  if (win.get_mapped() && win.get_width() > 0) break
}
surface.notifyMapped()
surface.settle()
await delay(700)

function overflowCenter(): { x: number; y: number } {
  const slot = surface.slotOf("overflow")
  const band = surface.band()
  const rel = slot - band.start
  if (dg.growAxis === "y") {
    return {
      x: rel + iconSize / 2,
      y: dg.growDir < 0 ? winHeight - iconSize / 2 : iconSize / 2,
    }
  }
  return {
    x: dg.growDir < 0 ? winWidth - iconSize / 2 : iconSize / 2,
    y: rel + iconSize / 2,
  }
}

if (singleApplet && panelOpen) {
  const cx =
    dg.growAxis === "y" ? iconSize / 2 : dg.growDir < 0 ? winWidth - iconSize / 2 : iconSize / 2
  const cy =
    dg.growAxis === "y"
      ? dg.growDir < 0
        ? winHeight - iconSize / 2
        : iconSize / 2
      : iconSize / 2
  surface.route("press", cx, cy)
  await delay(900)
} else if (rowScenario) {
  const mode = values.overflowMode ?? values.mode
  if (scenario.endsWith("-expanded") && mode) {
    dockRow.setMode(mode)
    await delay(600)
    const c = overflowCenter()
    surface.route("enter", c.x, c.y)
    surface.route("motion", c.x, c.y)
    await delay(1000)
  } else if (scenario.endsWith("-overflow-revealed")) {
    const c = overflowCenter()
    surface.route("enter", c.x, c.y)
    surface.route("motion", c.x, c.y)
    await delay(1000)
  } else if (scenario.startsWith("dock-move-")) {
    dockRow.enterMoveMode()
    await delay(800)
    if (scenario === "dock-move-snapped-resting") {
      dockRow.exitMoveMode()
      await delay(800)
    }
  }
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
disposeRoot?.()
