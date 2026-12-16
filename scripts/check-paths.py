#!/usr/bin/env python3
"""Reject tracked files that name a machine-local or checkout-local path."""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

CHECKOUT = r"dev|src|code|projects|git|repos|checkout|workspace"
DETECTORS = [
    ("D1", "foreign-home", re.compile(r"(?<![\w.-])/home/(?!\d)[A-Za-z0-9._-]+/")),
    ("D1", "foreign-home", re.compile(r"(?<![\w.-])/Users/[A-Za-z0-9._-]+/")),
    ("D4", "foreign-uid-home", re.compile(r"(?<![\w.-])/home/\d+/")),
    ("D2", "checkout-location", re.compile(rf"(?<![\w.-])~/(?:{CHECKOUT})/")),
    ("D2", "checkout-location", re.compile(rf"\$(?:\{{HOME\}}|HOME)/(?:{CHECKOUT})/")),
    ("D2", "checkout-location", re.compile(rf"__HOME__/(?:{CHECKOUT})/")),
    ("D3", "runtime-id", re.compile(r"/run/user/\d+")),
    ("D3", "runtime-id", re.compile(r"uid[-_]?\d{3,}")),
]


def read_allowlist(path: Path) -> list[dict]:
    if not path.exists():
        return []
    entries = []
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split("|")
        target = parts[0]
        detector = parts[1] if len(parts) > 1 else ""
        reason = "|".join(parts[2:]).strip()
        if ":" not in target:
            continue
        rel, number = target.rsplit(":", 1)
        try:
            line_no = int(number)
        except ValueError:
            continue
        entries.append(
            {
                "target": target,
                "rel": rel,
                "line": line_no,
                "detector": detector,
                "reason": reason,
                "raw": line,
            }
        )
    return entries


def tracked_files(root: Path) -> list[str]:
    output = subprocess.check_output(["git", "-C", str(root), "ls-files", "-z"])
    return [item for item in output.decode("utf-8").split("\0") if item]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check tracked files for local path references.")
    parser.add_argument("--root", type=Path, default=None)
    parser.add_argument("--allow-owner-home", default=None)
    parser.add_argument("--allow-file", default=".portability-allow.txt")
    parser.add_argument("--quiet", action="store_true")
    args = parser.parse_args(argv)

    if args.root is not None:
        root = args.root.resolve()
    else:
        script = Path(__file__).resolve()
        root = Path(subprocess.check_output(["git", "-C", str(script.parent), "rev-parse", "--show-toplevel"]).decode().strip())
    allow_path = Path(args.allow_file)
    if not allow_path.is_absolute():
        allow_path = root / allow_path
    allow = read_allowlist(allow_path)
    used: set[str] = set()
    findings = []
    scanned = 0

    for rel in tracked_files(root):
        if rel == ".portability-allow.txt":
            continue
        path = root / rel
        if not path.is_file():
            continue
        try:
            data = path.read_bytes()
        except OSError:
            continue
        if b"\0" in data or len(data) > 4 * 1024 * 1024:
            continue
        scanned += 1
        lines = data.decode("utf-8", errors="replace").split("\n")
        for index, text in enumerate(lines, start=1):
            for cls, name, pattern in DETECTORS:
                match = pattern.search(text)
                if match is None:
                    continue
                if cls == "D1" and args.allow_owner_home:
                    home = re.search(r"/home/([A-Za-z0-9._-]+)/", text)
                    if home and home.group(1) == args.allow_owner_home:
                        continue
                entry = next(
                    (
                        item
                        for item in allow
                        if item["rel"] == rel and item["line"] == index and item["detector"] == name
                    ),
                    None,
                )
                if entry is not None:
                    used.add(entry["raw"])
                    continue
                findings.append((rel, index, cls, name, match.group(0), text.strip()[:160]))

    if not args.quiet:
        for rel, line, cls, name, ref, text in findings:
            print(f"{rel}:{line}: {cls} {name}: {ref} - {text}")
    stale = [item for item in allow if item["raw"] not in used]
    if stale and not args.quiet:
        for item in stale:
            print(f"stale {allow_path.name} entry (nothing matched): {item['raw']}")
    summary = (
        f"portability: {len(findings)} hit(s) in {len({item[0] for item in findings})} file(s), "
        f"{scanned} tracked text file(s) scanned, {len(used)} accepted"
    )
    if stale:
        summary += f", {len(stale)} stale entr(y/ies)"
    print(summary)
    return 1 if findings else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
