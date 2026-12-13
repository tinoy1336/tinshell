/**
 * host.ts — the substrate PORT the shared applet renderer
 * (common/applets/surface/surface.ts) runs on.
 *
 * ONE renderer, two substrates:
 *   - the dock (apps/dock) — a layer-shell window: the renderer's Gtk.Fixed is
 *     the window's child, a geometry change resizes the window and moves its
 *     row-start margin, and pointer delivery is bounded by a wl_surface input
 *     region (the discs + panel stadiums union, plus the bar band the dock
 *     absorbs);
 *   - the greeter strip (apps/greeter) — an embedded widget: the fixed is a
 *     child of the strip container, a geometry change sizes that container,
 *     and GTK's own pick bounds delivery across the whole row rect (the strip
 *     has no surface of its own), so the renderer's router enforces the
 *     capture geometry itself.
 *
 * Every member here is something those two genuinely do differently. Nothing
 * in this port carries appearance values, layout math, panel wiring or
 * backdrop paint — all of that is the renderer's. The renderer takes the host
 * as a plain parameter (`createAppletSurface({ geometry, config, host })`), so
 * no host is reached through a module global.
 */

import Gdk from "gi://Gdk"
import type { CairoRegion } from "@common/applets/utils/row-region"
import { Gtk } from "ags/gtk4"

/** Raw pointer events, already mapped into the renderer's coordinate space
 *  (surface-local: row-axis band offsets + grow axis from the grow edge). The
 *  renderer's router applies every semantic (hit-test, open suppression,
 *  pending-enter promotion, indicator latching). */
export interface AppletSurfacePointer {
  enter: (x: number, y: number, fromTouch: boolean) => void
  motion: (x: number, y: number, fromTouch: boolean) => void
  /** A press inside the host's bounds — the touch tap-to-open path. `fromTouch`
   *  is true when the press came from the SCREEN rather than a pointer: a
   *  touchscreen tap never moves the cursor, so nothing will ever report the
   *  pointer leaving and every touch-opened panel needs its own close path. */
  press: (x: number, y: number, fromTouch: boolean) => void
  /** The button release, at the position it happened. A gesture holds the
   *  pointer, so the crossing machinery may never deliver the motion beyond the
   *  widget boundary; the release is then the only position sample left, and the
   *  router re-runs the crossing on it (a press inside + release outside must
   *  still produce the leave a panel closes on). */
  release: (x: number, y: number, fromTouch: boolean) => void
  /** The pointer left the host's bounds. `fromTouch` marks the crossing a finger
   *  produces: GDK emulates one from the screen's logical device when the touch
   *  ends, and the cursor never moved, so it must not clear the cursor's
   *  position. */
  leave: (fromTouch: boolean) => void
  /** Drop the recorded cursor position without ending a crossing. A screen
   *  device's emulated pointer was recorded as the cursor's until that device
   *  was known to be the screen's. */
  forgetPointer: () => void
}

/** Wire a substrate's pointer source: one row-level EventControllerMotion plus
 *  a GestureClick forward enter/leave/motion/press into the renderer's router in
 *  surface-local coordinates. `target` is whatever receives the events for that
 *  substrate — the dock's layer window, the greeter's strip container — which is
 *  why the wiring is shared here and only the target differs. */
export function connectSurfacePointer(target: Gtk.Widget, sink: AppletSurfacePointer): void {
  const motion = new Gtk.EventControllerMotion()
  // ── Telling a finger from a cursor ──
  // A screen touch reaches GTK through two doors. The touch itself is
  // GDK_TOUCH_BEGIN / _UPDATE / _END / _CANCEL. Everything else a finger does
  // arrives EMULATED: GDK builds a crossing and GDK_MOTION_NOTIFY from the
  // seat's own logical touch device, which is exactly what an
  // EventControllerMotion listens for, so the event type alone files a finger's
  // drag as a mouse's and its point then counts as a parked cursor.
  //
  // The DEVICE is the reliable half: those emulated events are built from the
  // same logical device the touch events carry, so a device that produced a
  // touch event is the screen's for the rest of the process, whatever type its
  // later events arrive as. A real touchscreen device is known by its source.
  const screenDevices: Gdk.Device[] = []
  const learn = (device: Gdk.Device | null): void => {
    if (!device || screenDevices.includes(device)) return
    screenDevices.push(device)
    // Samples this device already delivered were filed as the cursor's. They are
    // its emulated pointer, so the point it left behind is not where the cursor
    // rests — retract it rather than leave a finger's position answering for one.
    sink.forgetPointer()
  }
  const isTouch = (c: any): boolean => {
    const device: Gdk.Device | null = c?.get_current_event_device?.() ?? null
    const type = c?.get_current_event?.()?.get_event_type?.()
    const touchEvent =
      type === Gdk.EventType.TOUCH_BEGIN ||
      type === Gdk.EventType.TOUCH_UPDATE ||
      type === Gdk.EventType.TOUCH_END ||
      type === Gdk.EventType.TOUCH_CANCEL
    if (touchEvent || device?.get_source?.() === Gdk.InputSource.TOUCHSCREEN) {
      learn(device)
      return true
    }
    if (device && screenDevices.includes(device)) return true
    return false
  }
  motion.connect("enter", (c: any, x: number, y: number) => sink.enter(x, y, isTouch(c)))
  motion.connect("motion", (c: any, x: number, y: number) => sink.motion(x, y, isTouch(c)))
  motion.connect("leave", (c: any) => sink.leave(isTouch(c)))
  target.add_controller(motion)

  const click = new Gtk.GestureClick()
  click.connect("pressed", (c: any, _n: number, x: number, y: number) => {
    sink.press(x, y, isTouch(c))
  })
  click.connect("released", (c: any, _n: number, x: number, y: number) => {
    // The release position is the last sample a gesture gives us: motion stops
    // at the widget boundary while the sequence is held.
    sink.release(x, y, isTouch(c))
  })
  target.add_controller(click)
}

export interface AppletSurfaceHost {
  /** The hosting window: the dock's layer window, the greeter's window. The
   *  applet bindings hand it to the applet cores (panel Escape target) and
   *  applets read host-specific props off it (the dock's window carries
   *  `gdkmonitor`). */
  window: Gtk.Window
  /** Attach the renderer's row widget (its Gtk.Fixed: backdrop + icons +
   *  panel overlays) to the substrate. */
  mountRow: (row: Gtk.Fixed) => void
  /** Apply the surface extent: the row-axis band length × the grow-axis band
   *  height (layout.pillHeight — the band hosts open panels). */
  setExtent: (row: number, grow: number) => void
  /** Apply the row-axis band start within the host. The dock writes the
   *  margin of the edge its row axis is anchored to (the band start itself for
   *  a centred or start-aligned dock, the config margin for a flush-end one);
   *  an embedded strip container centres itself and no-ops. */
  setRowStart: (start: number) => void
  /** Apply the pointer input region (null = clear). Returns true when the
   *  region is handled — set on the surface, or deliberately not applicable
   *  for this substrate (a widget host uses GTK pick) — and false when it
   *  could not be applied YET (the dock's window has no wl_surface before
   *  realize), in which case the renderer re-issues it on the next geometry
   *  change (its map leg included). */
  setInputRegion: (region: CairoRegion | null) => boolean
  /** Does this substrate's bar BAND absorb pointer input across the whole row
   *  — is it a hit target in its own right? The dock's layer-shell band sits
   *  over the desktop, so a press on the bar must land on the surface instead
   *  of falling through to the layer below: true. An embedded strip inside the
   *  host's own window (the greeter) has nothing behind it to shield: false,
   *  and only the discs and the open panels' pills capture — the band above
   *  the icons and the discs' square corners stay inert.
   *
   *  This is also the capture model of a substrate with NO input region of its
   *  own: the renderer's router enforces the region geometry either way (see
   *  common/applets/utils/row-region.ts), so an embedded host that cannot clip
   *  delivery captures exactly the same pixels a layer surface does.
   *
   *  Default: true (the layer-surface model the dock is built on). */
  captureBand?: boolean
  /** Current bounds in the same coordinate space pointer events arrive in —
   *  the renderer drops out-of-bounds (synthetic) events against them. */
  bounds: () => { w: number; h: number }
  /** Wire the substrate's pointer source. The dock attaches the controllers
   *  to its layer window; the greeter attaches them to the strip container. */
  connectPointer: (sink: AppletSurfacePointer) => void
  /** Commit pending host state (the dock repaints its layer window so a
   *  changed input region reaches the compositor). */
  repaint: () => void
}
