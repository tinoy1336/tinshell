#!/usr/bin/env python3
"""Snapshot installed paths before switchover and restore them on rollback."""

from __future__ import annotations

import argparse
import errno
import hashlib
import json
import os
import sys
import tempfile
from pathlib import Path


def missing_parent_dirs(path: Path) -> list[str]:
    missing: list[str] = []
    parent = path.parent
    while str(parent) not in ("", ".", "/"):
        if parent.exists():
            break
        missing.append(str(parent))
        parent = parent.parent
    return missing


def snapshot(args: argparse.Namespace) -> int:
    backup = args.backup_dir.resolve()
    backup.mkdir(parents=True, exist_ok=True)
    entries = []
    created_dirs: list[str] = []
    seen_dirs: set[str] = set()
    for index, raw in enumerate(args.path):
        path = Path(raw)
        for parent in missing_parent_dirs(path):
            if parent not in seen_dirs:
                seen_dirs.add(parent)
                created_dirs.append(parent)
        entry = {"path": str(path)}
        if path.is_symlink():
            entry["kind"] = "symlink"
            entry["target"] = os.readlink(path)
            entry["mtime_ns"] = path.lstat().st_mtime_ns
        elif path.is_file():
            data = path.read_bytes()
            stored = backup / f"{index:04d}.blob"
            stored.write_bytes(data)
            stat = path.stat()
            entry["kind"] = "file"
            entry["backup"] = stored.name
            entry["mode"] = stat.st_mode & 0o7777
            entry["mtime_ns"] = stat.st_mtime_ns
            entry["sha256"] = hashlib.sha256(data).hexdigest()
        elif path.exists():
            entry["kind"] = "other"
        else:
            entry["kind"] = "absent"
        entries.append(entry)
    created_dirs.sort(key=lambda value: (-len(Path(value).parts), value))
    manifest = {"version": 2, "entries": entries, "created_dirs": created_dirs}
    manifest_path = backup / "manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"snapshot: recorded {len(entries)} path(s) in {backup}")
    return 0


def remove_created_dirs(created_dirs: list[str], dry_run: bool) -> int:
    failures = 0
    ordered = sorted(created_dirs, key=lambda value: (len(Path(value).parts), value), reverse=True)
    for raw in ordered:
        directory = Path(raw)
        if dry_run:
            print(f"dry-run: remove directory {directory}")
            continue
        if directory.is_symlink() or not directory.is_dir():
            continue
        try:
            directory.rmdir()
        except OSError as error:
            if error.errno in (errno.ENOTEMPTY, errno.EEXIST):
                continue
            print(f"snapshot: could not remove directory {directory}: {error}", file=sys.stderr)
            failures += 1
    return failures


def restore(args: argparse.Namespace) -> int:
    backup = args.backup_dir.resolve()
    manifest_path = backup / "manifest.json"
    if not manifest_path.exists():
        print(f"snapshot: manifest missing: {manifest_path}", file=sys.stderr)
        return 1
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        print(f"snapshot: manifest unreadable: {error}", file=sys.stderr)
        return 1
    version = manifest.get("version")
    if version not in (1, 2) or not isinstance(manifest.get("entries"), list):
        print("snapshot: manifest has an unsupported shape", file=sys.stderr)
        return 1
    created_dirs = manifest.get("created_dirs", [])
    if not isinstance(created_dirs, list) or not all(isinstance(item, str) for item in created_dirs):
        print("snapshot: manifest has an unsupported shape", file=sys.stderr)
        return 1
    for entry in manifest["entries"]:
        if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
            print("snapshot: manifest has an unsupported shape", file=sys.stderr)
            return 1
    dry_run = args.dry_run
    failures = 0
    for entry in manifest["entries"]:
        path = Path(entry["path"])
        kind = entry.get("kind")
        if dry_run:
            print(f"dry-run: restore {path} ({kind})")
            continue
        try:
            if kind == "absent":
                if path.is_symlink() or path.is_file():
                    path.unlink()
            elif kind == "symlink":
                if path.is_symlink() or path.is_file():
                    path.unlink()
                path.parent.mkdir(parents=True, exist_ok=True)
                os.symlink(entry["target"], path)
                if "mtime_ns" in entry:
                    mtime_ns = int(entry["mtime_ns"])
                    os.utime(path, ns=(mtime_ns, mtime_ns), follow_symlinks=False)
            elif kind == "file":
                data = (backup / entry["backup"]).read_bytes()
                if hashlib.sha256(data).hexdigest() != entry.get("sha256"):
                    print(f"snapshot: backup digest mismatch for {path}", file=sys.stderr)
                    failures += 1
                    continue
                path.parent.mkdir(parents=True, exist_ok=True)
                fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
                tmp = Path(tmp_name)
                try:
                    with os.fdopen(fd, "wb") as handle:
                        handle.write(data)
                        handle.flush()
                        os.fsync(handle.fileno())
                    os.chmod(tmp, int(entry.get("mode", 0o644)))
                    if "mtime_ns" in entry:
                        mtime_ns = int(entry["mtime_ns"])
                        os.utime(tmp, ns=(mtime_ns, mtime_ns))
                    os.replace(tmp, path)
                finally:
                    if tmp.exists():
                        tmp.unlink()
            else:
                print(f"snapshot: skipped unsupported entry kind for {path}", file=sys.stderr)
                failures += 1
        except OSError as error:
            print(f"snapshot: restore failed for {path}: {error}", file=sys.stderr)
            failures += 1
    failures += remove_created_dirs(created_dirs, dry_run)
    if failures:
        print(f"snapshot: {failures} restore failure(s)", file=sys.stderr)
        return 1
    if not dry_run:
        print(f"snapshot: restored {len(manifest['entries'])} path(s) from {backup}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Snapshot and restore installed tinshell paths.")
    sub = parser.add_subparsers(dest="action", required=True)
    create = sub.add_parser("create")
    create.add_argument("--backup-dir", type=Path, required=True)
    create.add_argument("--path", action="append", default=[])
    create.set_defaults(func=snapshot)
    restore_cmd = sub.add_parser("restore")
    restore_cmd.add_argument("--backup-dir", type=Path, required=True)
    restore_cmd.add_argument("--dry-run", action="store_true")
    restore_cmd.set_defaults(func=restore)
    args = parser.parse_args(argv)
    if args.action == "create" and not args.path:
        print("snapshot: no paths given", file=sys.stderr)
        return 1
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
