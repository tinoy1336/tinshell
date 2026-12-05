/**
 * A PAM failure, rewritten as a line the person at the machine can act on.
 *
 * greetd reports every PAM failure in Rust debug form — `format!("{prefix}:
 * {rc:?}")` in `greetd/src/pam/mod.rs` — which is where `pam_authenticate:
 * AUTH_ERR` on the login card comes from. Two wrappers arrive around that
 * shape: `new auth token required: …` (the password must be changed before
 * this session can start) and `abort error: …`. A PAM module's own
 * conversation message (pam_faillock's "The account is locked due to N failed
 * logins.", pam_unix's "Authentication failure") reaches the card as free text
 * instead, and AstalAuth's lock-mode failures carry `pam_strerror` text, so
 * both are classified here rather than printed raw.
 *
 * The classification is the point: codes cannot be retried by the user, so a
 * failed credential says what to do next, an expired password names the way
 * out, and a broken PAM stack keeps its raw string visible because only an
 * administrator can fix it — with the greeter being the only interface on that
 * screen, hiding the evidence would leave nothing to act on.
 *
 * Pure: no gi, no logging. The caller owns the sink for the raw string.
 */

/** Codes pam_sys names where the submitted credential was refused, and a
 *  retry with a different one is the fix. */
const RETRY_CODES = new Set([
  "AUTH_ERR",
  "MAXTRIES",
  "USER_UNKNOWN",
  "PERM_DENIED",
  "CRED_INSUFFICIENT",
  "TRY_AGAIN",
  "IGNORE",
  "CONV_AGAIN",
  "AUTHTOK_DISABLE_AGING",
])

/** Codes where the account's password is past its date; no retype helps. */
const EXPIRED_CODES = new Set([
  "NEW_AUTHTOK_REQD",
  "AUTHTOK_EXPIRED",
  "ACCT_EXPIRED",
  "CRED_EXPIRED",
])

/** Codes where this account cannot authenticate until something is reset. */
const LOCKED_CODES = new Set(["AUTHTOK_LOCK_BUSY", "AUTHTOK_RECOVERY_ERR"])

/** Codes about the PAM stack itself — configuration, modules, a broken
 *  exchange. The raw string is the only diagnostic on a pre-login screen. */
const SERVICE_CODES = new Set([
  "ABORT",
  "AUTHINFO_UNAVAIL",
  "AUTHTOK_ERR",
  "BAD_ITEM",
  "BUF_ERR",
  "CONV_ERR",
  "CRED_UNAVAIL",
  "INCOMPLETE",
  "MODULE_UNKNOWN",
  "NO_MODULE_DATA",
  "OPEN_ERR",
  "SERVICE_ERR",
  "SESSION_ERR",
  "SYMBOL_ERR",
  "SYSTEM_ERR",
])

const RETRY_LOCK = "Wrong password. Try again."
const RETRY_LOGIN = "Wrong username or password. Try again."
const EXPIRED = "This password has expired. Change it from a text console, then log in."
const LOCKED = "This account is locked. An administrator has to unlock it."
const SERVICE = "The login service is unavailable."
const UNRECOGNISED = "Login failed. Try again."

/** The PAM text that means "the credential was wrong"; PAM writes it for a
 *  person already, so it maps to the same line as the AUTH_ERR family. */
const CREDENTIAL_TEXT =
  /authentication failure|login incorrect|incorrect password|permission denied/i

export type AuthFailureKind = "credentials" | "expired" | "locked" | "service" | "other"

export interface AuthFailureMessage {
  /** What the failure means. The caller keeps a specific message from being
   *  overwritten by the generic retry line that PAM sends right after it. */
  kind: AuthFailureKind
  /** The line the card shows. */
  text: string
  /** Evidence worth keeping on screen (a raw PAM code or sentence), or null
   *  when `text` already says everything the reader needs. */
  detail: string | null
}

/** The card caps itself at two lines, and an explicit newline inside a PAM
 *  string defeats that cap — measured: a three-line message measures three
 *  lines tall and moves the fields above it. Every line here is one line. */
function singleLine(raw: string): string {
  return raw.replace(/\s+/g, " ").trim()
}

/** The trailing `: CODE` of a greetd PAM error, or null for free text. */
function pamCodeOf(raw: string): string | null {
  const match = /:\s*([A-Z][A-Z0-9_]+)$/.exec(raw)
  return match ? match[1] : null
}

/**
 * `lock` switches the wording for the lock screen, where the card authenticates
 * the session owner and shows no username field.
 */
export function describeAuthFailure(raw: string, opts?: { lock?: boolean }): AuthFailureMessage {
  const trimmed = raw.trim()
  const retry = opts?.lock ? RETRY_LOCK : RETRY_LOGIN
  if (!trimmed) return { kind: "credentials", text: retry, detail: null }

  // greetd's wrapper for a password that must be changed before login.
  if (/^new auth token required\b/i.test(trimmed))
    return { kind: "expired", text: EXPIRED, detail: null }

  const code = pamCodeOf(trimmed)
  if (code !== null) {
    if (RETRY_CODES.has(code)) return { kind: "credentials", text: retry, detail: null }
    if (EXPIRED_CODES.has(code)) return { kind: "expired", text: EXPIRED, detail: null }
    if (LOCKED_CODES.has(code)) return { kind: "locked", text: LOCKED, detail: null }
    if (SERVICE_CODES.has(code))
      return { kind: "service", text: SERVICE, detail: singleLine(trimmed) }
    return { kind: "other", text: UNRECOGNISED, detail: singleLine(trimmed) }
  }

  // Free text: a PAM module's own message, or pam_strerror from the lock path.
  // pam_faillock's sentence carries the attempt count and any unlock delay, so
  // it is shown as written.
  if (/\blocked\b/i.test(trimmed))
    return { kind: "locked", text: singleLine(trimmed), detail: null }
  if (/expired/i.test(trimmed)) return { kind: "expired", text: EXPIRED, detail: null }
  if (CREDENTIAL_TEXT.test(trimmed)) return { kind: "credentials", text: retry, detail: null }
  return { kind: "other", text: singleLine(trimmed), detail: null }
}
