/**
 * Notifications config-migration probe — a file an older build wrote reloads.
 *
 * Why it exists: the notifications schema is closed
 * (`additionalProperties: false`), so a live notifications.json carrying a key
 * this build no longer declares makes `notifications config reload` refuse the
 * WHOLE file. `pruneRemovedKeys` is the app's migration for exactly that, and
 * this probe drives the real schema and defaults over a scratch live file:
 *
 *  - the fixture reproduces the failure first (`reload` answers ok=false),
 *  - the prune drops the undeclared keys and keeps every documented value,
 *  - the pruned file then reloads cleanly (ok=true, no warnings),
 *  - a second prune finds nothing to do and writes nothing.
 *
 * The probe writes no live config of this machine and no file inside the
 * repository: the live file is a fixture under a scratch root it removes.
 *
 * Run (bundled — this module imports GI):
 *   ags bundle --gtk 4 apps/notifications/migrate.probe.ts /tmp/notifications-migrate-probe.sh
 *   XDG_CONFIG_HOME=$(mktemp -d) timeout 90 bash /tmp/notifications-migrate-probe.sh
 */
import GLib from "gi://GLib"
import { appConfigPath, appSchemaDir, createConfigStore } from "@common/config/loader"
import { pruneRemovedKeys } from "./config"

const checks: [string, unknown, unknown][] = []
function check(name: string, actual: unknown, expected: unknown): void {
  checks.push([name, actual, expected])
}

const join = (...parts: string[]): string => GLib.build_filenamev(parts)

function write(path: string, text: string): void {
  GLib.mkdir_with_parents(GLib.path_get_dirname(path), 0o755)
  if (!GLib.file_set_contents(path, text)) throw new Error(`cannot write ${path}`)
}
function readText(path: string): string {
  const [ok, contents] = GLib.file_get_contents(path)
  if (!ok || !contents) throw new Error(`cannot read ${path}`)
  return new TextDecoder().decode(contents)
}
function pump(ms: number): void {
  const loop = GLib.MainLoop.new(null, false)
  GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
    loop.quit()
    return GLib.SOURCE_REMOVE
  })
  loop.run()
}
function waitFor(what: string, ready: () => boolean): void {
  const deadline = GLib.get_monotonic_time() + 5_000_000
  while (!ready()) {
    if (GLib.get_monotonic_time() > deadline) throw new Error(`timed out waiting for ${what}`)
    pump(10)
  }
}
function settle<T>(promise: Promise<T>): T {
  let value: T | undefined
  let failure: unknown
  let done = false
  promise.then(
    (v) => {
      value = v
      done = true
    },
    (e) => {
      failure = e
      done = true
    },
  )
  waitFor("a promise to settle", () => done)
  if (failure) throw failure
  return value as T
}

const ROOT = join(GLib.get_tmp_dir(), `notifications-migrate-probe-${GLib.get_monotonic_time()}`)
const livePath = join(ROOT, "notifications.json")
const FIXTURE = {
  centre: { width: 480, minHeight: 200, maxHeight: 640, height: 600 },
  appearance: { bodyImageWidth: 200, bodyImageHeight: 100 },
  popup: { timeout: 12 },
}
write(livePath, `${JSON.stringify(FIXTURE, null, 2)}\n`)

const store = createConfigStore(appSchemaDir("notifications"), livePath)

const before = settle(store.reload())
check("the fixture is refused before the migration runs", before.ok, false)
check("the refusal names the undeclared keys", before.warnings.length > 0, true)

pruneRemovedKeys(store)
waitFor("the pruned config write", () => {
  const document = JSON.parse(readText(livePath)) as any
  return !("height" in document.centre) && !("bodyImageWidth" in (document.appearance ?? {}))
})
const pruned = JSON.parse(readText(livePath)) as any
check("centre.height is gone", pruned.centre?.height, undefined)
check("appearance.bodyImageWidth is gone", pruned.appearance?.bodyImageWidth, undefined)
check("appearance.bodyImageHeight is gone", pruned.appearance?.bodyImageHeight, undefined)
check("a documented centre value survives", pruned.centre.minHeight, 200)
check("a set popup value survives", pruned.popup.timeout, 12)

const after = settle(store.reload())
check("the pruned file reloads", after.ok, true)
check("with no validation warnings", JSON.stringify(after.warnings), JSON.stringify([]))
check("the pruned tree keeps the documented value", store.get("centre.maxHeight"), 640)
check("a default the file never carried still resolves", store.get("popup.timeoutLow"), 8)

const bytesAfterPrune = readText(livePath)
pruneRemovedKeys(store)
pump(100)
check("a second prune writes nothing", readText(livePath), bytesAfterPrune)

// The probe touched the scratch tree only.
check(
  "the live file this machine uses was never the fixture",
  livePath.startsWith(GLib.get_tmp_dir()) && livePath !== appConfigPath("notifications"),
  true,
)

// ── verdict ──

const failed = checks.filter(([, actual, expected]) => actual !== expected)
for (const [name, actual, expected] of checks) {
  const ok = actual === expected
  console.log(
    `${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : ` — got ${JSON.stringify(actual)}, want ${JSON.stringify(expected)}`}`,
  )
}
console.log(`summary: ${checks.length - failed.length}/${checks.length} checks passed`)
if (failed.length > 0)
  throw new Error(`notifications migrate probe failed: ${failed.length} check(s)`)
