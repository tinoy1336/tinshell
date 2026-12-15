#!/usr/bin/env python3
"""Create a synthetic altered image and a cropped image for the smoke test."""

from __future__ import annotations

import sys
from pathlib import Path

from PIL import Image

MARKER = (255, 0, 255, 255)


def main() -> None:
    if len(sys.argv) != 4:
        raise SystemExit("usage: make-synthetic.py <src.png> <mutated.png> <cropped.png>")
    source = Path(sys.argv[1])
    mutated = Path(sys.argv[2])
    cropped = Path(sys.argv[3])

    image = Image.open(source).convert("RGBA")
    pixels = image.load()
    points = [(10, 20), (11, 20), (30, 40)]
    changed = 0
    for x, y in points:
        if pixels[x, y] != MARKER:
            pixels[x, y] = MARKER
            changed += 1
    image.save(mutated)

    width, height = image.size
    crop = image.crop((0, 0, max(1, width - 1), max(1, height - 1)))
    crop.save(cropped)
    print(f"mutated={changed} crop={crop.size[0]}x{crop.size[1]}")


if __name__ == "__main__":
    main()
