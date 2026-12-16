#!/usr/bin/env bash
# Open a new files window through the router.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
args=(new)
if [ "$#" -ge 1 ] && [ -n "$1" ]; then
  args+=("$@")
fi
exec "$dir/tinshell-route" files "${args[@]}"
