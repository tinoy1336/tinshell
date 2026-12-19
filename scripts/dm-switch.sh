#!/usr/bin/env bash
# Switch the display manager between greetd and plasmalogin.
set -euo pipefail

usage() {
  printf 'usage: dm-switch.sh <greetd|plasmalogin>\n'
}

systemctl_bin="${TINSHELL_SYSTEMCTL:-systemctl}"
priv=()
if [ -n "${TINSHELL_DM_SUDO-sudo}" ]; then
  read -r -a priv <<<"${TINSHELL_DM_SUDO-sudo}"
fi

case "${1:-}" in
  greetd)
    printf 'disabling plasmalogin (drops the display-manager.service symlink)\n'
    "${priv[@]}" "$systemctl_bin" disable plasmalogin
    printf 'enabling greetd (takes the display-manager.service alias)\n'
    "${priv[@]}" "$systemctl_bin" enable greetd
    printf 'starting greetd on VT 1\n'
    "${priv[@]}" "$systemctl_bin" start greetd
    ;;
  plasmalogin)
    printf 'stopping and disabling greetd\n'
    "${priv[@]}" "$systemctl_bin" disable --now greetd
    printf 'enabling and starting plasmalogin\n'
    "${priv[@]}" "$systemctl_bin" enable plasmalogin
    "${priv[@]}" "$systemctl_bin" start plasmalogin
    ;;
  -h|--help)
    usage
    ;;
  *)
    usage >&2
    exit 1
    ;;
esac
