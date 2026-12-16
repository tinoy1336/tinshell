# shellcheck shell=bash
# Shared helpers sourced by tinshell v2 scripts.

die() {
  local name="${0##*/}"
  printf '%s: %s\n' "$name" "$*" >&2
  exit 1
}

warn() {
  local name="${0##*/}"
  printf '%s: %s\n' "$name" "$*" >&2
}

sed_escape() {
  printf '%s' "$1" | sed 's/[&|\\]/\\&/g'
}

# Render one template with the install-time tokens. Fails when a token remains.
render_template() {
  local src="$1" dst="$2"
  local tree home user
  tree="$(sed_escape "${TINSHELL_HOME:?TINSHELL_HOME not set}")"
  home="$(sed_escape "${TINSHELL_SESSION_HOME:-${HOME:?HOME not set}}")"
  user="$(sed_escape "${TINSHELL_SESSION_USER:-$(id -un)}")"
  [ -f "$src" ] || {
    warn "template missing: $src"
    return 1
  }
  sed -e "s|__TREE__|$tree|g" -e "s|__HOME__|$home|g" -e "s|__USER__|$user|g" \
    "$src" >"$dst" || return 1
  if grep -qE '__TREE__|__HOME__|__USER__' "$dst"; then
    warn "template token left in $dst"
    rm -f "$dst"
    return 1
  fi
}
