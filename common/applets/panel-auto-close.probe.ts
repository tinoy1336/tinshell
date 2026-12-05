/**
 * panel-auto-close.probe — reproducible probe for the panel auto-close span
 * (common/applets/panel-auto-close.ts).
 *
 * The module owns GLib timers, so this probe runs in the bundled tier. What it
 * pins is the decision every timer in it is armed from: a pointer-opened panel
 * outside tablet mode has its natural close path (the pointer's leave) and must
 * arm NOTHING, while a panel a SCREEN TOUCH opened has no leave coming and must
 * always arm. The defect it exists for: a finger on the dock opened a panel that
 * waited for a cursor-leave event that Wayland never sends.
 *
 * Run:  bash scripts/check-probes.sh
 */
import { autoCloseDelay } from "./panel-auto-close"

const checks: [string, string, string][] = []
const span = (name: string, got: number | null, want: string): void => {
  checks.push([name, String(got), want])
}
const spans = { tabletMs: 3000, touchMs: 5000 }

span("a mouse-opened panel arms nothing", autoCloseDelay("pointer", false, spans), "null")
span("a screen-touch panel closes on touchCloseMs", autoCloseDelay("touch", false, spans), "5000")
span("tablet mode closes a pointer-opened panel", autoCloseDelay("pointer", true, spans), "3000")
span("tablet mode keeps its own span for a touch", autoCloseDelay("touch", true, spans), "3000")
span(
  "touchCloseMs = 0 disables the touch close",
  autoCloseDelay("touch", false, { tabletMs: 3000, touchMs: 0 }),
  "null",
)
span(
  "tabletCloseMs = 0 falls back to the touch span",
  autoCloseDelay("touch", true, { tabletMs: 0, touchMs: 5000 }),
  "5000",
)
span(
  "both spans disabled arms nothing",
  autoCloseDelay("touch", true, { tabletMs: 0, touchMs: 0 }),
  "null",
)

const failed = checks.filter(([, actual, expected]) => actual !== expected)
for (const [name, actual, expected] of checks) {
  const ok = actual === expected
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : ` — got ${actual}, want ${expected}`}`)
}
console.log(`summary: ${checks.length - failed.length}/${checks.length} checks passed`)
if (failed.length > 0) throw new Error(`panel-auto-close probe failed: ${failed.length} check(s)`)
