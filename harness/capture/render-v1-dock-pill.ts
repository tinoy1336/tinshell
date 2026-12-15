// Renders the tinshell v1 dock pill paint functions to a transparent ARGB32
// surface. Inputs come from the pinned config fixture and the scenario values
// below; the paint functions come from the tinshell v1 tree unchanged.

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
const [ok, bytes] = GLib.file_get_contents(configPath)
if (!ok) throw new Error(`cannot read config fixture ${configPath}`)
const config = JSON.parse(new TextDecoder().decode(bytes))

const iconSize = config.layout.iconSize
const pillHeight = config.layout.pillHeight
const spacing = config.layout.spacing
const width = 3 * iconSize + 2 * spacing
const height = pillHeight
const scale = 2

const applets = [
  { kind: "volume", slot: 0, value: 72, glyph: config.appearance.icons.volumeHigh, ring: config.appearance.ringColours.volume },
  { kind: "brightness", slot: iconSize + spacing, value: 60, glyph: config.appearance.icons.brightness, ring: config.appearance.ringColours.brightness },
  { kind: "workspaces", slot: 2 * (iconSize + spacing), value: 3, glyph: "3", ring: null },
]

setDiscOverBackdrop(true)

const surface = new cairo.ImageSurface(cairo.Format.ARGB32, width * scale, height * scale)
const cr = new cairo.Context(surface)
cr.scale(scale, scale)

const stripEnd = width
drawPillBackdrop(cr, {
  geometry: {
    growAxis: "y",
    growDir: -1,
    iconSize,
    pillHeight,
  },
  strip: { a: 0, b: stripEnd },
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

for (const applet of applets) {
  cr.save()
  cr.translate(applet.slot, flush)
  const cx = iconSize / 2
  const cy = iconSize / 2
  drawDisc(config, cr, cx, cy, iconSize / 2)
  if (applet.ring) {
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
      undefined,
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
      undefined,
      shadow.alpha,
    )
  }
  cr.restore()
}

surface.writeToPNG(outPath)
print(`rendered ${outPath} ${width * scale}x${height * scale}`)
