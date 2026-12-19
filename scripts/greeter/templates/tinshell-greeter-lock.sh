#!/usr/bin/env bash
# In-session lock entry point. Override the binary path with TINSHELL_GREETER_BIN.
set -euo pipefail
if [ -n "${TINSHELL_GREETER_BIN:-}" ]; then
  binary="$TINSHELL_GREETER_BIN"
elif [ -n "${TINSHELL_HOME:-}" ] && [ -x "$TINSHELL_HOME/target/release/tinshell-greeter" ]; then
  binary="$TINSHELL_HOME/target/release/tinshell-greeter"
else
  binary="/etc/greetd/tinshell-greeter.sh"
fi
if [ ! -x "$binary" ]; then
  printf 'tinshell-greeter-lock: missing binary %s\n' "$binary" >&2
  exit 127
fi
export TINSHELL_GREETER_MODE=lock
exec "$binary" "$@"
