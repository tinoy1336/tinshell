#!/usr/bin/env bash
# Install the boot splash runtime files and rebuild the boot images.
set -euo pipefail

dry_run=0
source_dir="${TINSHELL_SPLASH_SRC:-}"
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    --dry-run=1) dry_run=1 ;;
    --dry-run=0) dry_run=0 ;;
    --source) shift; source_dir="${1:-}" ;;
    --source=*) source_dir="${arg#--source=}" ;;
    -h|--help)
      printf 'usage: install-boot-splash.sh [--dry-run[=0|1]] [--source DIR]\n'
      exit 0
      ;;
    *)
      printf 'install-boot-splash: unknown argument: %s\n' "$arg" >&2
      exit 1
      ;;
  esac
done

script_dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
root="$(cd -- "$script_dir/.." && pwd)"
# shellcheck source=lib/common.sh
. "$script_dir/lib/common.sh"
# shellcheck source=lib/install.sh
. "$script_dir/lib/install.sh"
export TINSHELL_HOME="${TINSHELL_HOME:-$root}"
DRY_RUN="$dry_run"
SYSROOT="${TINSHELL_SYSROOT:-}"

if [ -z "$source_dir" ]; then
  source_dir="$root/scripts/boot-splash"
fi
if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: boot splash source directory would be %s\n' "$source_dir"
  printf 'dry-run: install boot splash program, config, dracut module, units and rebuild images\n'
  exit 0
fi

if [ "${DRY_RUN}" -eq 0 ] && [ -z "$SYSROOT" ] && [ "$(id -u)" -ne 0 ]; then
  die "must run as root, or set TINSHELL_SYSROOT for a staging root"
fi

for required in tinshell-splash.c tinshell-boot-refresh; do
  if [ ! -f "$source_dir/$required" ]; then
    printf 'install-boot-splash: missing source file: %s/%s\n' "$source_dir" "$required" >&2
    exit 1
  fi
done
if [ ! -f "$root/crates/tinshell-greeter/boot-config.defaults.json" ] || \
   [ ! -f "$root/crates/tinshell-greeter/boot-config.schema.json" ]; then
  printf 'install-boot-splash: boot config inputs missing in crates/tinshell-greeter\n' >&2
  exit 1
fi

if ! "$script_dir/check-boot-splash.sh"; then
  printf 'install-boot-splash: external boot prerequisites are missing; nothing installed\n' >&2
  exit 1
fi

install_file 644 "$source_dir/tinshell-splash.c" "$(sysroot_path /usr/local/src/tinshell-splash/tinshell-splash.c)"
install_file 644 "$root/crates/tinshell-greeter/boot-config.defaults.json" "$(sysroot_path /usr/local/src/tinshell-splash/config.defaults.json)"
install_file 644 "$root/crates/tinshell-greeter/boot-config.schema.json" "$(sysroot_path /usr/local/src/tinshell-splash/config.schema.json)"
install_file 755 "$source_dir/tinshell-boot-refresh" "$(sysroot_path /usr/local/sbin/tinshell-boot-refresh)"
install_file 755 "$root/systemd/boot/module-setup.sh" "$(sysroot_path /usr/lib/dracut/modules.d/80tinshell-splash/module-setup.sh)"
install_file 644 "$root/systemd/boot/tinshell-splash.service" "$(sysroot_path /usr/lib/systemd/system/tinshell-splash.service)"
install_file 644 "$root/systemd/boot/tinshell-splash-fallback.service" "$(sysroot_path /usr/lib/systemd/system/tinshell-splash-fallback.service)"
install_file 644 "$root/systemd/boot/50-tinshell-splash.conf" "$(sysroot_path /etc/dracut.conf.d/50-tinshell-splash.conf)"
install_file 644 "$root/systemd/boot/zz-tinshell-splash.conf" "$(sysroot_path /etc/dracut.conf.d/zz-tinshell-splash.conf)"

if ! "$script_dir/check-boot-splash.sh" --installed; then
  printf 'install-boot-splash: installed boot splash files are incomplete\n' >&2
  exit 1
fi

if [ -z "$SYSROOT" ]; then
  run_cmd /usr/local/sbin/tinshell-boot-refresh
else
  printf 'install-boot-splash: staging root set; skipped tinshell-boot-refresh\n'
fi
printf 'install-boot-splash: installed boot splash files\n'
