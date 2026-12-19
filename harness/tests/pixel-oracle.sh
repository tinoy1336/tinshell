#!/usr/bin/env bash
# Render every captured manifest scenario from workspace binaries and compare
# each frame with its committed v1 reference.
#
# Usage:
#   harness/tests/pixel-oracle.sh
set -euo pipefail

HARNESS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$HARNESS/.." && pwd)"
PIXDIFF="$HARNESS/target/debug/pixdiff"
SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-pixel-oracle.XXXXXX")"
cleanup() { rm -rf "$SCRATCH"; }
trap cleanup EXIT INT TERM

if [ "$(uname -s)" != "Linux" ]; then
  echo "pixel-oracle.sh: expected a Linux host" >&2
  exit 2
fi
command -v python3 >/dev/null 2>&1 || { echo "pixel-oracle.sh: python3 is not on PATH" >&2; exit 2; }
[ -f "$HARNESS/fixtures/fonts/fonts.conf" ] || {
  echo "pixel-oracle.sh: missing pinned fontconfig file" >&2
  exit 2
}

mkdir -p "$SCRATCH"/{home,config,state,data,cache,runtime,tmp,portal,renders,diffs}

echo "== build render binaries and pixdiff"
if ! timeout 600s cargo build --offline --workspace --bins --release \
  --manifest-path "$ROOT/Cargo.toml" >"$SCRATCH/build.log" 2>&1; then
  tail -60 "$SCRATCH/build.log" >&2
  echo "pixel-oracle.sh: workspace render build failed" >&2
  exit 1
fi
if ! timeout 300s cargo build --offline --manifest-path "$HARNESS/Cargo.toml" --bin pixdiff \
  >"$SCRATCH/pixdiff-build.log" 2>&1; then
  tail -60 "$SCRATCH/pixdiff-build.log" >&2
  echo "pixel-oracle.sh: pixdiff build failed" >&2
  exit 1
fi
[ -x "$PIXDIFF" ] || { echo "pixel-oracle.sh: missing $PIXDIFF" >&2; exit 1; }

export HOME="$SCRATCH/home"
export XDG_CONFIG_HOME="$SCRATCH/config"
export XDG_STATE_HOME="$SCRATCH/state"
export XDG_DATA_HOME="$SCRATCH/data"
export XDG_CACHE_HOME="$SCRATCH/cache"
export XDG_RUNTIME_DIR="$SCRATCH/runtime"
export TMPDIR="$SCRATCH/tmp"
export TZ=UTC
export LANG=C.UTF-8
export LC_ALL=C.UTF-8
export FONTCONFIG_FILE="$HARNESS/fixtures/fonts/fonts.conf"
export TINSHELL_PORTAL_RENDER_ROOT="$SCRATCH/portal"

render_bin() {
  local name="$1"
  local dir="$SCRATCH/renders/$name"
  mkdir -p "$dir"
  if ! timeout 180s "$ROOT/target/release/$name" --out "$dir" >"$SCRATCH/$name.log" 2>&1; then
    tail -40 "$SCRATCH/$name.log" >&2
    echo "pixel-oracle.sh: renderer $name failed" >&2
    exit 1
  fi
}

echo "== render captured scenarios"
for name in \
  dock-render \
  launcher-render \
  notifications-render \
  clipboard-render \
  keyboard-render \
  promptd-render \
  portal-render \
  notes-render \
  files-render \
  annotate-render \
  media-render \
  greeter-render; do
  render_bin "$name"
done
mkdir -p "$SCRATCH/renders/slice"
if ! timeout 180s "$ROOT/target/release/tinshell-slice" render \
  --out "$SCRATCH/renders/slice" >"$SCRATCH/tinshell-slice.log" 2>&1; then
  tail -40 "$SCRATCH/tinshell-slice.log" >&2
  echo "pixel-oracle.sh: renderer tinshell-slice failed" >&2
  exit 1
fi

python3 - "$HARNESS" >"$SCRATCH/map.tsv" <<'PY'
import json
import sys
from pathlib import Path

harness = Path(sys.argv[1])
manifest = json.loads((harness / "manifest" / "scenarios.json").read_text())


def owner(scenario_id):
    if scenario_id == "files-card-default":
        return "files-card", "slice"
    if scenario_id.startswith("slice-clock-"):
        return "slice-clock", "slice"
    if scenario_id.startswith(("applet-", "dock-")):
        return "dock-applets-menus", "dock-render"
    if scenario_id.startswith(("notification-", "notifications-")):
        return "notifications", "notifications-render"
    if scenario_id.startswith("launcher-"):
        return "launcher", "launcher-render"
    if scenario_id.startswith("promptd-"):
        return "promptd", "promptd-render"
    if scenario_id.startswith("polkit-"):
        return "polkit", "promptd-render"
    if scenario_id.startswith("portal-"):
        return "portal", "portal-render"
    if scenario_id.startswith("notes-"):
        return "notes", "notes-render"
    if scenario_id.startswith("files-"):
        return "files", "files-render"
    if scenario_id.startswith("annotate-"):
        return "annotate", "annotate-render"
    if scenario_id.startswith("media-"):
        return "media", "media-render"
    if scenario_id.startswith("greeter-"):
        return "greeter", "greeter-render"
    if scenario_id.startswith("clipboard-"):
        return "clipboard", "clipboard-render"
    if scenario_id.startswith("keyboard-"):
        return "keyboard", "keyboard-render"
    raise SystemExit(f"unmapped captured scenario: {scenario_id}")


for scenario in manifest["scenarios"]:
    expected = scenario["expected"]
    if expected["status"] != "captured":
        continue
    scenario_id = scenario["id"]
    family, renderer = owner(scenario_id)
    print(f"{scenario_id}\t{family}\t{renderer}\t{scenario_id}.png")
PY
[ -s "$SCRATCH/map.tsv" ] || { echo "pixel-oracle.sh: empty scenario map" >&2; exit 1; }

dock_expected="$(awk -F '\t' '$2 == "dock-applets-menus" { count++ } END { print count + 0 }' "$SCRATCH/map.tsv")"
slice_clock_expected="$(awk -F '\t' '$2 == "slice-clock" { count++ } END { print count + 0 }' "$SCRATCH/map.tsv")"
if [ "$dock_expected" -ne 232 ] || [ "$slice_clock_expected" -ne 7 ] || [ $((dock_expected + slice_clock_expected)) -ne 239 ]; then
  echo "FAIL dock production coverage: expected 232 dock/applet/menu plus 7 slice-clock scenarios, mapped $dock_expected and $slice_clock_expected"
  exit 1
fi
launcher_expected="$(awk -F '\t' '$2 == "launcher" { count++ } END { print count + 0 }' "$SCRATCH/map.tsv")"
notifications_expected="$(awk -F '\t' '$2 == "notifications" { count++ } END { print count + 0 }' "$SCRATCH/map.tsv")"
if [ "$launcher_expected" -ne 13 ] || [ "$notifications_expected" -ne 26 ]; then
  echo "FAIL launcher and notification production coverage: expected 13 launcher and 26 notification scenarios, mapped $launcher_expected and $notifications_expected"
  exit 1
fi
production_expected="$(awk -F '\t' '$3 != "slice" { count++ } END { print count + 0 }' "$SCRATCH/map.tsv")"
slice_preview_expected="$(awk -F '\t' '$3 == "slice" { count++ } END { print count + 0 }' "$SCRATCH/map.tsv")"
if [ "$production_expected" -ne 361 ] || [ "$slice_preview_expected" -ne 8 ]; then
  echo "FAIL captured oracle coverage: expected 361 production-path and 8 slice preview scenarios, mapped $production_expected and $slice_preview_expected"
  exit 1
fi

# Fail when the dock renderer falls back to fixture-only scenario renderers or
# drops the production scene and menu paths.
if grep -Eq 'parity::render_scenario|menu::render_scenario' "$ROOT/crates/tinshell-dock/src/bin/dock-render.rs"; then
  echo "FAIL dock-render still calls a fixture-only or menu scenario renderer"
  exit 1
fi
if ! grep -q 'tinshell_dock::fixture::render_scenario' "$ROOT/crates/tinshell-dock/src/bin/dock-render.rs"; then
  echo "FAIL dock-render does not call the production fixture driver"
  exit 1
fi
if ! grep -q 'render_scene_png' "$ROOT/crates/tinshell-dock/src/fixture.rs" || ! grep -q 'render_menu_png' "$ROOT/crates/tinshell-dock/src/fixture.rs"; then
  echo "FAIL dock fixture driver does not render through production scene and menu painters"
  exit 1
fi

# Fail when the launcher or notification renderers fall back to fixture-only
# scenario renderers or stop calling the production window, popup or centre paths.
if grep -Eq 'parity::render_scenario|tinshell_launcher::parity' "$ROOT/crates/tinshell-launcher/src/bin/launcher-render.rs"; then
  echo "FAIL launcher-render still calls a fixture-only scenario renderer"
  exit 1
fi
if ! grep -q 'render_png' "$ROOT/crates/tinshell-launcher/src/bin/launcher-render.rs" || ! grep -q 'LauncherWindow' "$ROOT/crates/tinshell-launcher/src/fixture.rs" || ! grep -q 'render_png' "$ROOT/crates/tinshell-launcher/src/fixture.rs"; then
  echo "FAIL launcher fixture driver does not render through the production LauncherWindow"
  exit 1
fi
if grep -Eq 'parity::render_scenario|tinshell_notifications::parity' "$ROOT/crates/tinshell-notifications/src/bin/notifications-render.rs"; then
  echo "FAIL notifications-render still calls a fixture-only scenario renderer"
  exit 1
fi
if ! grep -q 'tinshell_notifications::fixture' "$ROOT/crates/tinshell-notifications/src/bin/notifications-render.rs" || ! grep -q 'PopupSurfaceState' "$ROOT/crates/tinshell-notifications/src/fixture.rs" || ! grep -q 'CentreState' "$ROOT/crates/tinshell-notifications/src/fixture.rs" || ! grep -q 'render_png' "$ROOT/crates/tinshell-notifications/src/fixture.rs"; then
  echo "FAIL notification fixture driver does not render through the production popup and centre paths"
  exit 1
fi

echo "== compare with committed references"
total=0
passed=0
failed=0
while IFS=$'\t' read -r id family renderer relpath; do
  total=$((total + 1))
  expected="$HARNESS/expected/v1/$id.png"
  actual="$SCRATCH/renders/$renderer/$relpath"
  if [ ! -f "$expected" ]; then
    echo "FAIL $id: missing expected image $expected"
    failed=$((failed + 1))
    continue
  fi
  if [ ! -f "$actual" ]; then
    echo "FAIL $id: missing rendered image $actual"
    failed=$((failed + 1))
    continue
  fi
  set +e
  out="$(timeout 30s "$PIXDIFF" "$expected" "$actual" --diff "$SCRATCH/diffs/$id.diff.png" 2>&1)"
  status=$?
  set -e
  if [ "$status" -eq 0 ]; then
    case "$out" in
      "PASS differing_pixels=0 "*)
        passed=$((passed + 1))
        ;;
      *)
        echo "FAIL $id: unexpected pixdiff pass line: $out"
        failed=$((failed + 1))
        ;;
    esac
  else
    echo "FAIL $id: $out"
    failed=$((failed + 1))
  fi
done <"$SCRATCH/map.tsv"

echo "== renderer coverage"
echo "production dock renderer with fixture live state: dock, applets, clocks, menus (232) via dock-render"
echo "production launcher renderer with fixture live state: launcher (13) via launcher-render"
echo "production notification renderer with fixture popup and centre state: notifications and centre (26) via notifications-render"
echo "production draw with fixture state: annotate (11), clipboard (9), files (10), greeter (6), keyboard (7), media (4), notes (5), promptd (24), polkit (3)"
echo "production backend, pointer routing and draw with fixture D-Bus options: portal (11)"
echo "slice renderer for the 3-slot slice pill and files card previews: slice-clock (7) and files-card-default (1) via tinshell-slice"
echo "production-path captured: $production_expected; slice previews: $slice_preview_expected; total captured: $total"

if [ "$failed" -ne 0 ]; then
  echo "ORACLE FAIL captured=$total passed=$passed failed=$failed"
  exit 1
fi
echo "ORACLE PASS captured=$total passed=$passed failed=$failed"
