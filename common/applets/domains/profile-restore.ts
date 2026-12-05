import type { TlpProfile } from "@common/applets/types"

/** The profile a restore should apply, or null when nothing may move.
 *
 *  Decided here, gi-free, because the branch is the whole point of remembering:
 *  a fresh state file (nothing stored) leaves the daemon's own reading alone, a
 *  profile the daemon already reports needs no write, and an unanswered read
 *  (`unknown`) must never move the machine onto a profile nobody observed. */
export function profileToRestore(
  current: TlpProfile,
  stored: TlpProfile | null,
): TlpProfile | null {
  if (stored === null || current === "unknown") return null
  return stored === current ? null : stored
}
