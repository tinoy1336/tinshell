# shellcheck shell=bash
# Config deployment rules shared by installers and deploy scripts.
#
# Source this file before using its functions. TINSHELL_DEPLOY_SUDO is the
# privilege prefix, defaulting to sudo; an empty value writes directly.
# TINSHELL_DEPLOY_FORCE=1 lets deploy_seed_config replace an existing file.
# deploy_config_line records created, appended, already-set or failed in
# TINSHELL_DEPLOY_OUTCOME.

set -euo pipefail

DEPLOY_SUDO=()
if [ -n "${TINSHELL_DEPLOY_SUDO-sudo}" ]; then
  read -r -a DEPLOY_SUDO <<<"${TINSHELL_DEPLOY_SUDO-sudo}"
fi

deploy_md5() {
  "${DEPLOY_SUDO[@]}" md5sum -- "$1" 2>/dev/null | cut -d' ' -f1 || true
}

# Seed a live config from defaults. Preserve an existing file unless forced.
deploy_seed_config() {
  local src="$1" dst="$2" before
  if [ ! -f "$src" ]; then
    printf '[deploy] ERROR: shipped source missing: %s\n' "$src" >&2
    return 1
  fi
  if [ ! -e "$dst" ]; then
    "${DEPLOY_SUDO[@]}" install -Dm644 "$src" "$dst" || return 1
    printf '[deploy] seeded %s from %s (was absent)\n' "$dst" "$src"
    return 0
  fi
  if "${DEPLOY_SUDO[@]}" cmp -s "$src" "$dst"; then
    printf '[deploy] %s already matches %s\n' "$dst" "$src"
    return 0
  fi
  if [ "${TINSHELL_DEPLOY_FORCE:-}" = "1" ]; then
    before="$(deploy_md5 "$dst")"
    "${DEPLOY_SUDO[@]}" install -Dm644 "$src" "$dst" || return 1
    printf '[deploy] replaced %s with %s (previous md5 %s, TINSHELL_DEPLOY_FORCE=1)\n' \
      "$dst" "$src" "${before:-unreadable}"
    return 0
  fi
  printf '[deploy] preserved %s (differs from %s; set TINSHELL_DEPLOY_FORCE=1 to replace)\n' \
    "$dst" "$src"
  return 0
}

# Replace a payload file read directly by a daemon. Report the old digest.
deploy_payload_config() {
  local src="$1" dst="$2" before
  if [ ! -f "$src" ]; then
    printf '[deploy] ERROR: shipped source missing: %s\n' "$src" >&2
    return 1
  fi
  if [ ! -e "$dst" ]; then
    "${DEPLOY_SUDO[@]}" install -Dm644 "$src" "$dst" || return 1
    printf '[deploy] installed %s from %s (was absent)\n' "$dst" "$src"
    return 0
  fi
  before="$(deploy_md5 "$dst")"
  "${DEPLOY_SUDO[@]}" install -Dm644 "$src" "$dst" || return 1
  printf '[deploy] re-deployed %s from %s (superseded md5 %s)\n' \
    "$dst" "$src" "${before:-unreadable}"
}

# Append one line when the marker is absent. Validate the merged file first.
deploy_config_line() {
  local file="$1" line="$2" marker="$3" mode="${4:-644}" tmp
  local -a validator=()
  if [ "$#" -gt 4 ]; then
    validator=("${@:5}")
  fi

  TINSHELL_DEPLOY_OUTCOME=""
  if [ -f "$file" ] && "${DEPLOY_SUDO[@]}" grep -q -e "$marker" "$file"; then
    TINSHELL_DEPLOY_OUTCOME="already-set"
    printf '[deploy] %s already carries "%s"\n' "$file" "$marker"
    return 0
  fi

  tmp="$(mktemp)" || return 1
  if [ -e "$file" ]; then
    if ! "${DEPLOY_SUDO[@]}" cp -- "$file" "$tmp" || ! printf '%s\n' "$line" >>"$tmp"; then
      rm -f "$tmp"
      TINSHELL_DEPLOY_OUTCOME="failed"
      printf '[deploy] ERROR: could not merge %s; nothing installed\n' "$file" >&2
      return 1
    fi
    TINSHELL_DEPLOY_OUTCOME="appended"
  else
    if ! printf '%s\n' "$line" >"$tmp"; then
      rm -f "$tmp"
      TINSHELL_DEPLOY_OUTCOME="failed"
      printf '[deploy] ERROR: could not write new %s; nothing installed\n' "$file" >&2
      return 1
    fi
    TINSHELL_DEPLOY_OUTCOME="created"
  fi

  if [ "${#validator[@]}" -gt 0 ]; then
    local verdict=""
    if ! verdict="$("${DEPLOY_SUDO[@]}" "${validator[@]}" "$tmp" 2>&1)"; then
      rm -f "$tmp"
      TINSHELL_DEPLOY_OUTCOME="failed"
      printf '[deploy] ERROR: %s rejected the merged %s; nothing installed\n' \
        "${validator[0]}" "$file" >&2
      if [ -n "$verdict" ]; then
        printf '[deploy]   %s: %s\n' "${validator[0]}" "$verdict" >&2
      fi
      return 1
    fi
  fi

  if ! "${DEPLOY_SUDO[@]}" install -Dm"$mode" "$tmp" "$file"; then
    rm -f "$tmp"
    TINSHELL_DEPLOY_OUTCOME="failed"
    printf '[deploy] ERROR: could not install %s\n' "$file" >&2
    return 1
  fi
  rm -f "$tmp"
  case "$TINSHELL_DEPLOY_OUTCOME" in
    created) printf '[deploy] created %s with "%s"\n' "$file" "$line" ;;
    appended) printf '[deploy] appended to %s: %s\n' "$file" "$line" ;;
  esac
  return 0
}
