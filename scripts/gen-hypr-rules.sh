#!/usr/bin/env bash
# Render the Hyprland fragments into the target directory.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"

if [ -n "${TINSHELL_RULES_BIN:-}" ] && [ -x "$TINSHELL_RULES_BIN" ]; then
  exec "$TINSHELL_RULES_BIN" generate "$@"
fi
if command -v tinshell-rules >/dev/null 2>&1; then
  exec tinshell-rules generate "$@"
fi
exec python3 "$dir/gen-hypr-rules.py" "$@"
