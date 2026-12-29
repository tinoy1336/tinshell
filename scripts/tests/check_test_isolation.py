#!/usr/bin/env python3
"""Reject tests that invoke live desktop tools or sockets without a stub."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

TOOLS = ("xdg-open", "notify-send", "systemctl", "wl-copy", "wl-paste", "hyprctl")
TOOL_ALT = "|".join(re.escape(tool) for tool in TOOLS)
SPAWN = re.compile(rf"\b(?:Command::new|run_bounded|spawn_detached)\s*\(\s*(?:&?\[)?\s*\"({TOOL_ALT})\"")
LIVE_SOCKET = re.compile(
    r"\b(?:connect|send_call|send_request|send_request_with_bounds|send_request_with_timeout|attach_ipc)"
    r"\s*\(\s*\"[^\"]*(?:/run/tinshell|/run/polkit|/run/user|promptd\.sock)[^\"]*\""
)
SHELL_COMMAND = re.compile(rf"^\s*(?:env\s+)?({TOOL_ALT})\b")
PY_COMMAND = re.compile(rf"\[\s*['\"]({TOOL_ALT})['\"]")


def is_test_path(rel: Path) -> bool:
    name = rel.name
    return (
        name.endswith("_tests.rs")
        or name == "tests.rs"
        or name == "test_support.rs"
        or "tests" in rel.parts
    )


def test_line_numbers(text: str) -> set[int]:
    """Return line numbers inside inline #[cfg(test)] items."""
    lines: set[int] = set()
    marker = "#[cfg(test)]"
    index = 0
    n = len(text)
    while index < n:
        if not text.startswith(marker, index):
            index += 1
            continue
        pos = index + len(marker)
        depth = 0
        started = False
        while pos < n:
            ch = text[pos]
            if text.startswith("//", pos):
                end = text.find("\n", pos)
                pos = n if end == -1 else end
                continue
            if text.startswith("/*", pos):
                end = text.find("*/", pos + 2)
                if end == -1:
                    pos = n
                    break
                pos = end + 2
                continue
            if ch in ('"', "'"):
                quote = ch
                pos += 1
                while pos < n:
                    c = text[pos]
                    if c == "\\":
                        pos += 2
                        continue
                    pos += 1
                    if c == quote or c == "\n":
                        break
                continue
            if ch == "{":
                depth += 1
                started = True
            elif ch == ";" and not started:
                pos += 1
                break
            elif ch == "}" and started:
                depth -= 1
                if depth == 0:
                    pos += 1
                    break
            pos += 1
        start_line = text.count("\n", 0, index) + 1
        end_line = text.count("\n", 0, min(pos, n)) + 1
        lines.update(range(start_line, end_line + 1))
        index = pos
    return lines


def scan_rust(root: Path, findings: list[tuple[str, int, str, str]]) -> None:
    crates = root / "crates"
    if not crates.is_dir():
        return
    for path in sorted(crates.rglob("*.rs")):
        rel = path.relative_to(root)
        if any(part in ("target", ".git") for part in rel.parts):
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        inline_tests = test_line_numbers(text)
        whole_file = is_test_path(rel)
        for number, line in enumerate(text.splitlines(), start=1):
            if not whole_file and number not in inline_tests:
                continue
            match = SPAWN.search(line)
            if match:
                findings.append(
                    (rel.as_posix(), number, "live-tool", f"direct {match.group(1)} spawn in test")
                )
                continue
            if LIVE_SOCKET.search(line):
                findings.append((rel.as_posix(), number, "live-socket", "live runtime socket in test"))


def scan_test_scripts(root: Path, findings: list[tuple[str, int, str, str]]) -> None:
    tests = root / "scripts" / "tests"
    if not tests.is_dir():
        return
    for path in sorted(tests.iterdir()):
        if path.name == "check_test_isolation.py" or path.suffix not in (".sh", ".py"):
            continue
        rel = path.relative_to(root)
        for number, line in enumerate(
            path.read_text(encoding="utf-8", errors="replace").splitlines(), start=1
        ):
            pattern = SHELL_COMMAND if path.suffix == ".sh" else PY_COMMAND
            match = pattern.search(line)
            if match:
                findings.append(
                    (rel.as_posix(), number, "live-tool", f"direct {match.group(1)} invocation in test")
                )


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check tests for live desktop tool and socket use.")
    parser.add_argument("--root", type=Path, default=None)
    args = parser.parse_args(argv)
    root = args.root.resolve() if args.root else Path(__file__).resolve().parents[2]
    findings: list[tuple[str, int, str, str]] = []
    scan_rust(root, findings)
    scan_test_scripts(root, findings)
    if findings:
        for rel, line, kind, message in sorted(findings):
            print(f"{rel}:{line}: {kind}: {message}", file=sys.stderr)
        return 1
    print("check-test-isolation: 0 hit(s)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
