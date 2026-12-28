#!/usr/bin/env bash
# In-session lock entry point. Override the binary path with TINSHELL_GREETER_BIN.
set -euo pipefail

stamp_fingerprint() {
  local file="$1"
  [ -r "$file" ] || return 1
  sed -n 's/.*"fingerprint"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$file" | head -n 1
}

tree="${TINSHELL_GREETER_TREE:-__TREE__}"
deployed="/etc/greetd/tinshell-greeter.sh"
deployed_stamp="${TINSHELL_GREETER_STAMP:-$deployed.stamp.json}"
build_stamp="${TINSHELL_BUILD_STAMP:-${XDG_CACHE_HOME:-$HOME/.cache}/tinshell-v2/build-stamp.json}"
workspace="$tree/target/release/tinshell-greeter"

if [ -n "${TINSHELL_GREETER_BIN:-}" ]; then
  binary="$TINSHELL_GREETER_BIN"
elif [ -n "${TINSHELL_HOME:-}" ] && [ -x "$TINSHELL_HOME/target/release/tinshell-greeter" ]; then
  binary="$TINSHELL_HOME/target/release/tinshell-greeter"
else
  deployed_fp="$(stamp_fingerprint "$deployed_stamp" || true)"
  build_fp="$(stamp_fingerprint "$build_stamp" || true)"
  if [ -n "$deployed_fp" ] && [ -n "$build_fp" ] && [ "$deployed_fp" != "$build_fp" ]; then
    if [ ! -x "$workspace" ]; then
      printf 'tinshell-greeter-lock: deployed greeter is stale (stamp %s != %s) and no workspace binary at %s; run install-greeter\n' \
        "$deployed_fp" "$build_fp" "$workspace" >&2
      exit 127
    fi
    binary="$workspace"
  elif [ -z "$deployed_fp" ] && [ -x "$workspace" ]; then
    binary="$workspace"
  else
    binary="$deployed"
  fi
fi
if [ ! -x "$binary" ]; then
  printf 'tinshell-greeter-lock: missing binary %s\n' "$binary" >&2
  exit 127
fi
export TINSHELL_GREETER_MODE=lock
exec "$binary" "$@"
