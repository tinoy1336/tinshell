#!/usr/bin/env bash
# Deploy the greeter binary, config, templates and boot integration payloads.
set -euo pipefail

dry_run=0
force=0
no_build=0
no_boot=0
preflight=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    --force) force=1 ;;
    --no-build) no_build=1 ;;
    --no-boot) no_boot=1 ;;
    --preflight) preflight=1 ;;
    -h|--help)
      printf 'usage: install-greeter.sh [--dry-run] [--force] [--no-build] [--no-boot] [--preflight]\n'
      exit 0
      ;;
    *)
      printf 'install-greeter: unknown argument: %s\n' "$arg" >&2
      exit 1
      ;;
  esac
done
if [ "$force" -eq 1 ]; then
  export TINSHELL_DEPLOY_FORCE=1
fi

script_dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
root="$(cd -- "$script_dir/.." && pwd)"
# shellcheck source=lib/common.sh
. "$script_dir/lib/common.sh"
# shellcheck source=lib/install.sh
. "$script_dir/lib/install.sh"
export TINSHELL_HOME="${TINSHELL_HOME:-$root}"
DRY_RUN="$dry_run"
SYSROOT="${TINSHELL_SYSROOT:-}"

if [ "${DRY_RUN}" -eq 0 ] && [ -z "$SYSROOT" ] && [ "$(id -u)" -ne 0 ]; then
  die "must run as root, or set TINSHELL_SYSROOT for a staging root"
fi

if [ -z "${TINSHELL_DEPLOY_SUDO+x}" ]; then
  if [ "$(id -u)" -eq 0 ] || [ -n "$SYSROOT" ]; then
    TINSHELL_DEPLOY_SUDO=""
  else
    TINSHELL_DEPLOY_SUDO="sudo"
  fi
fi
export TINSHELL_DEPLOY_SUDO
# shellcheck source=lib/deploy-config.sh
. "$script_dir/lib/deploy-config.sh"

session_home="${TINSHELL_SESSION_HOME:-}"
if [ -z "$session_home" ] && [ -n "${SUDO_USER:-}" ]; then
  session_home="$(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6 || true)"
fi
if [ -z "$session_home" ]; then
  session_home="$HOME"
fi
export TINSHELL_SESSION_HOME="${TINSHELL_SESSION_HOME:-$session_home}"

greeter_bin="${TINSHELL_GREETER_BIN:-$root/target/release/tinshell-greeter}"
stamp_path="${TINSHELL_BUILD_STAMP:-${XDG_CACHE_HOME:-$session_home/.cache}/tinshell-v2/build-stamp.json}"
greeter_dir="$(sysroot_path /etc/greetd/tinshell-greeter)"
templates="$script_dir/greeter/templates"

verify_greeter_lua() {
  local file="$1"
  grep -q 'namespace = "greeter"' "$file" 2>/dev/null &&
    grep -q XF86MonBrightnessUp "$file" 2>/dev/null &&
    grep -q XF86MonBrightnessDown "$file" 2>/dev/null
}

verify_sources() {
  local src
  for src in \
    "$root/crates/tinshell-greeter/config.defaults.json" \
    "$templates/greetd.config.toml" \
    "$templates/greeter.lua" \
    "$templates/greeter-handoff.sh" \
    "$templates/tinshell-greeter-lock.sh" \
    "$templates/pam.d.greetd"; do
    if [ ! -f "$src" ]; then
      printf 'install-greeter: missing payload source: %s\n' "$src" >&2
      exit 1
    fi
  done
  if ! verify_greeter_lua "$templates/greeter.lua"; then
    printf 'install-greeter: greeter.lua lacks the greeter blur rule or brightness binds\n' >&2
    exit 1
  fi
  if [ "$no_boot" -eq 0 ]; then
    local splash_dir="${TINSHELL_SPLASH_SRC:-$root/scripts/boot-splash}"
    local required
    for required in tinshell-splash.c tinshell-boot-refresh; do
      if [ ! -f "$splash_dir/$required" ]; then
        printf 'install-greeter: missing boot splash source: %s/%s\n' "$splash_dir" "$required" >&2
        exit 1
      fi
    done
    for required in \
      "$root/crates/tinshell-greeter/boot-config.defaults.json" \
      "$root/crates/tinshell-greeter/boot-config.schema.json"; do
      if [ ! -f "$required" ]; then
        printf 'install-greeter: missing boot splash config input: %s\n' "$required" >&2
        exit 1
      fi
    done
    if ! "$script_dir/check-boot-splash.sh"; then
      printf 'install-greeter: boot splash prerequisites are missing; nothing installed\n' >&2
      exit 1
    fi
  fi
}

run_preflight() {
  if [ "$dry_run" -eq 1 ]; then
    return 0
  fi
  if [ "$preflight" -eq 0 ] && [ "$no_build" -eq 0 ]; then
    "$script_dir/build-all.sh" --quiet
  fi
  if [ ! -x "$greeter_bin" ]; then
    printf 'install-greeter: missing greeter binary: %s\n' "$greeter_bin" >&2
    exit 3
  fi
  if ! python3 "$script_dir/build_stamp.py" check --root "$root" --stamp "$stamp_path" --quiet; then
    printf 'install-greeter: refused: greeter build does not match the workspace sources\n' >&2
    exit 3
  fi
  if [ ! -f "$stamp_path" ]; then
    printf 'install-greeter: refused: build stamp missing: %s\n' "$stamp_path" >&2
    exit 3
  fi
  verify_sources
}

run_preflight
if [ "$preflight" -eq 1 ]; then
  printf 'install-greeter: preflight passed\n'
  exit 0
fi

if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: install greeter binary %s -> %s\n' "$greeter_bin" "$(sysroot_path /etc/greetd/tinshell-greeter.sh)"
else
  install_file 755 "$greeter_bin" "$(sysroot_path /etc/greetd/tinshell-greeter.sh)"
  install_file 644 "$stamp_path" "$(sysroot_path /etc/greetd/tinshell-greeter.sh.stamp.json)"
fi

deploy_seed "$root/crates/tinshell-greeter/config.defaults.json" "$greeter_dir/config.json"

dock_live="${TINSHELL_DOCK_CONFIG:-$session_home/.config/tinshell/dock.json}"
dock_dst="$greeter_dir/dock/config.json"
if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: ensure directory %s\n' "$greeter_dir/dock"
else
  mkdir -p "$greeter_dir/dock"
fi
if [ -r "$dock_live" ]; then
  install_file 644 "$dock_live" "$dock_dst"
else
  printf 'install-greeter: dock config mirror kept; live file unreadable: %s\n' "$dock_live" >&2
fi

deploy_payload "$templates/greetd.config.toml" "$(sysroot_path /etc/greetd/config.toml)"
deploy_payload "$templates/greeter.lua" "$(sysroot_path /etc/greetd/greeter.lua)"
install_file 755 "$templates/greeter-handoff.sh" "$(sysroot_path /etc/greetd/greeter-handoff.sh)"
install_rendered 755 "$templates/tinshell-greeter-lock.sh" "$(sysroot_path /etc/greetd/tinshell-lock.sh)"
deploy_payload "$templates/pam.d.greetd" "$(sysroot_path /etc/pam.d/greetd)"

if [ "$dry_run" -eq 0 ] && [ -z "$SYSROOT" ] && id greeter >/dev/null 2>&1; then
  chown -R greeter:greeter /etc/greetd/tinshell-greeter.sh /etc/greetd/tinshell-greeter
fi
if [ "$dry_run" -eq 0 ] && [ -z "$SYSROOT" ]; then
  users_dir="/etc/greetd/tinshell-greeter/users"
  mkdir -p "$users_dir"
  chmod 2775 "$users_dir" 2>/dev/null || true
  if getent group tinshell-greeter >/dev/null 2>&1; then
    chgrp tinshell-greeter "$users_dir" 2>/dev/null || true
  fi
fi

if [ "$no_boot" -eq 0 ]; then
  "$script_dir/install-boot-splash.sh" --dry-run=$dry_run
fi

if [ "$dry_run" -eq 1 ]; then
  printf 'install-greeter: dry run complete\n'
else
  printf 'install-greeter: deployed greeter payloads under %s\n' "$(sysroot_path /etc/greetd)"
fi
