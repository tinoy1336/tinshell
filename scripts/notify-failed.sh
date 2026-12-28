#!/usr/bin/env bash
# Notify a tinshell failure through the notification daemon and hyprctl.
set -euo pipefail

if [ "$#" -lt 1 ]; then
  printf 'usage: notify-failed.sh <app> [logpath-or-hint]\n' >&2
  exit 1
fi
app="$1"
shift
log="${*:-journalctl --user}"

if [ -z "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]; then
  runtime_dir="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
  sig="$(ls -t "$runtime_dir/hypr" 2>/dev/null | head -1 || true)"
  if [ -n "$sig" ]; then
    export HYPRLAND_INSTANCE_SIGNATURE="$sig"
  fi
fi

notify-send -u normal -a tinshell "tinshell: $app failed" "log: $log" 2>/dev/null || true

if command -v hyprctl >/dev/null 2>&1 && [ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]; then
  hyprctl notify 5000 0 "rgb(ff0000)" "tinshell $app failed - log: $log" >/dev/null 2>&1 || true
fi
exit 0
