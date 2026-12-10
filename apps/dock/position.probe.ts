/**
 * Dock placement probe — `layout.position` belongs to the state store.
 *
 * Why it exists: the dock position is set by dragging the band, so it is UI
 * intent rather than a durable preference: the config document must stop
 * carrying it, and a live config file an older build wrote still has to be
 * read once and then cleaned. This probe drives the REAL dock schema and
 * defaults over a scratch live file, so it proves:
 *
 *  - a `layout.position` in the file is adopted into the dock state store,
 *  - the key is then pruned from the file, with the rest of the layout intact,
 *  - the pruned file still validates (`reload` answers ok) under the closed
 *    schema,
 *  - a second migration finds nothing to do and writes nothing,
 *  - and the state store answers the placement through `dockPosition`.
 *
 * The probe writes no live config of this machine and no file inside the
 * repository: the live file is a fixture under a scratch root it removes, and
 * the state store lands under the runner's scratch `XDG_STATE_HOME`.
 *
 * Run (bundled — this module imports GI):
 *   ags bundle --gtk 4 apps/dock/position.probe.ts /tmp/dock-position-probe.sh
 *   XDG_STATE_HOME=$(mktemp -d) timeout 90 bash /tmp/dock-position-probe.sh
 */
import GLib from "gi://GLib"
import { appConfigPath, appSchemaDir, createConfigStore } from "@common/config/loader"
import { appStateFilePath } from "@common/state"
import { dockPosition, dockState, migrateLegacyPosition } from "./state"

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

const ROOT = join(GLib.get_tmp_dir(), `dock-position-probe-${GLib.get_monotonic_time()}`)
const livePath = join(ROOT, "dock.json")
write(livePath, `${JSON.stringify({ layout: { position: "left-top", iconSize: 30 } }, null, 2)}\n`)

const store = createConfigStore(appSchemaDir("dock"), livePath)
check("the fixture's placement loads into the live tree", store.get("layout.position"), "left-top")
check("the placement is not in the state store yet", dockState.get("position"), undefined)

migrateLegacyPosition(store)
check("the migration adopts the placement", dockState.get("position"), "left-top")
check("the store answers it", dockPosition(), "left-top")
waitFor("the pruned config write", () => {
  const document = JSON.parse(readText(livePath))
  return document.layout !== undefined && !("position" in document.layout)
})
const prunedDocument = JSON.parse(readText(livePath)) as any
check("the key is gone from the file", "position" in prunedDocument.layout, false)
check("the rest of the layout survives", prunedDocument.layout.iconSize, 30)

const bytesAfterMigration = readText(livePath)
migrateLegacyPosition(store)
pump(100)
check("a second migration writes nothing", readText(livePath), bytesAfterMigration)

const reloaded = settle(store.reload())
check("the pruned file validates under the closed schema", reloaded.ok, true)
check("with no validation warnings", JSON.stringify(reloaded.warnings), JSON.stringify([]))

check(
  "the state file sits under the runner's scratch state dir",
  appStateFilePath("dock").startsWith(GLib.get_tmp_dir()),
  true,
)
check(
  "the state file carries the placement",
  (JSON.parse(readText(appStateFilePath("dock"))) as any).position,
  "left-top",
)

// The probe touched the scratch tree and the runner's state dir only.
check(
  "the live file this machine uses was never the fixture",
  livePath.startsWith(GLib.get_tmp_dir()) && livePath !== appConfigPath("dock"),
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
if (failed.length > 0) throw new Error(`dock position probe failed: ${failed.length} check(s)`)
