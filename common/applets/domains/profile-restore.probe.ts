/**
 * profile-restore.probe — the remembered-profile restore decision
 * (common/applets/domains/profile-restore.ts).
 *
 * The performance applet puts the user's last hand-picked profile back after
 * TLP has applied its own at boot, and every edge of `profileToRestore` is a
 * case that would otherwise act on a reading nobody took or write a value the
 * daemon already has: no stored pick, a stored pick the daemon already reports,
 * an unanswered read, and a stored pick that genuinely differs.
 *
 * Run:  node --experimental-strip-types common/applets/domains/profile-restore.probe.ts
 */
import { profileToRestore } from "./profile-restore.ts"

const checks: [string, unknown, unknown][] = []
const check = (name: string, actual: unknown, expected: unknown): void => {
  checks.push([name, actual, expected])
}

check("nothing stored leaves the daemon alone", profileToRestore("balanced", null), null)
check(
  "a stored pick the daemon already reports needs no write",
  profileToRestore("performance", "performance"),
  null,
)
check(
  "an unanswered read never moves the profile",
  profileToRestore("unknown", "performance"),
  null,
)
check(
  "a stored pick that differs is applied",
  profileToRestore("balanced", "performance"),
  "performance",
)
check(
  "power-saver is restored like any other profile",
  profileToRestore("performance", "power-saver"),
  "power-saver",
)

const failed = checks.filter(([, actual, expected]) => actual !== expected)
for (const [name, actual, expected] of checks) {
  const ok = actual === expected
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : ` — got ${actual}, want ${expected}`}`)
}
console.log(`summary: ${checks.length - failed.length}/${checks.length} checks passed`)
if (failed.length > 0) throw new Error(`profile-restore probe failed: ${failed.length} check(s)`)
