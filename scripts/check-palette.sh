#!/usr/bin/env bash
# Palette carrier gate. Exit 0 current, 1 drift or pin mismatch, 2 render failure.
set -euo pipefail
dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
pin="$dir/palette/pin.json"

usage() {
  printf 'usage: check-palette.sh [--write]\n'
}

mode="check"
for arg in "$@"; do
  case "$arg" in
    --write) mode="write" ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'check-palette: unknown argument: %s\n' "$arg" >&2; usage >&2; exit 2 ;;
  esac
done

if ! python3 "$dir/lib/palette_pin_check.py" "$pin"; then
  printf 'render-failed: palette pin is unusable\n' >&2
  exit 2
fi

# Fall back to the committed pinned palette copy when the invoking home has
# none, so clean runners can verify carriers without a user palette config.
if [ -z "${COLOURWAY_PALETTE:-}" ]; then
  if [ -z "${HOME:-}" ] || [ ! -e "$HOME/.config/colourway/palette.json" ]; then
    export COLOURWAY_PALETTE="$dir/palette/palette.json"
  fi
fi

binary="${TINSHELL_PALETTE_BIN:-}"
if [ -z "$binary" ]; then
  root="$(cd -- "$dir/.." && pwd)"
  # shellcheck source=lib/tinshell-bin.sh
  . "$dir/lib/tinshell-bin.sh"
  if ! binary="$(tin_find_bin "$root" tinshell-palette)"; then
    if command -v tinshell-palette >/dev/null 2>&1; then
      binary="$(command -v tinshell-palette)"
    else
      binary=""
    fi
  fi
fi
if [ -z "$binary" ] || [ ! -x "$binary" ]; then
  printf 'render-failed: tinshell-palette binary missing; build the workspace\n' >&2
  exit 2
fi

set +e
"$binary" "$mode" --pin "$pin"
rc=$?
set -e
case "$rc" in
  0|1|2) exit "$rc" ;;
  *) printf 'render-failed: tinshell-palette exited %s\n' "$rc" >&2; exit 2 ;;
esac
