#!/usr/bin/env bash
# Open a media file through the router. --new opens another window.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
action="open"
if [ "${1:-}" = "--new" ]; then
  action="new"
  shift
fi
args=("$action")
if [ "$#" -ge 1 ] && [ -n "$1" ]; then
  args+=("$@")
fi
exec "$dir/tinshell-route" media "${args[@]}"
