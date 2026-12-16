# shellcheck shell=bash
# Installer helpers shared by user, root and greeter deploy scripts.
# Callers set DRY_RUN to 0 or 1 before sourcing.

SYSROOT="${TINSHELL_SYSROOT:-}"

sysroot_path() {
  printf '%s%s\n' "$SYSROOT" "$1"
}

run_cmd() {
  if [ "${DRY_RUN:-0}" = 1 ]; then
    local out="dry-run:"
    local arg
    for arg in "$@"; do
      out+=" $(printf '%q' "$arg")"
    done
    printf '%s\n' "$out"
    return 0
  fi
  "$@"
}

install_file() {
  local mode="$1" src="$2" dst="$3"
  if [ ! -f "$src" ]; then
    printf 'install: source missing: %s\n' "$src" >&2
    return 1
  fi
  if [ "${DRY_RUN:-0}" = 1 ]; then
    printf 'dry-run: install -Dm%s %s %s\n' "$mode" "$src" "$dst"
    return 0
  fi
  install -Dm"$mode" "$src" "$dst"
}

install_rendered() {
  local mode="$1" src="$2" dst="$3" tmp
  if [ "${DRY_RUN:-0}" = 1 ]; then
    printf 'dry-run: render %s -> %s (mode %s)\n' "$src" "$dst" "$mode"
    return 0
  fi
  tmp="$(mktemp)"
  if ! render_template "$src" "$tmp"; then
    rm -f "$tmp"
    return 1
  fi
  install -Dm"$mode" "$tmp" "$dst"
  rm -f "$tmp"
}

link_file() {
  local target="$1" link="$2"
  if [ "${DRY_RUN:-0}" = 1 ]; then
    printf 'dry-run: ln -sfn %s %s\n' "$target" "$link"
    return 0
  fi
  mkdir -p "$(dirname -- "$link")"
  ln -sfn "$target" "$link"
}

deploy_seed() {
  local src="$1" dst="$2"
  if [ "${DRY_RUN:-0}" = 1 ]; then
    printf 'dry-run: seed config %s from %s\n' "$dst" "$src"
    return 0
  fi
  deploy_seed_config "$src" "$dst"
}

deploy_payload() {
  local src="$1" dst="$2"
  if [ "${DRY_RUN:-0}" = 1 ]; then
    printf 'dry-run: deploy payload %s from %s\n' "$dst" "$src"
    return 0
  fi
  deploy_payload_config "$src" "$dst"
}

deploy_line() {
  local file="$1" line="$2" marker="$3" mode="${4:-644}"
  if [ "$#" -ge 4 ]; then
    shift 4
  fi
  if [ "${DRY_RUN:-0}" = 1 ]; then
    printf 'dry-run: config line in %s: %s\n' "$file" "$line"
    export TINSHELL_DEPLOY_OUTCOME="already-set"
    return 0
  fi
  if [ "$#" -gt 0 ]; then
    deploy_config_line "$file" "$line" "$marker" "$mode" "$@"
  else
    deploy_config_line "$file" "$line" "$marker" "$mode"
  fi
}
