#!/usr/bin/env bash
# Redirect the session compositor output to a runtime log file.
# Installed as a pacman PostTransaction hook action and run as root.
set -u

SESSION_FILE="${TINSHELL_SESSION_FILE:-/usr/share/wayland-sessions/hyprland.desktop}"
CANONICAL_EXEC='Exec=/usr/bin/start-hyprland >"${XDG_RUNTIME_DIR:-/tmp}/hyprland-session.log" 2>&1'

if [ ! -f "$SESSION_FILE" ]; then
  printf 'hyprland-session-redirect: %s absent; nothing to do\n' "$SESSION_FILE"
  exit 0
fi

current_exec="$(grep -m1 '^Exec=' "$SESSION_FILE" || true)"
if [ "$current_exec" = "$CANONICAL_EXEC" ]; then
  printf 'hyprland-session-redirect: redirect already present in %s; nothing to do\n' "$SESSION_FILE"
  exit 0
fi

case "$current_exec" in
  *start-hyprland*) ;;
  *)
    printf 'hyprland-session-redirect: no start-hyprland Exec line in %s; leaving it unchanged\n' "$SESSION_FILE"
    exit 0
    ;;
esac

tmp="$(mktemp "${SESSION_FILE}.XXXXXX")" || {
  printf 'hyprland-session-redirect: cannot create a temporary file next to %s\n' "$SESSION_FILE" >&2
  exit 0
}
trap 'rm -f "$tmp"' EXIT

awk -v exec_line="$CANONICAL_EXEC" '
  /^Exec=/ && !done { print exec_line; done = 1; next }
  { print }
  END { if (!done) exit 3 }
' "$SESSION_FILE" >"$tmp" || {
  printf 'hyprland-session-redirect: rewrite failed; %s unchanged\n' "$SESSION_FILE" >&2
  exit 0
}

chmod 0644 "$tmp" && mv "$tmp" "$SESSION_FILE" || {
  printf 'hyprland-session-redirect: could not replace %s; it is unchanged\n' "$SESSION_FILE" >&2
  exit 0
}
trap - EXIT

printf 'hyprland-session-redirect: re-applied the session console-log redirect in %s\n' "$SESSION_FILE"
exit 0
