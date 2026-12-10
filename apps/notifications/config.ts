/**
 * Notifications config — the notifications app's OWN store
 * (apps/notifications/config.{defaults,schema,json}).
 *
 * This module owns its config store (createConfigStore — no shared surface
 * registry). Exposes the app's API surface (`get`, `set`, `reloadConfig()`,
 * `store`). Reads are always direct property accesses on the live config
 * object — never cache, since `config set` mutates it in place.
 */
import {
  appConfigPath,
  appSchemaDir,
  type ConfigStore,
  createConfigStore,
} from "@common/config/loader"

/** The store (onConfigChanged fires only on notifications changes). */
export const store: ConfigStore = createConfigStore(
  appSchemaDir("notifications"),
  appConfigPath("notifications"),
)

/** Read a value by dotted path, e.g. get("popup.timeout", 10). */
export function get<T = any>(path: string, fallback?: T): T {
  const v = store.get(path)
  return (v === undefined ? fallback : v) as T
}

/**
 * Set a dotted-path value in the live config and persist it. Validates the
 * value against the schema; on rejection returns {ok:false,error}.
 */
export function set(path: string, value: any): { ok: boolean; error?: string } {
  return store.set(path, value)
}

/** Re-read config.json + validate (atomic). */
export function reloadConfig(): Promise<void> {
  return store.reload().then((r) => {
    if (!r.ok) console.warn(`config reload failed: ${r.error}`)
  })
}

/** Config keys this app no longer declares. `centre.height` was a fixed
 *  centre height (the surface now follows its content between `centre.minHeight`
 *  and `centre.maxHeight`); `appearance.bodyImageWidth` and
 *  `appearance.bodyImageHeight` bounded a body-thumbnail box that no longer
 *  exists. */
const REMOVED_KEYS: [string, string][] = [
  ["centre", "height"],
  ["appearance", "bodyImageWidth"],
  ["appearance", "bodyImageHeight"],
]

/**
 * Drop the config keys this app no longer declares.
 *
 * The root schema is closed (`additionalProperties: false`), so a live
 * notifications.json that still carries one of them makes the next
 * `notifications config reload` refuse the whole file — which is what a file
 * written by an older build does. Uses the primitives the app's own config
 * path already uses (`applyToLive` + the serialized write chain) and is
 * idempotent: a file with none of them is left untouched and nothing is
 * written.
 *
 * Called from the app's own mount, so a process that merely imports a function
 * from this app (the dock's screengrab menu) never writes its config. Takes
 * the store to prune because the check beside this module builds its own store
 * over a scratch file.
 */
export function pruneRemovedKeys(target: ConfigStore): void {
  const live = target.all()
  const present = REMOVED_KEYS.filter(([group, key]) => {
    const node = live?.[group]
    return node && typeof node === "object" && key in node
  })
  if (present.length === 0) return
  const clone = JSON.parse(JSON.stringify(live))
  for (const [group, key] of present) delete clone[group][key]
  target.applyToLive(clone)
  void target.queueWrite(clone)
}
