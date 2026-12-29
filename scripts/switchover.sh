#!/usr/bin/env bash
# Switch installed user files to this shell, with rollback.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
root="$(cd -- "$script_dir/.." && pwd)"
# shellcheck source=lib/common.sh
. "$script_dir/lib/common.sh"
export TINSHELL_HOME="${TINSHELL_HOME:-$root}"

usage() {
  printf 'usage: switchover.sh plan|apply|rollback [--dry-run] [--user-only|--root-only] [--backup-dir DIR] [--force] [--no-build] [--no-boot]\n'
}

action="${1:-}"
[ -n "$action" ] || { usage >&2; exit 1; }
shift

dry_run=0
user_only=0
root_only=0
backup_dir=""
force=0
no_build=0
no_boot=0
while [ "$#" -gt 0 ]; do
  case "$1" in
    --dry-run) dry_run=1; shift ;;
    --user-only) user_only=1; shift ;;
    --root-only) root_only=1; shift ;;
    --backup-dir)
      [ "$#" -ge 2 ] || { usage >&2; exit 1; }
      backup_dir="$2"
      shift 2
      ;;
    --backup-dir=*) backup_dir="${1#*=}"; shift ;;
    --force) force=1; shift ;;
    --no-build) no_build=1; shift ;;
    --no-boot) no_boot=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'switchover: unknown argument: %s\n' "$1" >&2; usage >&2; exit 1 ;;
  esac
done

if [ "$user_only" -eq 1 ] && [ "$root_only" -eq 1 ]; then
  printf 'switchover: --user-only and --root-only are mutually exclusive\n' >&2
  exit 1
fi

home="${HOME:?HOME not set}"
config_home="${XDG_CONFIG_HOME:-$home/.config}"
data_home="${XDG_DATA_HOME:-$home/.local/share}"
state_home="${XDG_STATE_HOME:-$home/.local/state}"
state_dir="$state_home/tinshell-v2/switchover"

target_paths() {
  local bin_dir="${TINSHELL_USER_BIN_DIR:-$home/.local/bin}"
  local unit_dir="${TINSHELL_USER_UNIT_DIR:-$config_home/systemd/user}"
  local apps_dir="${TINSHELL_USER_APPLICATIONS_DIR:-$data_home/applications}"
  local rules_dir="${TINSHELL_HYPR_RULES_DIR:-$config_home/hypr/rules}"
  if [ "$root_only" -eq 0 ]; then
    printf '%s\n' \
    "$bin_dir/tinshell-route" \
    "$bin_dir/tinshell-host" \
    "$bin_dir/tinshell-mode" \
    "$bin_dir/tinshell-boot" \
    "$bin_dir/tinshell-restart-shell" \
    "$bin_dir/tinshell-rebuild-restart" \
    "$bin_dir/tinshell-ensure-screengrab" \
    "$bin_dir/tinshell-notify-failed" \
    "$bin_dir/tinshell-perf" \
    "$bin_dir/shell-mem-probe" \
    "$bin_dir/prompt" \
    "$bin_dir/zenity" \
    "$bin_dir/pinentry-promptd" \
    "$bin_dir/ssh-askpass-promptd" \
    "$bin_dir/sudo-approve-askpass" \
    "$bin_dir/sudo-approve-password-cat" \
    "$data_home/tinshell/route-map.conf" \
    "$apps_dir/tinshell-notes.desktop" \
    "$apps_dir/tinshell-files.desktop" \
    "$apps_dir/tinshell-media.desktop" \
    "$apps_dir/tinshell-annotate.desktop" \
    "$data_home/xdg-desktop-portal/portals/tinshell-portal.portal" \
    "${TINSHELL_PORTALS_CONF:-$config_home/xdg-desktop-portal/portals.conf}" \
    "$unit_dir/tinshell-shell.service" \
    "$unit_dir/tinshell-islands-fallback.service" \
    "$unit_dir/tinshell-warm.service" \
    "$unit_dir/amdgpu-watch.service" \
    "$unit_dir/tinshell-promptd.service" \
    "$unit_dir/tinshell-portal.service" \
    "$unit_dir/tinshell-polkit.service" \
    "$rules_dir/00-placeholder.lua" \
    "$rules_dir/005-shell.lua" \
    "$rules_dir/010-dock.lua" \
    "$rules_dir/020-launcher.lua" \
    "$rules_dir/030-notifications.lua" \
    "$rules_dir/040-keyboard.lua" \
    "$rules_dir/050-clipboard.lua" \
    "$rules_dir/060-promptd.lua" \
    "$rules_dir/070-session.lua" \
    "$rules_dir/080-notes.lua" \
    "$rules_dir/090-files.lua" \
    "$rules_dir/100-media.lua" \
    "$rules_dir/110-portal.lua" \
    "$rules_dir/120-annotate.lua"
  fi
  if [ "$user_only" -eq 0 ]; then
    local sysroot="${TINSHELL_SYSROOT:-}"
    printf '%s\n' \
      "$sysroot/etc/greetd/tinshell-greeter.sh" \
      "$sysroot/etc/greetd/tinshell-greeter.sh.stamp.json" \
      "$sysroot/etc/greetd/tinshell-greeter/config.json" \
      "$sysroot/etc/greetd/tinshell-greeter/dock/config.json" \
      "$sysroot/etc/greetd/config.toml" \
      "$sysroot/etc/greetd/greeter.lua" \
      "$sysroot/etc/greetd/greeter-handoff.sh" \
      "$sysroot/etc/greetd/tinshell-lock.sh" \
      "$sysroot/etc/pam.d/greetd" \
      "$sysroot/etc/modprobe.d/asus-nb-wmi.conf" \
      "$sysroot/etc/udev/rules.d/99-battery-charge-threshold.rules" \
      "$sysroot/var/lib/tinshell/charge-cap" \
      "$sysroot/var/lib/tinshell/plugged-since" \
      "$sysroot/etc/sudoers.d/tinshell-battery" \
      "$sysroot/etc/sudoers.d/50-tinshell-greeter-battery" \
      "$sysroot/etc/tmpfiles.d/tinshell-applets.conf" \
      "$sysroot/usr/local/lib/hyprland-session-redirect.sh" \
      "$sysroot/etc/pacman.d/hooks/95-hyprland-session-log.hook" \
      "$sysroot/usr/share/wayland-sessions/hyprland.desktop"
    if [ "$no_boot" -eq 0 ]; then
      printf '%s\n' \
        "$sysroot/usr/local/sbin/tinshell-boot-refresh" \
        "$sysroot/usr/local/src/tinshell-splash/tinshell-splash.c" \
        "$sysroot/usr/local/src/tinshell-splash/config.defaults.json" \
        "$sysroot/usr/local/src/tinshell-splash/config.schema.json" \
        "$sysroot/usr/lib/dracut/modules.d/80tinshell-splash/module-setup.sh" \
        "$sysroot/usr/lib/systemd/system/tinshell-splash.service" \
        "$sysroot/usr/lib/systemd/system/tinshell-splash-fallback.service" \
        "$sysroot/etc/dracut.conf.d/50-tinshell-splash.conf" \
        "$sysroot/etc/dracut.conf.d/zz-tinshell-splash.conf"
    fi
  fi
}

run_snapshot() {
  local mode="$1" dir="$2"
  local -a snapshot_args=(--backup-dir "$dir")
  local path
  shift 2
  while IFS= read -r path; do
    [ -n "$path" ] && snapshot_args+=(--path "$path")
  done < <(target_paths)
  if [ "$mode" = create ]; then
    python3 "$script_dir/snapshot.py" create "${snapshot_args[@]}"
  else
    python3 "$script_dir/snapshot.py" restore "${snapshot_args[@]}" --link-root "$root" "$@"
  fi
}

case "$action" in
  plan)
    printf 'installed paths backed up before apply:\n'
    target_paths | while IFS= read -r path; do
      [ -n "$path" ] && printf '  %s\n' "$path"
    done
    if [ "$root_only" -eq 0 ]; then
      printf 'apply installs user files'
    fi
    if [ "$user_only" -eq 0 ]; then
      [ "$root_only" -eq 0 ] && printf ' and'
      printf ' root configuration'
    fi
    printf '; rollback restores the snapshot.\n'
    ;;
  apply)
    backup_dir="${backup_dir:-$state_dir/$(date +%Y%m%d-%H%M%S)}"
    if [ "$dry_run" -eq 1 ]; then
      if [ "$no_build" -eq 0 ]; then
        printf 'dry-run: build workspace release binaries\n'
      fi
      printf 'dry-run: snapshot paths into %s\n' "$backup_dir"
      [ "$root_only" -eq 0 ] && printf 'dry-run: install user files\n'
      if [ "$user_only" -eq 0 ]; then
        printf 'dry-run: install root configuration\n'
      fi
      exit 0
    fi
    if [ -z "${TINSHELL_SYSROOT:-}" ] && [ "$(id -u)" -ne 0 ]; then
      if [ "$root_only" -eq 1 ]; then
        die "must run as root, or set TINSHELL_SYSROOT for a staging root"
      fi
      if [ "$user_only" -eq 0 ]; then
        die "run user and root phases separately: switchover.sh apply --user-only, then switchover.sh apply --root-only as root"
      fi
    fi
    if [ -z "${TINSHELL_SYSROOT:-}" ] && [ "$(id -u)" -eq 0 ] && [ "$root_only" -eq 0 ]; then
      die "refusing to install user files as root; run the user phase as the session user and --root-only as root"
    fi
    if [ "$no_build" -eq 0 ]; then
      "$script_dir/build-all.sh" --quiet
    fi
    if [ "$user_only" -eq 0 ]; then
      root_preflight_args=(--preflight)
      [ "$force" -eq 1 ] && root_preflight_args+=(--force)
      [ "$no_boot" -eq 1 ] && root_preflight_args+=(--no-boot)
      "$script_dir/install-root.sh" "${root_preflight_args[@]}"
    fi
    run_snapshot create "$backup_dir"
    if [ "$root_only" -eq 0 ]; then
      user_args=()
      [ "$force" -eq 1 ] && user_args+=(--force)
      "$script_dir/install-user.sh" "${user_args[@]}"
    fi
    if [ "$user_only" -eq 0 ]; then
      root_args=()
      [ "$force" -eq 1 ] && root_args+=(--force)
      [ "$no_boot" -eq 1 ] && root_args+=(--no-boot)
      "$script_dir/install-root.sh" "${root_args[@]}"
    fi
    printf 'switchover: applied; rollback with: switchover.sh rollback --backup-dir %s\n' "$backup_dir"
    ;;
  rollback)
    if [ -z "$backup_dir" ]; then
      if [ -d "$state_dir" ]; then
        backup_dir="$(ls -1dt "$state_dir"/* 2>/dev/null | head -n1 || true)"
      fi
    fi
    [ -n "$backup_dir" ] || { printf 'switchover: no backup directory found\n' >&2; exit 1; }
    restore_args=()
    [ "$dry_run" -eq 1 ] && restore_args+=(--dry-run)
    run_snapshot restore "$backup_dir" "${restore_args[@]}"
    if [ "$dry_run" -eq 0 ] && [ "$root_only" -eq 0 ] && command -v systemctl >/dev/null 2>&1; then
      systemctl --user daemon-reload >/dev/null 2>&1 || true
    fi
    ;;
  *)
    usage >&2
    exit 1
    ;;
esac
