#!/usr/bin/env python3
"""Snapshot installed paths before switchover and restore them on rollback."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path


def snapshot(args: argparse.Namespace) -> int:
    backup = args.backup_dir.resolve()
    backup.mkdir(parents=True, exist_ok=True)
    entries = []
    for index, raw in enumerate(args.path):
        path = Path(raw)
        entry = {"path": str(path)}
        if path.is_symlink():
            entry["kind"] = "symlink"
            entry["target"] = os.readlink(path)
        elif path.is_file():
            data = path.read_bytes()
            stored = backup / f"{index:04d}.blob"
            stored.write_bytes(data)
            entry["kind"] = "file"
            entry["backup"] = stored.name
            entry["mode"] = path.stat().st_mode & 0o7777
            entry["sha256"] = hashlib.sha256(data).hexdigest()
        elif path.exists():
            entry["kind"] = "other"
        else:
            entry["kind"] = "absent"
        entries.append(entry)
    manifest = {"version": 1, "entries": entries}
    manifest_path = backup / "manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"snapshot: recorded {len(entries)} path(s) in {backup}")
    return 0


def restore(args: argparse.Namespace) -> int:
    backup = args.backup_dir.resolve()
    manifest_path = backup / "manifest.json"
    if not manifest_path.exists():
        print(f"snapshot: manifest missing: {manifest_path}", file=sys.stderr)
        return 1
    try:
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        print(f"snapshot: manifest unreadable: {error}", file=sys.stderr)
        return 1
    if manifest.get("version") != 1 or not isinstance(manifest.get("entries"), list):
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
