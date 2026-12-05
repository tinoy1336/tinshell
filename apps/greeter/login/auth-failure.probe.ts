/**
 * auth-failure.probe — reproducible probe for the login card's PAM-message
 * mapping (apps/greeter/login/auth-failure.ts).
 *
 * Pure module, no gi, no greetd: every fixture is a string the greeter really
 * receives. The code-shaped ones are greetd's own format (`format!("{prefix}:
 * {rc:?}")`, greetd/src/pam/mod.rs) across the return codes both greetd and
 * PAM name; the free-text ones are pam_faillock's and pam_unix's sentences, and
 * pam_strerror's wording that AstalAuth reports on the lock path. The defect it
 * pins: a PAM code reaching a login card unchanged, which tells the person at
 * the machine nothing about whether to retype a password, change it, or fetch
 * an administrator.
 *
 * Run:  node --experimental-strip-types apps/greeter/login/auth-failure.probe.ts
 */
import { describeAuthFailure } from "./auth-failure.ts"

const checks: [string, string, string][] = []
const say = (name: string, raw: string, want: string, lock = false): void => {
  const got = describeAuthFailure(raw, { lock })
  const detail = got.detail === null ? "" : ` + ${got.detail}`
  checks.push([name, `${got.text}${detail}`, want])
}

// ── refused credentials: retry with a different one ──
say("a wrong password", "pam_authenticate: AUTH_ERR", "Wrong username or password. Try again.")
say("an unknown user", "pam_authenticate: USER_UNKNOWN", "Wrong username or password. Try again.")
say("attempts exhausted", "pam_authenticate: MAXTRIES", "Wrong username or password. Try again.")
say("a refused credential", "pam_setcred: PERM_DENIED", "Wrong username or password. Try again.")
say("lock mode wording", "pam_authenticate: AUTH_ERR", "Wrong password. Try again.", true)
say("pam_unix's sentence", "Authentication failure", "Wrong username or password. Try again.")
say("login's sentence", "Login incorrect", "Wrong username or password. Try again.")

// ── the password is past its date: retyping cannot help ──
say(
  "an expired token",
  "pam_authenticate: AUTHTOK_EXPIRED",
  "This password has expired. Change it from a text console, then log in.",
)
say(
  "an expired account",
  "pam_acct_mgmt: ACCT_EXPIRED",
  "This password has expired. Change it from a text console, then log in.",
)
say(
  "greetd's change-password wrapper",
  "new auth token required: pam_chauthtok: NEW_AUTHTOK_REQD",
  "This password has expired. Change it from a text console, then log in.",
)
say(
  "PAM's own expiry sentence",
  "Your password has expired",
  "This password has expired. Change it from a text console, then log in.",
)

// ── locked accounts, including PAM's own counting sentence ──
say(
  "a locked token",
  "pam_authenticate: AUTHTOK_LOCK_BUSY",
  "This account is locked. An administrator has to unlock it.",
)
say(
  "pam_faillock's counting sentence",
  "The account is locked due to 9 failed logins.",
  "The account is locked due to 9 failed logins.",
)
say(
  "pam_faillock's lockout sentence",
  "User tinoy is temporarily locked out due to 9 consecutive failed login attempts",
  "User tinoy is temporarily locked out due to 9 consecutive failed login attempts",
)

// ── a broken stack: the raw string stays visible, it is the only evidence ──
say(
  "greetd's abort wrapper",
  "abort error: pam_authenticate: ABORT",
  "The login service is unavailable. + abort error: pam_authenticate: ABORT",
)
say(
  "a missing service",
  "pam_start: SERVICE_ERR",
  "The login service is unavailable. + pam_start: SERVICE_ERR",
)
say(
  "a system failure",
  "pam_authenticate: SYSTEM_ERR",
  "The login service is unavailable. + pam_authenticate: SYSTEM_ERR",
)
say(
  "no module data",
  "pam_authenticate: NO_MODULE_DATA",
  "The login service is unavailable. + pam_authenticate: NO_MODULE_DATA",
)
say(
  "a session that cannot open",
  "pam_open_session: SESSION_ERR",
  "The login service is unavailable. + pam_open_session: SESSION_ERR",
)

// ── a code nothing here names: generic line, raw kept ──
say(
  "an unknown code",
  "pam_authenticate: NOT_A_CODE",
  "Login failed. Try again. + pam_authenticate: NOT_A_CODE",
)

// ── free text is never swallowed ──
say("greetd's io failure", "connection reset", "connection reset")
say(
  "a multi-line PAM message",
  "The account is locked.\n\nAsk an administrator.",
  "The account is locked. Ask an administrator.",
)
say("an empty message", "", "Wrong username or password. Try again.")
say("whitespace only", "   ", "Wrong username or password. Try again.")

// ── the meaning a caller needs to keep a specific line on screen ──
const kinds: [string, string, string][] = []
const kindOf = (name: string, raw: string): void => {
  kinds.push([name, describeAuthFailure(raw).kind, name.split(" → ")[1]])
}
kindOf("a rejected credential → credentials", "pam_authenticate: AUTH_ERR")
kindOf("a changed-password notice → expired", "pam_authenticate: AUTHTOK_EXPIRED")
kindOf("pam_faillock's sentence → locked", "The account is locked due to 9 failed logins.")
kindOf("an unreadable stack → service", "pam_start: SERVICE_ERR")
kindOf("a stray sentence → other", "connection reset")

const failed = checks.filter(([, actual, expected]) => actual !== expected)
for (const [name, actual, expected] of checks) {
  const ok = actual === expected
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : ` — got ${actual}, want ${expected}`}`)
}
const failedKinds = kinds.filter(([, actual, expected]) => actual !== expected)
for (const [name, actual, expected] of kinds) {
  const ok = actual === expected
  console.log(`${ok ? "ok  " : "FAIL"} ${name}${ok ? "" : ` — got ${actual}, want ${expected}`}`)
}
const total = checks.length + kinds.length
const failedTotal = failed.length + failedKinds.length
console.log(`summary: ${total - failedTotal}/${total} checks passed`)
if (failedTotal > 0) throw new Error(`auth-failure probe failed: ${failedTotal} check(s)`)
