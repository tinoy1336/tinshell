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
assert_contains "$(cat "$tmp/notify.log")" "TINSHELL: screengrab failed" "notify-send miss"
assert_contains "$(cat "$tmp/hyprctl.log")" "TINSHELL screengrab failed" "hyprctl miss"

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
)
mkdir -p "$install_home/.run"
env "${install_env[@]}" "$scripts/install-user.sh" --skip-xdg >/dev/null
[ -x "$install_home/.local/bin/tinshell-route" ] || fail "route link"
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

# Promptd client wrappers tokenize the command and payload.
client_tmp="$tmp/clients"
mkdir -p "$client_tmp"
cat >"$client_tmp/route" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >>"$PROMPTD_LOG"
case "${1:-}:${2:-}" in
  promptd:ping) printf '%s\n' "${FAKE_PING:-pong}" ;;
  promptd:*) printf '%s\n' "${FAKE_REPLY:-reply}" ;;
esac
exit "${FAKE_REPLY_RC:-0}"
EOF
chmod +x "$client_tmp/route"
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
mkdir -p "$splash" "$sys/efi/grub" "$sys/boot/grub/themes/house" "$sys/run/systemd/ask-password"
touch "$splash/mark.svg" "$sys/efi/grub/bgrt-splash.bmp" "$sys/boot/grub/themes/house/theme.txt"
printf '{}\n' >"$sys/palette.json"
COLOURWAY_PALETTE="$sys/palette.json" TINSHELL_SYSROOT="$sys" "$scripts/check-boot-splash.sh" >/dev/null
rm -f "$splash/mark.svg"
set +e
out="$(COLOURWAY_PALETTE="$sys/palette.json" TINSHELL_SYSROOT="$sys" "$scripts/check-boot-splash.sh" 2>&1)"
rc=$?
set -e
assert_eq "1" "$rc" "boot splash missing asset"
assert_contains "$out" "missing external prerequisite (mark)" "boot splash names missing mark"
assert_contains "$out" "TINSHELL_SYSROOT" "boot splash names staging override"
out="$("$scripts/check-boot-splash.sh" --help)"
assert_contains "$out" "usage: check-boot-splash.sh" "boot splash help usage"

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

# Switchover dry-run and plan do not touch the target HOME.
switch_home="$tmp/switch-home"
mkdir -p "$switch_home"
env HOME="$switch_home" XDG_CONFIG_HOME="$switch_home/.config" XDG_DATA_HOME="$switch_home/.local/share" \
  XDG_STATE_HOME="$switch_home/.local/state" \
  "$scripts/switchover.sh" plan --user-only >/dev/null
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
if [ -e "$root_sys/etc" ]; then
  fail "root install dry-run wrote files"
fi
out="$(TINSHELL_SPLASH_SRC="$tmp/no-splash" "$scripts/install-boot-splash.sh" --dry-run)"
assert_contains "$out" "boot splash source directory" "boot splash dry-run"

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

printf 'test_scripts: all checks passed\n'
