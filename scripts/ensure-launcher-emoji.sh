#!/usr/bin/env bash
# Open the launcher's emoji mode through the router.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
exec "$dir/tinshell-route" launcher emoji
