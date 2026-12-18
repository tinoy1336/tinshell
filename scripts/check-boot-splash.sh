#!/usr/bin/env bash
# Check the external assets and installed files the boot splash needs.
set -euo pipefail

usage() {
  cat <<'EOF'
usage: check-boot-splash.sh [--installed]
Checks external boot splash prerequisites. --installed also checks deployed files.
Set TINSHELL_SYSROOT to check a staging root.
EOF
}
installed=0
for arg in "$@"; do
  case "$arg" in
    --installed) installed=1 ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'check-boot-splash: unknown argument: %s\n' "$arg" >&2; usage >&2; exit 1 ;;
  esac
done

sysroot="${TINSHELL_SYSROOT:-}"
splash_dir="${TINSHELL_SPLASH_DIR:-$sysroot/usr/local/src/tinshell-splash}"
palette="${COLOURWAY_PALETTE:-$HOME/.config/colourway/palette.json}"

missing=0
require_path() {
  local kind="$1" path="$2"
  if [ ! -e "$path" ]; then
    printf 'boot-splash: missing external prerequisite (%s): %s\n' "$kind" "$path" >&2
    missing=$((missing + 1))
  fi
}

require_path mark "$splash_dir/mark.svg"
require_path frame "$sysroot/efi/grub/bgrt-splash.bmp"
require_path theme "$sysroot/boot/grub/themes/house/theme.txt"
require_path palette "$palette"
require_path ask-password "$sysroot/run/systemd/ask-password"

if [ "$installed" -eq 1 ]; then
  require_path source "$splash_dir/tinshell-splash.c"
  require_path defaults "$splash_dir/config.defaults.json"
  require_path schema "$splash_dir/config.schema.json"
  require_path refresh "$sysroot/usr/local/sbin/tinshell-boot-refresh"
  require_path module "$sysroot/usr/lib/dracut/modules.d/80tinshell-splash/module-setup.sh"
  require_path service "$sysroot/usr/lib/systemd/system/tinshell-splash.service"
  require_path fallback "$sysroot/usr/lib/systemd/system/tinshell-splash-fallback.service"
fi

if [ "$missing" -ne 0 ]; then
  printf 'boot-splash: %d external prerequisite(s) missing; provide them or set TINSHELL_SYSROOT for a staging root\n' "$missing" >&2
  exit 1
fi
printf 'boot-splash: prerequisites present\n'
exit 0
