#!/usr/bin/env bash
# Compare the two GSK renderers used by tinshell v1 GTK surfaces.
#
# Usage:
#   compare-gsk.sh --v1-root DIR --out DIR [--runtime-dir DIR]
#
# Runs a small files card window in a private nested Hyprland compositor. The
# same widget tree is rendered offscreen with Gsk.CairoRenderer and
# Gsk.GLRenderer, then captured onscreen with grim while the GL window is
# mapped. The caller's WAYLAND_DISPLAY is the parent display for the nested
# compositor; nothing in the caller's session is modified. A nested Hyprland
# window is mapped on the parent display for the duration of the run.
set -euo pipefail

HARNESS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BOUND="${TINSHELL_HARNESS_TIMEOUT:-120}"
V1_ROOT="${TINSHELL_V1_ROOT:-}"
OUT_DIR=""
RUNTIME_DIR=""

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
    --runtime-dir)
      RUNTIME_DIR="$2"
      shift 2
      ;;
    -h|--help)
      echo "usage: compare-gsk.sh --v1-root DIR --out DIR [--runtime-dir DIR]"
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

if [ -z "$V1_ROOT" ] || [ ! -f "$V1_ROOT/common/card/app-css.ts" ]; then
  echo "compare-gsk.sh: --v1-root or TINSHELL_V1_ROOT must name the tinshell v1 tree" >&2
  exit 2
fi
if [ -z "$OUT_DIR" ]; then
  echo "compare-gsk.sh: --out is required" >&2
  exit 2
fi
for tool in ags gjs Hyprland hyprctl grim python3; do
  command -v "$tool" >/dev/null 2>&1 || { echo "compare-gsk.sh: $tool is not on PATH" >&2; exit 2; }
done

PARENT_WAYLAND="${WAYLAND_DISPLAY:?compare-gsk.sh requires a parent Wayland display}"
PARENT_RUNTIME="${XDG_RUNTIME_DIR:?compare-gsk.sh requires XDG_RUNTIME_DIR}"
case "$PARENT_WAYLAND" in
  /*) PARENT_WAYLAND_PATH="$PARENT_WAYLAND" ;;
  *) PARENT_WAYLAND_PATH="$PARENT_RUNTIME/$PARENT_WAYLAND" ;;
esac
if [ ! -S "$PARENT_WAYLAND_PATH" ]; then
  echo "compare-gsk.sh: parent Wayland socket not found at $PARENT_WAYLAND_PATH" >&2
  exit 2
fi

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-harness-gl.XXXXXX")"
RUNTIME_CREATED=0
if [ -z "$RUNTIME_DIR" ]; then
  # Hyprland's socket path is limited to sun_path length, so keep this short.
  RUNTIME_DIR="$(mktemp -d /tmp/th.XXXXXX)"
  RUNTIME_CREATED=1
else
  if [ -e "$RUNTIME_DIR" ] && [ -n "$(ls -A "$RUNTIME_DIR" 2>/dev/null)" ]; then
    echo "compare-gsk.sh: --runtime-dir must be absent or empty" >&2
    exit 2
  fi
  mkdir -p "$RUNTIME_DIR"
fi

HYPR_PID=""
RENDER_PID=""
cleanup() {
  if [ -n "$RENDER_PID" ]; then
    kill "$RENDER_PID" 2>/dev/null || true
    wait "$RENDER_PID" 2>/dev/null || true
  fi
  if [ -n "$HYPR_PID" ]; then
    kill -TERM "$HYPR_PID" 2>/dev/null || true
    wait "$HYPR_PID" 2>/dev/null || true
  fi
  rm -rf "$SCRATCH"
  if [ "$RUNTIME_CREATED" -eq 1 ]; then
    rm -rf "$RUNTIME_DIR"
  else
    rm -rf "$RUNTIME_DIR/hypr" "$RUNTIME_DIR/wayland-1" "$RUNTIME_DIR/wayland-1.lock" "$RUNTIME_DIR/dconf"
  fi
}
trap cleanup EXIT INT TERM

mkdir -p "$SCRATCH"/{config/gtk-4.0,state,data,cache,home,out,runtime}
cp "$HARNESS/fixtures/gtk-4.0/settings.ini" "$SCRATCH/config/gtk-4.0/settings.ini"
if ! sha256sum -c "$HARNESS/fixtures/fonts/fonts.sha256" >/dev/null 2>&1; then
  echo "compare-gsk.sh: pinned font files do not match fixtures/fonts/fonts.sha256" >&2
  exit 2
fi

cat >"$SCRATCH/hypr.lua" <<'LUA'
hl.monitor({
    output = "WAYLAND-1",
    mode = "1280x800@60",
    position = "0x0",
    scale = 2,
})
hl.window_rule({
    name = "harness-card",
    match = { title = "^harness$" },
    float = true,
    size = { 320, 165 },
    move = { 20, 20 },
})
hl.config({
    general = { gaps_out = 0, gaps_in = 0, border_size = 0 },
    decoration = { rounding = 0, shadow = { enabled = false }, blur = { enabled = false } },
    animations = { enabled = false },
    cursor = { no_hardware_cursors = true, inactive_timeout = 0 },
    misc = { disable_hyprland_logo = true, force_default_wallpaper = 0, background_color = "rgba(111111ff)" },
    debug = { enable_stdout_logs = false },
})
LUA

export HOME="$SCRATCH/home"
export XDG_CONFIG_HOME="$SCRATCH/config"
export XDG_STATE_HOME="$SCRATCH/state"
export XDG_DATA_HOME="$SCRATCH/data"
export XDG_CACHE_HOME="$SCRATCH/cache"
export XDG_RUNTIME_DIR="$SCRATCH/runtime"
export TZ=UTC
export LANG=C.UTF-8
export LC_ALL=C.UTF-8
export FONTCONFIG_FILE="$HARNESS/fixtures/fonts/fonts.conf"
export GTK_THEME=adw-gtk3-dark
export GSETTINGS_BACKEND=memory
export NO_AT_BRIDGE=1
unset DBUS_SESSION_BUS_ADDRESS

timeout "$BOUND" ags bundle --gtk 4 -r "$V1_ROOT" "$HARNESS/capture/render-v1-card.ts" "$SCRATCH/render-card.sh" >/dev/null 2>&1 || {
  echo "compare-gsk.sh: bundle failed for render-v1-card.ts" >&2
  exit 1
}

export WAYLAND_DISPLAY="$PARENT_WAYLAND_PATH"
export XDG_CURRENT_DESKTOP=Hyprland
export HYPRLAND_NO_SD_NOTIFY=1
export HYPRLAND_NO_SD_VARS=1
export HYPRLAND_NO_CRASHREPORTER=1
unset DISPLAY HYPRLAND_INSTANCE_SIGNATURE

XDG_RUNTIME_DIR="$RUNTIME_DIR" Hyprland --config "$SCRATCH/hypr.lua" >"$SCRATCH/hypr.log" 2>&1 &
HYPR_PID=$!
for _ in $(seq 1 100); do
  [ -S "$RUNTIME_DIR/wayland-1" ] && break
  sleep 0.1
done
if [ ! -S "$RUNTIME_DIR/wayland-1" ]; then
  echo "compare-gsk.sh: nested Hyprland did not create its Wayland socket" >&2
  tail -20 "$SCRATCH/hypr.log" >&2 || true
  exit 1
fi
sleep 0.5

SIG="$(basename "$(ls -d "$RUNTIME_DIR"/hypr/*/ 2>/dev/null | head -1)")"
for _ in $(seq 1 50); do
  if XDG_RUNTIME_DIR="$RUNTIME_DIR" HYPRLAND_INSTANCE_SIGNATURE="$SIG" timeout 5s hyprctl monitors -j >/dev/null 2>&1; then break; fi
  sleep 0.1
done
MONITOR="$(XDG_RUNTIME_DIR="$RUNTIME_DIR" HYPRLAND_INSTANCE_SIGNATURE="$SIG" timeout 5s hyprctl monitors -j 2>/dev/null | python3 -c 'import json,sys; d=json.load(sys.stdin); print(d[0]["name"], "%sx%s" % (d[0]["width"], d[0]["height"]), "scale", d[0]["scale"])' 2>/dev/null || echo "unknown")"
echo "nested monitor: $MONITOR"

export WAYLAND_DISPLAY="$RUNTIME_DIR/wayland-1"
export GDK_BACKEND=wayland
export GSK_RENDERER=gl

TINSHELL_HARNESS_RENDERER=cairo \
  TINSHELL_HARNESS_CONFIG="$HARNESS/fixtures/config/files.json" \
  TINSHELL_HARNESS_OUT="$OUT_DIR/card-cairo.png" \
  timeout "$BOUND" bash "$SCRATCH/render-card.sh"
sleep 0.3

TINSHELL_HARNESS_HOLD_MS=2500 \
  TINSHELL_HARNESS_RENDERER=gl \
  TINSHELL_HARNESS_CONFIG="$HARNESS/fixtures/config/files.json" \
  TINSHELL_HARNESS_OUT="$OUT_DIR/card-gl.png" \
  timeout "$BOUND" bash "$SCRATCH/render-card.sh" >"$SCRATCH/render-gl.log" 2>&1 &
RENDER_PID=$!
for _ in $(seq 1 100); do
  [ -f "$OUT_DIR/card-gl.png" ] && break
  sleep 0.1
done
sleep 0.3
if timeout 10s grim -g "20,20 320x165" "$OUT_DIR/card-onscreen-gl.png" 2>"$SCRATCH/grim.log"; then
  echo "onscreen capture: $OUT_DIR/card-onscreen-gl.png"
else
  echo "onscreen capture skipped: $(tr '\n' ' ' <"$SCRATCH/grim.log")"
fi
wait "$RENDER_PID" || { cat "$SCRATCH/render-gl.log" >&2; exit 1; }
RENDER_PID=""
grep -E 'rendered|FAILED' "$SCRATCH/render-gl.log" || true

PIXDIFF="${PIXDIFF:-$HARNESS/target/debug/pixdiff}"
if [ ! -x "$PIXDIFF" ]; then
  echo "compare-gsk.sh: pixdiff not built; run cargo build --manifest-path $HARNESS/Cargo.toml --bin pixdiff" >&2
  exit 2
fi
set +e
"$PIXDIFF" "$OUT_DIR/card-cairo.png" "$OUT_DIR/card-gl.png" --diff "$OUT_DIR/card-gl-vs-cairo.diff.png"
status=$?
set -e
if [ "$status" -eq 0 ]; then
  echo "gsk-renderer-comparison: matching"
elif [ "$status" -eq 1 ]; then
  echo "gsk-renderer-comparison: divergent"
else
  echo "compare-gsk.sh: pixdiff failed with exit $status" >&2
  exit 1
fi
