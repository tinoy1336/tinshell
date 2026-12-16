#!/usr/bin/env bash
# Watch the kernel journal for amdgpu resets and copy devcoredumps before expiry.
set -euo pipefail

log_dir="${TINSHELL_AMDGPU_LOG_DIR:-$HOME/.local/state}"
mkdir -p "$log_dir"
events="$log_dir/amdgpu-crashes.log"
dump_dir="$log_dir/amdgpu-devcoredumps"
mkdir -p "$dump_dir"

journalctl -k --since "-12 hours" --no-pager 2>/dev/null |
  grep -E "ring gfx.*timeout|GPU reset begin" | while read -r line; do
  printf 'backfill: %s\n' "$line" >>"$events"
done || true

journalctl -k -f -o cat 2>/dev/null | while read -r line; do
  if [[ "$line" =~ ring\ gfx.*timeout|GPU\ reset\ begin|MES\ failed ]]; then
    ts="$(date +%Y%m%d-%H%M%S)"
    printf '%s: %s\n' "$ts" "$line" >>"$events"
    for d in /sys/class/drm/card1/device/devcoredump/*/; do
      [ -d "$d" ] || continue
      if [ -r "$d/data" ]; then
        if cp "$d/data" "$dump_dir/devcoredump-$ts.bin" 2>/dev/null; then
          printf '%s: copied devcoredump to %s\n' "$ts" "$dump_dir/devcoredump-$ts.bin" >>"$events"
        fi
      else
        printf '%s: devcoredump unreadable (root needed): %s\n' "$ts" "$d/data" >>"$events"
      fi
    done
  fi
done
