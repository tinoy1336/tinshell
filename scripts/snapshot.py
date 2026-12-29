#!/usr/bin/env python3
"""Snapshot installed paths before switchover and restore them on rollback."""

from __future__ import annotations

import argparse
import errno
import hashlib
import json
import os
import re
import stat
import sys
import tempfile
from pathlib import Path

BLOB_NAME = re.compile(r"^[0-9]{4}\.blob$")
SHA256_HEX = re.compile(r"^[0-9a-f]{64}$")


class SnapshotError(Exception):
    pass


def fail(message: str) -> None:
    raise SnapshotError(message)


def normalize_absolute_path(raw: object, label: str) -> Path:
    if not isinstance(raw, str) or not raw or "\0" in raw:
        fail(f"{label} is invalid")
    if not os.path.isabs(raw):
        fail(f"{label} is not absolute: {raw}")
    if ".." in raw.split("/"):
        fail(f"{label} escapes its directory: {raw}")
    normalized = os.path.normpath(raw)
    if normalized != raw:
        fail(f"{label} is not normalized: {raw}")
    return Path(normalized)


def reject_symlink_components(path: Path, label: str) -> None:
    current = Path(path.anchor)
    for part in path.parts[1:]:
        current = current / part
        try:
            info = os.lstat(current)
        except FileNotFoundError:
            return
        if stat.S_ISLNK(info.st_mode):
            fail(f"{label} path contains a symlink: {current}")


def check_secure_dir(path: Path, label: str) -> None:
    try:
        info = os.lstat(path)
    except FileNotFoundError:
        fail(f"{label} missing: {path}")
    if not stat.S_ISDIR(info.st_mode):
        fail(f"{label} is not a directory: {path}")
    if info.st_uid != os.geteuid():
        fail(f"{label} is not owned by the invoking user: {path}")
    if info.st_mode & 0o022:
        fail(f"{label} is group or world writable: {path}")


def prepare_backup_dir(backup: Path) -> None:
    reject_symlink_components(backup, "backup directory")
    if os.path.lexists(backup):
        check_secure_dir(backup, "backup directory")
        return
    backup.mkdir(parents=True, exist_ok=True, mode=0o700)
    try:
        os.chmod(backup, 0o700)
    except OSError as error:
        fail(f"could not secure backup directory {backup}: {error}")
    check_secure_dir(backup, "backup directory")


def write_secure_file(path: Path, data: bytes) -> None:
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
    try:
        fd = os.open(path, flags, 0o600)
    except OSError as error:
        fail(f"could not create {path}: {error}")
    try:
        with os.fdopen(fd, "wb") as handle:
            fd = -1
            os.fchmod(handle.fileno(), 0o600)
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
    except OSError as error:
        if fd >= 0:
            os.close(fd)
        fail(f"could not write {path}: {error}")


def read_blob(backup: Path, name: str, target: str) -> bytes:
    if not isinstance(name, str) or not BLOB_NAME.fullmatch(name):
        fail(f"manifest has an invalid backup name for {target}")
    blob_path = backup / name
    try:
        fd = os.open(blob_path, os.O_RDONLY | os.O_NOFOLLOW)
    except FileNotFoundError:
        fail(f"backup file missing for {target}: {name}")
    except OSError as error:
        fail(f"backup file unreadable for {target}: {error}")
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            fail(f"backup file is not a regular file for {target}: {name}")
        if info.st_uid != os.geteuid():
            fail(f"backup file is not owned by the invoking user for {target}: {name}")
        if info.st_mode & 0o022:
            fail(f"backup file is group or world writable for {target}: {name}")
        with os.fdopen(fd, "rb") as handle:
            fd = -1
            return handle.read()
    finally:
        if fd >= 0:
            os.close(fd)


def validate_mode(raw: object, target: str) -> int:
    if isinstance(raw, bool) or not isinstance(raw, int) or raw < 0 or raw > 0o7777:
        fail(f"manifest has an invalid mode for {target}")
    if raw & 0o7000:
        fail(f"manifest mode has special permission bits for {target}")
    return raw & 0o755


def validate_mtime(entry: dict, target: str) -> int | None:
    if "mtime_ns" not in entry:
        return None
    value = entry["mtime_ns"]
    if isinstance(value, bool) or not isinstance(value, int) or value < 0 or value > (1 << 63) - 1:
        fail(f"manifest has an invalid mtime for {target}")
    return value


def validate_symlink_target(raw: object, link_roots: list[Path], target: str) -> str:
    if not isinstance(raw, str) or not raw or "\0" in raw:
        fail(f"manifest has an invalid symlink target for {target}")
    if os.path.isabs(raw):
        absolute = normalize_absolute_path(raw, f"symlink target for {target}")
        if not any(absolute == root or root in absolute.parents for root in link_roots):
            fail(f"symlink target for {target} is outside allowed link roots: {raw}")
        return raw
    if ".." in raw.split("/"):
        fail(f"symlink target for {target} escapes its directory: {raw}")
    return raw


def validate_manifest(
    manifest: object,
    backup: Path,
    allowed_paths: list[Path],
    link_roots: list[Path],
) -> tuple[list[dict], list[Path]]:
    if not isinstance(manifest, dict):
        fail("manifest has an unsupported shape")
    version = manifest.get("version")
    if version not in (1, 2) or not isinstance(manifest.get("entries"), list):
        fail("manifest has an unsupported shape")
    created_dirs_raw = manifest.get("created_dirs", [])
    if not isinstance(created_dirs_raw, list) or not all(isinstance(item, str) for item in created_dirs_raw):
        fail("manifest has an unsupported shape")

    allowed_set = {str(path) for path in allowed_paths}
    validated: list[dict] = []
    seen_paths: set[str] = set()
    for entry in manifest["entries"]:
        if not isinstance(entry, dict) or not isinstance(entry.get("path"), str):
            fail("manifest has an unsupported shape")
        path = normalize_absolute_path(entry["path"], "manifest entry path")
        path_key = str(path)
        if path_key not in allowed_set:
            fail(f"manifest entry path is outside allowed targets: {path}")
        if path_key in seen_paths:
            fail(f"manifest has duplicate entry path: {path}")
        seen_paths.add(path_key)
        kind = entry.get("kind")
        item: dict = {"path": path, "kind": kind}
        if kind == "file":
            data = read_blob(backup, entry.get("backup"), path_key)
            digest = entry.get("sha256")
            if not isinstance(digest, str) or not SHA256_HEX.fullmatch(digest):
                fail(f"manifest has an invalid digest for {path}")
            if hashlib.sha256(data).hexdigest() != digest:
                fail(f"backup digest mismatch for {path}")
            item["data"] = data
            item["mode"] = validate_mode(entry.get("mode", 0o644), path_key)
            item["mtime_ns"] = validate_mtime(entry, path_key)
        elif kind == "symlink":
            item["target"] = validate_symlink_target(entry.get("target"), link_roots, path_key)
            item["mtime_ns"] = validate_mtime(entry, path_key)
        elif kind == "absent":
            pass
        else:
            fail(f"manifest has an unsupported entry kind for {path}")
        validated.append(item)

    created_dirs: list[Path] = []
    seen_dirs: set[str] = set()
    entry_paths = [item["path"] for item in validated]
    for raw_dir in created_dirs_raw:
        directory = normalize_absolute_path(raw_dir, "created directory")
        key = str(directory)
        if key == "/":
            fail("manifest created directory is invalid: /")
        if key in seen_dirs:
            fail(f"manifest has duplicate created directory: {directory}")
        if key in seen_paths or key in allowed_set:
            fail(f"manifest created directory matches an allowed target: {directory}")
        if not any(directory in path.parents for path in entry_paths):
            fail(f"manifest created directory is outside allowed targets: {directory}")
        seen_dirs.add(key)
        created_dirs.append(directory)
    return validated, created_dirs


def read_manifest(backup: Path) -> dict:
    manifest_path = backup / "manifest.json"
    try:
        fd = os.open(manifest_path, os.O_RDONLY | os.O_NOFOLLOW)
    except FileNotFoundError:
        fail(f"manifest missing: {manifest_path}")
    except OSError as error:
        fail(f"manifest unreadable: {error}")
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode):
            fail(f"manifest is not a regular file: {manifest_path}")
        if info.st_uid != os.geteuid():
            fail(f"manifest is not owned by the invoking user: {manifest_path}")
        if info.st_mode & 0o022:
            fail(f"manifest is group or world writable: {manifest_path}")
        with os.fdopen(fd, "r", encoding="utf-8") as handle:
            fd = -1
            try:
                return json.load(handle)
            except (OSError, json.JSONDecodeError) as error:
                fail(f"manifest unreadable: {error}")
    finally:
        if fd >= 0:
            os.close(fd)
    fail(f"manifest unreadable: {manifest_path}")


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
    backup = Path(os.path.abspath(str(args.backup_dir)))
    prepare_backup_dir(backup)
    entries = []
    created_dirs: list[str] = []
    seen_dirs: set[str] = set()
    for index, raw in enumerate(args.path):
        path = Path(os.path.normpath(os.path.abspath(raw)))
        for parent in missing_parent_dirs(path):
            if parent not in seen_dirs:
                seen_dirs.add(parent)
                created_dirs.append(parent)
        entry = {"path": str(path)}
        if path.is_symlink():
            target = os.readlink(path)
            entry["kind"] = "symlink"
            entry["target"] = target
            entry["mtime_ns"] = path.lstat().st_mtime_ns
        elif path.is_file():
            data = path.read_bytes()
            stored = backup / f"{index:04d}.blob"
            write_secure_file(stored, data)
            info = path.stat()
            entry["kind"] = "file"
            entry["backup"] = stored.name
            entry["mode"] = info.st_mode & 0o7777
            entry["mtime_ns"] = info.st_mtime_ns
            entry["sha256"] = hashlib.sha256(data).hexdigest()
        elif path.exists():
            entry["kind"] = "other"
        else:
            entry["kind"] = "absent"
        entries.append(entry)
    created_dirs.sort(key=lambda value: (-len(Path(value).parts), value))
    manifest = {"version": 2, "entries": entries, "created_dirs": created_dirs}
    manifest_path = backup / "manifest.json"
    manifest_bytes = (json.dumps(manifest, indent=2, sort_keys=True) + "\n").encode("utf-8")
    write_secure_file(manifest_path, manifest_bytes)
    print(f"snapshot: recorded {len(entries)} path(s) in {backup}")
    return 0


def remove_created_dirs(created_dirs: list[Path], dry_run: bool) -> int:
    failures = 0
    ordered = sorted(created_dirs, key=lambda value: (len(value.parts), str(value)), reverse=True)
    for directory in ordered:
        if dry_run:
            print(f"dry-run: remove directory {directory}")
            continue
        try:
            info = os.lstat(directory)
        except FileNotFoundError:
            continue
        if stat.S_ISLNK(info.st_mode) or not stat.S_ISDIR(info.st_mode):
            continue
        try:
            os.rmdir(directory)
        except OSError as error:
            if error.errno in (errno.ENOTEMPTY, errno.EEXIST):
                continue
            print(f"snapshot: could not remove directory {directory}: {error}", file=sys.stderr)
            failures += 1
    return failures


def restore(args: argparse.Namespace) -> int:
    backup = Path(os.path.abspath(str(args.backup_dir)))
    reject_symlink_components(backup, "backup directory")
    check_secure_dir(backup, "backup directory")
    if not args.path:
        fail("no allowed target paths given")
    allowed_paths = [normalize_absolute_path(raw, "allowed target path") for raw in args.path]
    link_roots = [normalize_absolute_path(str(root), "link root") for root in args.link_root]
    manifest = read_manifest(backup)
    entries, created_dirs = validate_manifest(manifest, backup, allowed_paths, link_roots)
    dry_run = args.dry_run
    failures = 0
    for entry in entries:
        path = entry["path"]
        kind = entry["kind"]
        if dry_run:
            print(f"dry-run: restore {path} ({kind})")
            continue
        try:
            if kind == "absent":
                try:
                    info = os.lstat(path)
                except FileNotFoundError:
                    info = None
                if info is not None and (stat.S_ISLNK(info.st_mode) or stat.S_ISREG(info.st_mode)):
                    os.unlink(path)
            elif kind == "symlink":
                try:
                    info = os.lstat(path)
                except FileNotFoundError:
                    info = None
                if info is not None and (stat.S_ISLNK(info.st_mode) or stat.S_ISREG(info.st_mode)):
                    os.unlink(path)
                path.parent.mkdir(parents=True, exist_ok=True)
                os.symlink(entry["target"], path)
                if entry["mtime_ns"] is not None:
                    mtime_ns = entry["mtime_ns"]
                    os.utime(path, ns=(mtime_ns, mtime_ns), follow_symlinks=False)
            elif kind == "file":
                path.parent.mkdir(parents=True, exist_ok=True)
                fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
                tmp = Path(tmp_name)
                try:
                    with os.fdopen(fd, "wb") as handle:
                        handle.write(entry["data"])
                        handle.flush()
                        os.fsync(handle.fileno())
                    os.chmod(tmp, entry["mode"])
                    if entry["mtime_ns"] is not None:
                        mtime_ns = entry["mtime_ns"]
                        os.utime(tmp, ns=(mtime_ns, mtime_ns))
                    os.replace(tmp, path)
                finally:
                    if tmp.exists():
                        tmp.unlink()
        except OSError as error:
            print(f"snapshot: restore failed for {path}: {error}", file=sys.stderr)
            failures += 1
    failures += remove_created_dirs(created_dirs, dry_run)
    if failures:
        print(f"snapshot: {failures} restore failure(s)", file=sys.stderr)
        return 1
    if not dry_run:
        print(f"snapshot: restored {len(entries)} path(s) from {backup}")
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
    restore_cmd.add_argument("--path", action="append", default=[])
    restore_cmd.add_argument("--link-root", action="append", default=[])
    restore_cmd.add_argument("--dry-run", action="store_true")
    restore_cmd.set_defaults(func=restore)
    args = parser.parse_args(argv)
    if args.action == "create" and not args.path:
        print("snapshot: no paths given", file=sys.stderr)
        return 1
    try:
        return args.func(args)
    except SnapshotError as error:
        print(f"snapshot: {error}", file=sys.stderr)
        return 1
    except OSError as error:
        print(f"snapshot: {args.action} failed: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
