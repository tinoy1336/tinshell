#!/usr/bin/env bash
# Freeze the greeter frame by killing the greeter compositor tree at login.
set -u

pgrep -x start-hyprland | xargs -r kill -9
pgrep -x Hyprland | xargs -r kill -9
pgrep -x hyprland | xargs -r kill -9
pgrep -x awww-daemon | xargs -r kill -9
