#!/usr/bin/env bash
# In-session lock entry point. Override the binary path with TINSHELL_GREETER_BIN.
set -euo pipefail
binary="${TINSHELL_GREETER_BIN:-${TINSHELL_HOME:-}/target/release/tinshell-greeter}"
if [ ! -x "$binary" ]; then
  printf 'tinshell-greeter-lock: missing binary %s\n' "$binary" >&2
  exit 127
fi
export TINSHELL_GREETER_MODE=lock
exec "$binary" "$@"
