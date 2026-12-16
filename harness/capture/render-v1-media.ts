// Renders tinshell v1 media viewer window states through gtk4-broadwayd and
// Gsk.CairoRenderer. Generated still and animated fixtures are copied into the
// isolated scratch directory before opening.

import Gdk from "gi://Gdk?version=4.0"
import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"
import app from "ags/gtk4/app"
import { mediaCss } from "@apps/media/mount"
import { activeViewer, openPath, setActiveZoom } from "@apps/media/window"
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

const scenario = GLib.getenv("TINSHELL_HARNESS_SCENARIO") ?? "media-image"
const stillFixture = env("TINSHELL_HARNESS_MEDIA_STILL")
const animatedFixture = env("TINSHELL_HARNESS_MEDIA_ANIMATED")

const dataHome = GLib.get_user_data_dir()
const sourceDir = GLib.build_filenamev([dataHome, "fixtures", "media"])
GLib.mkdir_with_parents(sourceDir, 0o755)
const stillPath = GLib.build_filenamev([sourceDir, "still.png"])
const animatedPath = GLib.build_filenamev([sourceDir, "animated.gif"])
for (const [src, dst] of [
  [stillFixture, stillPath],
  [animatedFixture, animatedPath],
] as [string, string][]) {
  const [ok, bytes] = GLib.file_get_contents(src)
  if (!ok) throw new Error(`cannot read media fixture ${src}`)
  GLib.file_set_contents(dst, bytes as any)
}

try {
  app.register(null)
} catch (e) {
  print(`app register: ${e}`)
}
Gtk.init()
const display = Gdk.Display.get_default()
if (!display) throw new Error("no Gdk display")
const provider = new Gtk.CssProvider()
provider.load_from_string(mediaCss)
Gtk.StyleContext.add_provider_for_display(
  display,
  provider,
  Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION,
)
let mediaPath = stillPath
if (scenario === "media-image" || scenario === "media-zoom-in" || scenario === "media-zoom-out") {
  mediaPath = stillPath
} else if (scenario === "media-animated") {
  mediaPath = animatedPath
} else {
  throw new Error(`unknown media scenario ${scenario}`)
}

const refused = openPath(mediaPath)
if (refused !== null) throw new Error(`media refused ${mediaPath}: ${refused}`)
const surface = activeViewer()
if (!surface) throw new Error("media viewer was not created")
const win = surface.win
prepareHeadlessWindow(win)

for (let i = 0; i < 40; i++) {
  await delay(100)
  if (win.get_mapped() && win.get_width() > 0) break
}
await delay(700)

if (scenario === "media-zoom-in") setActiveZoom("in")
else if (scenario === "media-zoom-out") setActiveZoom("out")

await delay(400)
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
