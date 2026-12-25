#!/usr/bin/env python3
"""Content-based build stamp for workspace binaries."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import pwd
import sys
import tempfile
from pathlib import Path

STAMP_VERSION = 1
EXCLUDED_DIRS = {".git", "target", "node_modules", "__pycache__"}
USER_CARGO_CONFIG_KEY = "user-cargo-config.toml"


def input_files(root: Path) -> list[str]:
    files: list[str] = []
    for name in ("Cargo.toml", "Cargo.lock"):
        path = root / name
        if path.is_file():
            files.append(name)
    crates = root / "crates"
    if crates.is_dir():
        for dirpath, dirnames, filenames in os.walk(crates):
            dirnames[:] = sorted(d for d in dirnames if d not in EXCLUDED_DIRS)
            for filename in sorted(filenames):
                path = Path(dirpath) / filename
                if path.is_file():
                    files.append(str(path.relative_to(root)))
    return sorted(set(files))


def user_cargo_config_path() -> Path | None:
    cargo_home = os.environ.get("CARGO_HOME")
    if cargo_home:
        base = Path(cargo_home)
    else:
        user = os.environ.get("SUDO_USER")
        home: Path | None = None
        if user:
            try:
                home = Path(pwd.getpwnam(user).pw_dir)
            except KeyError:
                home = None
        if home is None:
            try:
                home = Path(pwd.getpwuid(os.getuid()).pw_dir)
            except KeyError:
                home = Path(os.environ.get("HOME", ""))
        base = home / ".cargo"
    candidate = base / "config.toml"
    return candidate if candidate.is_file() else None


def stamp_inputs(root: Path) -> list[tuple[str, Path]]:
    inputs = [(rel, root / rel) for rel in input_files(root)]
    project_config = root / ".cargo" / "config.toml"
    if project_config.is_file():
        inputs.append((".cargo/config.toml", project_config))
    user_config = user_cargo_config_path()
    if user_config is not None:
        inputs.append((USER_CARGO_CONFIG_KEY, user_config))
    return sorted(inputs, key=lambda item: item[0])


def file_digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def build_stamp(root: Path) -> dict:
    entries = {rel: file_digest(path) for rel, path in stamp_inputs(root)}
    combined = hashlib.sha256()
    for rel in sorted(entries):
        combined.update(rel.encode("utf-8"))
        combined.update(b"\0")
        combined.update(entries[rel].encode("ascii"))
        combined.update(b"\n")
    return {"version": STAMP_VERSION, "fingerprint": combined.hexdigest(), "files": entries}


def default_stamp_path() -> Path:
    override = os.environ.get("TINSHELL_BUILD_STAMP")
    if override:
        return Path(override)
    cache = os.environ.get("XDG_CACHE_HOME")
    if cache:
        return Path(cache) / "tinshell-v2" / "build-stamp.json"
    return Path(os.environ.get("HOME", "")) / ".cache" / "tinshell-v2" / "build-stamp.json"


def write_stamp(stamp_path: Path, stamp: dict) -> None:
    stamp_path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{stamp_path.name}.", dir=stamp_path.parent)
    tmp = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            json.dump(stamp, handle, indent=2, sort_keys=True)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp, stamp_path)
    finally:
        if tmp.exists():
            tmp.unlink()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Write or check the workspace build stamp.")
    parser.add_argument("action", choices=("write", "check", "show"))
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--stamp", type=Path, default=None)
    parser.add_argument("--quiet", action="store_true")
    args = parser.parse_args(argv)

    root = args.root.resolve()
    stamp_path = args.stamp or default_stamp_path()
    current = build_stamp(root)
    if args.action == "write":
        write_stamp(stamp_path, current)
        if not args.quiet:
            print(f"build-stamp: wrote {stamp_path} ({len(current['files'])} source files)")
        return 0
    if args.action == "show":
        print(current["fingerprint"])
        return 0

    if not stamp_path.exists():
        print(f"check-builds: build stamp missing: {stamp_path}", file=sys.stderr)
        return 1
    try:
        recorded = json.loads(stamp_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        print(f"check-builds: build stamp unreadable: {error}", file=sys.stderr)
        return 1
    if recorded.get("version") != STAMP_VERSION or not isinstance(recorded.get("files"), dict):
        print(f"check-builds: build stamp has an unsupported shape: {stamp_path}", file=sys.stderr)
        return 1
    old = recorded["files"]
    new = current["files"]
    changed = sorted(rel for rel in new if rel in old and old[rel] != new[rel])
    added = sorted(rel for rel in new if rel not in old)
    removed = sorted(rel for rel in old if rel not in new)
    if not changed and not added and not removed:
        if not args.quiet:
            print(f"check-builds: current ({current['fingerprint']}, {len(new)} source files)")
        return 0
    for rel in changed:
        print(f"check-builds: changed: {rel}", file=sys.stderr)
    for rel in added:
        print(f"check-builds: added: {rel}", file=sys.stderr)
    for rel in removed:
        print(f"check-builds: removed: {rel}", file=sys.stderr)
    print("check-builds: artifacts are stale; run scripts/build-all.sh", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
