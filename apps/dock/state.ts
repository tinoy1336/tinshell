/**
 * dock state — the dock's runtime intent, in the shared state store
 * (`~/.local/state/tinshell/apps/dock/state.json`).
 *
 * Two values live here and neither is configuration:
 *
 *  - `overflowMode` — where the row's hidden applets go (`auto`/`show`/`hide`),
 *    flipped from the overflow dial and by the reveal session.
 *  - `position` — which of the 12 placements the band rests at. It is set by
 *    dragging the dock, so the file a save touches is the state store; the
 *    config document records durable preferences only.
 *
 * `migrateLegacyPosition` carries a `layout.position` from a pre-state config
 * file across once and prunes it, because the dock config schema is closed and
 * a leftover key would make `dock config reload` refuse the whole file.
 */
import { POSITIONS } from "@common/applets/layout"
import type { ConfigStore } from "@common/config/loader"
import { createStateStore } from "@common/state"

export type DockPosition = (typeof POSITIONS)[number]
export type OverflowMode = "auto" | "show" | "hide"

const positionNames = new Set<string>(POSITIONS)

function isDockPosition(v: unknown): v is DockPosition {
  return typeof v === "string" && positionNames.has(v)
}

function isOverflowMode(v: unknown): v is OverflowMode {
  return v === "auto" || v === "show" || v === "hide"
}

/** The dock's persisted runtime state. */
export const dockState = createStateStore<"overflowMode" | "position">({
  app: "dock",
  version: 1,
  keys: { overflowMode: isOverflowMode, position: isDockPosition },
})

/** The shipped placement, used until a drag records one. */
const DEFAULT_POSITION: DockPosition = "top-right"

/** The placement the band builds at. A real stored value always beats the
 *  default; a hand-edited state file cannot put an unknown string in its
 *  place, because the store drops values that fail their validator. */
export function dockPosition(): DockPosition {
  const stored = dockState.get("position")
  return isDockPosition(stored) ? stored : DEFAULT_POSITION
}

/** Persist the placement a drag committed. */
export function setDockPosition(position: DockPosition): void {
  dockState.set("position", position)
}

/**
 * Carry `layout.position` from the config file across into the state store,
 * then drop the key from the live tree.
 *
 * The store's own value wins when it has one; otherwise the config key is
 * copied across, so the band stays where the user dragged it. The prune uses
 * the primitives the app's config path already uses (`applyToLive` + the
 * serialized write chain) and is idempotent: a file with no `layout.position`
 * is left untouched and nothing is written.
 *
 * Called from `dockMount`, the dock app's own mount: no process that merely
 * reads something from this app writes its config.
 */
export function migrateLegacyPosition(store: ConfigStore): void {
  if (!isDockPosition(dockState.get("position"))) {
    const legacy = store.get("layout.position")
    if (isDockPosition(legacy)) dockState.set("position", legacy)
  }
  const live = store.config
  const layout = live?.layout
  if (!layout || typeof layout !== "object" || !("position" in layout)) return
  const clone = JSON.parse(JSON.stringify(live))
  delete clone.layout.position
  store.applyToLive(clone)
  void store.queueWrite(clone)
}
