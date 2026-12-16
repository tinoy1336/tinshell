#!/usr/bin/env bash
# Route a region capture to the live dock. Report a route miss on both channels.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"

set +e
"$dir/tinshell-route" --no-start dock screengrab capture still select
status=$?
set -e

if [ "$status" -eq 2 ]; then
  "$dir/notify-failed.sh" screengrab \
    "no live instance hosts the screen grab applet; start tinshell-mode shell and press Print again"
fi
exit 0
