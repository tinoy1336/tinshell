#!/usr/bin/env bash
# Capture deterministic reference images from the reference tree.
#
# Usage:
#   capture-v1.sh --v1-root DIR --out DIR [scenario ...]
#
# TINSHELL_V1_ROOT is used when --v1-root is omitted. The reference tree is read
# only. All XDG directories, HOME, caches and generated bundles live in a
# temporary directory removed on exit.

set -euo pipefail

HARNESS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BOUND="${TINSHELL_HARNESS_TIMEOUT:-120}"
V1_ROOT="${TINSHELL_V1_ROOT:-}"
OUT_DIR=""
SCENARIOS=()
PORTAL_MOUNTPOINT=""
FILES_MOUNTPOINT=""

M2_SCENARIOS="
promptd-askpass-default promptd-askpass-typed promptd-input-default
promptd-input-typed promptd-approve-default promptd-approve-cached
promptd-confirm-default promptd-choice-default promptd-form-default
promptd-wrong-password promptd-approve-typed promptd-form-typed
promptd-choice-empty promptd-long-body-scroll
polkit-approval-pending polkit-password-masked
polkit-approval-error notifications-popup-low notifications-popup-normal
notifications-popup-critical notifications-popup-image-normal
notifications-popup-stacked-two notifications-centre-empty
notifications-centre-populated notifications-centre-dnd-on
notifications-popup-actions-hover notifications-popup-image-critical
notifications-centre-dnd-off notifications-centre-action-row
notifications-centre-image-card notifications-centre-persisted-restored
notifications-centre-grouped-app notifications-centre-row-hover
notifications-centre-row-selected
clipboard-empty clipboard-history clipboard-pinned clipboard-image-entry
clipboard-search-query clipboard-search-empty keyboard-standard-none
keyboard-thumbs-none launcher-empty launcher-results-apps
launcher-results-empty launcher-units launcher-url launcher-emoji-grid
launcher-calculator launcher-emoji-recents launcher-keyboard-navigation
launcher-scroll-results launcher-row-hover launcher-bang-search
launcher-bang-preview
clipboard-row-selected clipboard-scrolled
notifications-centre-scrolled
promptd-askpass-button-hover promptd-approve-button-hover promptd-input-button-hover
promptd-confirm-button-hover promptd-choice-button-hover promptd-form-button-hover
promptd-askpass-focus-input promptd-approve-focus-input promptd-input-focus-input
promptd-form-focus-input
portal-listing portal-empty portal-error portal-save portal-accept-enabled
portal-accept-disabled portal-selected portal-path-edit portal-cancel-hover
clipboard-row-hover portal-row-hover portal-scrolled
keyboard-standard-shift keyboard-standard-caps keyboard-thumbs-shift
keyboard-hover keyboard-pressed notifications-popup-entrance-t0ms
notifications-popup-entrance-t80ms notifications-popup-entrance-t160ms
notifications-popup-entrance-t240ms
notifications-popup-live-no-icon notifications-popup-live-pi
notifications-popup-live-desktop-icon notifications-popup-live-app-icon
notifications-popup-live-actions notifications-popup-live-long
notifications-popup-live-image notifications-popup-live-hover-close
notifications-popup-live-many notifications-popup-live-longsummary
"

M3_SCENARIOS="
notes-empty notes-editing notes-window-small notes-window-large notes-scroll
files-listing files-empty files-row-selected files-row-hover
files-preview-side files-preview-full files-hidden-shown files-path-edit
files-error files-scrolled files-row-hover
annotate-tool-freehand annotate-tool-highlight annotate-tool-arrow
annotate-tool-rect annotate-tool-ellipse annotate-tool-text annotate-empty
annotate-colour-picker annotate-line-width annotate-undo-disabled
annotate-redo-enabled annotate-clear-confirm annotate-saved annotate-row-hover
media-image media-video-playing media-video-paused media-controls-hover
media-zoom-in media-zoom-out media-rotated-90 media-fullscreen media-loading
media-error media-audio
greeter-login-empty greeter-login-typing greeter-login-error
greeter-login-sessions-open greeter-login-power-hover greeter-lock-prompt
greeter-lock-typing greeter-lock-error greeter-lock-unlocking
greeter-preview-login greeter-preview-lock greeter-strip-default
greeter-strip-values greeter-login-error-shake-f75ms
"

usage() {
  echo "usage: capture-v1.sh --v1-root DIR --out DIR [scenario ...]"
}

is_m2_scenario() {
  case " $(echo "$M2_SCENARIOS" | tr '\n' ' ') " in
    *" $1 "*) return 0 ;;
    *) return 1 ;;
  esac
}

is_m3_scenario() {
  case " $(echo "$M3_SCENARIOS" | tr '\n' ' ') " in
    *" $1 "*) return 0 ;;
    *) return 1 ;;
  esac
}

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
      usage
      exit 0
      ;;
    dock-pill|card|clock-*|applet-*|dock-pill-*|dock-overflow-*|dock-move-*|dock-clock-*|dock-menu-*|dock-panel-*|notification-popup-in-*)
      SCENARIOS+=("$1")
      shift
      ;;
    *)
      if is_m2_scenario "$1" || is_m3_scenario "$1"; then
        SCENARIOS+=("$1")
        shift
      else
        echo "unknown argument: $1" >&2
        exit 2
      fi
      ;;
  esac
done

if [ -z "$V1_ROOT" ] || [ ! -f "$V1_ROOT/common/applets/backdrop.ts" ]; then
  echo "capture-v1.sh: --v1-root or TINSHELL_V1_ROOT must name the reference tree" >&2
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
command -v gtk4-broadwayd >/dev/null 2>&1 || { echo "capture-v1.sh: gtk4-broadwayd is not on PATH" >&2; exit 2; }

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-harness.XXXXXX")"
PORTAL_MOUNTPOINT="$SCRATCH/portal-mount"
FILES_MOUNTPOINT="$SCRATCH/files-mount"
BROADWAY_PID=""
cleanup() {
  if [ -n "$BROADWAY_PID" ]; then
    kill "$BROADWAY_PID" 2>/dev/null || true
    wait "$BROADWAY_PID" 2>/dev/null || true
  fi
  rmdir "$PORTAL_MOUNTPOINT" 2>/dev/null || true
  rmdir "$FILES_MOUNTPOINT" 2>/dev/null || true
  rm -rf "$SCRATCH"
}
trap cleanup EXIT INT TERM

if ! sha256sum -c "$HARNESS/fixtures/fonts/fonts.sha256" >/dev/null 2>&1; then
  echo "capture-v1.sh: pinned font files do not match fixtures/fonts/fonts.sha256" >&2
  sha256sum -c "$HARNESS/fixtures/fonts/fonts.sha256" >&2 || true
  exit 2
fi

mkdir -p "$SCRATCH/bin"
cat > "$SCRATCH/bin/hyprctl" <<'STUB'
#!/usr/bin/env bash
case "$2" in
  monitors) cat "$TINSHELL_HARNESS_MONITORS" ;;
  activewindow) cat "$TINSHELL_HARNESS_ACTIVEWINDOW" ;;
  *) echo '{}' ;;
esac
STUB
chmod +x "$SCRATCH/bin/hyprctl"
# Keep key gestures from sending synthetic input to the live session.
cat > "$SCRATCH/bin/ydotool" <<'STUB'
#!/usr/bin/env bash
exit 0
STUB
chmod +x "$SCRATCH/bin/ydotool"

export TINSHELL_HOME="$V1_ROOT"
export TINSHELL_HARNESS_MONITORS="$HARNESS/fixtures/hyprland/monitors.json"
export TINSHELL_HARNESS_ACTIVEWINDOW="$HARNESS/fixtures/hyprland/activewindow.json"
export TINSHELL_HARNESS_NOTIFICATION_SAMPLES="$HARNESS/fixtures/notifications/samples.json"
export TINSHELL_HARNESS_CLIPBOARD_SAMPLES="$HARNESS/fixtures/clipboard/samples.json"
export TINSHELL_HARNESS_FIXTURE_IMAGE="$HARNESS/fixtures/clipboard/fixture-image.png"
export TINSHELL_HARNESS_PORTAL_DIR="$PORTAL_MOUNTPOINT/fixture"
export TINSHELL_HARNESS_PORTAL_EMPTY="$PORTAL_MOUNTPOINT/empty"
export TINSHELL_HARNESS_ANNOTATE_IMAGE="$HARNESS/fixtures/annotate/sample.png"
export TINSHELL_HARNESS_MEDIA_STILL="$HARNESS/fixtures/media/still.png"
export TINSHELL_HARNESS_MEDIA_ANIMATED="$HARNESS/fixtures/media/animated.gif"
export TINSHELL_HARNESS_MEDIA_AUDIO="$HARNESS/fixtures/media/audio.wav"
export PATH="$SCRATCH/bin:$PATH"
export TZ=UTC
export LANG=C.UTF-8
export LC_ALL=C.UTF-8
export FONTCONFIG_FILE="$HARNESS/fixtures/fonts/fonts.conf"
export GTK_THEME=adw-gtk3-dark
export GSETTINGS_BACKEND=memory
export GSETTINGS_SCHEMA_DIR=/usr/share/glib-2.0/schemas
export NO_AT_BRIDGE=1

reset_env() {
  rm -rf "$SCRATCH"/{config,state,data,data-dirs,cache,runtime,home}
  mkdir -p "$SCRATCH"/{config/tinshell,config/gtk-4.0,state,data/applications,data-dirs,cache,runtime,home}
  cp "$HARNESS/fixtures/gtk-4.0/settings.ini" "$SCRATCH/config/gtk-4.0/settings.ini"
  for f in "$HARNESS"/fixtures/config/*.json; do
    cp "$f" "$SCRATCH/config/tinshell/$(basename "$f")"
  done
  cp "$HARNESS"/fixtures/applications/*.desktop "$SCRATCH/data/applications/"
  for n in fonts glib-2.0 glycin-loaders icons locale mime themes; do
    ln -s "/usr/share/$n" "$SCRATCH/data-dirs/$n"
  done
  export XDG_CONFIG_HOME="$SCRATCH/config"
  export XDG_STATE_HOME="$SCRATCH/state"
  export XDG_DATA_HOME="$SCRATCH/data"
  export XDG_DATA_DIRS="$SCRATCH/data-dirs"
  export XDG_CACHE_HOME="$SCRATCH/cache"
  export XDG_RUNTIME_DIR="$SCRATCH/runtime"
  export HOME="$SCRATCH/home"
  unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS
}

reset_env

bundle_renderer() {
  local source="$1"
  local bundle="$2"
  if [ -f "$bundle" ]; then
    return 0
  fi
  timeout "$BOUND" ags bundle --gtk 4 -r "$V1_ROOT" "$source" "$bundle" >/dev/null 2>&1 || {
    echo "capture-v1.sh: bundle failed for $source" >&2
    exit 1
  }
}

start_broadway() {
  local runtime="$SCRATCH/runtime"
  rm -rf "$runtime"
  mkdir -p "$runtime"
  XDG_RUNTIME_DIR="$runtime" gtk4-broadwayd :90 >"$SCRATCH/broadway.log" 2>&1 &
  BROADWAY_PID=$!
  local ready=0
  for _ in $(seq 1 50); do
    if ls "$runtime"/broadway*.socket >/dev/null 2>&1; then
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
}

stop_broadway() {
  if [ -n "$BROADWAY_PID" ]; then
    kill "$BROADWAY_PID" 2>/dev/null || true
    wait "$BROADWAY_PID" 2>/dev/null || true
    BROADWAY_PID=""
  fi
}

snapshot_broadway() {
  local internal_scenario="$1"
  local source="$2"
  local bundle="$3"
  local out_file="$4"
  shift 4
  local xft_dpi=""
  for arg in "$@"; do
    case "$arg" in
      TINSHELL_HARNESS_GTK_XFT_DPI=*) xft_dpi="${arg#*=}" ;;
    esac
  done
  reset_env
  if [ -n "$xft_dpi" ]; then
    sed -i "s/^gtk-xft-dpi=.*/gtk-xft-dpi=$xft_dpi/" "$SCRATCH/config/gtk-4.0/settings.ini"
  fi
  bundle_renderer "$source" "$bundle"
  local raw="$SCRATCH/$out_file.bgra"
  local meta="$SCRATCH/$out_file.json"
  start_broadway
  if ! env "$@" \
    TINSHELL_HARNESS_SCENARIO="$internal_scenario" \
    TINSHELL_HARNESS_RAW_OUT="$raw" \
    TINSHELL_HARNESS_META_OUT="$meta" \
    TINSHELL_HARNESS_SCALE=2 \
    GDK_BACKEND=broadway \
    BROADWAY_DISPLAY=:90 \
    timeout "$BOUND" bash "$bundle" >"$SCRATCH/render.log" 2>&1; then
    stop_broadway
    echo "capture-v1.sh: render failed for $out_file" >&2
    cat "$SCRATCH/render.log" >&2 || true
    exit 1
  fi
  stop_broadway
  python3 "$HARNESS/capture/premul-to-png.py" \
    --raw "$raw" \
    --meta "$meta" \
    --out "$OUT_DIR/$out_file.png"
}

snapshot_portal() {
  local scenario="$1"
  local source="$2"
  local bundle="$3"
  reset_env
  # Live Wayland GTK takes its font DPI from the settings portal (96 dpi).
  sed -i "s/^gtk-xft-dpi=.*/gtk-xft-dpi=98304/" "$SCRATCH/config/gtk-4.0/settings.ini"
  bundle_renderer "$source" "$bundle"
  local raw="$SCRATCH/$scenario.bgra"
  local meta="$SCRATCH/$scenario.json"
  mkdir -p "$PORTAL_MOUNTPOINT"
  if ! env SCRATCH="$SCRATCH" HARNESS="$HARNESS" V1_ROOT="$V1_ROOT" BOUND="$BOUND" \
    PORTAL_MOUNTPOINT="$PORTAL_MOUNTPOINT" SCENARIO="$scenario" BUNDLE="$bundle" \
    RAW="$raw" META="$meta" \
    unshare -rm bash -c '
      set -euo pipefail
      mount -t tmpfs -o size=64M tmpfs "$PORTAL_MOUNTPOINT"
      mount --rbind "$SCRATCH" /mnt
      mount -t tmpfs -o size=16M tmpfs /tmp
      mkdir -p "$SCRATCH"
      mount --rbind /mnt "$SCRATCH"
      PORTAL=/tmp/tinshell-harness-portal
      mkdir -p "$PORTAL"
      mount --bind /mnt/portal-mount "$PORTAL"
      mkdir -p "$PORTAL/fixture" "$PORTAL/empty" "$PORTAL/home"
      export HOME="$PORTAL/home"
      if [ "$SCENARIO" = "portal-scrolled" ]; then
        cp -r "$HARNESS/fixtures/portal/listing-large/." "$PORTAL/fixture/"
      else
        cp -r "$HARNESS/fixtures/portal/listing/." "$PORTAL/fixture/"
      fi
      chmod -R u+rwX,go+rX "$PORTAL/fixture"
      find "$PORTAL/fixture" -exec touch -h -d "2026-01-01T12:00:00Z" {} +
      touch -d "2026-01-01T12:00:00Z" "$PORTAL" "$PORTAL/fixture" "$PORTAL/fixture/subdir" "$PORTAL/empty"
      export TINSHELL_HARNESS_PORTAL_DIR="$PORTAL/fixture"
      export TINSHELL_HARNESS_PORTAL_EMPTY="$PORTAL/empty"
      export TINSHELL_HARNESS_SCENARIO="$SCENARIO"
      export TINSHELL_HARNESS_RAW_OUT="$RAW"
      export TINSHELL_HARNESS_META_OUT="$META"
      export TINSHELL_HARNESS_SCALE=2
      rm -rf "$SCRATCH/runtime"
      mkdir -p "$SCRATCH/runtime"
      XDG_RUNTIME_DIR="$SCRATCH/runtime" gtk4-broadwayd :90 >"$SCRATCH/broadway.log" 2>&1 &
      bpid=$!
      trap "kill $bpid 2>/dev/null || true; wait $bpid 2>/dev/null || true" EXIT
      ready=0
      for _ in $(seq 1 50); do
        if ls "$SCRATCH/runtime"/broadway*.socket >/dev/null 2>&1; then
          ready=1
          break
        fi
        sleep 0.1
      done
      if [ "$ready" -ne 1 ]; then
        echo "capture-v1.sh: gtk4-broadwayd did not start for portal" >&2
        exit 1
      fi
      GDK_BACKEND=broadway BROADWAY_DISPLAY=:90 timeout "$BOUND" bash "$BUNDLE" >"$SCRATCH/render.log" 2>&1
    '; then
    rmdir "$PORTAL_MOUNTPOINT" 2>/dev/null || true
    echo "capture-v1.sh: render failed for $scenario" >&2
    cat "$SCRATCH/render.log" >&2 || true
    exit 1
  fi
  rmdir "$PORTAL_MOUNTPOINT" 2>/dev/null || true
  python3 "$HARNESS/capture/premul-to-png.py" \
    --raw "$raw" \
    --meta "$meta" \
    --out "$OUT_DIR/$scenario.png"
}

snapshot_files() {
  local scenario="$1"
  local source="$2"
  local bundle="$3"
  reset_env
  # Live Wayland GTK takes its font DPI from the settings portal (96 dpi).
  sed -i "s/^gtk-xft-dpi=.*/gtk-xft-dpi=98304/" "$SCRATCH/config/gtk-4.0/settings.ini"
  bundle_renderer "$source" "$bundle"
  local raw="$SCRATCH/$scenario.bgra"
  local meta="$SCRATCH/$scenario.json"
  mkdir -p "$FILES_MOUNTPOINT"
  if ! env SCRATCH="$SCRATCH" HARNESS="$HARNESS" V1_ROOT="$V1_ROOT" BOUND="$BOUND" \
    FILES_MOUNTPOINT="$FILES_MOUNTPOINT" SCENARIO="$scenario" BUNDLE="$bundle" \
    RAW="$raw" META="$meta" \
    unshare -rm bash -c '
      set -euo pipefail
      mount -t tmpfs -o size=64M tmpfs "$FILES_MOUNTPOINT"
      mount --rbind "$SCRATCH" /mnt
      mount -t tmpfs -o size=16M tmpfs /tmp
      mkdir -p "$SCRATCH"
      mount --rbind /mnt "$SCRATCH"
      FILES=/tmp/tinshell-harness-files
      mkdir -p "$FILES"
      mount --bind /mnt/files-mount "$FILES"
      mkdir -p "$FILES/listing" "$FILES/empty"
      cp -r "$HARNESS/fixtures/files/listing/." "$FILES/listing/"
      chmod -R u+rwX,go+rX "$FILES/listing"
      find "$FILES/listing" "$FILES/empty" -exec touch -h -d "2026-01-01T12:00:00Z" {} +
      touch -d "2026-01-01T12:00:00Z" "$FILES"
      export TINSHELL_HARNESS_FILES_DIR="$FILES/listing"
      export TINSHELL_HARNESS_FILES_EMPTY="$FILES/empty"
      export TINSHELL_HARNESS_FILES_ERROR="$FILES/missing"
      export TINSHELL_HARNESS_SCENARIO="$SCENARIO"
      export TINSHELL_HARNESS_RAW_OUT="$RAW"
      export TINSHELL_HARNESS_META_OUT="$META"
      export TINSHELL_HARNESS_SCALE=2
      export TINSHELL_HARNESS_TARGET=window
      export TINSHELL_HOST_INSTANCE=shell
      export TINSHELL_SHELL=1
      rm -rf "$SCRATCH/runtime"
      mkdir -p "$SCRATCH/runtime"
      XDG_RUNTIME_DIR="$SCRATCH/runtime" gtk4-broadwayd :90 >"$SCRATCH/broadway.log" 2>&1 &
      bpid=$!
      trap "kill $bpid 2>/dev/null || true; wait $bpid 2>/dev/null || true" EXIT
      ready=0
      for _ in $(seq 1 50); do
        if ls "$SCRATCH/runtime"/broadway*.socket >/dev/null 2>&1; then
          ready=1
          break
        fi
        sleep 0.1
      done
      if [ "$ready" -ne 1 ]; then
        echo "capture-v1.sh: gtk4-broadwayd did not start for files" >&2
        exit 1
      fi
      GDK_BACKEND=broadway BROADWAY_DISPLAY=:90 timeout "$BOUND" bash "$BUNDLE" >"$SCRATCH/render.log" 2>&1
    '; then
    rmdir "$FILES_MOUNTPOINT" 2>/dev/null || true
    echo "capture-v1.sh: render failed for $scenario" >&2
    cat "$SCRATCH/render.log" >&2 || true
    exit 1
  fi
  rmdir "$FILES_MOUNTPOINT" 2>/dev/null || true
  python3 "$HARNESS/capture/premul-to-png.py" \
    --raw "$raw" \
    --meta "$meta" \
    --out "$OUT_DIR/$scenario.png"
}

snapshot_greeter() {
  local scenario="$1"
  local source="$2"
  local bundle="$3"
  reset_env
  bundle_renderer "$source" "$bundle"
  local raw="$SCRATCH/$scenario.bgra"
  local meta="$SCRATCH/$scenario.json"
  if ! env SCRATCH="$SCRATCH" HARNESS="$HARNESS" V1_ROOT="$V1_ROOT" BOUND="$BOUND" \
    SCENARIO="$scenario" BUNDLE="$bundle" RAW="$raw" META="$meta" \
    unshare -rm bash -c '
      set -euo pipefail
      mount -t tmpfs -o size=16M tmpfs /etc/greetd/tinshell-greeter
      cp "$V1_ROOT/apps/greeter/config.schema.json" /etc/greetd/tinshell-greeter/config.schema.json
      cp "$V1_ROOT/apps/greeter/config.defaults.json" /etc/greetd/tinshell-greeter/config.defaults.json
      cp "$HARNESS/fixtures/config/greeter.json" /etc/greetd/tinshell-greeter/config.json
      mount -t tmpfs -o size=4M tmpfs /usr/share/wayland-sessions
      printf "[Desktop Entry]\nName=Hyprland\nExec=/usr/bin/true\nDesktopNames=Hyprland\n" > /usr/share/wayland-sessions/hyprland.desktop
      printf "[Desktop Entry]\nName=Sway\nExec=/usr/bin/true\nDesktopNames=sway\n" > /usr/share/wayland-sessions/sway.desktop
      printf "fixture-user:x:0:0:fixture:/tmp:/usr/bin/bash\n" > "$SCRATCH/fake-passwd"
      mount --bind "$SCRATCH/fake-passwd" /etc/passwd
      export TINSHELL_GREETER_STATE_FILE="$SCRATCH/state/greeter-last-user"
      export TINSHELL_HARNESS_SCENARIO="$SCENARIO"
      export TINSHELL_HARNESS_RAW_OUT="$RAW"
      export TINSHELL_HARNESS_META_OUT="$META"
      export TINSHELL_HARNESS_SCALE=2
      export TINSHELL_HARNESS_TARGET=window
      export TINSHELL_HOST_INSTANCE=shell
      export TINSHELL_SHELL=1
      rm -rf "$SCRATCH/runtime"
      mkdir -p "$SCRATCH/runtime"
      XDG_RUNTIME_DIR="$SCRATCH/runtime" gtk4-broadwayd :90 >"$SCRATCH/broadway.log" 2>&1 &
      bpid=$!
      trap "kill $bpid 2>/dev/null || true; wait $bpid 2>/dev/null || true" EXIT
      ready=0
      for _ in $(seq 1 50); do
        if ls "$SCRATCH/runtime"/broadway*.socket >/dev/null 2>&1; then
          ready=1
          break
        fi
        sleep 0.1
      done
      if [ "$ready" -ne 1 ]; then
        echo "capture-v1.sh: gtk4-broadwayd did not start for greeter" >&2
        exit 1
      fi
      GDK_BACKEND=broadway BROADWAY_DISPLAY=:90 timeout "$BOUND" bash "$BUNDLE" >"$SCRATCH/render.log" 2>&1
    '; then
    echo "capture-v1.sh: render failed for $scenario" >&2
    cat "$SCRATCH/render.log" >&2 || true
    exit 1
  fi
  python3 "$HARNESS/capture/premul-to-png.py" \
    --raw "$raw" \
    --meta "$meta" \
    --out "$OUT_DIR/$scenario.png"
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
      start_broadway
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
      stop_broadway
      ;;
    promptd-*|polkit-*)
      internal="${scenario#promptd-}"
      snapshot_broadway "$internal" \
        "$HARNESS/capture/render-v1-promptd.ts" \
        "$SCRATCH/render-v1-promptd.sh" \
        "$scenario" \
        TINSHELL_HARNESS_GTK_XFT_DPI=98304
      ;;
    notifications-*)
      internal="${scenario#notifications-}"
      extra_env=()
      case "$scenario" in
        notifications-popup-entrance-*) extra_env+=(TINSHELL_HARNESS_ALLOW_EMPTY=1) ;;
      esac
      snapshot_broadway "$internal" \
        "$HARNESS/capture/render-v1-notifications.ts" \
        "$SCRATCH/render-v1-notifications.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HARNESS_GTK_XFT_DPI=98304 \
        "${extra_env[@]}"
      ;;
    notification-popup-in-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-notifications.ts" \
        "$SCRATCH/render-v1-notifications.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HARNESS_GTK_XFT_DPI=98304 \
        TINSHELL_HARNESS_ALLOW_EMPTY=1
      ;;
    clipboard-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-clipboard.ts" \
        "$SCRATCH/render-v1-clipboard.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HARNESS_GTK_XFT_DPI=98304
      ;;
    keyboard-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-keyboard.ts" \
        "$SCRATCH/render-v1-keyboard.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HARNESS_GTK_XFT_DPI=98304
      ;;
    launcher-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-launcher.ts" \
        "$SCRATCH/render-v1-launcher.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window
      ;;
    portal-*)
      snapshot_portal "$scenario" \
        "$HARNESS/capture/render-v1-portal.ts" \
        "$SCRATCH/render-v1-portal.sh"
      ;;
    notes-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-notes.ts" \
        "$SCRATCH/render-v1-notes.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HARNESS_GTK_XFT_DPI=98304 \
        TINSHELL_HOST_INSTANCE=shell \
        TINSHELL_SHELL=1
      ;;
    files-*)
      snapshot_files "$scenario" \
        "$HARNESS/capture/render-v1-files.ts" \
        "$SCRATCH/render-v1-files.sh"
      ;;
    annotate-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-annotate.ts" \
        "$SCRATCH/render-v1-annotate.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HOST_INSTANCE=shell \
        TINSHELL_SHELL=1
      ;;
    media-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-media.ts" \
        "$SCRATCH/render-v1-media.sh" \
        "$scenario" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HOST_INSTANCE=shell \
        TINSHELL_SHELL=1
      ;;
    greeter-*)
      snapshot_greeter "$scenario" \
        "$HARNESS/capture/render-v1-greeter.ts" \
        "$SCRATCH/render-v1-greeter.sh"
      ;;
    applet-*|dock-pill-*|dock-overflow-*|dock-move-*|dock-clock-*|dock-panel-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-dock.ts" \
        "$SCRATCH/render-v1-dock.sh" \
        "$scenario" \
        TINSHELL_HARNESS_MANIFEST="$HARNESS/manifest/scenarios.json" \
        TINSHELL_HARNESS_TARGET=window \
        TINSHELL_HOST_INSTANCE=shell \
        TINSHELL_SHELL=1
      ;;
    dock-menu-*)
      snapshot_broadway "$scenario" \
        "$HARNESS/capture/render-v1-menu.ts" \
        "$SCRATCH/render-v1-menu.sh" \
        "$scenario" \
        TINSHELL_HARNESS_MANIFEST="$HARNESS/manifest/scenarios.json"
      ;;
  esac
done
