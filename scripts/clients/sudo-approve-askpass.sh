#!/usr/bin/env bash
# sudo -A askpass bridge to promptd windows with a yad fallback.
set -u

# shellcheck source=promptd-client.sh
. "$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)/promptd-client.sh"

PROMPT="${1:-[sudo] password: }"
promptd_askpass "$PROMPT" "sudo authentication" "Enter your password to run the approved command(s):"
