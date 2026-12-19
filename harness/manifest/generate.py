#!/usr/bin/env python3
"""Build harness/manifest/scenarios.json from the scenario matrix tables.

State values are merged over defaults.state at capture time. Every scenario
names a pinned geometry and expected image path. Captured scenarios carry the
sha256 and dimensions of the committed PNG. Other scenarios carry their
triage status: covered-by-feature-test, non-v1-parity or v2-only.
"""

from __future__ import annotations

import hashlib
import json
import struct
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXPECTED_DIR = ROOT / "harness" / "expected" / "v1"

DOCK_POSITIONS = [
    "bottom-middle",
    "bottom-left",
    "bottom-right",
    "top-middle",
    "top-left",
    "top-right",
    "left-middle",
    "left-top",
    "left-bottom",
    "right-middle",
    "right-top",
    "right-bottom",
]

APPLETS = [
    "performance",
    "battery",
    "media",
    "volume",
    "brightness",
    "screengrab",
    "wifi",
    "bluetooth",
    "workspaces",
    "keyboard",
    "lockSession",
    "power",
]

CAPTURED = {
    "dock-pill-default": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "files-card-default": ("files-window", "files", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 320, 165),
    "slice-clock-digital-stacked": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "slice-clock-digital-one-line": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "slice-clock-analogue-stacked": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "slice-clock-clean-stacked": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "slice-clock-transient-volume": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "slice-clock-hover": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "slice-clock-active": ("dock-pill", "dock", "cairo-draw", "cairo-surface", "cairo", "v1-cairo", 114, 140),
    "promptd-askpass-default": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-askpass-typed": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-input-default": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-input-typed": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-approve-default": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 161),
    "promptd-approve-cached": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 317, 144),
    "promptd-confirm-default": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 166, 72),
    "promptd-choice-default": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 159, 176),
    "promptd-form-default": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 268, 216),
    "promptd-wrong-password": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "polkit-approval-pending": ("polkit", "polkit", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 418, 110),
    "polkit-password-masked": ("polkit", "polkit", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 418, 110),
    "polkit-approval-error": ("polkit", "polkit", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 418, 131),
    "notifications-popup-low": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 377, 87),
    "notifications-popup-normal": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notifications-popup-critical": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 116),
    "notifications-popup-image-normal": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 445, 155),
    "notifications-popup-stacked-two": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 377, 242),
    "notifications-centre-empty": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 204),
    "notifications-centre-populated": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 430),
    "notifications-centre-dnd-on": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 430),
    "clipboard-empty": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 36),
    "clipboard-history": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 188),
    "clipboard-pinned": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 188),
    "clipboard-image-entry": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 116),
    "clipboard-search-query": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 106),
    "clipboard-search-empty": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 36),
    "keyboard-standard-none": ("keyboard-main", "keyboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1440, 230),
    "keyboard-thumbs-none": ("keyboard-main", "keyboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1440, 230),
    "launcher-empty": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 295, 36),
    "launcher-results-apps": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 456, 262),
    "launcher-results-empty": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 295, 36),
    "launcher-units": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 295, 84),
    "launcher-url": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 295, 84),
    "launcher-emoji-grid": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1196, 262),
    "portal-listing": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-empty": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-error": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-save": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-accept-enabled": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-accept-disabled": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),

    "annotate-empty": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-redo-enabled": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-row-hover": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-saved": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-tool-arrow": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-tool-ellipse": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-tool-freehand": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-tool-highlight": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-tool-rect": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-tool-text": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "annotate-undo-disabled": ('annotate-window', 'annotate', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 630, 450),
    "applet-battery-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-battery-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-bluetooth-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-bluetooth-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-brightness-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-brightness-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-brightness-variant-0": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-brightness-variant-1": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-brightness-variant-2": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-brightness-variant-3": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-keyboard-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-keyboard-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-lockSession-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-lockSession-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-media-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-media-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-performance-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-performance-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-power-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-power-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-screengrab-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-screengrab-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-variant-0": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-variant-1": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-variant-2": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-variant-3": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-variant-4": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-variant-5": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-volume-variant-6": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-wifi-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-wifi-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-1-0": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-10-9": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-11-10": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-2-1": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-3-2": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-4-3": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-5-4": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-6-5": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-7-6": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-8-7": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-9-8": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-panel-open": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "applet-workspaces-variant-11": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 34, 140),
    "dock-move-handle-collapsed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 34),
    "dock-move-idle": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 34),
    "dock-move-snapped-resting": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 274),
    "dock-overflow-auto-expanded": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-overflow-hide-expanded": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-overflow-show-expanded": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-pill-bottom-left-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 274, 140),
    "dock-pill-bottom-left-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-pill-bottom-middle-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 274, 140),
    "dock-pill-bottom-middle-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-pill-bottom-right-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 274, 140),
    "dock-pill-bottom-right-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-pill-left-bottom-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 274),
    "dock-pill-left-bottom-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 514),
    "dock-pill-left-middle-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 274),
    "dock-pill-left-middle-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 514),
    "dock-pill-left-top-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 274),
    "dock-pill-left-top-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 514),
    "dock-pill-right-bottom-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 274),
    "dock-pill-right-bottom-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 514),
    "dock-pill-right-middle-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 274),
    "dock-pill-right-middle-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 514),
    "dock-pill-right-top-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 274),
    "dock-pill-right-top-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 140, 514),
    "dock-pill-top-left-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 274, 140),
    "dock-pill-top-left-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-pill-top-middle-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 274, 140),
    "dock-pill-top-middle-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "dock-pill-top-right-closed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 274, 140),
    "dock-pill-top-right-overflow-revealed": ('dock-pill', 'dock', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 514, 140),
    "files-empty": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "files-error": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 705, 390),
    "files-hidden-shown": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "files-listing": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "files-path-edit": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "files-preview-full": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "files-preview-side": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "files-row-selected": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "files-scrolled": ('files-window', 'files', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 620, 390),
    "greeter-lock-error": ('greeter-lock', 'greeter', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 1440, 900),
    "greeter-lock-prompt": ('greeter-lock', 'greeter', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 1440, 900),
    "greeter-lock-typing": ('greeter-lock', 'greeter', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 1440, 900),
    "greeter-login-empty": ('greeter-login', 'greeter', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 1440, 900),
    "greeter-login-error": ('greeter-login', 'greeter', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 1440, 900),
    "greeter-login-typing": ('greeter-login', 'greeter', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 1440, 900),
    "media-image": ('media-window', 'media', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 670, 380),
    "media-zoom-in": ('media-window', 'media', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 670, 380),
    "media-zoom-out": ('media-window', 'media', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 670, 380),
    "notes-editing": ('notes-window', 'notes', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 250, 250),
    "notes-empty": ('notes-window', 'notes', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 250, 250),
    "notes-scroll": ('notes-window', 'notes', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 250, 250),
    "notes-window-large": ('notes-window', 'notes', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 520, 420),
    "notes-window-small": ('notes-window', 'notes', 'gtk-broadway-cairo', 'gtk-snapshot', 'cairo', 'v1-offscreen', 250, 250),
}

CAPTURED.update({
    "notifications-popup-actions-hover": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notifications-popup-image-critical": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 420, 116),
    "notifications-centre-action-row": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 204),
    "notifications-centre-dnd-off": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 204),
    "notifications-centre-grouped-app": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 384),
    "notifications-centre-image-card": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 228),
    "notifications-centre-persisted-restored": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 282),
    "notifications-centre-row-hover": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 430),
    "notifications-centre-row-selected": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 430),
    "promptd-approve-typed": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 161),
    "promptd-choice-empty": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 144, 92),
    "promptd-form-typed": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 268, 216),
    "promptd-long-body-scroll": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 396),
    "portal-cancel-hover": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-path-edit": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-selected": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "launcher-calculator": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 295, 84),
    "launcher-emoji-recents": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 308, 214),
    "dock-clock-clean-stacked": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "dock-clock-digital-one-line": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "dock-clock-digital-stacked": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "dock-clock-overflow-auto": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "dock-clock-overflow-hide": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "dock-clock-overflow-show": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 514, 140),
})

CAPTURED.update({
    "dock-menu-wifi-open": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-wifi-scanning": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-wifi-empty": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-wifi-row-hover": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-wifi-password-entry": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-wifi-connected": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-bluetooth-open": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-bluetooth-scanning": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-bluetooth-connected": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-bluetooth-row-hover": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-bluetooth-off": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-screengrab-capture-open": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 142, 40),
    "dock-menu-screengrab-settings-open": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-menu-screengrab-settings-row-hover": ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296),
    "dock-clock-analogue-stacked": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "clipboard-row-selected": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 106),
    "clipboard-scrolled": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 610),
    "notifications-centre-scrolled": ("notifications-centre", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 484, 584),
    "files-row-hover": ("files-window", "files", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 620, 390),
    "promptd-askpass-button-hover": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-approve-button-hover": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 161),
    "promptd-input-button-hover": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-confirm-button-hover": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 166, 72),
    "promptd-choice-button-hover": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 159, 176),
    "promptd-form-button-hover": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 268, 216),
    "promptd-askpass-focus-input": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-approve-focus-input": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 161),
    "promptd-input-focus-input": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 364, 94),
    "promptd-form-focus-input": ("promptd", "promptd", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 268, 216),
})

for _id in (
    "applet-battery-variant-0", "applet-battery-variant-1", "applet-battery-variant-2", "applet-battery-variant-3",
    "applet-battery-variant-4", "applet-battery-variant-5", "applet-battery-variant-7", "applet-bluetooth-bluetoothConnected-2",
    "applet-bluetooth-bluetoothDisabled-0", "applet-bluetooth-bluetoothIdle-1", "applet-media-variant-0", "applet-media-variant-1",
    "applet-media-variant-2", "applet-media-variant-3", "applet-media-variant-5", "applet-media-variant-8",
    "applet-performance-cpu-0", "applet-performance-cpu-1", "applet-performance-cpu-2", "applet-performance-profile-6",
    "applet-performance-profile-7", "applet-performance-profile-8", "applet-performance-profile-9", "applet-performance-ram-3",
    "applet-performance-temperature-4", "applet-performance-temperature-5", "applet-screengrab-idle-0", "applet-screengrab-recording-5",
    "applet-screengrab-recording-6", "applet-screengrab-recording-7", "applet-volume-variant-9", "applet-wifi-wifiConnectedFair-6",
    "applet-wifi-wifiConnectedGood-7", "applet-wifi-wifiConnectedStrong-8", "applet-wifi-wifiConnectedWeak-5", "applet-wifi-wifiDisabled-0",
    "applet-wifi-wifiNoInternetFair-10", "applet-wifi-wifiNoInternetGood-11", "applet-wifi-wifiNoInternetStrong-12", "applet-wifi-wifiNoInternetWeak-9",
    "applet-wifi-wifiScanningFair-2", "applet-wifi-wifiScanningGood-3", "applet-wifi-wifiScanningStrong-4", "applet-wifi-wifiScanningWeak-1",
):
    CAPTURED[_id] = ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140)

CAPTURED.update({
    "applet-performance-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-performance-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-battery-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-battery-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-media-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-media-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-volume-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-volume-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-brightness-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-brightness-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-screengrab-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-screengrab-hover-1": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-screengrab-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-wifi-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-wifi-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-bluetooth-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-bluetooth-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-workspaces-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-workspaces-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-keyboard-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-keyboard-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-lockSession-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-lockSession-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-power-hover": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-power-pressed": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-lockSession-resting-0": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-lockSession-hover-1": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-lockSession-pressed-2": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-power-resting-0": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-power-hover-1": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-power-menu-open-4": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-keyboard-off-0": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-keyboard-on-1": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-keyboard-hover-4": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-media-variant-4": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-performance-readout-10": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "dock-clock-transient-volume": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "dock-clock-transient-brightness": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "dock-clock-transient-battery": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 274, 140),
    "keyboard-standard-shift": ("keyboard-main", "keyboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1440, 230),
    "keyboard-standard-caps": ("keyboard-main", "keyboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1440, 230),
    "keyboard-thumbs-shift": ("keyboard-main", "keyboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1440, 230),
    "keyboard-hover": ("keyboard-main", "keyboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1440, 230),
    "keyboard-pressed": ("keyboard-main", "keyboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 1440, 230),
    "clipboard-row-hover": ("clipboard-picker", "clipboard", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 500, 106),
    "portal-row-hover": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "portal-scrolled": ("portal", "portal", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 630, 420),
    "applet-volume-variant-7": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-volume-variant-8": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-brightness-variant-4": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-brightness-variant-5": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "applet-battery-variant-8": ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140),
    "launcher-keyboard-navigation": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 456, 276),
    "launcher-scroll-results": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 456, 276),
    "launcher-row-hover": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 456, 276),
    "launcher-bang-search": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 295, 84),
    "launcher-bang-preview": ("launcher", "launcher", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 295, 97),
    "media-audio": ("media-window", "media", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 670, 380),
    "notifications-popup-entrance-t0ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notifications-popup-entrance-t80ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notifications-popup-entrance-t160ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notifications-popup-entrance-t240ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notification-popup-in-f0-t0ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notification-popup-in-f5-t80ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notification-popup-in-f10-t160ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
    "notification-popup-in-f15-t240ms": ("notifications-popup", "notifications", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 360, 155),
})

for applet_name in APPLETS:
    for phase in ["opening", "closing"]:
        CAPTURED[f"applet-{applet_name}-panel-{phase}"] = (
            "dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140
        )
for name in [
    "dock-panel-open-f0-t0ms", "dock-panel-open-f4-t75ms", "dock-panel-open-f9-t150ms",
    "dock-panel-open-f14-t225ms", "dock-panel-open-f18-t300ms",
    "dock-panel-close-f0-t0ms", "dock-panel-close-f9-t150ms", "dock-panel-close-f18-t300ms",
]:
    CAPTURED[name] = ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 34, 140)
for name in [
    "dock-overflow-reveal-f0-t0ms", "dock-overflow-reveal-f6-t100ms",
    "dock-overflow-reveal-f12-t200ms", "dock-overflow-reveal-f18-t300ms",
    "dock-overflow-auto-collapsed-t0ms", "dock-overflow-auto-collapsed-t150ms", "dock-overflow-auto-collapsed-t300ms",
    "dock-overflow-hide-collapsed-t0ms", "dock-overflow-hide-collapsed-t150ms", "dock-overflow-hide-collapsed-t300ms",
]:
    CAPTURED[name] = ("dock-pill", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 514, 140)
for name in ["dock-menu-fade-f0-t0ms", "dock-menu-fade-f5-t90ms", "dock-menu-fade-f11-t180ms"]:
    CAPTURED[name] = ("dock-menu", "dock", "gtk-broadway-cairo", "gtk-snapshot", "cairo", "v1-offscreen", 560, 296)

scenarios: list[dict] = []
seen: set[str] = set()


def png_info(path: Path) -> tuple[str, str]:
    data = path.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    width, height = struct.unpack(">II", data[16:24])
    return digest, f"{width}x{height}"


def non_captured_status(scenario_id: str) -> str:
    if scenario_id.startswith("dock-pill-") and scenario_id.endswith("-hover"):
        return "non-v1-parity"
    if scenario_id.startswith("dock-overflow-show-collapsed-"):
        return "non-v1-parity"
    if scenario_id.startswith("dock-move-dragging-") or scenario_id == "dock-move-committed-snap":
        return "covered-by-feature-test"
    if scenario_id in {
        "applet-battery-variant-6",
        "applet-battery-variant-9",
        "applet-media-variant-6",
        "applet-media-variant-7",
        "applet-media-variant-9",
    }:
        return "non-v1-parity"
    if scenario_id.startswith(("applet-screengrab-", "applet-wifi-", "applet-bluetooth-", "applet-keyboard-tablet-", "applet-power-")):
        return "non-v1-parity"
    if scenario_id == "applet-workspaces-variant-12":
        return "non-v1-parity"
    if scenario_id in {
        "dock-clock-transient-cpu",
        "dock-clock-transient-ram",
        "dock-clock-transient-temp",
        "dock-clock-transient-uptime",
    }:
        return "non-v1-parity"
    if scenario_id.startswith("dock-clock-reappear-"):
        return "covered-by-feature-test"
    if scenario_id in {
        "dock-menu-wifi-reconnect",
        "dock-menu-wifi-forget-confirm",
        "dock-menu-bluetooth-reconnect",
        "dock-menu-screengrab-settings-toggle-on",
        "dock-menu-screengrab-settings-toggle-off",
        "dock-menu-scrim-open",
        "dock-menu-scrim-closing-t90ms",
        "dock-corner-idle",
        "dock-corner-pressed",
    }:
        return "non-v1-parity"
    if scenario_id.startswith("dock-hover-fade-"):
        return "non-v1-parity"
    if scenario_id.startswith("launcher-"):
        return "non-v1-parity"
    if scenario_id.startswith(("notifications-popup-exit-", "notification-popup-out-")):
        return "covered-by-feature-test"
    if scenario_id.startswith("notifications-"):
        return "non-v1-parity"
    if scenario_id.startswith("clipboard-") or scenario_id.startswith("keyboard-"):
        return "non-v1-parity"
    if scenario_id.startswith(("promptd-", "polkit-", "portal-", "notes-", "files-")):
        return "non-v1-parity"
    if scenario_id in {"annotate-colour-picker", "annotate-line-width"}:
        return "covered-by-feature-test"
    if scenario_id == "annotate-clear-confirm":
        return "non-v1-parity"
    if scenario_id in {"media-video-playing", "media-video-paused", "media-controls-hover"}:
        return "covered-by-feature-test"
    if scenario_id.startswith("media-"):
        return "non-v1-parity"
    if scenario_id in {
        "greeter-preview-login",
        "greeter-preview-lock",
        "greeter-strip-default",
        "greeter-strip-values",
    }:
        return "covered-by-feature-test"
    if scenario_id == "greeter-lock-unlocking":
        return "v2-only"
    if scenario_id.startswith("greeter-"):
        return "non-v1-parity"
    raise SystemExit(f"unclassified non-captured scenario: {scenario_id}")


def expected_for(scenario_id: str) -> dict:
    image = f"harness/expected/v1/{scenario_id}.png"
    if scenario_id in CAPTURED:
        path = ROOT / image
        if not path.exists():
            raise SystemExit(f"captured expected image missing: {image}")
        digest, dimensions = png_info(path)
        return {
            "image": image,
            "sha256": digest,
            "dimensions": dimensions,
            "status": "captured",
            "diff_tool": "pixdiff",
            "required_differing_pixels": 0,
        }
    return {
        "image": image,
        "sha256": None,
        "dimensions": None,
        "status": non_captured_status(scenario_id),
        "diff_tool": "pixdiff",
        "required_differing_pixels": 0,
    }


def tier_capture(tier: str) -> dict:
    if tier == "cairo-draw":
        return {"tool": "cairo-surface", "renderer": "cairo", "reference": "v1-cairo"}
    if tier == "gtk-broadway-cairo":
        return {"tool": "gtk-snapshot", "renderer": "cairo", "reference": "v1-offscreen"}
    if tier == "gtk-wayland-gl":
        return {"tool": "gtk-snapshot", "renderer": "gl", "reference": "v1-gl"}
    return {"tool": "grim", "renderer": "compositor-gl", "reference": "v1-gl"}


def add(
    scenario_id: str,
    title: str,
    surface: str,
    app: str,
    width: int,
    height: int,
    *,
    tier: str = "gtk-wayland-gl",
    x: int = 0,
    y: int = 0,
    values: dict | None = None,
    content: dict | None = None,
    hover: str | None = None,
    focus: str | None = None,
    cursor: tuple[int, int] | None = None,
    selection: dict | None = None,
    scroll: tuple[int, int] | None = None,
    animation: tuple[int, int] | None = None,
    notification: str | None = None,
    clipboard: str | None = None,
    transition: str | None = None,
) -> None:
    if scenario_id in seen:
        raise SystemExit(f"duplicate scenario id: {scenario_id}")
    seen.add(scenario_id)
    state: dict = {"values": values or {}}
    if content:
        state["content"] = content
    if hover is not None:
        state["hover"] = hover
    if focus is not None:
        state["focus"] = focus
    if cursor is not None:
        state["cursor"] = {"x": cursor[0], "y": cursor[1], "visible": True}
    if selection is not None:
        state["selection"] = selection
    if scroll is not None:
        state["scroll"] = {"x": scroll[0], "y": scroll[1]}
    if animation is not None:
        state["animation"] = {"frame": animation[0], "phase_ms": animation[1]}
    if notification is not None or clipboard is not None:
        state["data"] = {"notification": notification, "clipboard": clipboard}
    if transition is not None:
        state["transition"] = transition
    if scenario_id in CAPTURED:
        surface, app, tier, _, _, _, geom_w, geom_h = CAPTURED[scenario_id]
        width, height = geom_w, geom_h
    scenarios.append(
        {
            "id": scenario_id,
            "title": title,
            "surface": surface,
            "app": app,
            "tier": tier,
            "capture": tier_capture(tier),
            "geometry": {"width": width, "height": height, "x": x, "y": y},
            "state": state,
            "expected": expected_for(scenario_id),
        }
    )


def add_animation_series(
    prefix: str,
    title: str,
    surface: str,
    app: str,
    width: int,
    height: int,
    points: list[tuple[int, int]],
    *,
    tier: str = "gtk-wayland-gl",
    values: dict | None = None,
    transition: str | None = None,
) -> None:
    for frame, phase in points:
        suffix = f"f{frame}-t{phase}ms"
        merged = dict(values or {})
        merged["animation_frame"] = frame
        merged["animation_phase_ms"] = phase
        add(
            f"{prefix}-{suffix}",
            f"{title} at frame {frame}, {phase} ms",
            surface,
            app,
            width,
            height,
            tier=tier,
            values=merged,
            animation=(frame, phase),
            transition=transition or prefix,
        )


# Reference captures recorded now.
add(
    "dock-pill-default",
    "Dock pill strip with volume, brightness and workspace applets",
    "dock-pill",
    "dock",
    114,
    140,
    tier="cairo-draw",
    values={
        "position": "bottom-middle",
        "overflowMode": "auto",
        "applets": ["volume", "brightness", "workspaces"],
        "volume": 72,
        "brightness": 60,
        "workspace": 3,
    },
    content={"fixture": "dock-pill-default"},
)
add(
    "files-card-default",
    "Files card header, status line and action bar",
    "files-window",
    "files",
    320,
    165,
    tier="gtk-broadway-cairo",
    values={"window": "files", "state": "header-and-actionbar"},
    content={"fixture": "files-card-default"},
)
for clock_id, clock_title, clock_values in [
    (
        "slice-clock-digital-stacked",
        "Slice dock clock digital stacked at 12:00:00",
        {"clock": {"mode": "digital", "digitalLayout": "stacked"}},
    ),
    (
        "slice-clock-digital-one-line",
        "Slice dock clock digital one-line at 12:00:00",
        {"clock": {"mode": "digital", "digitalLayout": "one-line"}},
    ),
    (
        "slice-clock-analogue-stacked",
        "Slice dock clock analogue at 12:00:00",
        {"clock": {"mode": "analogue", "digitalLayout": "stacked"}},
    ),
    (
        "slice-clock-clean-stacked",
        "Slice dock clock clean at 12:00:00",
        {"clock": {"mode": "clean", "digitalLayout": "stacked"}},
    ),
    (
        "slice-clock-transient-volume",
        "Slice dock clock transient volume readout 72",
        {"clock": {"mode": "digital", "transient": "volume"}},
    ),
    (
        "slice-clock-hover",
        "Slice dock clock hover caret at rest",
        {"clock": {"mode": "digital"},"hover": "overflow"},
    ),
    (
        "slice-clock-active",
        "Slice dock clock active caret quarter-turned",
        {"clock": {"mode": "digital"},"active": "overflow"},
    ),
]:
    values = {
        "position": "bottom-middle",
        "overflowMode": "auto",
        "applets": ["volume", "clock", "workspaces"],
        "volume": 72,
        "workspace": 3,
    }
    values.update(clock_values)
    add(
        clock_id,
        clock_title,
        "dock-pill",
        "dock",
        114,
        140,
        tier="cairo-draw",
        values=values,
        content={"fixture": clock_id},
    )

# Dock pill across positions, overflow and move mode.
for position in DOCK_POSITIONS:
    vertical = position.startswith(("left-", "right-"))
    width, height = (140, 480) if vertical else (480, 140)
    add(
        f"dock-pill-{position}-closed",
        f"Dock pill closed at {position}",
        "dock-pill",
        "dock",
        width,
        height,
        tier="cairo-draw",
        values={"position": position, "overflowMode": "auto", "applets": APPLETS, "panel": None},
    )
    add(
        f"dock-pill-{position}-hover",
        f"Dock pill with volume hovered at {position}",
        "dock-pill",
        "dock",
        width,
        height,
        tier="cairo-draw",
        values={"position": position, "overflowMode": "auto", "applets": APPLETS},
        hover="volume",
    )
    add(
        f"dock-pill-{position}-overflow-revealed",
        f"Dock pill overflow revealed at {position}",
        "dock-pill",
        "dock",
        width,
        height,
        tier="cairo-draw",
        values={"position": position, "overflowMode": "show", "reveal": "expanded", "applets": APPLETS},
        animation=(18, 300),
    )

for mode in ["auto", "show", "hide"]:
    for phase in [0, 150, 300]:
        add(
            f"dock-overflow-{mode}-collapsed-t{phase}ms",
            f"Dock overflow {mode} collapsed at {phase} ms",
            "dock-pill",
            "dock",
            480,
            140,
            tier="cairo-draw",
            values={"position": "bottom-middle", "overflowMode": mode, "reveal": "collapsed", "applets": APPLETS},
            animation=(phase // 16, phase),
        )
    add(
        f"dock-overflow-{mode}-expanded",
        f"Dock overflow {mode} expanded",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "overflowMode": mode, "reveal": "expanded", "applets": APPLETS},
    )

for state in ["idle", "handle-collapsed", "dragging-t100ms", "dragging-t200ms", "committed-snap", "snapped-resting"]:
    add(
        f"dock-move-{state}",
        f"Dock move mode {state}",
        "dock-pill",
        "dock",
        140,
        480,
        tier="cairo-draw",
        values={"position": "left-middle", "moveMode": state, "applets": APPLETS},
        transition="move",
    )

# Per-applet interaction states.
for applet in APPLETS:
    add(
        f"applet-{applet}-resting",
        f"{applet} applet resting",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": [applet], "panel": None},
    )
    add(
        f"applet-{applet}-hover",
        f"{applet} applet hovered",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": [applet], "panel": None},
        hover=applet,
        transition="hover-fade",
    )
    add(
        f"applet-{applet}-pressed",
        f"{applet} applet pressed",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": [applet], "panel": None},
        hover=applet,
        selection={"pressed": applet},
    )
    add(
        f"applet-{applet}-panel-opening",
        f"{applet} panel opening",
        "dock-pill",
        "dock",
        480,
        480,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": [applet], "panel": applet, "panel_phase": "opening"},
        animation=(9, 150),
        transition="panel-open",
    )
    add(
        f"applet-{applet}-panel-open",
        f"{applet} panel open",
        "dock-pill",
        "dock",
        480,
        480,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": [applet], "panel": applet, "panel_phase": "open"},
    )
    add(
        f"applet-{applet}-panel-closing",
        f"{applet} panel closing",
        "dock-pill",
        "dock",
        480,
        480,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": [applet], "panel": applet, "panel_phase": "closing"},
        animation=(9, 150),
        transition="panel-close",
    )

applet_values: dict[str, list[dict]] = {
    "performance": [
        {"mode": "cpu", "cpu": 20, "level": "low"},
        {"mode": "cpu", "cpu": 60, "level": "mid"},
        {"mode": "cpu", "cpu": 92, "level": "high"},
        {"mode": "ram", "ram": 61},
        {"mode": "temperature", "temp": 55, "gpu_colour": "normal"},
        {"mode": "temperature", "temp": None, "gpu_colour": "disabled"},
        {"mode": "profile", "profile": "auto"},
        {"mode": "profile", "profile": "power-saver"},
        {"mode": "profile", "profile": "balanced"},
        {"mode": "profile", "profile": "performance"},
        {"mode": "readout", "temp": 67, "gpu_colour": "warm", "ringFill": 0},
    ],
    "battery": [
        {"status": "Charging", "percentage": 42, "wattage": 45, "charge_cap": 80, "verified_cap": True},
        {"status": "Discharging", "percentage": 60, "wattage": 8, "level": "ok"},
        {"status": "Discharging", "percentage": 25, "wattage": 7, "level": "warn"},
        {"status": "Discharging", "percentage": 10, "wattage": 6, "level": "low"},
        {"status": "Full", "percentage": 80, "wattage": 0, "level": "plugged", "charge_cap": 80, "verified_cap": True},
        {"status": "Charging", "percentage": 90, "wattage": 30, "charge_cap": 80, "verified_cap": True, "over_cap": True},
        {"status": "Charging", "percentage": 100, "wattage": 0, "counter": "1:02"},
        {"status": "Discharging", "percentage": 50, "wattage": None, "level": "ok"},
        {"status": "Discharging", "percentage": 50, "wattage": 9, "level": "ok", "ringFill": 0},
        {"available": False, "surface": "greeter"},
    ],
    "media": [
        {"playback": "Stopped", "ringFill": 1},
        {"playback": "Playing", "progress": 0.25, "player": "chromium"},
        {"playback": "Playing", "progress": 0.72, "player": "mpv"},
        {"playback": "Paused", "progress": 0.5, "player": "chromium"},
        {"playback": "Playing", "progress": 0.0, "ringFill": 0.5},
        {"playback": "Playing", "progress": 1.0},
        {"hover_action": "prev"},
        {"hover_action": "next"},
        {"panel_open": True},
        {"idle": True},
    ],
    "volume": [
        {"volume": 0, "muted": False, "kind": "speaker"},
        {"volume": 25, "muted": False, "kind": "speaker"},
        {"volume": 72, "muted": False, "kind": "speaker"},
        {"volume": 80, "muted": True, "kind": "speaker"},
        {"volume": 30, "muted": False, "kind": "headset"},
        {"volume": 45, "muted": False, "kind": "bluetooth"},
        {"volume": 55, "muted": False, "kind": "usb"},
        {"volume": 50, "muted": False, "kind": "speaker", "ringFill": 0},
        {"volume": 64, "muted": False, "kind": "speaker", "ringFill": 0, "readout": True},
        {"available": False, "surface": "greeter"},
    ],
    "brightness": [
        {"value": 0},
        {"value": 25},
        {"value": 60},
        {"value": 100},
        {"value": 50, "ringFill": 0},
        {"value": 80, "ringFill": 0, "readout": True},
    ],
    "screengrab": [
        {"state": "idle"},
        {"state": "hover"},
        {"state": "capture-mode-step"},
        {"state": "still"},
        {"state": "video"},
        {"state": "recording", "blink": 0},
        {"state": "recording", "blink": 600},
        {"state": "recording", "blink": 1200},
        {"state": "menu-open"},
        {"state": "settings-open"},
        {"state": "after-capture"},
    ],
    "wifi": [
        {"icon": "wifiDisabled"},
        {"icon": "wifiScanningWeak"},
        {"icon": "wifiScanningFair"},
        {"icon": "wifiScanningGood"},
        {"icon": "wifiScanningStrong"},
        {"icon": "wifiConnectedWeak", "rate": "down"},
        {"icon": "wifiConnectedFair", "rate": "up"},
        {"icon": "wifiConnectedGood"},
        {"icon": "wifiConnectedStrong"},
        {"icon": "wifiNoInternetWeak"},
        {"icon": "wifiNoInternetFair"},
        {"icon": "wifiNoInternetGood"},
        {"icon": "wifiNoInternetStrong"},
        {"icon": "wifiOff"},
        {"icon": "wifiOn"},
        {"icon": "wifiReconnect"},
        {"icon": "wifiOpen"},
        {"state": "idle"},
    ],
    "bluetooth": [
        {"icon": "bluetoothDisabled"},
        {"icon": "bluetoothIdle"},
        {"icon": "bluetoothConnected"},
        {"icon": "bluetoothOff"},
        {"icon": "bluetoothOn"},
        {"icon": "bluetoothReconnect"},
        {"icon": "bluetoothOpen"},
    ],
    "workspaces": [{"workspace": n} for n in range(1, 12)]
    + [{"tablet": True}, {"tablet": False}],
    "keyboard": [
        {"state": "off"},
        {"state": "on"},
        {"state": "tablet-on"},
        {"state": "tablet-off"},
        {"state": "hover"},
    ],
    "lockSession": [{"state": "resting"}, {"state": "hover"}, {"state": "pressed"}],
    "power": [
        {"state": "resting"},
        {"state": "hover"},
        {"icon": "sleepBlocked"},
        {"icon": "sleepAllowed"},
        {"state": "menu-open"},
        {"state": "menu-hover", "action": "hibernate"},
        {"state": "menu-hover", "action": "restart"},
        {"state": "menu-hover", "action": "shutdown"},
    ],
}
for applet, entries in applet_values.items():
    for index, values in enumerate(entries):
        label = values.get("icon") or values.get("mode") or values.get("state") or values.get("workspace")
        suffix = f"{label}-{index}" if label is not None else f"variant-{index}"
        merged = {"position": "bottom-middle", "applets": [applet]}
        merged.update(values)
        add(
            f"applet-{applet}-{suffix}",
            f"{applet} applet {suffix}",
            "dock-pill",
            "dock",
            480,
            480 if values.get("panel_open") else 140,
            tier="cairo-draw",
            values=merged,
        )

# Overflow clock modes and transient readouts.
for mode, layout in [
    ("analogue", "stacked"),
    ("clean", "stacked"),
    ("digital", "stacked"),
    ("digital", "one-line"),
]:
    add(
        f"dock-clock-{mode}-{layout}",
        f"Overflow clock {mode} {layout}",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": APPLETS, "clock": {"mode": mode, "digitalLayout": layout}},
    )
for readout in ["cpu", "ram", "temp", "battery", "volume", "brightness", "uptime"]:
    add(
        f"dock-clock-transient-{readout}",
        f"Overflow clock transient {readout} readout",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": APPLETS, "clock": {"transient": readout}},
    )
for mode in ["auto", "show", "hide"]:
    add(
        f"dock-clock-overflow-{mode}",
        f"Overflow clock under overflow mode {mode}",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": APPLETS, "overflowMode": mode, "clock": {"mode": "digital"}},
    )
for phase in [0, 1000, 2000]:
    add(
        f"dock-clock-reappear-t{phase}ms",
        f"Overflow clock reappear at {phase} ms",
        "dock-pill",
        "dock",
        480,
        140,
        tier="cairo-draw",
        values={"position": "bottom-middle", "applets": APPLETS, "clock": {"mode": "digital"}},
        animation=(phase // 16, phase),
    )

# Dock menus, scrim, corner handle.
# Wifi, bluetooth and screengrab capture rows render the real menu components
# in the shared 560x296 menu shell; the capture overlay renders its own 142x40
# panel. Rows needing pointer or animation state carry a non-captured disposition.
dock_menus = {
    "wifi": [
        "open",
        "scanning",
        "empty",
        "row-hover",
        "password-entry",
        "connected",
        "reconnect",
        "forget-confirm",
    ],
    "bluetooth": ["open", "scanning", "connected", "row-hover", "off", "reconnect"],
    "screengrab-capture": ["open"],
    "screengrab-settings": ["open", "row-hover", "toggle-on", "toggle-off"],
}
for menu, states in dock_menus.items():
    for state in states:
        add(
            f"dock-menu-{menu}-{state}",
            f"Dock {menu} menu {state}",
            "dock-menu",
            "dock",
            380,
            420,
            values={"menu": menu, "state": state, "position": "bottom-middle"},
            hover="row-0" if "hover" in state else None,
            transition="menu-fade" if state == "open" else None,
        )
add_animation_series(
    "dock-menu-fade",
    "Dock menu fade",
    "dock-menu",
    "dock",
    380,
    420,
    [(0, 0), (5, 90), (11, 180)],
    values={"menu": "wifi", "state": "open"},
)
for state in ["open", "closing-t90ms"]:
    add(
        f"dock-menu-scrim-{state}",
        f"Dock menu scrim {state}",
        "dock-menu-scrim",
        "dock",
        1440,
        900,
        values={"state": state, "menu": "wifi"},
    )
for state in ["idle", "pressed"]:
    add(
        f"dock-corner-{state}",
        f"Dock corner cancel {state}",
        "dock-corner",
        "dock",
        64,
        64,
        values={"state": state},
    )

# Launcher states.
launcher_states = [
    ("empty", {"mode": "search", "query": ""}, {}),
    ("querying", {"mode": "search", "query": "fire"}, {}),
    ("results-apps", {"mode": "search", "query": "term", "results": "apps"}, {}),
    ("results-files", {"mode": "search", "query": "notes", "results": "files"}, {}),
    ("results-empty", {"mode": "search", "query": "zzzzzz"}, {}),
    ("history", {"mode": "history"}, {}),
    ("calculator", {"mode": "calculator", "query": "12*(3+4)"}, {}),
    ("units", {"mode": "units", "query": "10 km in mi"}, {}),
    ("time-parsing", {"mode": "time", "query": "3pm"}, {}),
    ("bang-search", {"mode": "search", "query": "!w tinshell"}, {}),
    ("bang-preview", {"mode": "search", "query": "!w tinshell", "preview": True}, {}),
    ("url", {"mode": "search", "query": "https://example.invalid/"}, {}),
    ("emoji-grid", {"mode": "emoji", "query": ""}, {}),
    ("emoji-recents", {"mode": "emoji", "recents": ["cat", "rocket"]}, {}),
    ("preview-open", {"mode": "search", "query": "tinshell", "preview": True}, {}),
    ("preview-image", {"mode": "search", "query": "fixture-image", "preview": "image"}, {}),
    ("keyboard-navigation", {"mode": "search", "query": "term", "selected": 2}, {}),
    ("row-hover", {"mode": "search", "query": "term"}, {"hover": "row-1"}),
    ("scroll-results", {"mode": "search", "query": "term"}, {"scroll": (0, 240)}),
    ("scroll-history", {"mode": "history"}, {"scroll": (0, 180)}),
]
for name, values, extra in launcher_states:
    add(
        f"launcher-{name}",
        f"Launcher {name}",
        "launcher",
        "launcher",
        620,
        420,
        values=values,
        **extra,
    )
for name, values, extra in launcher_states:
    if name in {"history", "calculator", "emoji-grid", "results-empty"}:
        add(
            f"launcher-{name}-long-content",
            f"Launcher {name} with long fixture content",
            "launcher",
            "launcher",
            620,
            420,
            values={**values, "content": "long"},
            **extra,
        )

# Notifications.
for intent in ["low", "normal", "critical"]:
    add(
        f"notifications-popup-{intent}",
        f"Notification popup {intent}",
        "notifications-popup",
        "notifications",
        380,
        110,
        notification=intent,
        values={"intent": intent},
    )
add(
    "notifications-popup-actions-hover",
    "Notification popup action row hovered",
    "notifications-popup",
    "notifications",
    380,
    140,
    notification="normal",
    hover="action-0",
    values={"intent": "normal"},
)
for kind in ["normal", "critical"]:
    add(
        f"notifications-popup-image-{kind}",
        f"Notification popup {kind} with image",
        "notifications-popup",
        "notifications",
        380,
        190,
        notification=kind,
        values={"intent": kind, "image": True},
    )
add(
    "notifications-popup-stacked-two",
    "Two notification popups stacked",
    "notifications-popup",
    "notifications",
    380,
    220,
    notification="normal",
    values={"stack": ["normal", "low"]},
)
for phase in [0, 80, 160, 240]:
    add(
        f"notifications-popup-entrance-t{phase}ms",
        f"Notification popup entrance at {phase} ms",
        "notifications-popup",
        "notifications",
        380,
        110,
        notification="normal",
        animation=(phase // 16, phase),
        transition="popup-in",
    )
for phase in [0, 80, 160]:
    add(
        f"notifications-popup-exit-t{phase}ms",
        f"Notification popup exit at {phase} ms",
        "notifications-popup",
        "notifications",
        380,
        110,
        notification="normal",
        animation=(phase // 16, phase),
        transition="popup-out",
    )

centre_states = [
    ("empty", {}, {}),
    ("populated", {"entries": ["normal", "low", "critical"]}, {}),
    ("scrolled", {"entries": ["normal", "low", "critical"]}, {"scroll": (0, 160)}),
    ("row-hover", {"entries": ["normal", "low", "critical"]}, {"hover": "row-1"}),
    ("row-selected", {"entries": ["normal", "low", "critical"]}, {"selection": {"row": 1}}),
    ("action-row", {"entries": ["normal"]}, {}),
    ("dnd-on", {"entries": ["normal"], "dnd": True}, {}),
    ("dnd-off", {"entries": ["normal"], "dnd": False}, {}),
    ("clear-confirm", {"entries": ["normal", "low"], "confirm": "clear-all"}, {}),
    ("persisted-restored", {"entries": ["normal", "critical"], "restored": True}, {}),
    ("image-card", {"entries": ["normal"], "image": True}, {}),
    ("grouped-app", {"entries": ["normal", "normal"], "grouped": True}, {}),
]
for name, values, extra in centre_states:
    add(
        f"notifications-centre-{name}",
        f"Notification centre {name}",
        "notifications-centre",
        "notifications",
        500,
        600,
        values=values,
        **extra,
    )
add(
    "notifications-centre-open-f150ms",
    "Notification centre opening at 150 ms",
    "notifications-centre",
    "notifications",
    500,
    600,
    values={"entries": ["normal", "low"]},
    animation=(9, 150),
    transition="centre-open",
)

# Clipboard.
clipboard_states = [
    ("empty", {}, {}),
    ("history", {"entries": ["text-short", "text-long", "image"]}, {}),
    ("pinned", {"entries": ["text-short", "text-long", "image"], "pinned": ["text-long"]}, {}),
    ("image-entry", {"entries": ["image"]}, {}),
    ("search-query", {"query": "fixture"}, {}),
    ("search-empty", {"query": "no-match"}, {}),
    ("preview-open", {"entries": ["text-long"], "preview": "text-long"}, {}),
    ("preview-image", {"entries": ["image"], "preview": "image"}, {}),
    ("row-hover", {"entries": ["text-short", "text-long"]}, {"hover": "row-0"}),
    ("row-selected", {"entries": ["text-short", "text-long"]}, {"selection": {"row": 1}}),
    ("persist-images-on", {"entries": ["image"], "persistImages": True}, {}),
    ("persist-images-off", {"entries": ["image"], "persistImages": False}, {}),
    ("delete-confirm", {"entries": ["text-long"], "confirm": "delete"}, {}),
    ("scrolled", {"entries": ["text-short", "text-long", "image"]}, {"scroll": (0, 120)}),
]
for name, values, extra in clipboard_states:
    add(
        f"clipboard-{name}",
        f"Clipboard picker {name}",
        "clipboard-picker",
        "clipboard",
        800,
        600,
        values=values,
        clipboard=values.get("preview"),
        **extra,
    )
add_animation_series(
    "clipboard-open",
    "Clipboard picker opening",
    "clipboard-picker",
    "clipboard",
    800,
    600,
    [(0, 0), (9, 150), (18, 300)],
    values={"entries": ["text-short", "text-long"]},
)

# Keyboard.
for layout in ["standard", "thumbs"]:
    for modifier in ["none", "shift", "caps", "ctrl", "alt", "meta"]:
        add(
            f"keyboard-{layout}-{modifier}",
            f"On-screen keyboard {layout} with {modifier}",
            "keyboard-main",
            "keyboard",
            1440,
            320,
            values={"layout": layout, "modifier": modifier},
        )
for state, extra in [
    ("hover", {"hover": "key-a"}),
    ("pressed", {"selection": {"key": "a"}}),
    ("repeat", {"values": {"layout": "standard", "repeat": True}}),
    ("touch", {"values": {"layout": "standard", "touch": True}}),
]:
    add(
        f"keyboard-{state}",
        f"On-screen keyboard {state}",
        "keyboard-main",
        "keyboard",
        1440,
        320,
        values=extra.get("values", {"layout": "standard"}),
        hover=extra.get("hover"),
        selection=extra.get("selection"),
    )
add_animation_series(
    "keyboard-show",
    "On-screen keyboard show",
    "keyboard-main",
    "keyboard",
    1440,
    320,
    [(0, 0), (4, 75), (9, 150), (14, 225), (18, 300)],
    values={"layout": "standard"},
)
add_animation_series(
    "keyboard-hide",
    "On-screen keyboard hide",
    "keyboard-main",
    "keyboard",
    1440,
    320,
    [(0, 0), (4, 75), (9, 150)],
    values={"layout": "standard"},
)

# Promptd dialogs.
promptd_kinds = ["askpass", "approve", "input", "confirm", "choice", "form"]
for kind in promptd_kinds:
    add(
        f"promptd-{kind}-default",
        f"Promptd {kind} dialog default",
        "promptd",
        "promptd",
        460,
        260,
        values={"kind": kind, "state": "default"},
    )
    add(
        f"promptd-{kind}-typed",
        f"Promptd {kind} dialog typed input",
        "promptd",
        "promptd",
        460,
        260,
        values={"kind": kind, "state": "typed", "input": "fixture value"},
        focus="input",
    )
    add(
        f"promptd-{kind}-button-hover",
        f"Promptd {kind} dialog button hovered",
        "promptd",
        "promptd",
        460,
        260,
        values={"kind": kind, "state": "default"},
        hover="primary-button",
    )
    add(
        f"promptd-{kind}-focus-input",
        f"Promptd {kind} dialog input focused",
        "promptd",
        "promptd",
        460,
        260,
        values={"kind": kind, "state": "default"},
        focus="input",
    )
for name, values in [
    ("wrong-password", {"kind": "askpass", "state": "wrong-password", "error": "Wrong password"}),
    ("attempts-remaining", {"kind": "askpass", "state": "wrong-password", "attempts": 2}),
    ("locked-out", {"kind": "askpass", "state": "locked-out"}),
    ("timeout-warning", {"kind": "input", "state": "timeout-warning"}),
    ("long-body-scroll", {"kind": "approve", "state": "scroll", "scroll": True}),
    ("button-disabled", {"kind": "confirm", "state": "disabled"}),
    ("choice-empty", {"kind": "choice", "state": "empty"}),
    ("form-validation-error", {"kind": "form", "state": "validation-error"}),
]:
    extra = {"scroll": (0, 120)} if values.get("scroll") else {}
    add(
        f"promptd-{name}",
        f"Promptd {name}",
        "promptd",
        "promptd",
        460,
        300,
        values=values,
        **extra,
    )
add(
    "promptd-approve-cached",
    "Promptd approve dialog with cached sudo credentials",
    "promptd",
    "promptd",
    460,
    260,
    values={"kind": "approve", "state": "cached"},
)

# Polkit agent prompts (rendered through promptd).
for name, values in [
    ("approval-pending", {"state": "pending"}),
    ("password-masked", {"state": "typed"}),
    ("approval-error", {"state": "error"}),
    ("approval-timeout", {"state": "timeout"}),
    ("approval-cancelled", {"state": "cancelled"}),
]:
    add(
        f"polkit-{name}",
        f"Polkit agent {name}",
        "polkit",
        "polkit",
        460,
        260,
        values=values,
    )

# Portal chooser.
for name, values, extra in [
    ("loading", {"state": "loading"}, {}),
    ("listing", {"state": "listing"}, {}),
    ("empty", {"state": "empty"}, {}),
    ("selected", {"state": "listing"}, {"selection": {"row": 1}}),
    ("row-hover", {"state": "listing"}, {"hover": "row-0"}),
    ("accept-enabled", {"state": "listing", "filter": "*.png"}, {}),
    ("accept-disabled", {"state": "listing", "filter": "*.png", "selected": None}, {}),
    ("cancel-hover", {"state": "listing"}, {"hover": "cancel"}),
    ("path-edit", {"state": "listing", "edit": True}, {"focus": "path"}),
    ("error", {"state": "error"}, {}),
    ("scrolled", {"state": "listing"}, {"scroll": (0, 200)}),
]:
    add(
        f"portal-{name}",
        f"Portal chooser {name}",
        "portal",
        "portal",
        630,
        420,
        values=values,
        **extra,
    )
add(
    "portal-save",
    "Portal chooser save dialog with a suggested name",
    "portal",
    "portal",
    630,
    420,
    values={"state": "save", "filter": "*.txt"},
    focus="name",
)

# Notes, files, annotate, media.
for name, values, extra in [
    ("empty", {"state": "empty"}, {}),
    ("editing", {"state": "editing", "text": "fixture note"}, {"focus": "editor"}),
    ("markdown-preview", {"state": "markdown-preview"}, {}),
    ("session-list", {"state": "session-list"}, {}),
    ("history", {"state": "history"}, {}),
    ("hover-row", {"state": "session-list"}, {"hover": "row-0"}),
    ("window-small", {"state": "editing", "size": "250x250"}, {}),
    ("window-large", {"state": "editing", "size": "520x420"}, {}),
    ("scroll", {"state": "editing", "text": "long"}, {"scroll": (0, 240)}),
]:
    add(
        f"notes-{name}",
        f"Notes window {name}",
        "notes-window",
        "notes",
        520 if name == "window-large" else 250,
        420 if name == "window-large" else 250,
        values=values,
        **extra,
    )

for name, values, extra in [
    ("listing", {"state": "listing"}, {}),
    ("empty", {"state": "empty"}, {}),
    ("loading", {"state": "loading"}, {}),
    ("row-selected", {"state": "listing"}, {"selection": {"row": 1}}),
    ("row-hover", {"state": "listing"}, {"hover": "row-0"}),
    ("preview-side", {"state": "listing", "preview": "side"}, {}),
    ("preview-full", {"state": "listing", "preview": "full"}, {}),
    ("hidden-shown", {"state": "listing", "hidden": True}, {}),
    ("path-edit", {"state": "listing", "edit": True}, {"focus": "path"}),
    ("error", {"state": "error"}, {}),
    ("scrolled", {"state": "listing"}, {"scroll": (0, 220)}),
]:
    add(
        f"files-{name}",
        f"Files window {name}",
        "files-window",
        "files",
        620,
        390,
        values=values,
        content={"fixture": "files-listing"},
        **extra,
    )

for tool in ["freehand", "highlight", "arrow", "rect", "ellipse", "text"]:
    add(
        f"annotate-tool-{tool}",
        f"Annotate editor with {tool} tool selected",
        "annotate-window",
        "annotate",
        630,
        450,
        values={"tool": tool, "state": "editing"},
        content={"fixture": "annotate-strokes"},
    )
for name, values, extra in [
    ("empty", {"state": "empty"}, {}),
    ("colour-picker", {"state": "colour-picker"}, {}),
    ("line-width", {"state": "line-width"}, {}),
    ("undo-disabled", {"state": "empty", "undo": False}, {}),
    ("redo-enabled", {"state": "editing", "redo": True}, {}),
    ("clear-confirm", {"state": "clear-confirm"}, {}),
    ("saved", {"state": "saved"}, {}),
    ("row-hover", {"state": "editing"}, {"hover": "save"}),
]:
    add(
        f"annotate-{name}",
        f"Annotate editor {name}",
        "annotate-window",
        "annotate",
        630,
        450,
        values=values,
        content={"fixture": "annotate-strokes"},
        **extra,
    )

for name, values, extra in [
    ("image", {"state": "image"}, {}),
    ("video-playing", {"state": "playing"}, {}),
    ("video-paused", {"state": "paused"}, {}),
    ("controls-hover", {"state": "playing"}, {"hover": "controls"}),
    ("zoom-in", {"state": "image", "zoom": 2.0}, {}),
    ("zoom-out", {"state": "image", "zoom": 0.5}, {}),
    ("rotated-90", {"state": "image", "rotation": 90}, {}),
    ("fullscreen", {"state": "playing", "fullscreen": True}, {}),
    ("loading", {"state": "loading"}, {}),
    ("error", {"state": "error"}, {}),
    ("audio", {"state": "audio"}, {}),
]:
    add(
        f"media-{name}",
        f"Media window {name}",
        "media-window",
        "media",
        670,
        380,
        values=values,
        content={"fixture": "media-sample"},
        **extra,
    )

# Greeter login, lock, preview and strip.
greeter_states = [
    ("login-empty", "greeter-login", 1440, 900, {"mode": "login", "state": "empty"}, {}),
    ("login-typing", "greeter-login", 1440, 900, {"mode": "login", "state": "typing"}, {"focus": "username"}),
    ("login-error", "greeter-login", 1440, 900, {"mode": "login", "state": "error", "error": "Authentication failed"}, {}),
    ("login-sessions-open", "greeter-login", 1440, 900, {"mode": "login", "state": "sessions-open"}, {}),
    ("login-power-hover", "greeter-login", 1440, 900, {"mode": "login", "state": "power-hover"}, {"hover": "power"}),
    ("lock-prompt", "greeter-lock", 1440, 900, {"mode": "lock", "state": "prompt"}, {}),
    ("lock-typing", "greeter-lock", 1440, 900, {"mode": "lock", "state": "typing"}, {"focus": "password"}),
    ("lock-error", "greeter-lock", 1440, 900, {"mode": "lock", "state": "error", "error": "Wrong password"}, {}),
    ("lock-unlocking", "greeter-lock", 1440, 900, {"mode": "lock", "state": "unlocking"}, {"animation": (9, 150)}),
    ("preview-login", "greeter-login", 620, 420, {"mode": "preview", "state": "login"}, {}),
    ("preview-lock", "greeter-lock", 620, 420, {"mode": "preview", "state": "lock"}, {}),
    ("strip-default", "greeter-strip", 480, 140, {"state": "default", "applets": APPLETS}, {}),
    ("strip-values", "greeter-strip", 480, 140, {"state": "values", "applets": APPLETS, "values": {"volume": 40, "battery": 70, "wifi": "wifiConnectedStrong"}}, {}),
    ("login-error-shake-f75ms", "greeter-login", 1440, 900, {"mode": "login", "state": "error"}, {"animation": (4, 75)}),
]
for name, surface, width, height, values, extra in greeter_states:
    add(
        f"greeter-{name}",
        f"Greeter {name}",
        surface,
        "greeter",
        width,
        height,
        values=values,
        **extra,
    )

# Explicit sampled transitions.
panel_values = {"position": "bottom-middle", "applets": ["volume"], "panel": "volume"}
transitions = [
    ("dock-panel-open", "dock-pill", "dock", 480, 480, [(0, 0), (4, 75), (9, 150), (14, 225), (18, 300)], {**panel_values, "panel_phase": "opening"}),
    ("dock-panel-close", "dock-pill", "dock", 480, 480, [(0, 0), (9, 150), (18, 300)], {**panel_values, "panel_phase": "closing"}),
    ("dock-hover-fade", "dock-pill", "dock", 480, 140, [(0, 0), (5, 90), (11, 180)], None),
    ("dock-overflow-reveal", "dock-pill", "dock", 480, 140, [(0, 0), (6, 100), (12, 200), (18, 300)], {"position": "bottom-middle", "overflowMode": "auto", "applets": APPLETS}),
    ("launcher-open", "launcher", "launcher", 620, 420, [(0, 0), (9, 150), (18, 300)], None),
    ("launcher-close", "launcher", "launcher", 620, 420, [(0, 0), (9, 150), (18, 300)], None),
    ("notification-popup-in", "notifications-popup", "notifications", 380, 110, [(0, 0), (5, 80), (10, 160), (15, 240)], None),
    ("notification-popup-out", "notifications-popup", "notifications", 380, 110, [(0, 0), (5, 80), (10, 160)], None),
    ("notifications-centre-open", "notifications-centre", "notifications", 500, 600, [(0, 0), (9, 150), (18, 300)], None),
    ("promptd-close", "promptd", "promptd", 460, 260, [(0, 0), (5, 90), (11, 180)], None),
]
for name, surface, app, width, height, points, values in transitions:
    add_animation_series(name, f"Transition {name}", surface, app, width, height, points, values=values)

manifest = {
    "schema_version": 1,
    "description": "Pinned state matrix for the tinshell v2 pixel comparison harness.",
    "defaults": {
        "theme": {
            "palette_revision": "2575377",
            "theme_css": "v1:common/shell/theme.css",
            "theme_css_sha256": "6b0820bac966359a321e5d8b820dd678f07639cdb1a89bdf66d2800fdb215d96",
            "tokens_module": "v1:common/css/tokens.ts",
            "tokens_module_sha256": "9f741bdbcc74c124b18ec3ed3acbbf708058630f814e3908252f386415127a99",
        },
        "config": {
            "dir": "harness/fixtures/config",
            "state_dir": "harness/fixtures/state",
            "template": "{dir}/{app}.json",
            "state_file": "{state_dir}/{app}.json",
        },
        "fonts": {
            "family": "JetBrainsMono Nerd Font",
            "fallback": ["JetBrainsMono Nerd Font", "monospace"],
            "regular_file": "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf",
            "regular_sha256": "1c680e8cde9fcf8b88a5605ce8d1fb94dd3fb15841f7ca7bf4c55664855e5611",
            "bold_file": "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Bold.ttf",
            "bold_sha256": "e490660ad75e0b152c93b1604c2ea1a4ea675f1b8a3fe0d005b1998568f99f1f",
            "fontconfig_file": "harness/fixtures/fonts/fonts.conf",
            "hinting": True,
            "hintstyle": "hintslight",
            "autohint": False,
            "antialias": True,
            "lcdfilter": "lcddefault",
            "embeddedbitmap": True,
            "rgba": "none",
        },
        "display": {
            "scale_factor": 2,
            "output_width_px": 2880,
            "output_height_px": 1800,
            "logical_width": 1440,
            "logical_height": 900,
            "transform": 0,
            "colour_space": "srgb",
        },
        "cursor": {"x": 0, "y": 0, "visible": False},
        "clock": {
            "fixed_iso": "2026-01-01T12:00:00Z",
            "timezone": "UTC",
            "monotonic_ms": 0,
        },
        "animation": {"frame": 0, "phase_ms": 0},
        "environment": {
            "tz": "UTC",
            "lang": "C.UTF-8",
            "locale": "C.UTF-8",
            "gtk_theme": "adw-gtk3-dark",
            "gtk_settings_fixture": "harness/fixtures/gtk-4.0/settings.ini",
            "gsettings_backend": "memory",
            "gsk_renderer": "gl",
            "wayland_backend": "wayland",
            "session_bus": "isolated",
        },
        "compositor": {
            "blur": {"enabled": True, "size": 4, "passes": 2, "popups": True},
            "background_colour": "#111111",
            "rounding": 14,
            "border_size": 1,
            "animations": False,
            "wallpaper": "harness/fixtures/wallpaper/gradient.ppm",
        },
        "fixtures": {
            "notifications": "harness/fixtures/notifications/samples.json",
            "clipboard": "harness/fixtures/clipboard/samples.json",
        },
        "gsk_renderer_comparison": {
            "production_renderer": "GSK_RENDERER=gl (Gsk.GLRenderer)",
            "offscreen_baseline": "Gsk.CairoRenderer",
            "script": "harness/capture/compare-gsk.sh",
            "status": "measured-divergent",
            "differing_pixels": 16411,
            "total_pixels": 52800,
            "max_channel_delta": 82,
        },
        "state": {
            "values": {},
            "content": {"fixture": "none"},
            "hover": None,
            "focus": None,
            "cursor": {"x": 0, "y": 0, "visible": False},
            "selection": None,
            "scroll": {"x": 0, "y": 0},
            "animation": {"frame": 0, "phase_ms": 0},
            "data": {"notification": None, "clipboard": None},
            "transition": None,
        },
    },
    "scenarios": scenarios,
}

out = ROOT / "harness" / "manifest" / "scenarios.json"
out.write_text(json.dumps(manifest, indent=2) + "\n")
print(f"wrote {out} with {len(scenarios)} scenarios")
