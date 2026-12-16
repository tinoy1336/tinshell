#!/usr/bin/env python3
"""Validate the palette pin document shape. Exit 2 on an unusable pin."""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: palette_pin_check.py <pin.json>", file=sys.stderr)
        return 2
    path = Path(argv[1])
    try:
        pin = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        print(f"pin {path} could not be read: {error}", file=sys.stderr)
        return 2
    renderer = pin.get("renderer") if isinstance(pin, dict) else None
    palette = pin.get("palette") if isinstance(pin, dict) else None
    shaped = (
        isinstance(renderer, dict)
        and isinstance(renderer.get("package"), str)
        and renderer["package"] != ""
        and isinstance(renderer.get("version"), str)
        and renderer["version"] != ""
        and isinstance(palette, dict)
        and isinstance(palette.get("revision"), str)
        and palette["revision"] != ""
        and isinstance(palette.get("sha256"), str)
        and re.fullmatch(r"[0-9a-f]{64}", palette["sha256"]) is not None
    )
    if not shaped:
        print(f"pin {path} names no renderer version, palette revision and digest", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
