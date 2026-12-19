#!/usr/bin/env bash
# Bootstrap tinshell v2 on an Arch or EndeavourOS machine.
set -euo pipefail

dry_run=0
force=0
no_packages=0
no_root=0
no_greeter=0
no_boot=0
no_start=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    --force) force=1 ;;
    --no-packages) no_packages=1 ;;
    --no-root) no_root=1 ;;
    --no-greeter) no_greeter=1 ;;
    --no-boot) no_boot=1 ;;
    --no-start) no_start=1 ;;
    -h|--help)
      printf 'usage: setup.sh [--dry-run] [--force] [--no-packages] [--no-root] [--no-greeter] [--no-boot] [--no-start]\n'
      exit 0
      ;;
    *)
      printf 'setup: unknown argument: %s\n' "$arg" >&2
      exit 1
      ;;
  esac
done

root="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
script_dir="$root/scripts"
# shellcheck source=scripts/lib/common.sh
. "$script_dir/lib/common.sh"
export TINSHELL_HOME="${TINSHELL_HOME:-$root}"

if [ -f /etc/os-release ] && ! grep -qiE 'arch|endeavour' /etc/os-release; then
  die "setup targets Arch or EndeavourOS"
fi
if [ ! -d "$root/crates" ] || [ ! -d "$root/scripts" ]; then
  die "run setup.sh from a tinshell v2 checkout"
fi

echo "[setup] tinshell v2 bootstrap (dry-run=$dry_run)"
if [ "$no_packages" -eq 0 ]; then
  if [ "$dry_run" -eq 1 ]; then
    "$script_dir/install-packages.sh" --dry-run
  else
    "$script_dir/install-packages.sh"
  fi
fi

if [ "$dry_run" -eq 1 ]; then
  "$script_dir/build-all.sh" --dry-run
else
  "$script_dir/build-all.sh"
fi

user_args=()
[ "$dry_run" -eq 1 ] && user_args+=(--dry-run)
[ "$force" -eq 1 ] && user_args+=(--force)
"$script_dir/install-user.sh" "${user_args[@]}"

if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: loginctl enable-linger %s\n' "$(id -un)"
else
  loginctl enable-linger "$(id -un)"
fi

if [ "$no_root" -eq 0 ]; then
  root_args=()
  [ "$dry_run" -eq 1 ] && root_args+=(--dry-run)
  [ "$force" -eq 1 ] && root_args+=(--force)
  [ "$no_greeter" -eq 1 ] && root_args+=(--no-greeter)
  [ "$no_boot" -eq 1 ] && root_args+=(--no-boot)
  if [ "$dry_run" -eq 1 ] || [ -n "${TINSHELL_SYSROOT:-}" ]; then
    "$script_dir/install-root.sh" "${root_args[@]}"
  else
    user_stamp="${TINSHELL_BUILD_STAMP:-${XDG_CACHE_HOME:-$HOME/.cache}/tinshell-v2/build-stamp.json}"
    user_dock="${TINSHELL_DOCK_CONFIG:-${XDG_CONFIG_HOME:-$HOME/.config}/tinshell/dock.json}"
    sudo env TINSHELL_HOME="$root" \
      TINSHELL_SESSION_USER="$(id -un)" \
      TINSHELL_SESSION_HOME="$HOME" \
      TINSHELL_BUILD_STAMP="$user_stamp" \
      TINSHELL_DOCK_CONFIG="$user_dock" \
      "$script_dir/install-root.sh" "${root_args[@]}"
  fi
fi

if [ "$no_start" -eq 0 ]; then
  if [ "$dry_run" -eq 1 ]; then
    printf 'dry-run: systemctl --user start tinshell-shell.service\n'
  else
    systemctl --user start tinshell-shell.service
  fi
fi

if [ "$dry_run" -eq 1 ]; then
  echo "[setup] dry run complete"
else
  echo "[setup] complete"
fi
