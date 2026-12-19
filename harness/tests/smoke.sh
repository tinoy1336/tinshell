#!/usr/bin/env bash
# End-to-end smoke test for the deterministic pixel harness.
#
# Usage:
#   smoke.sh --v1-root DIR
#
# Captures one reference scenario from every capture family in isolated
# temporary directories, compares each capture against the committed expected
# image, then proves the failure path with a mutated image and a cropped image.
set -euo pipefail

HARNESS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
V1_ROOT="${TINSHELL_V1_ROOT:-}"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --v1-root)
      V1_ROOT="$2"
      shift 2
      ;;
    -h|--help)
      echo "usage: smoke.sh --v1-root DIR"
      exit 0
      ;;
    *)
      echo "unknown argument: $1" >&2
      exit 2
      ;;
  esac
done
if [ -z "$V1_ROOT" ] || [ ! -f "$V1_ROOT/common/applets/backdrop.ts" ]; then
  echo "smoke.sh: --v1-root or TINSHELL_V1_ROOT must name the reference tree" >&2
  exit 2
fi
command -v python3 >/dev/null 2>&1 || { echo "smoke.sh: python3 is not on PATH" >&2; exit 2; }
python3 -c 'import PIL' 2>/dev/null || { echo "smoke.sh: python3 Pillow is required" >&2; exit 2; }

SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-harness-smoke.XXXXXX")"
cleanup() { rm -rf "$SCRATCH"; }
trap cleanup EXIT INT TERM

echo "== manifest check"
python3 - "$HARNESS" <<'PY'
import hashlib
import json
import struct
import sys
from pathlib import Path

harness = Path(sys.argv[1])
manifest = json.loads((harness / "manifest" / "scenarios.json").read_text())
schema = json.loads((harness / "manifest" / "schema.json").read_text())
assert schema["$defs"]["scenario"]["properties"]["surface"]["enum"]
ids = [item["id"] for item in manifest["scenarios"]]
assert len(ids) == len(set(ids)), "duplicate scenario id"
assert len(ids) >= 100, len(ids)
required = {"id", "title", "surface", "app", "tier", "capture", "geometry", "state", "expected"}
for item in manifest["scenarios"]:
    assert required <= item.keys(), item["id"]
    assert item["expected"]["required_differing_pixels"] == 0
for item in manifest["scenarios"]:
    expected = item["expected"]
    if expected["status"] != "captured":
        continue
    path = harness.parent / expected["image"]
    data = path.read_bytes()
    assert hashlib.sha256(data).hexdigest() == expected["sha256"], path
    width, height = struct.unpack(">II", data[16:24])
    assert f"{width}x{height}" == expected["dimensions"], path
print(f"manifest: {len(ids)} scenarios, {sum(1 for i in manifest['scenarios'] if i['expected']['status'] == 'captured')} captured")
PY

echo "== build pixdiff"
timeout 300s cargo build --manifest-path "$HARNESS/Cargo.toml" --bin pixdiff
PIXDIFF="$HARNESS/target/debug/pixdiff"
[ -x "$PIXDIFF" ] || { echo "smoke.sh: missing $PIXDIFF" >&2; exit 1; }

echo "== capture v1 references"
timeout 480s bash "$HARNESS/capture/capture-v1.sh" --v1-root "$V1_ROOT" --out "$SCRATCH/captured" \
  dock-pill card promptd-askpass-default polkit-approval-pending \
  notifications-popup-normal notifications-centre-populated clipboard-history \
  keyboard-standard-none launcher-results-apps portal-listing portal-error \
  notes-editing files-listing annotate-tool-rect media-image \
  greeter-login-empty applet-volume-panel-open dock-pill-bottom-middle-closed \
  dock-overflow-auto-expanded dock-menu-wifi-open \
  applet-volume-panel-opening dock-overflow-reveal-f6-t100ms \
  dock-menu-fade-f5-t90ms

for pair in \
  "dock-pill-default:dock-pill-default.png" \
  "files-card-default:files-card-default.png" \
  "promptd-askpass-default:promptd-askpass-default.png" \
  "polkit-approval-pending:polkit-approval-pending.png" \
  "notifications-popup-normal:notifications-popup-normal.png" \
  "notifications-centre-populated:notifications-centre-populated.png" \
  "clipboard-history:clipboard-history.png" \
  "keyboard-standard-none:keyboard-standard-none.png" \
  "launcher-results-apps:launcher-results-apps.png" \
  "portal-listing:portal-listing.png" \
  "portal-error:portal-error.png" \
  "notes-editing:notes-editing.png" \
  "files-listing:files-listing.png" \
  "annotate-tool-rect:annotate-tool-rect.png" \
  "media-image:media-image.png" \
  "greeter-login-empty:greeter-login-empty.png" \
  "applet-volume-panel-open:applet-volume-panel-open.png" \
  "dock-pill-bottom-middle-closed:dock-pill-bottom-middle-closed.png" \
  "dock-overflow-auto-expanded:dock-overflow-auto-expanded.png" \
  "dock-menu-wifi-open:dock-menu-wifi-open.png" \
  "applet-volume-panel-opening:applet-volume-panel-opening.png" \
  "dock-overflow-reveal-f6-t100ms:dock-overflow-reveal-f6-t100ms.png" \
  "dock-menu-fade-f5-t90ms:dock-menu-fade-f5-t90ms.png"; do
  id="${pair%%:*}"
  file="${pair##*:}"
  expected="$HARNESS/expected/v1/$id.png"
  actual="$SCRATCH/captured/$file"
  echo "== zero-diff pass: $id"
  [ -f "$expected" ] || { echo "smoke.sh: missing expected image $expected" >&2; exit 1; }
  [ -f "$actual" ] || { echo "smoke.sh: missing captured image $actual" >&2; exit 1; }
  out="$(timeout 60s "$PIXDIFF" "$expected" "$actual")"
  echo "$out"
  case "$out" in
    "PASS differing_pixels=0 "*) ;;
    *)
      echo "smoke.sh: expected zero differing pixels for $id" >&2
      exit 1
      ;;
  esac
done

echo "== synthetic differing-pixel failure"
python3 "$HARNESS/tests/make-synthetic.py" \
  "$SCRATCH/captured/dock-pill-default.png" \
  "$SCRATCH/mutated.png" \
  "$SCRATCH/cropped.png"
set +e
fail_out="$(timeout 60s "$PIXDIFF" "$SCRATCH/captured/dock-pill-default.png" "$SCRATCH/mutated.png" --diff "$SCRATCH/mutated.diff.png" 2>&1)"
fail_status=$?
set -e
echo "$fail_out"
if [ "$fail_status" -ne 1 ]; then
  echo "smoke.sh: mutated image should exit 1, got $fail_status" >&2
  exit 1
fi
case "$fail_out" in
  *"differing_pixels=3 "*"bbox=10,20,21,21 "*"diff_image=$SCRATCH/mutated.diff.png"*)
    ;;
  *)
    echo "smoke.sh: unexpected failure line for mutated image" >&2
    exit 1
    ;;
esac
[ -s "$SCRATCH/mutated.diff.png" ] || { echo "smoke.sh: diff image was not written" >&2; exit 1; }

echo "== dimension mismatch failure"
set +e
dim_out="$(timeout 60s "$PIXDIFF" "$SCRATCH/captured/dock-pill-default.png" "$SCRATCH/cropped.png" --diff "$SCRATCH/cropped.diff.png" 2>&1)"
dim_status=$?
set -e
echo "$dim_out"
if [ "$dim_status" -ne 2 ]; then
  echo "smoke.sh: cropped image should exit 2, got $dim_status" >&2
  exit 1
fi
case "$dim_out" in
  *"FAIL dimension_mismatch expected=228x280 actual=227x279"*) ;;
  *)
    echo "smoke.sh: unexpected dimension failure line" >&2
    exit 1
    ;;
esac
[ -s "$SCRATCH/cropped.diff.png" ] || { echo "smoke.sh: dimension diff image was not written" >&2; exit 1; }

echo "== production render oracle"
bash "$HARNESS/tests/pixel-oracle.sh"

echo "SMOKE PASS"
