#!/usr/bin/env bash
# SSH_ASKPASS bridge to promptd windows with a yad fallback.
set -u

# shellcheck source=promptd-client.sh
. "$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)/promptd-client.sh"

PROMPT="${1:-Enter passphrase: }"
promptd_askpass "$PROMPT" "ssh passphrase" "$PROMPT"
