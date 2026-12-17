#!/usr/bin/env python3
"""Generate deterministic fixture images for the pixel harness.

Requires python3 with Pillow for the image fixtures. The generated files are
committed; run this script only when the fixture definition changes.
"""

import wave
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


def pattern_image(path: Path, width: int, height: int) -> None:
    image = Image.new("RGB", (width, height))
    for y in range(height):
        for x in range(width):
            r = 32 + (x * 160) // max(width - 1, 1)
            g = 40 + (y * 150) // max(height - 1, 1)
            b = 96 + ((x ^ y) * 120) // 256
            if (x // 16 + y // 16) % 2 == 0:
                r = min(255, r + 18)
            image.putpixel((x, y), (r, g, b))
    image.save(path)


def animated_gif(path: Path, width: int = 48, height: int = 24) -> None:
    frames = []
    for frame in range(4):
        image = Image.new("P", (width, height))
        palette = []
        for i in range(256):
            r = (i * 7 + frame * 40) % 256
            g = (i * 5) % 256
            b = (i * 3 + frame * 60) % 256
            palette.extend((r, g, b))
        image.putpalette(palette)
        for y in range(height):
            for x in range(width):
                image.putpixel((x, y), ((x * 4 + y * 6 + frame * 32) % 256))
        frames.append(image)
    frames[0].save(path, save_all=True, append_images=frames[1:], duration=100, loop=0)


def silent_wav(path: Path, seconds: int = 2, rate: int = 8000) -> None:
    with wave.open(str(path), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(1)
        out.setframerate(rate)
        out.writeframes(bytes([128]) * (seconds * rate))


def files_listing(root: Path) -> None:
    out = root / "files" / "listing"
    files = {
        "alpha.txt": "alpha fixture\n",
        "empty.txt": "",
        "gamma.log": "gamma fixture line\n",
        "notes.md": "# fixture\nbody text\n",
        "subdir/inner.txt": "inner file\n",
        ".hidden.txt": "hidden fixture\n",
    }
    for index in range(1, 13):
        files[f"entry-{index:02d}.txt"] = f"entry {index:02d} fixture\n"
    for name, text in files.items():
        path = out / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    pattern_image(out / "beta-image.png", 64, 40)
    (root / "files" / "empty").mkdir(parents=True, exist_ok=True)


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
    large = root / "portal" / "listing-large"
    for index in range(1, 25):
        path = large / f"large-{index:02d}.txt"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"large fixture {index:02d}\n")
    (large / "zeta-folder").mkdir(parents=True, exist_ok=True)
    (large / "zeta-folder" / "inner.txt").write_text("inner\n")


def main() -> None:
    root = Path(__file__).resolve().parent
    gradient_ppm(root / "wallpaper" / "gradient.ppm")
    clipboard_image(root / "clipboard" / "fixture-image.png")
    desktop_entries(root)
    portal_listing(root)
    files_listing(root)
    (root / "annotate").mkdir(parents=True, exist_ok=True)
    pattern_image(root / "annotate" / "sample.png", 160, 100)
    (root / "media").mkdir(parents=True, exist_ok=True)
    pattern_image(root / "media" / "still.png", 320, 200)
    animated_gif(root / "media" / "animated.gif")
    silent_wav(root / "media" / "audio.wav")


if __name__ == "__main__":
    main()
