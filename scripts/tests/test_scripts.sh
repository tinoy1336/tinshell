#!/usr/bin/env bash
# Static and dry-run tests for tinshell v2 scripts. No test touches the live system.
set -euo pipefail

root="$(cd -- "$(dirname -- "$(readlink -f "${BASH_SOURCE[0]}")")/../.." && pwd)"
scripts="$root/scripts"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/tinshell-scripts-test.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT

fail() {
  printf 'FAIL: %s\n' "$*" >&2
  exit 1
}

assert_eq() {
  local expected="$1" actual="$2" label="$3"
  if [ "$expected" != "$actual" ]; then
    fail "$label: expected [$expected], got [$actual]"
  fi
}

assert_contains() {
  local haystack="$1" needle="$2" label="$3"
  if [[ "$haystack" != *"$needle"* ]]; then
    fail "$label: missing [$needle] in [$haystack]"
  fi
}

assert_not_contains() {
  local haystack="$1" needle="$2" label="$3"
  if [[ "$haystack" == *"$needle"* ]]; then
    fail "$label: unexpected [$needle] in [$haystack]"
  fi
}

# Dispatch wrappers use TINSHELL_BIN_DIR when set.
fake_bin="$tmp/fake-bin"
mkdir -p "$fake_bin"
cat >"$fake_bin/tinshell-route" <<'EOF'
#!/usr/bin/env bash
printf 'route:%s\n' "$*"
printf 'map:%s\n' "${TINSHELL_ROUTE_MAP:-}"
exit "${FAKE_ROUTE_RC:-0}"
EOF
for name in tinshell-host tinshell-mode tinshell-boot; do
  cat >"$fake_bin/$name" <<EOF
#!/usr/bin/env bash
printf '$name:%s\\n' "\$*"
EOF
done
chmod +x "$fake_bin"/*

out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/tinshell-route" notes open "a b.md")"
assert_contains "$out" "route:notes open a b.md" "router argv tokens"
assert_contains "$out" "map:$scripts/route-map.conf" "router map env"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/tinshell-host" start --set notes --foreground)"
assert_contains "$out" "tinshell-host:start --set notes --foreground" "host wrapper"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/tinshell-mode" island notes)"
assert_contains "$out" "tinshell-mode:island notes" "mode wrapper"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/tinshell-boot" fleet)"
assert_contains "$out" "tinshell-boot:fleet" "boot wrapper"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/restart-shell.sh")"
assert_contains "$out" "tinshell-host:restart" "restart wrapper"

rebuild_dir="$tmp/rebuild-bin"
mkdir -p "$rebuild_dir"
cp "$scripts/rebuild-shell.sh" "$rebuild_dir/rebuild-shell.sh"
cat >"$rebuild_dir/build-all.sh" <<'EOF'
#!/usr/bin/env bash
printf 'build-all:%s\n' "$*"
EOF
cat >"$rebuild_dir/restart-shell.sh" <<'EOF'
#!/usr/bin/env bash
printf 'restart-shell\n'
EOF
chmod +x "$rebuild_dir/build-all.sh" "$rebuild_dir/restart-shell.sh" "$rebuild_dir/rebuild-shell.sh"
out="$("$rebuild_dir/rebuild-shell.sh")"
assert_eq $'build-all:--quiet\nrestart-shell' "$out" "rebuild wrapper rebuilds then restarts"

out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-launcher-toggle.sh")"
assert_contains "$out" "route:launcher toggle" "launcher toggle handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-launcher-emoji.sh")"
assert_contains "$out" "route:launcher emoji" "launcher emoji handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-files-open.sh" /tmp/dir)"
assert_contains "$out" "route:files new /tmp/dir" "files desktop handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-media-open.sh" --new /tmp/a.png)"
assert_contains "$out" "route:media new /tmp/a.png" "media desktop handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-annotate-open.sh" /tmp/a.png)"
assert_contains "$out" "route:annotate open /tmp/a.png" "annotate desktop handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-notes-new.sh" fresh)"
assert_contains "$out" "route:notes fresh" "notes fresh handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-notes-new.sh")"
assert_contains "$out" "route:notes new" "notes default handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-notes-open.sh")"
assert_contains "$out" "route:notes session" "notes session handler"
out="$(TINSHELL_BIN_DIR="$fake_bin" "$scripts/ensure-notes-open.sh" /tmp/n.md)"
assert_contains "$out" "route:notes open /tmp/n.md" "notes file handler"

# Print handler reports a route miss and exits 0.
notify_bin="$tmp/notify-bin"
mkdir -p "$notify_bin"
cat >"$notify_bin/notify-send" <<EOF
#!/usr/bin/env bash
printf '%s\\n' "\$*" >>"$tmp/notify.log"
EOF
cat >"$notify_bin/hyprctl" <<EOF
#!/usr/bin/env bash
printf '%s\\n' "\$*" >>"$tmp/hyprctl.log"
EOF
chmod +x "$notify_bin"/*
set +e
out="$(PATH="$notify_bin:$PATH" HYPRLAND_INSTANCE_SIGNATURE=test TINSHELL_BIN_DIR="$fake_bin" \
  FAKE_ROUTE_RC=2 "$scripts/ensure-screengrab.sh")"
rc=$?
set -e
assert_eq "0" "$rc" "screengrab handler exit"
assert_not_contains "$out" "error" "screengrab handler output"
assert_contains "$(cat "$tmp/notify.log")" "tinshell: screengrab failed" "notify-send miss"
assert_contains "$(cat "$tmp/hyprctl.log")" "tinshell screengrab failed" "hyprctl miss"

# Deploy-config rules in a temporary directory.
deploy_tmp="$tmp/deploy"
mkdir -p "$deploy_tmp"
printf 'defaults\n' >"$deploy_tmp/src.json"
(
  export TINSHELL_DEPLOY_SUDO=""
  # shellcheck source=../lib/deploy-config.sh
  . "$scripts/lib/deploy-config.sh"
  deploy_seed_config "$deploy_tmp/src.json" "$deploy_tmp/live.json" >/dev/null
  [ "$(cat "$deploy_tmp/live.json")" = "defaults" ]
  printf 'user\n' >"$deploy_tmp/live.json"
  deploy_seed_config "$deploy_tmp/src.json" "$deploy_tmp/live.json" >/dev/null
  [ "$(cat "$deploy_tmp/live.json")" = "user" ]
  TINSHELL_DEPLOY_FORCE=1 deploy_seed_config "$deploy_tmp/src.json" "$deploy_tmp/live.json" >/dev/null
  [ "$(cat "$deploy_tmp/live.json")" = "defaults" ]
  printf 'payload-old\n' >"$deploy_tmp/payload.conf"
  out="$(deploy_payload_config "$deploy_tmp/src.json" "$deploy_tmp/payload.conf")"
  [ "$(cat "$deploy_tmp/payload.conf")" = "defaults" ]
  case "$out" in
    *"superseded md5"*) ;;
    *) exit 1 ;;
  esac
  deploy_config_line "$deploy_tmp/modprobe.conf" "options test=1" "test=1" 644 >/dev/null
  [ "$TINSHELL_DEPLOY_OUTCOME" = "created" ]
  deploy_config_line "$deploy_tmp/modprobe.conf" "options other=2" "other=2" 644 >/dev/null
  [ "$TINSHELL_DEPLOY_OUTCOME" = "appended" ]
  deploy_config_line "$deploy_tmp/modprobe.conf" "options other=2" "other=2" 644 >/dev/null
  [ "$TINSHELL_DEPLOY_OUTCOME" = "already-set" ]
  [ "$(wc -l <"$deploy_tmp/modprobe.conf")" -eq 2 ]
  if deploy_config_line "$deploy_tmp/invalid.conf" "bad line" "bad" 644 false >/dev/null 2>&1; then
    exit 1
  fi
  [ "$TINSHELL_DEPLOY_OUTCOME" = "failed" ]
  [ ! -e "$deploy_tmp/invalid.conf" ]
) || fail "deploy-config rules"

# Template rendering and missing source failure.
(
  export TINSHELL_HOME="/tmp/fake-tree"
  export TINSHELL_SESSION_HOME="/tmp/fake-home"
  export TINSHELL_SESSION_USER="tester"
  # shellcheck source=../lib/common.sh
  . "$scripts/lib/common.sh"
  template="$deploy_tmp/template.txt"
  printf '%s\n' "__TREE__ __HOME__ __USER__" >"$template"
  render_template "$template" "$deploy_tmp/rendered.txt"
  assert_eq "/tmp/fake-tree /tmp/fake-home tester" "$(cat "$deploy_tmp/rendered.txt")" "template tokens"
  if render_template "$deploy_tmp/absent.txt" "$deploy_tmp/out.txt" >/dev/null 2>&1; then
    exit 1
  fi
) || fail "render_template"

# User installation in an isolated HOME.
install_home="$tmp/install-home"
mkdir -p "$install_home"
install_env=(
  "HOME=$install_home"
  "XDG_CONFIG_HOME=$install_home/.config"
  "XDG_DATA_HOME=$install_home/.local/share"
  "XDG_STATE_HOME=$install_home/.local/state"
  "XDG_CACHE_HOME=$install_home/.cache"
  "XDG_RUNTIME_DIR=$install_home/.run"
  "TINSHELL_INSTALL_SKIP_SYSTEMCTL=1"
  "HYPRLAND_INSTANCE_SIGNATURE="
)
mkdir -p "$install_home/.run"
env "${install_env[@]}" "$scripts/install-user.sh" --skip-xdg >/dev/null
[ -x "$install_home/.local/bin/tinshell-route" ] || fail "route link"
[ -x "$install_home/.local/bin/tinshell-perf" ] || fail "perf link"
[ -x "$install_home/.local/bin/prompt" ] || fail "prompt link"
[ -f "$install_home/.local/share/tinshell/route-map.conf" ] || fail "route map install"
[ -f "$install_home/.local/share/applications/tinshell-notes.desktop" ] || fail "notes desktop"
if grep -qE '__TREE__|__HOME__|__USER__' "$install_home/.local/share/applications/tinshell-notes.desktop"; then
  fail "desktop tokens left"
fi
[ -f "$install_home/.config/systemd/user/tinshell-shell.service" ] || fail "shell unit install"
if grep -qE '__TREE__|__HOME__|__USER__' "$install_home/.config/systemd/user/tinshell-shell.service"; then
  fail "unit tokens left"
fi
[ -f "$install_home/.config/hypr/rules/00-placeholder.lua" ] || fail "rules placeholder"
[ -f "$install_home/.config/hypr/rules/010-dock.lua" ] || fail "rules dock"
assert_contains "$(cat "$install_home/.config/xdg-desktop-portal/portals.conf")" \
  "org.freedesktop.impl.portal.FileChooser=tinshell-portal" "portal preference"
env "${install_env[@]}" "$scripts/install-user.sh" --skip-xdg >/dev/null
count="$(grep -c 'FileChooser=tinshell-portal' "$install_home/.config/xdg-desktop-portal/portals.conf")"
assert_eq "1" "$count" "portal preference idempotent"
env "${install_env[@]}" "$scripts/install-user.sh" --dry-run >/dev/null

# Hyprland integration verification and live duplicate bind report.
verify_home="$tmp/verify-home"
mkdir -p "$verify_home/.run" "$tmp/fake-hypr"
cat >"$tmp/fake-hypr/hyprctl" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = "-j" ] && [ "$2" = "binds" ]; then
  printf '[{"modmask":64,"key":"V"},{"modmask":64,"key":"V"}]\n'
fi
EOF
chmod +x "$tmp/fake-hypr/hyprctl"
verify_out="$(env PATH="$tmp/fake-hypr:$PATH" HYPRLAND_INSTANCE_SIGNATURE=test \
  HOME="$verify_home" XDG_CONFIG_HOME="$verify_home/.config" \
  XDG_DATA_HOME="$verify_home/.local/share" XDG_STATE_HOME="$verify_home/.local/state" \
  XDG_CACHE_HOME="$verify_home/.cache" XDG_RUNTIME_DIR="$verify_home/.run" \
  TINSHELL_INSTALL_SKIP_SYSTEMCTL=1 "$scripts/install-user.sh" --skip-xdg 2>&1)"
assert_contains "$verify_out" "Hyprland integration verified" "hyprland rules verified"
assert_contains "$verify_out" "binds one key twice: 64:V" "live duplicate binds named"

# The folder mime default is checked by result after installing the desktop entries.
xdg_home="$tmp/xdg-home"
mkdir -p "$xdg_home/.run" "$tmp/fake-xdg"
cat >"$tmp/fake-xdg/xdg-mime" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = "query" ] && [ "$2" = "default" ] && [ "$3" = "inode/directory" ]; then
  printf 'tinshell-files.desktop\n'
  exit 0
fi
exit 0
EOF
chmod +x "$tmp/fake-xdg/xdg-mime"
xdg_out="$(env PATH="$tmp/fake-xdg:$PATH" HYPRLAND_INSTANCE_SIGNATURE= \
  HOME="$xdg_home" XDG_CONFIG_HOME="$xdg_home/.config" \
  XDG_DATA_HOME="$xdg_home/.local/share" XDG_STATE_HOME="$xdg_home/.local/state" \
  XDG_CACHE_HOME="$xdg_home/.cache" XDG_RUNTIME_DIR="$xdg_home/.run" \
  TINSHELL_INSTALL_SKIP_SYSTEMCTL=1 "$scripts/install-user.sh" 2>&1)"
assert_contains "$xdg_out" "inode/directory resolves to tinshell-files.desktop" "folder mime result check"

# Promptd client wrappers tokenize the command and payload.
client_tmp="$tmp/clients"
mkdir -p "$client_tmp"
cat >"$client_tmp/route" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$PROMPTD_LOG"
if [ -n "${FAKE_DELAY:-}" ]; then
  sleep "$FAKE_DELAY"
fi
case "${1:-}:${2:-}" in
  promptd:ping) printf '%s\n' "${FAKE_PING:-pong}" ;;
  promptd:*) printf '%s\n' "${FAKE_REPLY:-reply}" ;;
esac
exit "${FAKE_REPLY_RC:-0}"
EOF
chmod +x "$client_tmp/route"

# Interactive promptd commands wait on the router and host bounds. A wrapper
# that shells out to timeout would be caught by this guard.
timeout_guard="$client_tmp/timeout-guard"
mkdir -p "$timeout_guard"
cat >"$timeout_guard/timeout" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$TIMEOUT_GUARD_LOG"
exit 99
EOF
chmod +x "$timeout_guard/timeout"
export TIMEOUT_GUARD_LOG="$client_tmp/timeout-called"

# The tree router is used even when an older installed router exists in HOME.
tree_home="$tmp/tree-home"
mkdir -p "$tree_home/.local/bin" "$tmp/tree-bin"
cat >"$tree_home/.local/bin/tinshell-route" <<'EOF'
#!/usr/bin/env bash
printf 'installed router called\n' >"$TREE_ROUTER_MARKER"
exit 9
EOF
chmod +x "$tree_home/.local/bin/tinshell-route"
cat >"$tmp/tree-bin/tinshell-route" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$TREE_ROUTER_LOG"
printf 'tree-reply\n'
EOF
chmod +x "$tmp/tree-bin/tinshell-route"
: >"$tmp/tree.log"
tree_out="$(env -u PROMPTD_ROUTE HOME="$tree_home" TINSHELL_BIN_DIR="$tmp/tree-bin" \
  TREE_ROUTER_LOG="$tmp/tree.log" TREE_ROUTER_MARKER="$tmp/tree-installed-called" \
  "$scripts/clients/prompt.sh" --entry --title=Title --text=Body)"
assert_eq "tree-reply" "$tree_out" "tree router reply"
assert_contains "$(cat "$tmp/tree.log")" "promptd input " "tree router promptd tokens"
[ ! -e "$tmp/tree-installed-called" ] || fail "installed router was preferred"

export PROMPTD_ROUTE="$client_tmp/route"
export PROMPTD_LOG="$client_tmp/log"
: >"$PROMPTD_LOG"
out="$("$scripts/clients/prompt.sh" --entry --title=Title --text=Body)"
assert_eq "reply" "$out" "prompt entry reply"
line="$(sed -n '1p' "$PROMPTD_LOG")"
assert_contains "$line" "promptd input " "prompt token args"
expected_b64="$(printf '%s' '{"mode":"text","title":"Title","body":"Body","placeholder":""}' | base64 -w0)"
assert_contains "$line" "$expected_b64" "prompt payload token"
set +e
FAKE_REPLY="error: cancelled" FAKE_REPLY_RC=1 "$scripts/clients/prompt.sh" --question --text=Q >/dev/null
rc=$?
set -e
assert_eq "1" "$rc" "prompt cancel exit"
: >"$PROMPTD_LOG"
out="$(FAKE_REPLY=ok "$scripts/clients/zenity.sh" --question --title=Ask --text=S)" 2>/dev/null || true
[ -z "$out" ] || fail "zenity question emits no stdout"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd confirm " "zenity confirm"
: >"$PROMPTD_LOG"
out="$(printf 'SETDESC Pass\nGETPIN\nBYE\n' | FAKE_PING=pong FAKE_REPLY=secret \
  "$scripts/clients/pinentry-promptd.sh" 2>/dev/null | tr '\n' '|')"
assert_contains "$out" "D secret|OK" "pinentry protocol"
assert_contains "$(cat "$PROMPTD_LOG")" "promptd input " "pinentry input"

# Every interactive command kind tokenizes its command and payload and waits
# for a delayed router reply without a shell timeout wrapper.
: >"$PROMPTD_LOG"
rm -f "$TIMEOUT_GUARD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY='{"field1":"one","field2":"two"}' \
  "$scripts/clients/prompt.sh" --form --title=Form --text=Body --field=First --field=Second)"
assert_eq "one|two" "$out" "prompt form delayed reply"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd form " "prompt form token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY=two \
  "$scripts/clients/prompt.sh" --list --title=Pick --text=Pick --column=Name one two)"
assert_eq "two" "$out" "prompt choice delayed reply"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd choice " "prompt choice token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY=fixture-answer \
  "$scripts/clients/zenity.sh" --entry --title=Entry --text=Body)"
assert_eq "fixture-answer" "$out" "zenity input delayed reply"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd input " "zenity input token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY=two \
  "$scripts/clients/zenity.sh" --list --title=Pick --column=Name one two)"
assert_eq "two" "$out" "zenity choice delayed reply"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd choice " "zenity choice token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY='{"field1":"one"}' \
  "$scripts/clients/zenity.sh" --forms --title=Form --text=Body --add-entry=First)"
assert_eq "one" "$out" "zenity form delayed reply"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd form " "zenity form token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY=ok \
  "$scripts/clients/prompt.sh" --question --title=Ask --text=Sure)"
assert_eq "" "$out" "prompt confirm delayed reply"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd confirm " "prompt confirm token"
: >"$PROMPTD_LOG"
out="$(printf 'SETDESC Pass\nCONFIRM\nBYE\n' | PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 \
  FAKE_PING=pong FAKE_REPLY=ok "$scripts/clients/pinentry-promptd.sh")"
assert_eq "$(printf 'OK\nOK')" "$out" "pinentry confirm delayed reply"
assert_contains "$(cat "$PROMPTD_LOG")" "promptd confirm " "pinentry confirm token"
: >"$PROMPTD_LOG"
out="$(printf 'SETDESC Message\nMESSAGE\nBYE\n' | PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 \
  FAKE_PING=pong FAKE_REPLY=ok "$scripts/clients/pinentry-promptd.sh")"
assert_eq "$(printf 'OK\nOK')" "$out" "pinentry message delayed reply"
assert_contains "$(cat "$PROMPTD_LOG")" "promptd confirm " "pinentry message token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY=fixture-answer \
  "$scripts/clients/ssh-askpass-promptd.sh" 'SSH passphrase')"
assert_eq "fixture-answer" "$out" "ssh askpass delayed reply"
ssh_askpass_payload="$(printf '%s' 'SSH passphrase' | base64 -w0)"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" \
  "promptd askpass $ssh_askpass_payload" "ssh askpass token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY=fixture-answer \
  "$scripts/clients/sudo-approve-askpass.sh" '[sudo] password: ')"
assert_eq "fixture-answer" "$out" "sudo askpass delayed reply"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" "promptd askpass " "sudo askpass token"
: >"$PROMPTD_LOG"
out="$(PATH="$timeout_guard:$PATH" FAKE_DELAY=0.15 FAKE_REPLY='{"approved":true}' \
  bash -c 'source "$1"; promptd_request approve "{\"commands\":[]}"' _ \
  "$scripts/clients/promptd-client.sh")"
assert_eq '{"approved":true}' "$out" "promptd approve delayed reply"
approve_payload="$(printf '%s' '{"commands":[]}' | base64 -w0)"
assert_contains "$(sed -n '1p' "$PROMPTD_LOG")" \
  "promptd approve $approve_payload" "promptd approve token"
[ ! -e "$TIMEOUT_GUARD_LOG" ] || fail "promptd wrapper used timeout"

# Dev isolation helper prints isolated variables.
out="$("$scripts/dev-env.sh" --dir "$tmp/dev" --print)"
assert_contains "$out" "export TINSHELL_DEV=1" "dev flag"
assert_contains "$out" "export XDG_CONFIG_HOME=$tmp/dev/config" "dev config home"
assert_contains "$out" "export TINSHELL_ROUTE_MAP=$scripts/route-map.conf" "dev route map"
run_out="$("$scripts/dev-env.sh" --dir "$tmp/dev2" sh -c 'printf %s "$XDG_STATE_HOME"')"
assert_eq "$tmp/dev2/state" "$run_out" "dev command env"

# Boot splash prerequisite checker in a fake sysroot.
sys="$tmp/sysroot"
splash="$sys/usr/local/src/tinshell-splash"
toolbin="$tmp/boot-tools"
mkdir -p "$splash" "$sys/efi/grub" "$sys/boot/grub/themes/house" "$sys/run/systemd/ask-password" "$toolbin"
for tool in gcc rsvg-convert magick grub-mkfont dracut-rebuild uki-rebuild grub-mkconfig; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$toolbin/$tool"
  chmod +x "$toolbin/$tool"
done
ln -sf "$(command -v bash)" "$toolbin/bash"
ln -sf "$(command -v env)" "$toolbin/env"
touch "$splash/mark.svg" "$sys/efi/grub/bgrt-splash.bmp" "$sys/boot/grub/themes/house/theme.txt"
printf '{}\n' >"$sys/palette.json"
PATH="$toolbin:$PATH" COLOURWAY_PALETTE="$sys/palette.json" TINSHELL_SYSROOT="$sys" \
  "$scripts/check-boot-splash.sh" >/dev/null
mv "$toolbin/magick" "$toolbin/magick.off"
set +e
out="$(PATH="$toolbin" COLOURWAY_PALETTE="$sys/palette.json" TINSHELL_SYSROOT="$sys" \
  "$scripts/check-boot-splash.sh" 2>&1)"
rc=$?
set -e
assert_eq "1" "$rc" "boot splash missing tool"
assert_contains "$out" "missing build tool: magick" "boot splash names missing tool"
mv "$toolbin/magick.off" "$toolbin/magick"
rm -f "$splash/mark.svg"
set +e
out="$(PATH="$toolbin:$PATH" COLOURWAY_PALETTE="$sys/palette.json" TINSHELL_SYSROOT="$sys" \
  "$scripts/check-boot-splash.sh" 2>&1)"
rc=$?
set -e
assert_eq "1" "$rc" "boot splash missing asset"
assert_contains "$out" "missing external prerequisite (mark)" "boot splash names missing mark"
assert_contains "$out" "TINSHELL_SYSROOT" "boot splash names staging override"
out="$("$scripts/check-boot-splash.sh" --help)"
assert_contains "$out" "usage: check-boot-splash.sh" "boot splash help usage"

# Boot splash installs into a prepared staging root and validates installed files.
boot_sys="$tmp/boot-sys"
boot_splash="$boot_sys/usr/local/src/tinshell-splash"
mkdir -p "$boot_splash" "$boot_sys/efi/grub" "$boot_sys/boot/grub/themes/house" \
  "$boot_sys/run/systemd/ask-password"
touch "$boot_splash/mark.svg" "$boot_sys/efi/grub/bgrt-splash.bmp" \
  "$boot_sys/boot/grub/themes/house/theme.txt"
printf '{}\n' >"$boot_sys/palette.json"
boot_out="$(PATH="$toolbin:$PATH" COLOURWAY_PALETTE="$boot_sys/palette.json" \
  TINSHELL_SYSROOT="$boot_sys" TINSHELL_DEPLOY_SUDO="" \
  "$scripts/install-boot-splash.sh" 2>&1)"
assert_contains "$boot_out" "installed boot splash files" "boot splash staging install"
[ -x "$boot_sys/usr/local/sbin/tinshell-boot-refresh" ] || fail "boot refresh installed"
[ -f "$boot_sys/usr/local/src/tinshell-splash/config.defaults.json" ] || fail "boot config installed"
[ -f "$boot_sys/etc/dracut.conf.d/50-tinshell-splash.conf" ] || fail "dracut drop-in installed"
[ -f "$boot_sys/usr/lib/dracut/modules.d/80tinshell-splash/module-setup.sh" ] || fail "dracut module installed"

# Ported boot splash sources and default install source directory.
[ -f "$scripts/boot-splash/tinshell-splash.c" ] || fail "boot splash C source missing"
[ -x "$scripts/boot-splash/tinshell-boot-refresh" ] || fail "boot refresh script missing or not executable"
out="$("$scripts/install-boot-splash.sh" --dry-run)"
assert_contains "$out" "scripts/boot-splash" "boot splash default source dir"
if command -v gcc >/dev/null 2>&1; then
  gcc -O2 -Wall -Wextra -DFADE_STEPS=10 -DFADE_STEP_MS=60 \
    -DMARK_TOP_REF=1112 -DFRAME_LEFT_REF=1080 -DFRAME_TOP_REF=720 \
    -o "$tmp/tinshell-splash" "$scripts/boot-splash/tinshell-splash.c"
  [ -x "$tmp/tinshell-splash" ] || fail "boot splash C source did not compile"
fi

# Palette and emoji gates propagate binary exit codes and fail closed without a binary.
cat >"$client_tmp/fake-palette" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$FAKE_LOG"
printf 'palette:%s\n' "${COLOURWAY_PALETTE:-$HOME/.config/colourway/palette.json}" >>"$FAKE_LOG"
exit "${FAKE_RC:-0}"
EOF
cat >"$client_tmp/fake-emoji" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$FAKE_LOG"
exit "${FAKE_RC:-0}"
EOF
chmod +x "$client_tmp/fake-palette" "$client_tmp/fake-emoji"
: >"$client_tmp/gate.log"
TINSHELL_PALETTE_BIN="$client_tmp/fake-palette" FAKE_LOG="$client_tmp/gate.log" \
  "$scripts/check-palette.sh" --write
assert_contains "$(cat "$client_tmp/gate.log")" "write --pin $scripts/palette/pin.json" "palette args"
set +e
TINSHELL_PALETTE_BIN="$client_tmp/fake-palette" FAKE_LOG="$client_tmp/gate.log" FAKE_RC=1 \
  "$scripts/check-palette.sh" >/dev/null
rc=$?
set -e
assert_eq "1" "$rc" "palette drift exit"
set +e
TINSHELL_PALETTE_BIN="$client_tmp/missing-palette" "$scripts/check-palette.sh" >/dev/null 2>&1
rc=$?
set -e
assert_eq "2" "$rc" "palette missing binary exit"
: >"$client_tmp/gate.log"
env -u COLOURWAY_PALETTE HOME="$client_tmp/empty-home" \
  TINSHELL_PALETTE_BIN="$client_tmp/fake-palette" FAKE_LOG="$client_tmp/gate.log" \
  "$scripts/check-palette.sh" >/dev/null
assert_contains "$(cat "$client_tmp/gate.log")" "palette:$scripts/palette/palette.json" \
  "palette committed fallback"
: >"$client_tmp/gate.log"
mkdir -p "$client_tmp/user-home/.config/colourway"
printf '{}\n' >"$client_tmp/user-home/.config/colourway/palette.json"
env -u COLOURWAY_PALETTE HOME="$client_tmp/user-home" \
  TINSHELL_PALETTE_BIN="$client_tmp/fake-palette" FAKE_LOG="$client_tmp/gate.log" \
  "$scripts/check-palette.sh" >/dev/null
assert_contains "$(cat "$client_tmp/gate.log")" \
  "palette:$client_tmp/user-home/.config/colourway/palette.json" "palette home preference"
printf 'emoji\n' >"$client_tmp/emoji.txt"
: >"$client_tmp/gate.log"
TINSHELL_EMOJI_BIN="$client_tmp/fake-emoji" FAKE_LOG="$client_tmp/gate.log" \
  "$scripts/check-emoji.sh" --source "$client_tmp/emoji.txt" --check
assert_contains "$(cat "$client_tmp/gate.log")" "--source $client_tmp/emoji.txt --check" "emoji args"
set +e
"$scripts/check-emoji.sh" --source "$client_tmp/missing.txt" >/dev/null 2>&1
rc=$?
set -e
assert_eq "2" "$rc" "emoji missing input"
set +e
out="$("$scripts/check-emoji.sh" 2>&1)"
rc=$?
set -e
assert_eq "2" "$rc" "emoji missing source exit"
assert_contains "$out" "usage: check-emoji.sh --source <path|url>" "emoji missing source usage"
set +e
TINSHELL_EMOJI_BIN="$client_tmp/fake-emoji" FAKE_LOG="$client_tmp/gate.log" FAKE_RC=1 \
  "$scripts/check-emoji.sh" --source "$client_tmp/emoji.txt" >/dev/null
rc=$?
set -e
assert_eq "1" "$rc" "emoji drift exit"

# Greeter deploy seeds the live config, preserves it on re-deploy, and refuses a bad stamp.
greeter_home="$tmp/greeter-home"
greeter_root="$tmp/greeter-root"
mkdir -p "$greeter_home/.config/tinshell" "$greeter_root" "$tmp/greeter-bin"
printf '{"dock":"live"}\n' >"$greeter_home/.config/tinshell/dock.json"
printf '#!/usr/bin/env bash\nexit 0\n' >"$tmp/greeter-bin/tinshell-greeter"
chmod +x "$tmp/greeter-bin/tinshell-greeter"
python3 "$scripts/build_stamp.py" write --root "$root" --stamp "$tmp/build-stamp.json" --quiet
greeter_env=(
  "HOME=$greeter_home"
  "TINSHELL_SYSROOT=$greeter_root"
  "TINSHELL_DEPLOY_SUDO="
  "TINSHELL_GREETER_BIN=$tmp/greeter-bin/tinshell-greeter"
  "TINSHELL_BUILD_STAMP=$tmp/build-stamp.json"
)
env "${greeter_env[@]}" "$scripts/install-greeter.sh" --no-build --no-boot >/dev/null
[ -x "$greeter_root/etc/greetd/tinshell-greeter.sh" ] || fail "greeter binary install"
[ -f "$greeter_root/etc/greetd/tinshell-greeter/config.json" ] || fail "greeter config seed"
assert_eq '{"dock":"live"}' "$(cat "$greeter_root/etc/greetd/tinshell-greeter/dock/config.json")" "dock mirror"
[ -f "$greeter_root/etc/pam.d/greetd" ] || fail "greeter PAM payload"
[ -x "$greeter_root/etc/greetd/tinshell-lock.sh" ] || fail "lock entry install"
printf '#!/usr/bin/env bash\nprintf "mode:%%s\\n" "${TINSHELL_GREETER_MODE:-}"\n' >"$tmp/lock-probe"
chmod +x "$tmp/lock-probe"
lock_out="$(env -u TINSHELL_HOME -u TINSHELL_GREETER_BIN TINSHELL_GREETER_BIN="$tmp/lock-probe" \
  "$greeter_root/etc/greetd/tinshell-lock.sh")"
assert_eq "mode:lock" "$lock_out" "lock entry sets lock mode"
assert_contains "$(cat "$scripts/greeter/templates/tinshell-greeter-lock.sh")" \
  "/etc/greetd/tinshell-greeter.sh" "lock entry default deployed binary"
lock_tree="$tmp/lock-tree"
mkdir -p "$lock_tree/target/release"
cp "$tmp/lock-probe" "$lock_tree/target/release/tinshell-greeter"
printf '{"fingerprint": "old-stamp"}\n' >"$tmp/lock-deployed-stamp.json"
printf '{"fingerprint": "new-stamp"}\n' >"$tmp/lock-build-stamp.json"
lock_out="$(env -u TINSHELL_HOME -u TINSHELL_GREETER_BIN \
  TINSHELL_GREETER_TREE="$lock_tree" \
  TINSHELL_GREETER_STAMP="$tmp/lock-deployed-stamp.json" \
  TINSHELL_BUILD_STAMP="$tmp/lock-build-stamp.json" \
  "$greeter_root/etc/greetd/tinshell-lock.sh")"
assert_eq "mode:lock" "$lock_out" "lock entry prefers workspace binary when deployed stamp is stale"
set +e
stale_err="$(env -u TINSHELL_HOME -u TINSHELL_GREETER_BIN \
  TINSHELL_GREETER_TREE="$tmp/missing-lock-tree" \
  TINSHELL_GREETER_STAMP="$tmp/lock-deployed-stamp.json" \
  TINSHELL_BUILD_STAMP="$tmp/lock-build-stamp.json" \
  "$greeter_root/etc/greetd/tinshell-lock.sh" 2>&1)"
stale_rc=$?
set -e
assert_eq "127" "$stale_rc" "lock entry fails loudly when deployed stamp is stale and workspace missing"
assert_contains "$stale_err" "deployed greeter is stale" "lock stale refusal names stale deploy"
printf '{"user":"kept"}\n' >"$greeter_root/etc/greetd/tinshell-greeter/config.json"
env "${greeter_env[@]}" "$scripts/install-greeter.sh" --no-build --no-boot >/dev/null
assert_eq '{"user":"kept"}' "$(cat "$greeter_root/etc/greetd/tinshell-greeter/config.json")" "greeter config preserved"
env "${greeter_env[@]}" "$scripts/install-greeter.sh" --no-build --no-boot --force >/dev/null
assert_contains "$(cat "$greeter_root/etc/greetd/tinshell-greeter/config.json")" '"defaultUser"' "greeter config forced seed"
bad_root="$tmp/greeter-bad-root"
mkdir -p "$bad_root"
set +e
env HOME="$greeter_home" TINSHELL_SYSROOT="$bad_root" TINSHELL_DEPLOY_SUDO="" \
  TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
  TINSHELL_BUILD_STAMP="$tmp/missing-stamp.json" \
  "$scripts/install-greeter.sh" --no-build --no-boot >/dev/null 2>&1
rc=$?
set -e
assert_eq "3" "$rc" "greeter deploy refuses missing stamp"
if [ -e "$bad_root/etc/greetd/tinshell-greeter.sh" ]; then
  fail "greeter deploy wrote after refused stamp"
fi

# Under sudo, the invoking user's session home resolves the dock mirror and stamp.
sudo_home="$tmp/sudo-home"
session_home="$tmp/session-home"
sudo_root="$tmp/sudo-root"
mkdir -p "$sudo_home" "$session_home/.config/tinshell" \
  "$session_home/.cache/tinshell-v2" "$sudo_root"
printf '{"dock":"session"}\n' >"$session_home/.config/tinshell/dock.json"
cp "$tmp/build-stamp.json" "$session_home/.cache/tinshell-v2/build-stamp.json"
env -u TINSHELL_BUILD_STAMP -u TINSHELL_DOCK_CONFIG HOME="$sudo_home" \
  TINSHELL_SESSION_HOME="$session_home" TINSHELL_SYSROOT="$sudo_root" \
  TINSHELL_DEPLOY_SUDO="" TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
  "$scripts/install-greeter.sh" --no-build --no-boot >/dev/null
assert_eq '{"dock":"session"}' \
  "$(cat "$sudo_root/etc/greetd/tinshell-greeter/dock/config.json")" "session dock mirror"
[ -f "$sudo_root/etc/greetd/tinshell-greeter.sh.stamp.json" ] || fail "session stamp deployed"
nodock_home="$tmp/nodock-home"
nodock_root="$tmp/nodock-root"
mkdir -p "$nodock_home/.cache/tinshell-v2" "$nodock_root"
cp "$tmp/build-stamp.json" "$nodock_home/.cache/tinshell-v2/build-stamp.json"
env -u TINSHELL_BUILD_STAMP -u TINSHELL_DOCK_CONFIG HOME="$sudo_home" \
  TINSHELL_SESSION_HOME="$nodock_home" TINSHELL_SYSROOT="$nodock_root" \
  TINSHELL_DEPLOY_SUDO="" TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
  "$scripts/install-greeter.sh" --no-build --no-boot >/dev/null
[ -d "$nodock_root/etc/greetd/tinshell-greeter/dock" ] || fail "deployed dock directory created"
missing_root="$tmp/sudo-missing-root"
mkdir -p "$missing_root"
rm -f "$session_home/.cache/tinshell-v2/build-stamp.json"
set +e
env -u TINSHELL_BUILD_STAMP -u TINSHELL_DOCK_CONFIG HOME="$sudo_home" \
  TINSHELL_SESSION_HOME="$session_home" TINSHELL_SYSROOT="$missing_root" \
  TINSHELL_DEPLOY_SUDO="" TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
  "$scripts/install-greeter.sh" --no-build --no-boot >/dev/null 2>&1
rc=$?
set -e
assert_eq "3" "$rc" "session stamp missing refused"
[ ! -e "$missing_root/etc/greetd/tinshell-greeter.sh" ] || fail "missing session stamp wrote"
grep -q 'namespace = "greeter"' "$scripts/greeter/templates/greeter.lua" || fail "greeter lua blur rule"
grep -q XF86MonBrightnessUp "$scripts/greeter/templates/greeter.lua" || fail "greeter lua brightness up"
grep -q XF86MonBrightnessDown "$scripts/greeter/templates/greeter.lua" || fail "greeter lua brightness down"

# Display manager switch script keeps plasmalogin as rollback.
dm_bin="$tmp/dm-bin"
mkdir -p "$dm_bin"
cat >"$dm_bin/systemctl" <<EOF
#!/usr/bin/env bash
printf '%s\\n' "\$*" >>"$tmp/dm.log"
EOF
chmod +x "$dm_bin/systemctl"
: >"$tmp/dm.log"
PATH="$dm_bin:$PATH" TINSHELL_DM_SUDO="" TINSHELL_SYSTEMCTL=systemctl \
  "$scripts/dm-switch.sh" greetd >/dev/null
assert_eq "disable plasmalogin|enable greetd|start greetd" \
  "$(paste -sd'|' "$tmp/dm.log")" "dm switch to greetd"
: >"$tmp/dm.log"
PATH="$dm_bin:$PATH" TINSHELL_DM_SUDO="" TINSHELL_SYSTEMCTL=systemctl \
  "$scripts/dm-switch.sh" plasmalogin >/dev/null
assert_eq "disable --now greetd|enable plasmalogin|start plasmalogin" \
  "$(paste -sd'|' "$tmp/dm.log")" "dm switch rollback"

# Switchover dry-run and plan do not touch the target HOME.
switch_home="$tmp/switch-home"
mkdir -p "$switch_home"
env HOME="$switch_home" XDG_CONFIG_HOME="$switch_home/.config" XDG_DATA_HOME="$switch_home/.local/share" \
  XDG_STATE_HOME="$switch_home/.local/state" \
  "$scripts/switchover.sh" plan --user-only >/dev/null
plan_out="$(env TINSHELL_SYSROOT="$tmp/plan-sys" "$scripts/switchover.sh" plan 2>&1)"
assert_contains "$plan_out" "/etc/modprobe.d/asus-nb-wmi.conf" "switchover root plan modprobe"
assert_contains "$plan_out" "/var/lib/tinshell/charge-cap" "switchover root plan charge cap"
assert_contains "$plan_out" "/usr/local/sbin/tinshell-boot-refresh" "switchover root plan boot refresh"
assert_contains "$plan_out" "/usr/share/wayland-sessions/hyprland.desktop" "switchover root plan session entry"
plan_noboot="$(env TINSHELL_SYSROOT="$tmp/plan-sys" "$scripts/switchover.sh" plan --no-boot 2>&1)"
assert_contains "$plan_noboot" "/etc/modprobe.d/asus-nb-wmi.conf" "switchover no-boot plan modprobe"
case "$plan_noboot" in
  *tinshell-boot-refresh*) fail "switchover --no-boot plan includes boot splash target" ;;
esac

# Full apply without a sysroot refuses before writing user files; run phases separately.
refuse_home="$tmp/switch-refuse-home"
mkdir -p "$refuse_home"
set +e
refuse_out="$(env HOME="$refuse_home" XDG_CONFIG_HOME="$refuse_home/.config" \
  XDG_DATA_HOME="$refuse_home/.local/share" XDG_STATE_HOME="$refuse_home/.local/state" \
  "$scripts/switchover.sh" apply --no-build --no-boot --backup-dir "$tmp/switch-refuse-backup" 2>&1)"
rc=$?
set -e
assert_eq "1" "$rc" "switchover full apply refuses non-root host run"
if [ "$(id -u)" -eq 0 ]; then
  assert_contains "$refuse_out" "refusing to install user files as root" "switchover root phase message"
else
  assert_contains "$refuse_out" "phases separately" "switchover phase message"
fi
if [ -e "$tmp/switch-refuse-backup" ] || [ -e "$refuse_home/.local/bin" ]; then
  fail "switchover full apply refusal wrote files"
fi

# Staging install/switchover/rollback rehearsal with scratch HOME and sysroot.
stage="$tmp/switch-stage"
stage_home="$stage/home"
stage_sys="$stage/sys"
stage_bin="$stage/bin"
mkdir -p "$stage_home/.run" "$stage_home/.local/bin" "$stage_home/.config/tinshell" \
  "$stage_sys/etc/pam.d" "$stage_sys/usr/local/src/tinshell-splash" "$stage_sys/efi/grub" \
  "$stage_sys/boot/grub/themes/house" "$stage_sys/run/systemd/ask-password" "$stage_bin"
printf '{"dock":"stage"}\n' >"$stage_home/.config/tinshell/dock.json"
printf 'auth required pam_unix.so\n' >"$stage_sys/etc/pam.d/astal-auth"
printf 'old-route\n' >"$stage_home/.local/bin/tinshell-route"
chmod 750 "$stage_home/.local/bin/tinshell-route"
# Existing legacy probe file: switchover leaves user files outside its target list untouched.
printf 'old-probe\n' >"$stage_home/.local/bin/shell-mem-probe"
chmod 750 "$stage_home/.local/bin/shell-mem-probe"
touch -d @1600000000 "$stage_home/.local/bin/tinshell-route"
route_mode="$(stat -c %a "$stage_home/.local/bin/tinshell-route")"
route_mtime="$(stat -c %Y "$stage_home/.local/bin/tinshell-route")"
route_hash="$(sha256sum "$stage_home/.local/bin/tinshell-route" | cut -d' ' -f1)"
ln -s old-prompt.sh "$stage_home/.local/bin/prompt"
for tool in gcc rsvg-convert magick grub-mkfont dracut-rebuild uki-rebuild grub-mkconfig visudo systemctl xdg-mime update-desktop-database; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$stage_bin/$tool"
  chmod +x "$stage_bin/$tool"
done
cat >"$stage_bin/xdg-mime" <<'EOF'
#!/usr/bin/env bash
if [ "$1" = query ] && [ "$2" = default ] && [ "$3" = inode/directory ]; then
  printf 'tinshell-files.desktop\n'
  exit 0
fi
exit 0
EOF
chmod +x "$stage_bin/xdg-mime"
ln -sf "$(command -v bash)" "$stage_bin/bash"
touch "$stage_sys/usr/local/src/tinshell-splash/mark.svg" \
  "$stage_sys/efi/grub/bgrt-splash.bmp" "$stage_sys/boot/grub/themes/house/theme.txt"
printf '{}\n' >"$stage/palette.json"
printf '#!/usr/bin/env bash\nexit 0\n' >"$stage/greeter-bin"
chmod +x "$stage/greeter-bin"
python3 "$scripts/build_stamp.py" write --root "$root" --stamp "$stage/stamp.json" --quiet
stage_env=(
  "PATH=$stage_bin:$PATH"
  "HOME=$stage_home"
  "TINSHELL_SESSION_HOME=$stage_home"
  "TINSHELL_SESSION_USER=tester"
  "TINSHELL_SYSROOT=$stage_sys"
  "TINSHELL_DEPLOY_SUDO="
  "TINSHELL_BUILD_STAMP=$stage/stamp.json"
  "TINSHELL_GREETER_BIN=$stage/greeter-bin"
  "TINSHELL_DOCK_CONFIG=$stage_home/.config/tinshell/dock.json"
  "COLOURWAY_PALETTE=$stage/palette.json"
  "XDG_CONFIG_HOME=$stage_home/.config"
  "XDG_DATA_HOME=$stage_home/.local/share"
  "XDG_STATE_HOME=$stage_home/.local/state"
  "XDG_CACHE_HOME=$stage_home/.cache"
  "XDG_RUNTIME_DIR=$stage_home/.run"
  "HYPRLAND_INSTANCE_SIGNATURE="
  "TINSHELL_INSTALL_SKIP_SYSTEMCTL=1"
)
# Root-only phase with --no-boot leaves user paths and boot splash assets untouched.
rootstage="$tmp/switch-rootstage"
rootstage_home="$rootstage/home"
rootstage_sys="$rootstage/sys"
mkdir -p "$rootstage_home/.run" "$rootstage_home/.config/tinshell" "$rootstage_sys/etc/pam.d"
printf '{"dock":"stage"}\n' >"$rootstage_home/.config/tinshell/dock.json"
printf 'auth required pam_unix.so\n' >"$rootstage_sys/etc/pam.d/astal-auth"
rootstage_env=(
  "PATH=$stage_bin:$PATH"
  "HOME=$rootstage_home"
  "TINSHELL_SESSION_HOME=$rootstage_home"
  "TINSHELL_SESSION_USER=tester"
  "TINSHELL_SYSROOT=$rootstage_sys"
  "TINSHELL_DEPLOY_SUDO="
  "TINSHELL_BUILD_STAMP=$stage/stamp.json"
  "TINSHELL_GREETER_BIN=$stage/greeter-bin"
  "TINSHELL_DOCK_CONFIG=$rootstage_home/.config/tinshell/dock.json"
  "COLOURWAY_PALETTE=$stage/palette.json"
  "XDG_CONFIG_HOME=$rootstage_home/.config"
  "XDG_DATA_HOME=$rootstage_home/.local/share"
  "XDG_STATE_HOME=$rootstage_home/.local/state"
  "XDG_CACHE_HOME=$rootstage_home/.cache"
  "XDG_RUNTIME_DIR=$rootstage_home/.run"
  "HYPRLAND_INSTANCE_SIGNATURE="
  "TINSHELL_INSTALL_SKIP_SYSTEMCTL=1"
)
env "${rootstage_env[@]}" "$scripts/switchover.sh" apply --no-build --no-boot --root-only \
  --backup-dir "$rootstage/backup" >/dev/null
[ -f "$rootstage_sys/etc/modprobe.d/asus-nb-wmi.conf" ] || fail "root-only phase installs root config"
[ ! -e "$rootstage_sys/usr/local/sbin/tinshell-boot-refresh" ] || fail "root-only no-boot skipped boot refresh"
[ ! -e "$rootstage_sys/usr/lib/dracut" ] || fail "root-only no-boot skipped dracut files"
[ ! -e "$rootstage_sys/etc/dracut.conf.d" ] || fail "root-only no-boot skipped dracut conf"
[ ! -e "$rootstage_home/.local/bin" ] || fail "root-only phase wrote user bin"
python3 - "$rootstage/backup/manifest.json" "$rootstage_sys" <<'PY'
import json, sys
manifest = json.load(open(sys.argv[1]))
prefix = sys.argv[2]
paths = [entry["path"] for entry in manifest["entries"]]
assert paths and all(p.startswith(prefix) for p in paths), paths[:3]
assert not any("tinshell-boot-refresh" in p or "dracut" in p for p in paths)
assert any(p.endswith("/etc/modprobe.d/asus-nb-wmi.conf") for p in paths)
PY
env "${rootstage_env[@]}" "$scripts/switchover.sh" rollback --root-only \
  --backup-dir "$rootstage/backup" >/dev/null
[ ! -e "$rootstage_sys/etc/modprobe.d" ] || fail "root-only rollback removed modprobe file"
[ ! -e "$rootstage_sys/etc/greetd" ] || fail "root-only rollback removed greeter files"
[ -f "$rootstage_sys/etc/pam.d/astal-auth" ] || fail "root-only rollback kept PAM fixture"

env "${stage_env[@]}" "$scripts/switchover.sh" apply --no-build --backup-dir "$stage/backup" >/dev/null
[ -f "$stage_sys/etc/modprobe.d/asus-nb-wmi.conf" ] || fail "staging root modprobe installed"
[ -f "$stage_sys/var/lib/tinshell/charge-cap" ] || fail "staging charge cap installed"
[ -x "$stage_sys/etc/greetd/tinshell-lock.sh" ] || fail "staging greeter lock entry"
[ -L "$stage_home/.local/bin/tinshell-route" ] || fail "staging user route link installed"
[ -L "$stage_home/.local/bin/tinshell-perf" ] || fail "staging user perf link installed"
python3 - "$stage/backup/manifest.json" "$stage_home/.local/bin/shell-mem-probe" <<'PY'
import json, sys
manifest = json.load(open(sys.argv[1]))
paths = [entry["path"] for entry in manifest["entries"]]
assert sys.argv[2] not in paths, "retired legacy probe is not a switchover target"
PY
[ -f "$stage_home/.local/bin/shell-mem-probe" ] && [ ! -L "$stage_home/.local/bin/shell-mem-probe" ] || fail "staging legacy probe file kept"
assert_eq "old-probe" "$(cat "$stage_home/.local/bin/shell-mem-probe")" "staging legacy probe content"
printf 'changed\n' >"$stage_sys/etc/modprobe.d/asus-nb-wmi.conf"
env "${stage_env[@]}" "$scripts/switchover.sh" rollback --backup-dir "$stage/backup" >/dev/null
[ ! -e "$stage_sys/etc/modprobe.d/asus-nb-wmi.conf" ] || fail "staging root rollback removed new file"
[ ! -e "$stage_sys/etc/modprobe.d" ] || fail "staging rollback removed created modprobe directory"
[ ! -e "$stage_sys/etc/udev" ] || fail "staging rollback removed created udev directory"
[ ! -e "$stage_sys/etc/sudoers.d" ] || fail "staging rollback removed created sudoers directory"
[ ! -e "$stage_sys/etc/greetd" ] || fail "staging rollback removed created greetd directory"
[ ! -e "$stage_sys/var" ] || fail "staging rollback removed created var directory"
[ ! -e "$stage_sys/usr/local/sbin" ] || fail "staging rollback removed created sbin directory"
[ ! -e "$stage_sys/usr/lib" ] || fail "staging rollback removed created lib directory"
[ -d "$stage_sys/etc/pam.d" ] || fail "staging preexisting PAM directory kept"
assert_eq "auth required pam_unix.so" "$(cat "$stage_sys/etc/pam.d/astal-auth")" "staging unrelated PAM fixture kept"
[ -f "$stage_home/.local/bin/tinshell-route" ] && [ ! -L "$stage_home/.local/bin/tinshell-route" ] || fail "staging route file restored"
assert_eq "old-route" "$(cat "$stage_home/.local/bin/tinshell-route")" "staging route content"
assert_eq "$route_mode" "$(stat -c %a "$stage_home/.local/bin/tinshell-route")" "staging route mode restored"
assert_eq "$route_mtime" "$(stat -c %Y "$stage_home/.local/bin/tinshell-route")" "staging route mtime restored"
assert_eq "$route_hash" "$(sha256sum "$stage_home/.local/bin/tinshell-route" | cut -d' ' -f1)" "staging route hash restored"
assert_eq "old-prompt.sh" "$(readlink "$stage_home/.local/bin/prompt")" "staging prompt symlink restored"
[ ! -e "$stage_home/.local/bin/tinshell-perf" ] || fail "staging new perf link rolled back"
[ -f "$stage_home/.local/bin/shell-mem-probe" ] && [ ! -L "$stage_home/.local/bin/shell-mem-probe" ] || fail "staging legacy probe file kept after rollback"
assert_eq "old-probe" "$(cat "$stage_home/.local/bin/shell-mem-probe")" "staging legacy probe content after rollback"
[ -d "$stage_home/.local/bin" ] || fail "staging preexisting bin directory kept"
[ ! -e "$stage_home/.config/hypr" ] || fail "staging rollback removed created hypr directory"
[ ! -e "$stage_home/.config/systemd" ] || fail "staging rollback removed created systemd directory"
[ ! -e "$stage_home/.local/share/applications" ] || fail "staging rollback removed created applications directory"
env HOME="$switch_home" XDG_CONFIG_HOME="$switch_home/.config" XDG_DATA_HOME="$switch_home/.local/share" \
  XDG_STATE_HOME="$switch_home/.local/state" \
  "$scripts/switchover.sh" apply --dry-run --user-only >/dev/null
if [ -e "$switch_home/.local/state/tinshell-v2/switchover" ]; then
  fail "switchover dry-run created state"
fi

# Root install and boot splash dry-runs write nothing.
root_sys="$tmp/root-sys"
mkdir -p "$root_sys" "$tmp/root-home"
out="$(env HOME="$tmp/root-home" TINSHELL_SESSION_USER=tester \
  TINSHELL_SESSION_HOME="$tmp/root-home" TINSHELL_SYSROOT="$root_sys" TINSHELL_DEPLOY_SUDO="" \
  "$scripts/install-root.sh" --dry-run --no-greeter)"
assert_contains "$out" "dry-run: config line" "root install dry-run"
assert_contains "$out" "dry-run: prerequisite missing" "root install dry-run reports missing PAM"
if [ -e "$root_sys/etc" ]; then
  fail "root install dry-run wrote files"
fi
out="$(env HOME="$tmp/root-home" TINSHELL_SESSION_USER=tester \
  TINSHELL_SESSION_HOME="$tmp/root-home" TINSHELL_SYSROOT="$root_sys" TINSHELL_DEPLOY_SUDO="" \
  TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
  "$scripts/install-root.sh" --dry-run --no-boot 2>&1)"
assert_contains "$out" "dry-run: enable greetd and disable plasmalogin" "root install dm plan"
out="$(TINSHELL_SPLASH_SRC="$tmp/no-splash" "$scripts/install-boot-splash.sh" --dry-run)"
assert_contains "$out" "boot splash source directory" "boot splash dry-run"

# Missing PAM refuses real root install before any write.
pam_sys="$tmp/root-pam-missing"
mkdir -p "$pam_sys"
pam_before="$(find "$pam_sys" -printf '%P|%y\n' | sort)"
set +e
pam_out="$(env HOME="$tmp/root-home" TINSHELL_SESSION_USER=tester \
  TINSHELL_SESSION_HOME="$tmp/root-home" TINSHELL_SYSROOT="$pam_sys" TINSHELL_DEPLOY_SUDO="" \
  TINSHELL_BUILD_STAMP="$tmp/build-stamp.json" \
  TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
  "$scripts/install-root.sh" --no-greeter --no-boot 2>&1)"
rc=$?
set -e
assert_eq "1" "$rc" "root install refuses missing PAM"
assert_contains "$pam_out" "missing required PAM service file" "root install missing PAM message"
assert_eq "$pam_before" "$(find "$pam_sys" -printf '%P|%y\n' | sort)" "missing PAM wrote nothing"

# Missing or mismatched stamp refuses before any root write and exits 3.
stamp_sys="$tmp/root-badstamp"
mkdir -p "$stamp_sys/etc/pam.d"
printf 'auth required pam_unix.so\n' >"$stamp_sys/etc/pam.d/astal-auth"
stamp_before="$(find "$stamp_sys" -printf '%P|%y\n' | sort)"
python3 -c 'import json, sys; m = json.load(open(sys.argv[1])); m["files"]["Cargo.lock"] = "0" * 64; json.dump(m, open(sys.argv[2], "w"))' \
  "$tmp/build-stamp.json" "$tmp/mismatch-stamp.json"
for stamp_case in missing mismatch; do
  if [ "$stamp_case" = missing ]; then
    stamp_file="$tmp/absent-stamp.json"
  else
    stamp_file="$tmp/mismatch-stamp.json"
  fi
  set +e
  stamp_out="$(env HOME="$tmp/root-home" TINSHELL_SESSION_USER=tester \
    TINSHELL_SESSION_HOME="$tmp/root-home" TINSHELL_SYSROOT="$stamp_sys" TINSHELL_DEPLOY_SUDO="" \
    TINSHELL_BUILD_STAMP="$stamp_file" \
    TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
    "$scripts/install-root.sh" --no-boot 2>&1)"
  rc=$?
  set -e
  assert_eq "3" "$rc" "root install $stamp_case stamp refused"
  assert_contains "$stamp_out" "refused" "root install $stamp_case stamp message"
  assert_eq "$stamp_before" "$(find "$stamp_sys" -printf '%P|%y\n' | sort)" \
    "root install $stamp_case stamp wrote nothing"
done

# Switchover preflights root install before taking a snapshot or writing files.
preflight_home="$tmp/switch-preflight-home"
preflight_sys="$tmp/switch-preflight-sys"
mkdir -p "$preflight_home/.run" "$preflight_sys"
set +e
preflight_out="$(env HOME="$preflight_home" XDG_CONFIG_HOME="$preflight_home/.config" \
  XDG_DATA_HOME="$preflight_home/.local/share" XDG_STATE_HOME="$preflight_home/.local/state" \
  TINSHELL_SYSROOT="$preflight_sys" TINSHELL_DEPLOY_SUDO="" TINSHELL_SESSION_USER=tester \
  TINSHELL_BUILD_STAMP="$tmp/mismatch-stamp.json" \
  TINSHELL_GREETER_BIN="$tmp/greeter-bin/tinshell-greeter" \
  "$scripts/switchover.sh" apply --no-build --backup-dir "$tmp/switch-preflight-backup" 2>&1)"
rc=$?
set -e
assert_eq "3" "$rc" "switchover preflight refuses mismatched stamp"
assert_contains "$preflight_out" "refused" "switchover preflight stamp message"
if [ -e "$tmp/switch-preflight-backup" ]; then
  fail "switchover preflight created backup"
fi
if [ -e "$preflight_home/.local/bin" ] || [ -e "$preflight_home/.local/state" ]; then
  fail "switchover preflight wrote to HOME"
fi
assert_eq "" "$(find "$preflight_sys" -mindepth 1 -print -quit)" "switchover preflight wrote to sysroot"

# check-builds passes with fake binaries and a matching temporary stamp.
for bin in tinshell-host tinshell-mode tinshell-route tinshell-boot tinshell-greeter tinshell-rules tinshell-palette tinshell-emoji; do
  printf '#!/usr/bin/env bash\nexit 0\n' >"$tmp/greeter-bin/$bin"
  chmod +x "$tmp/greeter-bin/$bin"
done
env TINSHELL_BIN_DIR="$tmp/greeter-bin" TINSHELL_BUILD_STAMP="$tmp/build-stamp.json" \
  "$scripts/check-builds.sh" >/dev/null
set +e
env TINSHELL_BIN_DIR="$tmp/greeter-bin" TINSHELL_BUILD_STAMP="$tmp/missing-stamp.json" \
  "$scripts/check-builds.sh" >/dev/null 2>&1
rc=$?
set -e
assert_eq "1" "$rc" "check-builds rejects missing stamp"

# Package list covers the linked GTK, GStreamer, PAM and boot splash libraries.
pkg_out="$("$scripts/install-packages.sh" --dry-run)"
for pkg in gtk4 gstreamer gst-plugins-base-libs libxkbcommon pam imagemagick grub; do
  assert_contains "$pkg_out" "$pkg" "package list $pkg"
done

# Full setup dry-run writes nothing under the isolated HOME.
setup_home="$tmp/setup-home"
mkdir -p "$setup_home/.run"
out="$(env HOME="$setup_home" XDG_CONFIG_HOME="$setup_home/.config" XDG_DATA_HOME="$setup_home/.local/share" \
  XDG_STATE_HOME="$setup_home/.local/state" XDG_CACHE_HOME="$setup_home/.cache" \
  XDG_RUNTIME_DIR="$setup_home/.run" \
  "$root/setup.sh" --dry-run --no-packages --no-root --no-greeter --no-boot --no-start)"
assert_contains "$out" "dry-run: loginctl enable-linger" "setup linger plan"
if [ -e "$setup_home/.config/tinshell" ] || [ -e "$setup_home/.local/bin/tinshell-route" ]; then
  fail "setup dry-run wrote to HOME"
fi

# Setup forwards the invoking user's stamp and dock config through sudo install-root.
setup_run="$tmp/setup-run"
setup_fake="$tmp/setup-fake"
mkdir -p "$setup_run/.run" "$setup_fake"
for tool in cargo loginctl systemctl update-desktop-database sudo xdg-mime; do
  cat >"$setup_fake/$tool" <<EOF
#!/usr/bin/env bash
printf '%s\n' "$tool \$*" >>"$tmp/setup-tools.log"
exit 0
EOF
  chmod +x "$setup_fake/$tool"
done
: >"$tmp/setup-tools.log"
env PATH="$setup_fake:$PATH" HYPRLAND_INSTANCE_SIGNATURE= \
  TINSHELL_INSTALL_SKIP_SYSTEMCTL=1 \
  HOME="$setup_run" XDG_CONFIG_HOME="$setup_run/.config" XDG_DATA_HOME="$setup_run/.local/share" \
  XDG_STATE_HOME="$setup_run/.local/state" XDG_CACHE_HOME="$setup_run/.cache" \
  XDG_RUNTIME_DIR="$setup_run/.run" \
  "$root/setup.sh" --no-packages --no-greeter --no-boot >/dev/null 2>&1
assert_contains "$(cat "$tmp/setup-tools.log")" "loginctl enable-linger" "setup linger call"
assert_contains "$(cat "$tmp/setup-tools.log")" \
  "TINSHELL_BUILD_STAMP=$setup_run/.cache/tinshell-v2/build-stamp.json" "setup sudo stamp forwarding"
assert_contains "$(cat "$tmp/setup-tools.log")" \
  "TINSHELL_DOCK_CONFIG=$setup_run/.config/tinshell/dock.json" "setup sudo dock config forwarding"
assert_contains "$(cat "$tmp/setup-tools.log")" "systemctl --user start tinshell-shell.service" "setup start call"

printf 'test_scripts: all checks passed\n'
