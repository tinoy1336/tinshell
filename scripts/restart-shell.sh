#!/usr/bin/env bash
# Restart the live shell, or the live islands through the host CLI.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
exec "$dir/tinshell-host" restart
