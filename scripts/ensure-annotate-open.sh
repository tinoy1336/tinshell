#!/usr/bin/env bash
# Open an image in annotate through the router.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
args=(open)
if [ "$#" -ge 1 ] && [ -n "$1" ]; then
  args+=("$@")
fi
exec "$dir/tinshell-route" annotate "${args[@]}"
