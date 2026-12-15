#!/usr/bin/env python3
"""Generate deterministic fixture images for the pixel harness.

Requires python3 with Pillow for the PNG fixtures. The generated files are
committed; run this script only when the fixture definition changes.
"""

from pathlib import Path

from PIL import Image


def gradient_ppm(path: Path, width: int = 64, height: int = 40) -> None:
    rows = []
    for y in range(height):
        row = []
        for x in range(width):
            r = 40 + (x * 60) // max(width - 1, 1)
            g = 48 + (y * 70) // max(height - 1, 1)
            b = 64 + ((x + y) * 50) // max(width + height - 2, 1)
            row.append(f"{r} {g} {b}")
        rows.append(" ".join(row))
    path.write_text(f"P3\n{width} {height}\n255\n" + "\n".join(rows) + "\n")


def clipboard_image(path: Path, width: int = 48, height: int = 32) -> None:
    image = Image.new("RGBA", (width, height))
    for y in range(height):
        for x in range(width):
            image.putpixel((x, y), ((x * 5) % 256, (y * 8) % 256, 180, 255))
    image.save(path)


def main() -> None:
    root = Path(__file__).resolve().parent
    gradient_ppm(root / "wallpaper" / "gradient.ppm")
    clipboard_image(root / "clipboard" / "fixture-image.png")


if __name__ == "__main__":
    main()
