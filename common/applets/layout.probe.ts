/**
 * layout.probe — reproducible probe for the overflow caret's angles
 * (common/applets/layout.ts, overflowCaretAngles).
 *
 * The caret points into the screen at rest and swings 90° to face where the
 * parked applets fan out. It keyed that swing off the screen edge alone, so a
 * corner dock pointed it at the edge instead of at its own icons: a
 * bottom-right dock's hidden applets fan LEFT (computeOffsetsFor fans toward
 * the row start for a flush-end dock), while the caret turned right. These
 * cases pin the direction per position and the 90°-sweep property.
 *
 * Run:  bash scripts/check-probes.sh
 */
import { type DockGeometry, overflowCaretAngles } from "./layout"

const checks: [string, boolean][] = []
const expect = (name: string, ok: boolean): void => {
  checks.push([name, ok])
}
const angle = (position: string): { resting: number; reveal: number } => {
  const dg = {
    position,
    rowAxis: position.startsWith("left") || position.startsWith("right") ? "y" : "x",
    rowAlign: position.endsWith("middle")
      ? "center"
      : position.endsWith("right") || position.endsWith("bottom")
        ? "end"
        : "start",
  } as Pick<DockGeometry, "position" | "rowAxis" | "rowAlign">
  return overflowCaretAngles(dg)
}
const close = (a: number, b: number): boolean =>
  Math.abs(((a - b + Math.PI * 3) % (Math.PI * 2)) - Math.PI) < 1e-6
const RIGHT = Math.PI / 2
const LEFT = -Math.PI / 2
const UP = 0
const DOWN = Math.PI

// bottom family: caret rests pointing up (into the screen)
expect("bottom-middle rests up", close(angle("bottom-middle").resting, UP))
expect("bottom-middle faces right", close(angle("bottom-middle").reveal, RIGHT))
expect("bottom-left faces right", close(angle("bottom-left").reveal, RIGHT))
expect("bottom-right faces LEFT", close(angle("bottom-right").reveal, LEFT))

// top family: rests pointing down
expect("top-middle rests down", close(angle("top-middle").resting, DOWN))
expect("top-left faces right", close(angle("top-left").reveal, RIGHT))
expect("top-right faces LEFT", close(angle("top-right").reveal, LEFT))

// vertical docks: rest pointing into the screen, fan along the row
expect("left-middle rests right", close(angle("left-middle").resting, RIGHT))
expect("left-middle faces down", close(angle("left-middle").reveal, DOWN))
expect("left-top faces down", close(angle("left-top").reveal, DOWN))
expect("left-bottom faces up", close(angle("left-bottom").reveal, UP))
expect("right-middle rests left", close(angle("right-middle").resting, LEFT))
expect("right-middle faces down", close(angle("right-middle").reveal, DOWN))
expect("right-bottom faces up", close(angle("right-bottom").reveal, UP))

// the swing is always a clean quarter turn, never a 270° sweep
for (const p of [
  "bottom-middle",
  "bottom-left",
  "bottom-right",
  "top-left",
  "top-right",
  "left-top",
  "left-bottom",
  "right-top",
  "right-bottom",
]) {
  const a = angle(p)
  expect(`${p} swings 90°`, Math.abs(Math.abs(a.reveal - a.resting) - Math.PI / 2) < 1e-6)
}

const failed = checks.filter(([, ok]) => !ok)
for (const [name, ok] of checks) console.log(`${ok ? "ok  " : "FAIL"} ${name}`)
console.log(`summary: ${checks.length - failed.length}/${checks.length} checks passed`)
if (failed.length > 0) throw new Error(`layout probe failed: ${failed.length} check(s)`)
