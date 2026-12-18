// Renders reference dock applet states and dock row states through
// gtk4-broadwayd and Gsk.CairoRenderer. Applets mount on the shared surface
// with fixed backend samples read from the scenario manifest values.

import Gdk from "gi://Gdk?version=4.0"
import Gio from "gi://Gio"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import { createRoot } from "gnim"
import theme from "@common/shell/theme.css"
import dockStyle from "@apps/dock/style.css"
import { config, dock as dockStore } from "@apps/dock/config"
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
import { createFrameDriver } from "./frame-driver.ts"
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

const rowScenario = scenario.startsWith("dock-") && !/^dock-panel-/.test(scenario)
const applet: string = values.applets?.[0] ?? ""
const singleApplet = !rowScenario
const singlePanelOpen = /^applet-power-menu-open-4$/.test(scenario)
const singleHover =
  (singleApplet && scenario === `applet-${applet}-hover`) ||
  /^applet-(lockSession-hover-1|power-hover-1|keyboard-hover-4|screengrab-hover-1)$/.test(scenario)
const singlePressed =
  (singleApplet && scenario === `applet-${applet}-pressed`) ||
  /^applet-lockSession-pressed-2$/.test(scenario)
const panelPhase = singleApplet && values.panel === applet ? values.panel_phase : null
const panelOpening = panelPhase === "opening"
const panelClosing = panelPhase === "closing"
const overflowRevealFrame = /^dock-overflow-reveal-f/.test(scenario)
const overflowCollapseFrame = /^dock-overflow-(auto|show|hide)-collapsed-t/.test(scenario)

const wifiIcons = [
  "wifiDisabled",
  "wifiScanningWeak",
  "wifiScanningFair",
  "wifiScanningGood",
  "wifiScanningStrong",
  "wifiConnectedWeak",
  "wifiConnectedFair",
  "wifiConnectedGood",
  "wifiConnectedStrong",
  "wifiNoInternetWeak",
  "wifiNoInternetFair",
  "wifiNoInternetGood",
  "wifiNoInternetStrong",
]
const bluetoothIcons = ["bluetoothDisabled", "bluetoothIdle", "bluetoothConnected"]

function supportedSingleApplet(): boolean {
  if (
    scenario === `applet-${applet}-resting` ||
    scenario === `applet-${applet}-panel-open` ||
    panelOpening ||
    panelClosing
  ) {
    return true
  }
  if (/^applet-volume-variant-[0-9]$/.test(scenario)) return true
  if (/^applet-brightness-variant-[0-5]$/.test(scenario)) return true
  if (/^applet-workspaces-(\d+-\d+|variant-11)$/.test(scenario)) return true
  if (/^applet-battery-variant-([0-5]|7|8)$/.test(scenario)) return true
  if (
    /^applet-performance-(cpu-[0-2]|ram-3|temperature-[45]|profile-[6-9]|readout-10)$/.test(
      scenario,
    )
  ) {
    return true
  }
  if (/^applet-media-variant-([0-45]|8)$/.test(scenario)) return true
  if (/^applet-screengrab-(idle-0|recording-[567])$/.test(scenario)) return true
  if (/^applet-lockSession-(resting-0|hover-1|pressed-2)$/.test(scenario)) return true
  if (/^applet-power-(resting-0|hover-1|menu-open-4)$/.test(scenario)) return true
  if (/^applet-keyboard-(off-0|on-1|hover-4)$/.test(scenario)) return true
  if (singleHover || singlePressed || singlePanelOpen) return true
  if (applet === "wifi" && wifiIcons.includes(String(values.icon ?? ""))) return true
  if (applet === "bluetooth" && bluetoothIcons.includes(String(values.icon ?? ""))) return true
  return false
}

if (singleApplet) {
  if (!supportedSingleApplet()) {
    throw new Error(`state variant is not captured: ${scenario}`)
  }
} else {
  const supported =
    scenario.endsWith("-closed") ||
    scenario.endsWith("-overflow-revealed") ||
    scenario.endsWith("-expanded") ||
    scenario === "dock-move-idle" ||
    scenario === "dock-move-handle-collapsed" ||
    scenario === "dock-move-snapped-resting" ||
    /^dock-clock-(analogue-stacked|clean-stacked|digital-stacked|digital-one-line)$/.test(
      scenario,
    ) ||
    /^dock-clock-overflow-(auto|show|hide)$/.test(scenario) ||
    /^dock-clock-transient-(volume|brightness|battery)$/.test(scenario) ||
    overflowRevealFrame ||
    overflowCollapseFrame
  if (!supported) throw new Error(`row state is not captured: ${scenario}`)
}

if (values.clock?.mode) dockStore.setLive("appearance.clock.mode", values.clock.mode)
if (values.clock?.digitalLayout) {
  dockStore.setLive("appearance.clock.digitalLayout", values.clock.digitalLayout)
}
if (/^dock-clock-transient-/.test(scenario)) {
  dockStore.setLive("timing.fadeAnim", 0)
}

const panelOpen =
  !rowScenario &&
  ((values.panel === applet && values.panel_phase === "open") || values.panel_open === true)
const valueStates = values.values ?? {}

const volumeState = makeSink({
  available: values.available !== false,
  volume: Number(values.volume ?? valueStates.volume ?? 72),
  muted: Boolean(values.muted ?? false),
  kind: String(values.kind ?? "speaker"),
})
const brightnessState = makeSink({ screen: Number(values.value ?? valueStates.brightness ?? 60) })
const batteryState = makeSink({
  percentage:
    values.percentage != null
      ? Number(values.percentage)
      : scenario === "dock-clock-transient-battery"
        ? 65
        : 60,
  status: String(values.status ?? "Discharging"),
  wattage: values.wattage === null ? null : values.wattage != null ? Number(values.wattage) : 8,
})
const chargeCap = values.charge_cap != null ? Number(values.charge_cap) : 80
const FIXED_MONO_US = 1_000_000_000
const pluggedSince = values.counter ? Math.floor(FIXED_MS / 1000) - 62 : 0
const workspace = Number(values.workspace ?? valueStates.workspace ?? 3)
const tabletActive = values.tablet !== false

const perfCpu = values.cpu != null ? Number(values.cpu) : 35
const perfRam = values.ram != null ? Number(values.ram) : 60
const perfTemp = values.temp === null ? null : values.temp != null ? Number(values.temp) : 52
const gpuColourAliases: Record<string, string> = {
  normal: "green",
  warm: "yellow",
  disabled: "none",
}
const perfGpu = gpuColourAliases[String(values.gpu_colour ?? "")] ?? "none"
const perfProfile = values.mode === "profile" ? String(values.profile ?? "balanced") : "balanced"
const perfAuto = perfProfile === "auto"
const perfStored = perfAuto ? "balanced" : perfProfile

const playback = values.playback !== undefined ? String(values.playback) : "Paused"
const mediaPlaying = playback === "Playing"
const mediaProgress =
  values.progress != null ? Number(values.progress) : values.playback !== undefined ? 0 : 0.25
const mediaLengthUs = 120_000_000
const mediaPlayer = String(values.player ?? "fixture")

const sgRecording = values.state === "recording"
const sgAttention = sgRecording
  ? 0.5 + 0.5 * Math.sin(2 * Math.PI * (Number(values.blink ?? 0) / 1200))
  : 0

const wifiIcon = String(values.icon ?? "")
const wifiSignal: Record<string, number> = { Weak: 25, Fair: 50, Good: 75, Strong: 100 }
const wifiStatus = (() => {
  if (!wifiIcon) return { enabled: true, connected: true, signal: 80, connectivity: "full" }
  if (wifiIcon === "wifiDisabled") {
    return { enabled: false, connected: false, signal: 0, connectivity: "none" }
  }
  const strength = wifiIcon.replace(/^wifi(Scanning|Connected|NoInternet)/, "")
  const signal = wifiSignal[strength] ?? 80
  if (wifiIcon.startsWith("wifiScanning")) {
    return { enabled: true, connected: false, signal, connectivity: "none" }
  }
  if (wifiIcon.startsWith("wifiNoInternet")) {
    return { enabled: true, connected: true, signal, connectivity: "none" }
  }
  return { enabled: true, connected: true, signal, connectivity: "full" }
})()
const wifiRings =
  values.rate === "down"
    ? { downRing: 60, upRing: 10 }
    : values.rate === "up"
      ? { downRing: 10, upRing: 60 }
      : { downRing: 20, upRing: 10 }

const bluetoothStatus = (() => {
  const icon = String(values.icon ?? "")
  if (icon === "bluetoothDisabled") return { enabled: false, connected: false }
  if (icon === "bluetoothConnected") return { enabled: true, connected: true }
  return { enabled: true, connected: false }
})()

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
    pluggedSinceStore: { get: () => pluggedSince, set: () => {} },
    chargeThresholdStore: { get: () => chargeCap, set: () => {}, reload: () => {} },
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
    cpuUtilization: () => makeSink(perfCpu),
    ramUtilization: () => makeSink(perfRam),
    cpuTemperature: () => makeSink(perfTemp),
  },
  powerProfile: {
    profileStore: {
      get: (k: string) =>
        k === "autoProfile" ? perfAuto : k === "profile" ? perfStored : null,
      set: () => {},
    },
    readProfile: async () => perfStored,
    writeProfile: async () => {},
    onProfileChanged: () => () => {},
  },
  mpris: {
    mprisState: (cb: (state: any) => void) => {
      cb({
        noPlayer: false,
        playing: mediaPlaying,
        player: mediaPlayer,
        title: "Fixture Track",
        artist: "Fixture Artist",
        positionUs: Math.round(mediaProgress * mediaLengthUs),
        lengthUs: mediaLengthUs,
        sampledAtUs: FIXED_MONO_US,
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
    systemTick: () => makeSink({ gpuStatus: perfGpu === "none" ? null : "fixture" }),
    gpuColour: () => perfGpu,
  },
  wifi: {
    wifiStatus: async () => wifiStatus,
    subscribeWifiStatus: () => () => {},
    rescanWifi: async () => {},
    setWifiEnabled: async () => {},
  },
  network: { netState: () => makeSink(wifiRings) },
  bluetooth: {
    bluetoothEnabledStore: { get: () => true, set: () => {} },
    bluetoothStatus: async () => bluetoothStatus,
    subscribeBluetoothStatus: () => () => {},
    adapterExists: async () => true,
    adapterDiscovering: async () => false,
    isBluetoothEnabled: async () => true,
    setBluetoothEnabled: async () => {},
    startDiscovery: async () => {},
    stopDiscovery: async () => {},
  },
  screengrab: {
    isRecording: () => sgRecording,
    recordingStartUs: () => (sgRecording ? FIXED_MONO_US - 65_000_000 : 0),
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
let awRef: any = null
const hooks: any = {
  setAppletHidden: () => {},
  setAppletDeactivated: () => {},
  setAppletAttention: (_name: string, active: boolean) => {
    if (active && awRef) awRef.render.attention = sgAttention
  },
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
let mediaTickId: number | null = null
// The playing media applet redraws every 50 ms, which leaves Gtk.WidgetPaintable
// without a node. Stop the tick after settle and repaint the fixed frame once.
if (mediaPlaying && values.playback !== undefined) {
  const realTimeoutAdd = GLib.timeout_add
  GLib.timeout_add = ((prio: number, interval: number, fn: any) => {
    const id = realTimeoutAdd(prio, interval, fn)
    if (interval === 50) mediaTickId = id
    return id
  }) as any
}
createRoot((dispose) => {
  disposeRoot = dispose
  if (singleApplet) {
    const aw = createSurfaceApplet(surface, applet)
    awRef = aw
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

function singleAppletCenter(): { x: number; y: number } {
  return {
    x:
      dg.growAxis === "y" ? iconSize / 2 : dg.growDir < 0 ? winWidth - iconSize / 2 : iconSize / 2,
    y:
      dg.growAxis === "y"
        ? dg.growDir < 0
          ? winHeight - iconSize / 2
          : iconSize / 2
        : iconSize / 2,
  }
}

const animPhaseMs = Number(entry.state?.animation?.phase_ms ?? 0)
if (panelOpening) {
  const c = singleAppletCenter()
  const baseUs = GLib.get_monotonic_time()
  const driver = createFrameDriver(baseUs)
  surface.route("press", c.x, c.y)
  driver.pump(baseUs + animPhaseMs * 1000)
  await delay(120)
} else if (panelClosing) {
  const c = singleAppletCenter()
  surface.route("press", c.x, c.y)
  await delay(900)
  const baseUs = GLib.get_monotonic_time()
  const driver = createFrameDriver(baseUs)
  surface.route("enter", c.x, c.y)
  surface.route("leave", 0, 0)
  await delay(320)
  driver.pump(baseUs + animPhaseMs * 1000)
  await delay(120)
} else if (singleApplet && (panelOpen || singlePanelOpen || singleHover || singlePressed)) {
  const c = singleAppletCenter()
  if (singleHover && !panelOpen && !singlePanelOpen && !singlePressed) {
    surface.route("enter", c.x, c.y)
    surface.route("motion", c.x, c.y)
  } else {
    surface.route("press", c.x, c.y)
  }
  await delay(900)
} else if (rowScenario) {
  const mode = values.overflowMode ?? values.mode
  if (overflowRevealFrame) {
    const baseUs = GLib.get_monotonic_time()
    const driver = createFrameDriver(baseUs)
    const c = overflowCenter()
    surface.route("enter", c.x, c.y)
    await delay(100)
    driver.pump(baseUs + animPhaseMs * 1000)
    await delay(120)
  } else if (overflowCollapseFrame) {
    if (mode) {
      dockRow.setMode(mode)
      await delay(600)
    }
    const baseUs = GLib.get_monotonic_time()
    const driver = createFrameDriver(baseUs)
    const c = overflowCenter()
    surface.route("enter", c.x, c.y)
    await delay(100)
    const settleBase = baseUs + 10_000_000
    driver.pump(settleBase)
    await delay(120)
    surface.route("leave", 0, 0)
    await delay(320)
    const collapseBase = settleBase + 10_000_000
    driver.pump(collapseBase)
    await delay(3300)
    driver.pump(collapseBase + animPhaseMs * 1000)
    await delay(120)
  } else if (scenario.endsWith("-expanded") && mode) {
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
  } else if (scenario === "dock-clock-transient-volume") {
    volumeState.set({ ...volumeState.peek(), volume: 45 })
    await delay(500)
  } else if (scenario === "dock-clock-transient-brightness") {
    brightnessState.set({ screen: 50 })
    await delay(80)
    brightnessState.set({ screen: 80 })
    await delay(500)
  } else if (scenario === "dock-clock-transient-battery") {
    await delay(1200)
    batteryState.set({ ...batteryState.peek(), status: "Charging", wattage: 30 })
    await delay(400)
  } else if (scenario.startsWith("dock-move-")) {
    dockRow.enterMoveMode()
    await delay(800)
    if (scenario === "dock-move-snapped-resting") {
      dockRow.exitMoveMode()
      await delay(800)
    }
  } else if (scenario.startsWith("dock-clock-overflow-") && mode) {
    dockRow.setMode(mode)
    await delay(600)
  }
}

// Readout variants paint the icon with ringFill 0, the state the panel
// transition uses while the value text replaces the ring.
const readout =
  /^applet-(volume-variant-[78]|brightness-variant-[45]|battery-variant-8)$/.test(
    scenario,
  )
if (readout) {
  if (awRef) {
    awRef.render.ringFill = 0
    awRef.icon.queue_draw()
  }
  await delay(150)
}

if (mediaTickId !== null) {
  GLib.source_remove(mediaTickId)
  mediaTickId = null
}
if (sgRecording || (mediaPlaying && values.playback !== undefined)) {
  GLib.get_monotonic_time = () => FIXED_MONO_US
  if (awRef) awRef.icon.queue_draw()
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
