#!/usr/bin/env bash
# Compare the Rust vertical slice renders with the committed v1 Cairo references.
#
# Usage:
#   compare-slice.sh
set -euo pipefail

HARNESS="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ROOT="$(cd "$HARNESS/.." && pwd)"
BOUND="${TINSHELL_HARNESS_TIMEOUT:-180}"

SCRATCH="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-harness-slice.XXXXXX")"
cleanup() { rm -rf "$SCRATCH"; }
trap cleanup EXIT INT TERM

mkdir -p "$SCRATCH"/{config,state,data,cache,runtime,home,renders}

echo "== build pixdiff"
timeout 300s cargo build --manifest-path "$HARNESS/Cargo.toml" --bin pixdiff >/dev/null
PIXDIFF="$HARNESS/target/debug/pixdiff"
[ -x "$PIXDIFF" ] || { echo "compare-slice.sh: missing $PIXDIFF" >&2; exit 1; }

echo "== render vertical slice"
XDG_CONFIG_HOME="$SCRATCH/config" \
  XDG_STATE_HOME="$SCRATCH/state" \
  XDG_DATA_HOME="$SCRATCH/data" \
  XDG_CACHE_HOME="$SCRATCH/cache" \
  XDG_RUNTIME_DIR="$SCRATCH/runtime" \
  TZ=UTC \
  LANG=C.UTF-8 \
  LC_ALL=C.UTF-8 \
  FONTCONFIG_FILE="$HARNESS/fixtures/fonts/fonts.conf" \
  timeout "$BOUND" cargo run --offline -q --manifest-path "$ROOT/Cargo.toml" \
    -p tinshell-slice -- render --out "$SCRATCH/renders" >/dev/null

for stale in "$SCRATCH/renders"/dock-clock-*.png "$SCRATCH/renders"/dock-menu-*.png; do
  if [ -e "$stale" ]; then
    echo "compare-slice.sh: slice render emitted a production-named file: $stale" >&2
    exit 1
  fi
done

# Slice menu renders are a preview surface with no committed v1 reference.
pairs=(
  "dock-pill-default:dock-pill-default.png"
  "files-card-default:files-card-default.png"
  "slice-clock-digital-stacked:slice-clock-digital-stacked.png"
  "slice-clock-digital-one-line:slice-clock-digital-one-line.png"
  "slice-clock-analogue-stacked:slice-clock-analogue-stacked.png"
  "slice-clock-clean-stacked:slice-clock-clean-stacked.png"
  "slice-clock-transient-volume:slice-clock-transient-volume.png"
  "slice-clock-hover:slice-clock-hover.png"
  "slice-clock-active:slice-clock-active.png"
)

for pair in "${pairs[@]}"; do
  id="${pair%%:*}"
  file="${pair##*:}"
  expected="$HARNESS/expected/v1/$id.png"
  actual="$SCRATCH/renders/$file"
  [ -f "$expected" ] || { echo "compare-slice.sh: missing expected image $expected" >&2; exit 1; }
  [ -f "$actual" ] || { echo "compare-slice.sh: missing slice render $actual" >&2; exit 1; }
  echo -n "$file: "
  out="$(timeout 60s "$PIXDIFF" "$expected" "$actual")"
  echo "$out"
  case "$out" in
    "PASS differing_pixels=0 "*) ;;
    *)
      echo "compare-slice.sh: expected zero differing pixels for $id" >&2
      exit 1
      ;;
  esac
done

echo "SLICE COMPARE PASS"
