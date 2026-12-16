# shellcheck shell=bash
# Find and execute compiled tinshell v2 binaries from the checkout.

tin_find_bin() {
  local root="$1" name="$2" candidate
  if [ -n "${TINSHELL_BIN_DIR:-}" ]; then
    candidate="$TINSHELL_BIN_DIR/$name"
    if [ -x "$candidate" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  fi
  for candidate in "$root/target/release/$name" "$root/target/debug/$name"; do
    if [ -x "$candidate" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
}

tin_exec_bin() {
  local root="$1" name="$2" binary
  shift 2
  if ! binary="$(tin_find_bin "$root" "$name")"; then
    printf 'tinshell-v2: missing binary %s (build the workspace or set TINSHELL_BIN_DIR)\n' "$name" >&2
    exit 127
  fi
  exec "$binary" "$@"
}
