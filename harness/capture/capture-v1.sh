#!/usr/bin/env bash
# Capture deterministic reference images from the tinshell v1 tree.
#
# Usage:
#   capture-v1.sh --v1-root DIR --out DIR [dock-pill] [card] [clock-*]
#
# TINSHELL_V1_ROOT is used when --v1-root is omitted. The old tree is read
# only. All XDG directories, HOME, caches and generated bundles live in a
# temporary directory removed on exit.
set -euo pipefail

HARNESS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BOUND="${TINSHELL_HARNESS_TIMEOUT:-120}"
V1_ROOT="${TINSHELL_V1_ROOT:-}"
OUT_DIR=""
SCENARIOS=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    --v1-root)
      V1_ROOT="$2"
      shift 2
      ;;
    --out)
      OUT_DIR="$2"
      shift 2
      ;;
    -h|--help)
      echo "usage: capture-v1.sh --v1-root DIR --out DIR [dock-pill] [card] [clock-*]"
      exit 0
      ;;
    dock-pill|card|clock-digital-stacked|clock-digital-one-line|clock-analogue-stacked|clock-clean-stacked|clock-transient-volume|clock-hover|clock-active)
      SCENARIOS+=("$1")
      shift
      ;;
    *)
      echo "unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

if [ -z "$V1_ROOT" ] || [ ! -f "$V1_ROOT/common/applets/backdrop.ts" ]; then
  echo "capture-v1.sh: --v1-root or TINSHELL_V1_ROOT must name the tinshell v1 tree" >&2
  exit 2
fi
if [ -z "$OUT_DIR" ]; then
  echo "capture-v1.sh: --out is required" >&2
  exit 2
fi
if [ "${#SCENARIOS[@]}" -eq 0 ]; then
  SCENARIOS=(dock-pill card)
fi
command -v ags >/dev/null 2>&1 || { echo "capture-v1.sh: ags is not on PATH" >&2; exit 2; }
command -v gjs >/dev/null 2>&1 || { echo "capture-v1.sh: gjs is not on PATH" >&2; exit 2; }
command -v timeout >/dev/null 2>&1 || { echo "capture-v1.sh: timeout is not on PATH" >&2; exit 2; }

for scenario in "${SCENARIOS[@]}"; do
  if [ "$scenario" = "card" ] && ! command -v gtk4-broadwayd >/dev/null 2>&1; then
    echo "capture-v1.sh: gtk4-broadwayd is not on PATH" >&2
    exit 2
  fi
done

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-harness.XXXXXX")"
BROADWAY_PID=""
cleanup() {
  if [ -n "$BROADWAY_PID" ]; then
    kill "$BROADWAY_PID" 2>/dev/null || true
    wait "$BROADWAY_PID" 2>/dev/null || true
  fi
  rm -rf "$SCRATCH"
}
trap cleanup EXIT INT TERM

mkdir -p "$SCRATCH"/{config/gtk-4.0,state,data,cache,runtime,home,out}
cp "$HARNESS/fixtures/gtk-4.0/settings.ini" "$SCRATCH/config/gtk-4.0/settings.ini"

if ! sha256sum -c "$HARNESS/fixtures/fonts/fonts.sha256" >/dev/null 2>&1; then
  echo "capture-v1.sh: pinned font files do not match fixtures/fonts/fonts.sha256" >&2
  sha256sum -c "$HARNESS/fixtures/fonts/fonts.sha256" >&2 || true
  exit 2
fi

export XDG_CONFIG_HOME="$SCRATCH/config"
export XDG_STATE_HOME="$SCRATCH/state"
export XDG_DATA_HOME="$SCRATCH/data"
export XDG_CACHE_HOME="$SCRATCH/cache"
export XDG_RUNTIME_DIR="$SCRATCH/runtime"
export HOME="$SCRATCH/home"
export TZ=UTC
export LANG=C.UTF-8
export LC_ALL=C.UTF-8
export FONTCONFIG_FILE="$HARNESS/fixtures/fonts/fonts.conf"
export GTK_THEME=adw-gtk3-dark
export GSETTINGS_BACKEND=memory
export NO_AT_BRIDGE=1
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS

bundle_renderer() {
  local source="$1"
  local bundle="$2"
  timeout "$BOUND" ags bundle --gtk 4 -r "$V1_ROOT" "$source" "$bundle" >/dev/null 2>&1 || {
    echo "capture-v1.sh: bundle failed for $source" >&2
    exit 1
  }
}

for scenario in "${SCENARIOS[@]}"; do
  case "$scenario" in
    clock-*)
      bundle_renderer "$HARNESS/capture/render-v1-clock.ts" "$SCRATCH/render-clock.sh"
      case "$scenario" in
        clock-digital-stacked)
          CLOCK_MODE=digital CLOCK_LAYOUT=stacked CLOCK_STATE=rest ;;
        clock-digital-one-line)
          CLOCK_MODE=digital CLOCK_LAYOUT=one-line CLOCK_STATE=rest ;;
        clock-analogue-stacked)
          CLOCK_MODE=analogue CLOCK_LAYOUT=stacked CLOCK_STATE=rest ;;
        clock-clean-stacked)
          CLOCK_MODE=clean CLOCK_LAYOUT=stacked CLOCK_STATE=rest ;;
        clock-transient-volume)
          CLOCK_MODE=digital CLOCK_LAYOUT=stacked CLOCK_STATE=readout ;;
        clock-hover)
          CLOCK_MODE=digital CLOCK_LAYOUT=stacked CLOCK_STATE=hover ;;
        clock-active)
          CLOCK_MODE=digital CLOCK_LAYOUT=stacked CLOCK_STATE=active ;;
      esac
      TINSHELL_HARNESS_CONFIG="$HARNESS/fixtures/config/dock.json" \
        TINSHELL_HARNESS_CLOCK_MODE="$CLOCK_MODE" \
        TINSHELL_HARNESS_CLOCK_LAYOUT="$CLOCK_LAYOUT" \
        TINSHELL_HARNESS_CLOCK_STATE="$CLOCK_STATE" \
        TINSHELL_HARNESS_OUT="$OUT_DIR/slice-$scenario.png" \
        timeout "$BOUND" bash "$SCRATCH/render-clock.sh"
      ;;
    dock-pill)
      bundle_renderer "$HARNESS/capture/render-v1-dock-pill.ts" "$SCRATCH/render-dock-pill.sh"
      TINSHELL_HARNESS_CONFIG="$HARNESS/fixtures/config/dock.json" \
        TINSHELL_HARNESS_OUT="$OUT_DIR/dock-pill-default.png" \
        timeout "$BOUND" bash "$SCRATCH/render-dock-pill.sh"
      ;;
    card)
      bundle_renderer "$HARNESS/capture/render-v1-card.ts" "$SCRATCH/render-card.sh"
      rm -rf "$SCRATCH/runtime"
      mkdir -p "$SCRATCH/runtime"
      XDG_RUNTIME_DIR="$SCRATCH/runtime" gtk4-broadwayd :90 >"$SCRATCH/broadway.log" 2>&1 &
      BROADWAY_PID=$!
      ready=0
      for _ in $(seq 1 50); do
        if ls "$SCRATCH/runtime"/broadway*.socket >/dev/null 2>&1; then
          ready=1
          break
        fi
        sleep 0.1
      done
      if [ "$ready" -ne 1 ]; then
        echo "capture-v1.sh: gtk4-broadwayd did not start" >&2
        cat "$SCRATCH/broadway.log" >&2 || true
        exit 1
      fi
      GDK_BACKEND=broadway BROADWAY_DISPLAY=:90 \
        TINSHELL_HARNESS_RENDERER=cairo \
        TINSHELL_HARNESS_SCALE=2 \
        TINSHELL_HARNESS_DECORATED=0 \
        TINSHELL_HARNESS_CONFIG="$HARNESS/fixtures/config/files.json" \
        TINSHELL_HARNESS_RAW_OUT="$SCRATCH/card.bgra" \
        TINSHELL_HARNESS_META_OUT="$SCRATCH/card.json" \
        timeout "$BOUND" bash "$SCRATCH/render-card.sh"
      python3 "$HARNESS/capture/premul-to-png.py" \
        --raw "$SCRATCH/card.bgra" \
        --meta "$SCRATCH/card.json" \
        --out "$OUT_DIR/files-card-default.png"
      kill "$BROADWAY_PID" 2>/dev/null || true
      wait "$BROADWAY_PID" 2>/dev/null || true
      BROADWAY_PID=""
      ;;
  esac
done
