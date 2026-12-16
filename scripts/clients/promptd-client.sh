# shellcheck shell=bash
# Shared promptd client helpers for the dialog wrappers.
#
# Source this file; it defines functions only. PROMPTD_ROUTE overrides the
# router path for tests or callers that provide another router.

_promptd_script="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
_promptd_root="$(cd -- "$_promptd_script/../.." && pwd)"
if [ -z "${PROMPTD_ROUTE:-}" ]; then
  if [ -x "${HOME:-}/.local/bin/tinshell-route" ]; then
    PROMPTD_ROUTE="$HOME/.local/bin/tinshell-route"
  else
    PROMPTD_ROUTE="$_promptd_root/scripts/tinshell-route"
  fi
fi
unset _promptd_script _promptd_root

promptd_b64() { printf '%s' "$1" | base64 -w0; }

promptd_json_str() { printf '%s' "$1" | sed 's/\\/\\\\/g; s/"/\\"/g'; }

# Route one promptd command with its JSON payload as the second token.
promptd_request() {
  "$PROMPTD_ROUTE" promptd "$1" "$(promptd_b64 "$2")" 2>/dev/null
}

promptd_ping() {
  "$PROMPTD_ROUTE" promptd ping 2>/dev/null | grep -q '^pong$'
}

# Prefer promptd; fall back to yad only when promptd is unreachable or errors.
promptd_askpass() {
  local prompt="$1" title="$2" text="$3"
  local reply code
  reply="$(promptd_request askpass "$prompt")"
  code=$?
  if [ "$code" -eq 0 ] && [ "$reply" != "error: cancelled" ]; then
    case "$reply" in
      error:*) ;;
      *) printf '%s\n' "$reply"; return 0 ;;
    esac
  else
    [ "$reply" = "error: cancelled" ] && return 1
  fi
  exec yad --entry \
    --hide-text \
    --title="$title" \
    --text="$text" \
    --image=dialog-password \
    --button="Cancel":1 \
    --button="OK":0 \
    --width=380
}
