#!/usr/bin/env bash
# Toggle the launcher through the router.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
exec "$dir/tinshell-route" launcher toggle
