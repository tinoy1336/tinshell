#!/usr/bin/env bash
# Verify the compiled binaries exist and match the current source stamp.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")" && pwd)"
root="$(cd -- "$script_dir/.." && pwd)"
# shellcheck source=lib/common.sh
. "$script_dir/lib/common.sh"
# shellcheck source=lib/tinshell-bin.sh
. "$script_dir/lib/tinshell-bin.sh"

quiet=0
dry_run=0
for arg in "$@"; do
  case "$arg" in
    --quiet) quiet=1 ;;
    --dry-run) dry_run=1 ;;
    -h|--help)
      printf 'usage: check-builds.sh [--quiet] [--dry-run]\n'
      exit 0
      ;;
    *)
      printf 'check-builds: unknown argument: %s\n' "$arg" >&2
      exit 1
      ;;
  esac
done

required=(tinshell-host tinshell-mode tinshell-route tinshell-boot tinshell-greeter tinshell-rules tinshell-palette tinshell-emoji)
if [ "$dry_run" -eq 1 ]; then
  for bin in "${required[@]}"; do
    printf 'dry-run: requires binary %s\n' "$bin"
  done
  printf 'dry-run: check source stamp with build_stamp.py\n'
  exit 0
fi

missing=0
for bin in "${required[@]}"; do
  if ! tin_find_bin "$root" "$bin" >/dev/null; then
    printf 'check-builds: missing binary: %s\n' "$bin" >&2
    missing=1
  fi
done

stamp_ok=1
stamp_args=(check --root "$root")
if [ "$quiet" -eq 1 ]; then
  stamp_args+=(--quiet)
fi
if ! stamp_output="$(python3 "$script_dir/build_stamp.py" "${stamp_args[@]}" 2>&1)"; then
  printf '%s\n' "$stamp_output" >&2
  stamp_ok=0
elif [ "$quiet" -ne 1 ] && [ -n "$stamp_output" ]; then
  printf '%s\n' "$stamp_output"
fi

if [ "$missing" -ne 0 ] || [ "$stamp_ok" -ne 1 ]; then
  exit 1
fi
if [ "$quiet" -ne 1 ]; then
  printf 'check-builds: binaries present and source stamp current\n'
fi
