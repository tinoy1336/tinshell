/**
 * common/applets/panel-auto-close — the close path for a panel nothing else
 * will close.
 *
 * OWNER: the HOST process. Every input is host state — whether a panel is open
 * and what opened it (panel-hub's open/close notifications and its PanelOrigin),
 * what "the cursor left" means for each applet core (panel-hub's leave-eval
 * registry, filled by common/applets/shared/create-applet-core), and the
 * machine-wide tablet state (the applets backend's tablet domain, reaching the
 * host through the applet backend contract; the dock hosts the backend and
 * reads it directly, the greeter reads it over its transport).
 *
 * TWO inputs arm a close, because both leave a panel with no cursor to leave it:
 *
 *  - TABLET MODE is on. No pointer exists at all, so a `timing.tabletCloseMs`
 *    timer arms while a panel is open.
 *  - A TOUCHSCREEN opened the panel (`origin === "touch"`). A finger on the
 *    screen produces touch events, not pointer events: the cursor never moves
 *    and the widget's leave — the only close signal a pointer-opened panel
 *    has — never arrives. Its own `timing.touchCloseMs` timer arms, whatever
 *    the convertible switch says, so a laptop with the hinge open still closes.
 *
 * A touchpad or a mouse moves the real pointer, whose leave closes the panel
 * the normal way, so a pointer-opened panel arms nothing.
 *
 * On expiry the timer SIMULATES a cursor-leave on every applet window
 * (`simulateLeaveAll`), which re-runs each core's leave-grace evaluation with
 * the same guards a real leave has: the real pointer inside keeps it open, a
 * held drag keeps it open, a keepOpen pin keeps it open. The overflow reveal
 * session then collapses via overflowIdle and the clock recovers through its
 * own reappear timer — the timeout behaves exactly like moving the cursor off
 * the applet.
 *
 * The timer RE-ARMS on expiry while a guard keeps the panel open (the tablet
 * domain reports edges, not ticks, so the repeat has to live here), and closes
 * or tablet-off cancels it.
 *
 * A finger interacting with the panel restarts the span through
 * `noteTouchInteraction`, because a deadline that counts from the open would
 * close a panel the user is still working through — a selected option included,
 * since nothing else can reopen it once a finger is the only input.
 */
import GLib from "gi://GLib"
import type { AppletBackend } from "./backend"
import { onPanelOpenChange, type PanelOrigin, simulateLeaveAll } from "./panel-hub"

interface PanelAutoCloseOptions {
  /** The host's tablet domain (the applet backend contract). */
  tablet: AppletBackend["tablet"]
  /** Tablet-mode close span in ms (config.timing.tabletCloseMs); <= 0 disables. */
  tabletCloseMs: number
  /** Touch-opened panel close span in ms (config.timing.touchCloseMs); <= 0
   *  disables it, which is the only way to get the old behaviour back. */
  touchCloseMs: number
}

let started = false
let tabletMs = 0
let touchMs = 0
let panelOpen = false
let origin: PanelOrigin = "pointer"
let tabletOn = false
let timerId: number | null = null
let timerDelay = 0
let fired = 0

/** Which close span applies, or null when the panel has its own natural close
 *  path (a pointer-opened panel outside tablet mode). Tablet mode wins because
 *  it is the state with no cursor at all. */
export function autoCloseDelay(
  panelOrigin: PanelOrigin,
  tablet: boolean,
  spans: { tabletMs: number; touchMs: number },
): number | null {
  if (tablet && spans.tabletMs > 0) return spans.tabletMs
  if (panelOrigin === "touch" && spans.touchMs > 0) return spans.touchMs
  return null
}

function clearTimer(): void {
  if (timerId !== null) {
    GLib.source_remove(timerId)
    timerId = null
  }
  timerDelay = 0
}

function arm(delay: number): void {
  timerDelay = delay
  timerId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, delay, () => {
    timerId = null
    fired++
    print(`[panel-auto-close] ${delay}ms expired — simulating cursor-leave on all applets`)
    simulateLeaveAll()
    // Re-arm while a guard held the panel open (pointer inside, drag, pin).
    if (panelOpen) evaluate()
    return GLib.SOURCE_REMOVE
  })
}

/** Re-evaluate the timer after any input changed. */
function evaluate(): void {
  const delay = autoCloseDelay(origin, tabletOn, { tabletMs, touchMs })
  if (!panelOpen || delay === null) {
    clearTimer()
    return
  }
  if (timerId !== null && timerDelay === delay) return
  clearTimer()
  arm(delay)
}

/** Restart the close span from now: a finger just interacted with the panel,
 *  so the deadline counts from this touch rather than from the open (or the
 *  option selected a moment ago). Returns true when a span applies and was
 *  re-armed — false when the open panel has no timed close path of its own, in
 *  which case the caller keeps its normal behaviour. */
export function noteTouchInteraction(): boolean {
  if (!panelOpen) return false
  const delay = autoCloseDelay(origin, tabletOn, { tabletMs, touchMs })
  if (delay === null) return false
  clearTimer()
  arm(delay)
  return true
}

/** Wire the policy for one host (idempotent). */
export function startPanelAutoClose(opts: PanelAutoCloseOptions): void {
  if (started) return
  started = true
  tabletMs = opts.tabletCloseMs
  touchMs = opts.touchCloseMs
  onPanelOpenChange((open, panelOrigin) => {
    panelOpen = open
    origin = panelOrigin
    evaluate()
  })
  opts.tablet.onTabletChange((tablet) => {
    tabletOn = tablet
    evaluate()
  })
}

/** Introspection for the host's tablet debug request — the probe for whether
 *  the policy is live in THIS process (`dock tablet get`). */
export function panelAutoCloseInfo(): string {
  return (
    `panelOpen=${panelOpen ? 1 : 0} origin=${origin} tablet=${tabletOn ? 1 : 0}` +
    ` panelCloseTimer=${timerId !== null ? `armed(${timerDelay})` : "idle"}` +
    ` tabletCloseMs=${tabletMs} touchCloseMs=${touchMs} panelCloseFired=${fired}`
  )
}
