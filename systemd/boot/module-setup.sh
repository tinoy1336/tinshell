#!/bin/bash
# shellcheck disable=SC2154
# Dracut module 80tinshell-splash. Carries the static splash program and images.

check() {
  [[ -x "$moddir/tinshell-splash" ]] || {
    echo "80tinshell-splash: $moddir/tinshell-splash is missing; run tinshell-boot-refresh" >&2
    return 1
  }
  [[ -r "$moddir/mark.rgba" && -r "$moddir/well.rgba" && -r "$moddir/dot.rgba" && \
     -r "$moddir/frame.rgba" ]] || {
    echo "80tinshell-splash: splash images are missing; run tinshell-boot-refresh" >&2
    return 1
  }
  return 0
}

depends() {
  echo systemd-udevd
  return 0
}

install() {
  inst_simple "$moddir/tinshell-splash" /usr/libexec/tinshell-splash/tinshell-splash
  inst_simple "$moddir/mark.rgba" /usr/libexec/tinshell-splash/mark.rgba
  inst_simple "$moddir/well.rgba" /usr/libexec/tinshell-splash/well.rgba
  inst_simple "$moddir/dot.rgba" /usr/libexec/tinshell-splash/dot.rgba
  inst_simple "$moddir/frame.rgba" /usr/libexec/tinshell-splash/frame.rgba
  inst_multiple "$systemdsystemunitdir/tinshell-splash.service" \
    "$systemdsystemunitdir/tinshell-splash-fallback.service"

  $SYSTEMCTL -q --root "$initdir" enable tinshell-splash.service
  $SYSTEMCTL -q --root "$initdir" enable tinshell-splash-fallback.service

  mkdir -p "$initdir/etc/systemd/system"
  ln -sf /dev/null "$initdir/etc/systemd/system/systemd-ask-password-console.path"
  ln -sf /dev/null "$initdir/etc/systemd/system/systemd-ask-password-console.service"
}
