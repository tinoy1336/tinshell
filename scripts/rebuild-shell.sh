#!/usr/bin/env bash
# Rebuild the release workspace artifacts and restart the live shell.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
"$dir/build-all.sh" --quiet
exec "$dir/restart-shell.sh"
