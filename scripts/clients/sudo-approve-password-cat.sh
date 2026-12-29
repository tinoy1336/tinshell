#!/usr/bin/env bash
# Read and remove the approved password file for sudo -A.
set -euo pipefail
file="${SUDO_APPROVE_PASSWORD_FILE:?SUDO_APPROVE_PASSWORD_FILE not set}"
trap 'rm -f -- "$file"' EXIT
if [ -L "$file" ]; then
  printf '%s\n' "refusing symlink password file" >&2
  exit 1
fi
cat -- "$file"
