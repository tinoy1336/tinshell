#!/usr/bin/env bash
# Build the workspace release binaries and record the source stamp.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
root="$(cd -- "$script_dir/.." && pwd)"
# shellcheck source=lib/common.sh
. "$script_dir/lib/common.sh"

quiet=0
dry_run=0
for arg in "$@"; do
  case "$arg" in
    --quiet) quiet=1 ;;
    --force) : ;;
    --dry-run) dry_run=1 ;;
    -h|--help)
      printf 'usage: build-all.sh [--quiet] [--force] [--dry-run]\n'
      exit 0
      ;;
    *)
      printf 'build-all: unknown argument: %s\n' "$arg" >&2
      exit 1
      ;;
  esac
done

if [ "$dry_run" -eq 1 ]; then
  printf 'dry-run: cargo build --offline --workspace --release\n'
  printf 'dry-run: python3 %s/build_stamp.py write --root %s\n' "$script_dir" "$root"
  exit 0
fi

command -v cargo >/dev/null 2>&1 || die "cargo is required"
if [ "$quiet" -eq 1 ]; then
  cargo build --offline --workspace --release --quiet --manifest-path "$root/Cargo.toml"
else
  cargo build --offline --workspace --release --manifest-path "$root/Cargo.toml"
  printf 'build-all: release workspace binaries built\n'
fi
python3 "$script_dir/build_stamp.py" write --root "$root" --quiet
