// Manual frame clock for deterministic animation captures. Tick callbacks
// registered through Gtk.Widget.add_tick_callback are queued instead of
// scheduled, and GLib.get_monotonic_time reads a pinned microsecond clock.

import GLib from "gi://GLib"
import Gtk from "gi://Gtk?version=4.0"

interface PendingTick {
  widget: object
  callback: (widget: object, clock: { get_frame_time: () => number }) => boolean
}

export interface FrameDriver {
  setClockUs(us: number): void
  pump(us: number): number
  pending(): number
  restore(): void
}

export function createFrameDriver(startUs: number): FrameDriver {
  let clockUs = startUs
  const pending = new Map<number, PendingTick>()
  let nextId = 1
  const proto = Gtk.Widget.prototype as any
  const realAdd = proto.add_tick_callback
  const realRemove = proto.remove_tick_callback
  const realMonotonic = GLib.get_monotonic_time
  proto.add_tick_callback = function (callback: any): number {
    const id = nextId++
    pending.set(id, { widget: this, callback })
    return id
  }
  proto.remove_tick_callback = function (id: number): void {
    pending.delete(id)
  }
  GLib.get_monotonic_time = () => clockUs
  return {
    setClockUs(us: number): void {
      clockUs = us
    },
    pump(us: number): number {
      clockUs = us
      let ran = 0
      for (const [id, entry] of [...pending]) {
        if (!pending.has(id)) continue
        ran++
        const clock = { get_frame_time: () => clockUs }
        const keep = entry.callback(entry.widget, clock)
        if (!keep) pending.delete(id)
      }
      return ran
    },
    pending: () => pending.size,
    restore(): void {
      proto.add_tick_callback = realAdd
      proto.remove_tick_callback = realRemove
      GLib.get_monotonic_time = realMonotonic
      pending.clear()
    },
  }
}
