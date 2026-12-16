#!/usr/bin/env bash
# Open or create a note through the router.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
args=("$@")
if [ "${#args[@]}" -eq 0 ]; then
  args=(new)
fi
exec "$dir/tinshell-route" notes "${args[@]}"
