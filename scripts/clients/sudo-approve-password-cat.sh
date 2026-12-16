#!/usr/bin/env bash
# Read the approved password file for sudo -A.
set -euo pipefail
exec cat "${SUDO_APPROVE_PASSWORD_FILE:?SUDO_APPROVE_PASSWORD_FILE not set}"
