#!/usr/bin/env python3
"""Generate deterministic fixture images for the pixel harness.

Requires python3 with Pillow for the PNG fixtures. The generated files are
committed; run this script only when the fixture definition changes.
"""

from pathlib import Path

from PIL import Image

DESKTOP_ENTRIES = {
    "harness-fixture-terminal.desktop": """[Desktop Entry]
Type=Application
Name=Harness Terminal
GenericName=Terminal
Comment=Fixture terminal application
Exec=/usr/bin/true
Icon=utilities-terminal
Terminal=true
Categories=System;TerminalEmulator;
Keywords=term;shell;console;
""",
    "harness-fixture-notes.desktop": """[Desktop Entry]
Type=Application
Name=Harness Notes
GenericName=Text Editor
Comment=Fixture notes application
Exec=/usr/bin/true
Icon=accessories-text-editor
Categories=Utility;TextEditor;
Keywords=notes;editor;notepad;
""",
}

PORTAL_LISTING = {
    "a-first.txt": "fixture text\n",
    "b-second.png": "data",
    "subdir/inner.txt": "x",
    ".hidden.txt": "hidden",
}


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


def desktop_entries(root: Path) -> None:
    out = root / "applications"
    out.mkdir(parents=True, exist_ok=True)
    for name, text in DESKTOP_ENTRIES.items():
        (out / name).write_text(text)


def portal_listing(root: Path) -> None:
    out = root / "portal" / "listing"
    for name, text in PORTAL_LISTING.items():
        path = out / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)


def main() -> None:
    root = Path(__file__).resolve().parent
    gradient_ppm(root / "wallpaper" / "gradient.ppm")
    clipboard_image(root / "clipboard" / "fixture-image.png")
    desktop_entries(root)
    portal_listing(root)


if __name__ == "__main__":
    main()
