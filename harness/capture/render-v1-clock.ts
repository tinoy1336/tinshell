// Renders the tinshell v1 dock clock applet paint functions to a transparent
// ARGB32 surface at scale 2. The paint functions come from the tinshell v1
// tree; the clock face code mirrors apps/dock/Overflow.tsx.

import cairo from "gi://cairo"
import GLib from "gi://GLib"
import { drawPillBackdrop } from "@common/applets/backdrop"
import {
  backdropLiftColour,
  drawDisc,
  drawGlyph,
  drawRings,
  setDiscOverBackdrop,
} from "@common/applets/shared/draw-utils"

function env(name: string): string {
  const value = GLib.getenv(name)
  if (!value) throw new Error(`missing environment variable ${name}`)
  return value
}

const configPath = env("TINSHELL_HARNESS_CONFIG")
const outPath = env("TINSHELL_HARNESS_OUT")
const mode = GLib.getenv("TINSHELL_HARNESS_CLOCK_MODE") ?? "digital"
const layout = GLib.getenv("TINSHELL_HARNESS_CLOCK_LAYOUT") ?? "stacked"
const state = GLib.getenv("TINSHELL_HARNESS_CLOCK_STATE") ?? "rest"
const [ok, bytes] = GLib.file_get_contents(configPath)
if (!ok) throw new Error(`cannot read config fixture ${configPath}`)
const config = JSON.parse(new TextDecoder().decode(bytes))

const iconSize = config.layout.iconSize
const pillHeight = config.layout.pillHeight
const spacing = config.layout.spacing
const width = 3 * iconSize + 2 * spacing
const height = pillHeight
const scale = 2

const clockSlot = iconSize + spacing
const applets = [
  {
    kind: "volume",
    slot: 0,
    value: 72,
    glyph: config.appearance.icons.volumeHigh,
    ring: config.appearance.ringColours.volume,
  },
  { kind: "clock", slot: clockSlot, value: 0, glyph: config.appearance.icons.overflow, ring: null },
  { kind: "workspaces", slot: 2 * (iconSize + spacing), value: 3, glyph: "3", ring: null },
]

setDiscOverBackdrop(true)

const surface = new cairo.ImageSurface(cairo.Format.ARGB32, width * scale, height * scale)
const cr = new cairo.Context(surface)
cr.scale(scale, scale)

drawPillBackdrop(cr, {
  geometry: { growAxis: "y", growDir: -1, iconSize, pillHeight },
  strip: { a: 0, b: width },
  panels: [],
  colour: [
    config.appearance.backdrop.rgb[0],
    config.appearance.backdrop.rgb[1],
    config.appearance.backdrop.rgb[2],
    config.appearance.backdrop.alpha,
  ],
  lift: {
    colour: backdropLiftColour(config),
    discSlots: applets.map((applet) => applet.slot),
  },
})

const flush = pillHeight - iconSize
const thickness = config.appearance.ringThickness
const radius = (iconSize - thickness) / 2
const shadow = config.appearance.textShadow

const CLOCK_GEOM = {
  dotCentre: 16 / 18,
  dotRadius: (1.3 * 0.75) / 18,
  centreDot: 3 / 18,
  hour: { r1: 11 / 18, r2: 15.5 / 18, t: 3 / 18 },
  minute: { r1: 10 / 18, r2: 16 / 18, t: 2 / 18 },
  second: { r1: 10.2 / 18, r2: 16.5 / 18, t: 1.275 / 18 },
  tick: { r1: 15 / 18, r2: 16.5 / 18, t: 1.275 / 18 },
}
const MINOR_TICK = {
  inset: 15.5 / 18,
  length: 0.85 / 18,
  t: 0.7 / 18,
  alpha: 0.65,
}
const CLEAN_GEOM = {
  dotCentre: 16 / 18,
  dotRadius: (1.5 * 0.75) / 18,
  centreDot: 3 / 18,
  hour: { r1: 12 / 18, r2: 15 / 18, t: 4 / 18 },
  minute: { r1: 8 / 18, r2: 16.5 / 18, t: 1.8 / 18 },
}

function drawDot(
  cx: number,
  cy: number,
  r: number,
  colour: { rgb: number[]; alpha: number },
  fade = 1,
): void {
  cr.setSourceRGBA(
    colour.rgb[0],
    colour.rgb[1],
    colour.rgb[2],
    colour.alpha * Math.max(0, Math.min(1, fade)),
  )
  cr.arc(cx, cy, r, 0, Math.PI * 2)
  cr.fill()
}

function drawNotch(
  cx: number,
  cy: number,
  angle: number,
  r1: number,
  r2: number,
  t: number,
  colour: { rgb: number[]; alpha: number },
  fade = 1,
): void {
  cr.save()
  cr.setLineWidth(t)
  cr.setLineCap(1)
  cr.setSourceRGBA(
    colour.rgb[0],
    colour.rgb[1],
    colour.rgb[2],
    colour.alpha * Math.max(0, Math.min(1, fade)),
  )
  cr.moveTo(cx + r1 * Math.cos(angle), cy + r1 * Math.sin(angle))
  cr.lineTo(cx + r2 * Math.cos(angle), cy + r2 * Math.sin(angle))
  cr.stroke()
  cr.restore()
}

function dialTime(hour: number, minute: number, second: number) {
  const minuteF = minute + second / 60
  return {
    second: second % 60,
    minute: minuteF,
    hour: (hour % 12) + minuteF / 60,
    hh: String(hour).padStart(2, "0"),
    mm: String(minute).padStart(2, "0"),
  }
}

function notchTicks(count: number, minorPerGap: number) {
  const gap = Math.max(0, Math.floor(minorPerGap)) + 1
  const ticks: { slot: number; major: boolean }[] = []
  for (let slot = 0; slot < count * gap; slot++) ticks.push({ slot, major: slot % gap === 0 })
  return ticks
}

function drawCaret(cx: number, cy: number, rotation: number): void {
  const gc = config.appearance.glyphColour
  const glyph = config.appearance.icons.overflow
  const fs = config.fonts.iconSize
  const family = config.fonts.family

  cr.save()
  cr.translate(cx + shadow.offset, cy + shadow.offset)
  cr.rotate(rotation)
  drawGlyph(
    config,
    cr,
    0,
    0,
    glyph,
    fs,
    [shadow.rgb[0], shadow.rgb[1], shadow.rgb[2], shadow.alpha],
    family,
    0,
  )
  cr.restore()

  cr.save()
  cr.translate(cx, cy)
  cr.rotate(rotation)
  drawGlyph(
    config,
    cr,
    0,
    0,
    glyph,
    fs,
    [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha],
    family,
    0,
  )
  cr.restore()
}

function drawClockFace(cx: number, cy: number, r: number): void {
  const time = dialTime(12, 0, 0)
  const clk = config.appearance.clock
  const shadowColour = { rgb: shadow.rgb, alpha: shadow.alpha }
  const drawShadowedDot = (
    x: number,
    y: number,
    dotR: number,
    colour: { rgb: number[]; alpha: number },
  ) => {
    drawDot(x + shadow.offset, y + shadow.offset, dotR, shadowColour)
    drawDot(x, y, dotR, colour)
  }
  const drawShadowedNotch = (
    angle: number,
    r1: number,
    r2: number,
    t: number,
    colour: { rgb: number[]; alpha: number },
  ) => {
    drawNotch(cx + shadow.offset, cy + shadow.offset, angle, r1, r2, t, shadowColour)
    drawNotch(cx, cy, angle, r1, r2, t, colour)
  }
  const drawRimTicks = (
    ticks: { slot: number; major: boolean }[],
    major: { r1: number; r2: number; t: number },
    minor: typeof MINOR_TICK,
    colourAt: (i: number) => { rgb: number[]; alpha: number } | null,
  ) => {
    const slots = Math.max(1, ticks.length)
    for (const tick of ticks) {
      const a = -Math.PI / 2 + tick.slot * ((Math.PI * 2) / slots)
      const colour = colourAt(tick.slot)
      if (colour === null) continue
      if (tick.major) {
        drawShadowedNotch(a, r * major.r1, r * major.r2, r * major.t, colour)
      } else {
        drawShadowedNotch(a, r * minor.inset, r * (minor.inset + minor.length), r * minor.t, {
          rgb: colour.rgb,
          alpha: colour.alpha * minor.alpha,
        })
      }
    }
  }
  const drawRimDots = (count: number, dotCentre: number, dotRadius: number) => {
    for (let i = 0; i < count; i++) {
      const a = -Math.PI / 2 + i * ((Math.PI * 2) / count)
      drawShadowedDot(
        cx + r * dotCentre * Math.cos(a),
        cy + r * dotCentre * Math.sin(a),
        r * dotRadius,
        clk.dot,
      )
    }
  }

  if (mode === "digital") {
    const g = CLOCK_GEOM
    const ticks = notchTicks(12, clk.minorTicksPerGap)
    drawRimTicks(ticks, g.tick, MINOR_TICK, () => clk.dot)
    drawShadowedNotch(
      -Math.PI / 2 + time.second * ((Math.PI * 2) / 60),
      r * g.second.r1,
      r * g.second.r2,
      r * g.second.t,
      clk.second,
    )
    const fs = config.fonts.labelSize
    const shadowAlpha = shadow.alpha
    const lines =
      state === "readout" ? ["72"] : layout === "one-line" ? [`${time.hh}:${time.mm}`] : [time.hh, time.mm]
    const c = clk.text
    lines.forEach((line, i) => {
      const y = lines.length === 1 ? cy : cy + (i === 0 ? -1 : 1) * fs * 0.55
      drawGlyph(
        config,
        cr,
        cx,
        y,
        line,
        fs,
        [c.rgb[0], c.rgb[1], c.rgb[2], c.alpha],
        config.fonts.family,
        shadowAlpha,
        1,
      )
    })
  } else if (mode === "clean") {
    const g = CLEAN_GEOM
    drawRimDots(4, g.dotCentre, g.dotRadius)
    drawShadowedDot(cx, cy, r * g.centreDot, clk.centre)
    drawShadowedNotch(
      -Math.PI / 2 + time.hour * ((Math.PI * 2) / 12),
      r * g.hour.r1,
      r * g.hour.r2,
      r * g.hour.t,
      clk.hour,
    )
    drawShadowedNotch(
      -Math.PI / 2 + time.minute * ((Math.PI * 2) / 60),
      r * g.minute.r1,
      r * g.minute.r2,
      r * g.minute.t,
      clk.minute,
    )
  } else {
    const g = CLOCK_GEOM
    const ticks = notchTicks(12, clk.minorTicksPerGap)
    drawRimTicks(ticks, g.tick, MINOR_TICK, () => clk.dot)
    drawShadowedDot(cx, cy, r * g.centreDot, clk.centre)
    drawShadowedNotch(
      -Math.PI / 2 + time.hour * ((Math.PI * 2) / 12),
      r * g.hour.r1,
      r * g.hour.r2,
      r * g.hour.t,
      clk.hour,
    )
    drawShadowedNotch(
      -Math.PI / 2 + time.minute * ((Math.PI * 2) / 60),
      r * g.minute.r1,
      r * g.minute.r2,
      r * g.minute.t,
      clk.minute,
    )
    drawShadowedNotch(
      -Math.PI / 2 + time.second * ((Math.PI * 2) / 60),
      r * g.second.r1,
      r * g.second.r2,
      r * g.second.t,
      clk.second,
    )
  }
}

for (const applet of applets) {
  cr.save()
  cr.translate(applet.slot, flush)
  const cx = iconSize / 2
  const cy = iconSize / 2
  drawDisc(config, cr, cx, cy, iconSize / 2)
  if (applet.kind === "clock") {
    if (state === "hover") drawCaret(cx, cy, 0)
    else if (state === "active") drawCaret(cx, cy, Math.PI / 2)
    else drawClockFace(cx, cy, iconSize / 2)
  } else if (applet.ring) {
    const colour: [number, number, number, number] = [
      applet.ring.rgb[0],
      applet.ring.rgb[1],
      applet.ring.rgb[2],
      applet.ring.alpha,
    ]
    drawRings(cr, cx, cy, radius, thickness, [{ start: 0, end: applet.value, colour }], 1)
    drawGlyph(
      config,
      cr,
      cx,
      cy,
      applet.glyph,
      config.fonts.iconSize,
      [0.9, 0.9, 0.9, 1],
      config.fonts.family,
      shadow.alpha,
    )
  } else {
    const gc = config.appearance.glyphColour
    drawGlyph(
      config,
      cr,
      cx,
      cy,
      applet.glyph,
      config.fonts.labelSize,
      [gc.rgb[0], gc.rgb[1], gc.rgb[2], gc.alpha],
      config.fonts.family,
      shadow.alpha,
    )
  }
  cr.restore()
}

surface.writeToPNG(outPath)
print(`rendered ${outPath} ${width * scale}x${height * scale}`)
