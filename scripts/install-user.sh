#!/usr/bin/env bash
# Install user-scope tinshell v2 entries, links, units and rules.
set -euo pipefail

dry_run=0
force=0
skip_xdg=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    --force) force=1 ;;
    --skip-xdg) skip_xdg=1 ;;
    -h|--help)
      printf 'usage: install-user.sh [--dry-run] [--force] [--skip-xdg]\n'
      exit 0
      ;;
    *)
      printf 'install-user: unknown argument: %s\n' "$arg" >&2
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
export DRY_RUN="$dry_run"
if [ "$force" -eq 1 ]; then
  export TINSHELL_DEPLOY_FORCE=1
fi

home="${HOME:?HOME not set}"
config_home="${XDG_CONFIG_HOME:-$home/.config}"
data_home="${XDG_DATA_HOME:-$home/.local/share}"
bin_dir="${TINSHELL_USER_BIN_DIR:-$home/.local/bin}"
unit_dir="${TINSHELL_USER_UNIT_DIR:-$config_home/systemd/user}"
apps_dir="${TINSHELL_USER_APPLICATIONS_DIR:-$data_home/applications}"
portal_data="${TINSHELL_PORTAL_DATA_DIR:-$data_home/xdg-desktop-portal/portals}"
portal_conf="${TINSHELL_PORTALS_CONF:-$config_home/xdg-desktop-portal/portals.conf}"
rules_dir="${TINSHELL_HYPR_RULES_DIR:-$config_home/hypr/rules}"
route_map="$data_home/tinshell/route-map.conf"

# Executable entry points.
link_file "$script_dir/tinshell-route" "$bin_dir/tinshell-route"
link_file "$script_dir/tinshell-host" "$bin_dir/tinshell-host"
link_file "$script_dir/tinshell-mode" "$bin_dir/tinshell-mode"
link_file "$script_dir/tinshell-boot" "$bin_dir/tinshell-boot"
link_file "$script_dir/restart-shell.sh" "$bin_dir/tinshell-restart-shell"
link_file "$script_dir/rebuild-shell.sh" "$bin_dir/tinshell-rebuild-restart"
link_file "$script_dir/ensure-screengrab.sh" "$bin_dir/tinshell-ensure-screengrab"
link_file "$script_dir/notify-failed.sh" "$bin_dir/tinshell-notify-failed"
link_file "$script_dir/tinshell-perf" "$bin_dir/tinshell-perf"

for client in prompt zenity pinentry-promptd ssh-askpass-promptd \
  sudo-approve-askpass sudo-approve-password-cat; do
  link_file "$script_dir/clients/$client.sh" "$bin_dir/$client"
done

install_file 644 "$script_dir/route-map.conf" "$route_map"

# Desktop entries and mime associations.
for entry in "$root"/desktop/tinshell-*.desktop; do
  [ -f "$entry" ] || continue
  name="$(basename "$entry")"
  install_rendered 644 "$entry" "$apps_dir/$name"
  if [ "$skip_xdg" -eq 0 ] && [ "$dry_run" -eq 0 ]; then
    types="$(grep -m1 '^MimeType=' "$apps_dir/$name" | cut -d= -f2- | tr ';' ' ' || true)"
    for type in $types; do
      xdg-mime default "$name" "$type" >/dev/null 2>&1 || true
    done
  fi
done
if [ "$skip_xdg" -eq 0 ] && [ "$dry_run" -eq 0 ] && command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$apps_dir" >/dev/null 2>&1 || true
fi
if [ "$skip_xdg" -eq 0 ] && [ "$dry_run" -eq 0 ] && command -v xdg-mime >/dev/null 2>&1; then
  folder_default="$(xdg-mime query default inode/directory 2>/dev/null || true)"
  if [ "$folder_default" = "tinshell-files.desktop" ]; then
    printf 'install-user: inode/directory resolves to tinshell-files.desktop\n'
  else
    warn "inode/directory resolves to '${folder_default:-none}', not tinshell-files.desktop"
  fi
fi

# Portal backend files.
install_file 644 "$root/desktop/tinshell-portal.portal" "$portal_data/tinshell-portal.portal"
ensure_portals_conf() {
  local file="$1"
  if [ "$dry_run" -eq 1 ]; then
    printf 'dry-run: ensure portal FileChooser preference in %s\n' "$file"
    return 0
  fi
  mkdir -p "$(dirname -- "$file")"
  if [ ! -f "$file" ]; then
    printf '[preferred]\norg.freedesktop.impl.portal.FileChooser=tinshell-portal\n' >"$file"
    return 0
  fi
  if grep -q '^org.freedesktop.impl.portal.FileChooser=tinshell-portal$' "$file"; then
    return 0
  fi
  local tmp
  tmp="$(mktemp)"
  if grep -q '^\[preferred\]$' "$file"; then
    awk 'BEGIN { done = 0 }
      /^\[preferred\]$/ && !done {
        print
        print "org.freedesktop.impl.portal.FileChooser=tinshell-portal"
        done = 1
        next
      }
      { print }' "$file" >"$tmp"
  else
    cp "$file" "$tmp"
    printf '\n[preferred]\norg.freedesktop.impl.portal.FileChooser=tinshell-portal\n' >>"$tmp"
  fi
  mv "$tmp" "$file"
}
ensure_portals_conf "$portal_conf"

# Systemd user units.
units=(
  tinshell-shell.service
  tinshell-islands-fallback.service
  tinshell-warm.service
  amdgpu-watch.service
  tinshell-promptd.service
  tinshell-portal.service
  tinshell-polkit.service
)
for unit in "${units[@]}"; do
  install_rendered 644 "$root/systemd/$unit" "$unit_dir/$unit"
done

if [ "${TINSHELL_INSTALL_SKIP_SYSTEMCTL:-0}" != "1" ]; then
  run_cmd systemctl --user daemon-reload
  run_cmd systemctl --user enable tinshell-shell.service tinshell-warm.service
  run_cmd systemctl --user disable tinshell-promptd.service tinshell-portal.service tinshell-polkit.service || true
  if [ "$dry_run" -eq 0 ] && systemctl --user is-enabled hyprpolkitagent.service >/dev/null 2>&1; then
    systemctl --user disable hyprpolkitagent.service >/dev/null 2>&1 || true
  fi
fi

# Compositor rule fragments.
if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: %s/gen-hypr-rules.sh --target %s\n' "$script_dir" "$rules_dir"
else
  "$script_dir/gen-hypr-rules.sh" --target "$rules_dir"
fi

if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: verify Hyprland rules, keybinds and live bind duplicates\n'
else
  verify_hyprland_integration() {
    local config="$config_home/hypr/hyprland.lua"
    local missing=()
    hypr_rule_present() {
      grep -q "$1" "$config" 2>/dev/null || grep -rq "$1" "$rules_dir" 2>/dev/null
    }
    hypr_rule_present 'dock-\.\*' || missing+=('layerrule blur, dock-.*')
    hypr_rule_present 'namespace = "launcher"' || missing+=('layerrule blur, launcher')
    hypr_rule_present 'namespace = "promptd"' || missing+=('layerrule blur, promptd')
    hypr_rule_present 'start tinshell-shell' || missing+=('systemctl --user start tinshell-shell')
    hypr_rule_present 'notifications-\.\*' || missing+=('layerrule blur, notifications-.*')
    hypr_rule_present 'keyboard-\.\*' || missing+=('layerrule blur, keyboard-.*')
    hypr_rule_present 'clipboard-picker' || missing+=('layerrule blur, clipboard-picker')
    hypr_rule_present 'session-overlay' || missing+=('layerrule blur, session-overlay')
    hypr_rule_present 'files-float' || missing+=('windowrule files-float')
    hypr_rule_present 'notes-float' || missing+=('windowrule notes-float')
    hypr_rule_present 'annotate-float' || missing+=('windowrule annotate-float')
    hypr_rule_present 'portal-float' || missing+=('windowrule portal-float')
    hypr_rule_present 'media-float' || missing+=('windowrule media-float')
    hypr_rule_present 'tinshell-route launcher toggle' || missing+=('SUPER+Space launcher bind')
    hypr_rule_present 'tinshell-ensure-screengrab' || missing+=('Print screengrab bind')
    hypr_rule_present 'tinshell-route notifications toggle-centre' || missing+=('SUPER+TAB notifications bind')
    hypr_rule_present 'tinshell-route clipboard toggle' || missing+=('SUPER+SHIFT+V clipboard bind')
    hypr_rule_present 'tinshell-route notes fresh' || missing+=('SUPER+N notes bind')
    hypr_rule_present 'tinshell-restart-shell' || missing+=('SUPER+B restart bind')
    hypr_rule_present 'tinshell-rebuild-restart' || missing+=('SUPER+SHIFT+B rebuild-restart bind')
    if [ "${#missing[@]}" -eq 0 ]; then
      printf 'install-user: Hyprland integration verified\n'
    else
      warn "Hyprland config is missing integration lines: ${missing[*]}"
    fi
    if command -v hyprctl >/dev/null 2>&1 && [ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ] &&
      hyprctl -j binds >/dev/null 2>&1; then
      local duplicates
      duplicates="$(hyprctl -j binds 2>/dev/null | python3 -c 'import json,sys
binds=json.load(sys.stdin)
seen={}
for bind in binds:
    key=(bind.get("modmask"), bind.get("key"))
    seen[key]=seen.get(key,0)+1
print(", ".join(f"{m}:{k}" for (m,k),n in seen.items() if n>1))' 2>/dev/null || true)"
      if [ -n "$duplicates" ]; then
        warn "live compositor binds one key twice: $duplicates"
      else
        printf 'install-user: no duplicate live keybinds\n'
      fi
    fi
  }
  verify_hyprland_integration
fi

if [ "$dry_run" -eq 1 ]; then
  printf 'install-user: dry run complete\n'
else
  printf 'install-user: installed user artifacts for %s\n' "$home"
fi
