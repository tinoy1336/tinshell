#!/usr/bin/env bash
# Install the packages tinshell v2 expects on Arch or EndeavourOS.
set -euo pipefail

dry_run=0
for arg in "$@"; do
  case "$arg" in
    --dry-run) dry_run=1 ;;
    -h|--help)
      printf 'usage: install-packages.sh [--dry-run]\n'
      exit 0
      ;;
    *)
      printf 'install-packages: unknown argument: %s\n' "$arg" >&2
      exit 1
      ;;
  esac
done

official=(
  hyprland hypridle hyprlock
  networkmanager bluez bluez-utils upower wireplumber pipewire
  playerctl grim slurp wf-recorder libnotify libqalculate
  python firefox chromium kitty brightnessctl wl-clipboard xdg-utils zenity
  dbus mesa libva vulkan-radeon nvidia-utils nvidia-open nvidia-prime
  systemd tlp jq greetd
  rust cargo gcc pkgconf cairo pango glib2 gdk-pixbuf2 gtk4 librsvg libxkbcommon
  gstreamer gst-plugins-base gst-plugins-base-libs gst-plugins-good gst-plugins-bad gst-libav
  pam imagemagick grub
)
aur=(
  ttf-jetbrains-mono-nerd hyprshutdown ydotool wtype yad
)

if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: official packages: %s\n' "${official[*]}"
  printf 'dry-run: AUR packages: %s\n' "${aur[*]}"
  exit 0
fi

if ! command -v pacman >/dev/null 2>&1; then
  printf 'install-packages: pacman not found\n' >&2
  exit 1
fi

missing_official=()
for pkg in "${official[@]}"; do
  if ! pacman -Q "$pkg" >/dev/null 2>&1; then
    missing_official+=("$pkg")
  fi
done
if [ "${#missing_official[@]}" -gt 0 ]; then
  sudo pacman -S --needed --noconfirm "${missing_official[@]}"
fi

missing_aur=()
for pkg in "${aur[@]}"; do
  if ! pacman -Q "$pkg" >/dev/null 2>&1; then
    missing_aur+=("$pkg")
  fi
done
if [ "${#missing_aur[@]}" -gt 0 ]; then
  helper=""
  for candidate in yay paru; do
    if command -v "$candidate" >/dev/null 2>&1; then
      helper="$candidate"
      break
    fi
  done
  if [ -n "$helper" ]; then
    "$helper" -S --needed --noconfirm "${missing_aur[@]}"
  else
    printf 'install-packages: install these AUR packages manually: %s\n' "${missing_aur[*]}" >&2
  fi
fi

font_listing=""
if command -v fc-list >/dev/null 2>&1; then
  font_listing="$(fc-list 2>/dev/null || true)"
fi
if ! grep -qi 'JetBrainsMono.*Nerd' <<<"$font_listing"; then
  fc-cache -f >/dev/null 2>&1 || true
  if command -v fc-list >/dev/null 2>&1; then
    font_listing="$(fc-list 2>/dev/null || true)"
  fi
  if ! grep -qi 'JetBrainsMono.*Nerd' <<<"$font_listing"; then
    printf 'install-packages: JetBrainsMono Nerd Font not found\n' >&2
  fi
fi
