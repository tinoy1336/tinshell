#!/usr/bin/env bash
# Apply root-level machine configuration for tinshell v2.
set -euo pipefail

dry_run=0
force=0
no_greeter=0
no_boot=0
preflight=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    --force) force=1 ;;
    --no-greeter) no_greeter=1 ;;
    --no-boot) no_boot=1 ;;
    --preflight) preflight=1 ;;
    -h|--help)
      printf 'usage: install-root.sh [--dry-run] [--force] [--no-greeter] [--no-boot] [--preflight]\n'
      exit 0
      ;;
    *)
      printf 'install-root: unknown argument: %s\n' "$arg" >&2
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

if [ "$dry_run" -eq 0 ] && [ -z "$SYSROOT" ] && [ "$(id -u)" -ne 0 ]; then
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

user="${TINSHELL_SESSION_USER:-${SUDO_USER:-$(id -un)}}"
export TINSHELL_SESSION_USER="$user"
session_home="${TINSHELL_SESSION_HOME:-}"
if [ -z "$session_home" ] && [ -n "${SUDO_USER:-}" ]; then
  session_home="$(getent passwd "$SUDO_USER" 2>/dev/null | cut -d: -f6 || true)"
fi
if [ -z "$session_home" ]; then
  session_home="$HOME"
fi
export TINSHELL_SESSION_HOME="${TINSHELL_SESSION_HOME:-$session_home}"
legacy_state="${TINSHELL_LEGACY_STATE_DIR:-$session_home/.local/state/tinshell/apps}"

# Preflight every dependency that can fail later before any root path changes.
if [ "$no_greeter" -eq 0 ]; then
  greeter_preflight_args=(--preflight --no-build)
  [ "$DRY_RUN" -eq 1 ] && greeter_preflight_args+=(--dry-run)
  [ "$force" -eq 1 ] && greeter_preflight_args+=(--force)
  [ "$no_boot" -eq 1 ] && greeter_preflight_args+=(--no-boot)
  "$script_dir/install-greeter.sh" "${greeter_preflight_args[@]}"
fi

pam_file="$(sysroot_path /etc/pam.d/astal-auth)"
if [ ! -f "$pam_file" ]; then
  if [ "$DRY_RUN" -eq 1 ]; then
    printf 'dry-run: prerequisite missing: %s (lock authentication requires this PAM service file)\n' "$pam_file"
  else
    printf 'install-root: missing required PAM service file %s for lock authentication; no root configuration written\n' "$pam_file" >&2
    exit 1
  fi
fi

if [ "$DRY_RUN" -eq 0 ]; then
  for required in \
    systemd/tmpfiles.d/tinshell-applets.conf \
    systemd/pacman.d/hyprland-session-redirect.sh \
    systemd/pacman.d/hooks/95-hyprland-session-log.hook; do
    if [ ! -f "$root/$required" ]; then
      printf 'install-root: missing source file: %s\n' "$root/$required" >&2
      exit 1
    fi
  done
  if ! command -v visudo >/dev/null 2>&1; then
    printf 'install-root: missing visudo; no root configuration written\n' >&2
    exit 1
  fi
fi

if [ "$preflight" -eq 1 ]; then
  printf 'install-root: preflight passed\n'
  exit 0
fi

write_text_file() {
  local mode="$1" dst="$2" content="$3" tmp
  if [ "$DRY_RUN" -eq 1 ]; then
    printf 'dry-run: write %s (mode %s)\n' "$dst" "$mode"
    return 0
  fi
  tmp="$(mktemp)"
  printf '%s' "$content" >"$tmp"
  install -Dm"$mode" "$tmp" "$dst"
  rm -f "$tmp"
}

# Input group for tablet-mode switch reads.
user_groups="$(id -nG "$user" 2>/dev/null || true)"
if [ -n "$SYSROOT" ]; then
  printf 'install-root: staging root set; skipped input group update\n'
elif [[ " $user_groups " == *" input "* ]]; then
  printf 'install-root: input group already includes %s\n' "$user"
else
  run_cmd usermod -aG input "$user"
fi

modprobe_file="$(sysroot_path /etc/modprobe.d/asus-nb-wmi.conf)"
deploy_line "$modprobe_file" "options asus_nb_wmi tablet_mode_sw=2" "tablet_mode_sw=2" 644
if [ "$TINSHELL_DEPLOY_OUTCOME" != "already-set" ] && [ "$DRY_RUN" -eq 0 ] && [ -z "$SYSROOT" ]; then
  printf 'install-root: reload asus_nb_wmi to apply the tablet mode option\n'
fi

udev_file="$(sysroot_path /etc/udev/rules.d/99-battery-charge-threshold.rules)"
udev_line='ACTION=="add", SUBSYSTEM=="power_supply", KERNEL=="BAT0", RUN+="/bin/chmod 0666 /sys/class/power_supply/BAT0/charge_control_end_threshold"'
deploy_line "$udev_file" "$udev_line" "charge_control_end_threshold" 644
if [ "$TINSHELL_DEPLOY_OUTCOME" != "already-set" ] && [ "$DRY_RUN" -eq 0 ] && [ -z "$SYSROOT" ]; then
  run_cmd udevadm control --reload-rules
  run_cmd udevadm trigger || true
fi

cap_file="$(sysroot_path /var/lib/tinshell/charge-cap)"
if [ -f "$cap_file" ]; then
  printf 'install-root: charge-cap file present\n'
elif [ -f "$legacy_state/battery/state.json" ]; then
  install_file 644 "$legacy_state/battery/state.json" "$cap_file"
else
  write_text_file 644 "$cap_file" $'{\n  "version": 1\n}\n'
fi

stamp_file="$(sysroot_path /var/lib/tinshell/plugged-since)"
if [ -f "$stamp_file" ]; then
  printf 'install-root: plugged-since file present\n'
else
  legacy_since="0"
  if [ -f "$legacy_state/battery/state.json" ]; then
    legacy_since="$(sed -n 's/.*"pluggedSince"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' \
      "$legacy_state/battery/state.json" 2>/dev/null | head -n1 || true)"
    legacy_since="${legacy_since:-0}"
  fi
  write_text_file 644 "$stamp_file" "{\"version\": 1, \"pluggedSince\": $legacy_since}"$'\n'
fi

cap_tee='/usr/bin/tee /sys/class/power_supply/BAT0/charge_control_end_threshold, /usr/bin/tee /var/lib/tinshell/charge-cap'
stamp_tee='/usr/bin/tee /var/lib/tinshell/plugged-since'
deploy_line "$(sysroot_path /etc/sudoers.d/tinshell-battery)" \
  "$user ALL=(root) NOPASSWD: $cap_tee" "charge-cap" 440 visudo -c -f
deploy_line "$(sysroot_path /etc/sudoers.d/tinshell-battery)" \
  "$user ALL=(root) NOPASSWD: $stamp_tee" "plugged-since" 440 visudo -c -f
if id greeter >/dev/null 2>&1; then
  deploy_line "$(sysroot_path /etc/sudoers.d/50-tinshell-greeter-battery)" \
    "greeter ALL=(root) NOPASSWD: $cap_tee" "charge-cap" 440 visudo -c -f
fi

if [ -f "$pam_file" ]; then
  printf 'install-root: /etc/pam.d/astal-auth present\n'
fi

# Applets socket group and tmpfiles entry.
if [ -n "$SYSROOT" ]; then
  printf 'install-root: staging root set; skipped group setup\n'
elif getent group tinshell-greeter >/dev/null; then
  printf 'install-root: group tinshell-greeter present\n'
else
  run_cmd groupadd --system tinshell-greeter
fi
greeter_groups="$(id -nG greeter 2>/dev/null || true)"
if [ -z "$SYSROOT" ] && id greeter >/dev/null 2>&1; then
  if [[ " $greeter_groups " == *" tinshell-greeter "* ]]; then
    printf 'install-root: greeter already in tinshell-greeter\n'
  else
    run_cmd usermod -aG tinshell-greeter greeter
  fi
fi
session_groups="$(id -nG "$user" 2>/dev/null || true)"
if [ -z "$SYSROOT" ] && id "$user" >/dev/null 2>&1; then
  if [[ " $session_groups " == *" tinshell-greeter "* ]]; then
    printf 'install-root: %s already in tinshell-greeter\n' "$user"
  else
    run_cmd usermod -aG tinshell-greeter "$user"
  fi
fi
tmpfiles_dst="$(sysroot_path /etc/tmpfiles.d/tinshell-applets.conf)"
install_rendered 644 "$root/systemd/tmpfiles.d/tinshell-applets.conf" "$tmpfiles_dst"
if [ "$DRY_RUN" -eq 0 ] && [ -z "$SYSROOT" ]; then
  run_cmd systemd-tmpfiles --create "$tmpfiles_dst"
fi

session_redirect="$(sysroot_path /usr/local/lib/hyprland-session-redirect.sh)"
session_hook="$(sysroot_path /etc/pacman.d/hooks/95-hyprland-session-log.hook)"
install_file 755 "$root/systemd/pacman.d/hyprland-session-redirect.sh" "$session_redirect"
install_file 644 "$root/systemd/pacman.d/hooks/95-hyprland-session-log.hook" "$session_hook"
if [ -z "$SYSROOT" ]; then
  run_cmd "$session_redirect"
else
  printf 'install-root: staging root set; skipped session redirect apply\n'
fi

if [ "$no_greeter" -eq 0 ]; then
  greeter_args=()
  [ "$DRY_RUN" -eq 1 ] && greeter_args+=(--dry-run)
  [ "$force" -eq 1 ] && greeter_args+=(--force)
  [ "$no_boot" -eq 1 ] && greeter_args+=(--no-boot)
  greeter_args+=(--no-build)
  "$script_dir/install-greeter.sh" "${greeter_args[@]}"
fi

if [ "$no_greeter" -eq 0 ] && [ "$DRY_RUN" -eq 1 ]; then
  printf 'dry-run: enable greetd and disable plasmalogin when plasmalogin is the active DM\n'
elif [ "$no_greeter" -eq 0 ] && [ -z "$SYSROOT" ]; then
  if systemctl is-enabled greetd >/dev/null 2>&1 && ! systemctl is-enabled plasmalogin >/dev/null 2>&1; then
    printf 'install-root: display manager already uses greetd\n'
  elif [ -f /etc/greetd/tinshell-greeter.sh ] && systemctl is-enabled plasmalogin >/dev/null 2>&1; then
    run_cmd systemctl enable greetd
    run_cmd systemctl disable plasmalogin
    printf 'install-root: display manager switched to greetd; plasmalogin remains installed for rollback\n'
  else
    printf 'install-root: display manager switch skipped (greetd not deployed or plasmalogin not enabled)\n'
  fi
fi

if [ "$DRY_RUN" -eq 1 ]; then
  printf 'install-root: dry run complete\n'
else
  printf 'install-root: root configuration applied for %s\n' "$user"
fi
