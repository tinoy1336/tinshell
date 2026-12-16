#!/usr/bin/env bash
# Open a note path or the notes session through the router.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
if [ "$#" -ge 1 ] && [ -n "$1" ]; then
  exec "$dir/tinshell-route" notes open "$@"
fi
exec "$dir/tinshell-route" notes session
