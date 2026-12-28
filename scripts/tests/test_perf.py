#!/usr/bin/env python3
"""Isolated tests for scripts/tinshell-perf probe/scan modes."""

from __future__ import annotations

import contextlib
import html.parser
import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "tinshell-perf"
COLUMNS = [
    "ts_iso", "ts_epoch", "state", "mem_mib", "peak_mib", "anon_mib",
    "anon_thp_mib", "file_mib", "swap_mib", "zswap_mib", "zswapped_mib",
    "pids", "gjs_rss_mib", "gjs_cpu_ticks", "gjs_heap_mib", "gjs_cminflt",
    "psi_some_avg300", "psi_some_total_us", "psi_full_total_us",
    "memavail_mib", "swapused_mib", "pswpout", "pswpin", "zswpout", "zswpin",
    "zswpwb", "pgscan_direct", "pgsteal_direct", "refault_anon", "pgmajfault",
    "probe_ms", "probe_rc",
]
IPC_APPS = ["dock", "promptd", "notifications", "clipboard"]


class TtyBuffer(io.StringIO):
    def isatty(self):
        return True


class PerfTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="tinshell-perf-test."))
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        self.write_stub(
            "systemctl",
            "#!/usr/bin/env bash\n"
            'printf \'%s\\n\' "$*" >> "$SYSTEMCTL_LOG"\n'
            'printf \'ActiveState=%s\\nControlGroup=%s\\n\' "${FAKE_STATE:-active}" "${FAKE_CGROUP:-/test.slice}"\n',
        )
        self.write_stub("journalctl", "#!/usr/bin/env bash\nexit 0\n")
        self.write_stub("notify-send", "#!/usr/bin/env bash\nexit 0\n")
        self.write_stub("xdg-open", "#!/usr/bin/env bash\nexit 0\n")
        self.write_stub("tinshell-route", "#!/usr/bin/env bash\nexit 0\n")
        self.route = self.bin / "fake-route"
        self.write_stub(
            "fake-route",
            "#!/usr/bin/env bash\n"
            'printf \'%s\\n\' "$*" >> "$ROUTE_LOG"\n'
            'exit "${FAKE_ROUTE_RC:-0}"\n',
        )
        self.home = self.tmp / "home"
        self.state = self.tmp / "state"
        self.home.mkdir()
        self.state.mkdir()
        self.base_env = {
            "HOME": str(self.home),
            "XDG_STATE_HOME": str(self.state),
            "PATH": f"{self.bin}:/usr/bin:/bin",
            "SYSTEMCTL_LOG": str(self.tmp / "systemctl.log"),
            "ROUTE_LOG": str(self.tmp / "route.log"),
        }
        self.env = {
            k: v for k, v in os.environ.items()
            if not k.startswith("SHELL_MEM_PROBE_") and k not in ("TINSHELL_DEV", "NO_COLOR")
        }
        self.env.update(self.base_env)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def write_stub(self, name, content):
        path = self.bin / name
        path.write_text(content, encoding="utf-8")
        path.chmod(0o755)

    def run_cli(self, *args, extra_env=None, timeout=15):
        env = dict(self.env)
        if extra_env:
            env.update(extra_env)
        return subprocess.run(
            [str(SCRIPT), *args],
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
        )

    def load_module(self):
        loader = importlib.machinery.SourceFileLoader("tinshell_perf", str(SCRIPT))
        spec = importlib.util.spec_from_loader("tinshell_perf", loader)
        module = importlib.util.module_from_spec(spec)
        with contextlib.redirect_stdout(io.StringIO()):
            loader.exec_module(module)
        return module

    def test_probe_appends_header_and_32_column_row(self):
        log = self.tmp / "logs" / "shell-mem.tsv"
        result = self.run_cli(
            "probe",
            extra_env={
                "SHELL_MEM_PROBE_LOG": str(log),
                "SHELL_MEM_PROBE_ROUTE": str(self.route),
                "SHELL_MEM_PROBE_APP": "dock",
            },
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "")
        lines = log.read_text(encoding="utf-8").splitlines()
        self.assertEqual(len(lines), 2)
        header = lines[0].split("\t")
        row = lines[1].split("\t")
        self.assertEqual(header, COLUMNS)
        self.assertEqual(len(row), 32)
        fields = dict(zip(header, row))
        self.assertRegex(fields["ts_iso"], r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}[+-]\d{4}$")
        self.assertRegex(fields["ts_epoch"], r"^\d+$")
        self.assertEqual(fields["state"], "active")
        self.assertRegex(fields["probe_ms"], r"^\d+$")
        self.assertEqual(fields["probe_rc"], "0")
        self.assertEqual((self.tmp / "route.log").read_text().strip(), "--no-start dock ping")
        self.assertIn("--user show tinshell-shell.service -p ActiveState -p ControlGroup",
                      (self.tmp / "systemctl.log").read_text())

    def test_probe_env_overrides_and_probe_skip(self):
        log = self.tmp / "custom.tsv"
        result = self.run_cli(
            "probe",
            extra_env={
                "SHELL_MEM_PROBE_LOG": str(log),
                "SHELL_MEM_PROBE_UNIT": "dev-shell.service",
                "SHELL_MEM_PROBE_APP": "files",
                "SHELL_MEM_PROBE_ROUTE": str(self.route),
                "SHELL_MEM_PROBE_PROBE": "0",
            },
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        fields = dict(zip(COLUMNS, log.read_text().splitlines()[1].split("\t")))
        self.assertEqual(fields["state"], "active")
        self.assertEqual(fields["probe_ms"], "")
        self.assertEqual(fields["probe_rc"], "")
        self.assertFalse((self.tmp / "route.log").exists())
        self.assertIn("dev-shell.service", (self.tmp / "systemctl.log").read_text())

        # When enabled, the app override reaches the route command.
        result = self.run_cli(
            "probe",
            extra_env={
                "SHELL_MEM_PROBE_LOG": str(log),
                "SHELL_MEM_PROBE_APP": "files",
                "SHELL_MEM_PROBE_ROUTE": str(self.route),
            },
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.tmp / "route.log").read_text().strip(), "--no-start files ping")

    def test_probe_default_log_uses_xdg_then_home(self):
        result = self.run_cli("probe", extra_env={"SHELL_MEM_PROBE_ROUTE": str(self.route)})
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.state / "tinshell" / "shell-mem.tsv").exists())
        env = dict(self.env)
        env.pop("XDG_STATE_HOME")
        env["SHELL_MEM_PROBE_ROUTE"] = str(self.route)
        result = subprocess.run([str(SCRIPT), "probe"], env=env, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.home / ".local" / "state" / "tinshell" / "shell-mem.tsv").exists())

    def test_probe_rotation_moves_log_and_writes_fresh_header(self):
        log = self.tmp / "rot.tsv"
        with open(log, "wb") as handle:
            handle.write(b"old\n")
            handle.truncate(8 * 1024 * 1024 + 1)
        result = self.run_cli(
            "probe",
            extra_env={"SHELL_MEM_PROBE_LOG": str(log), "SHELL_MEM_PROBE_ROUTE": str(self.route)},
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.tmp / "rot.tsv.1").exists())
        self.assertEqual((self.tmp / "rot.tsv.1").stat().st_size, 8 * 1024 * 1024 + 1)
        lines = log.read_text().splitlines()
        self.assertEqual(len(lines), 2)
        self.assertEqual(lines[0].split("\t"), COLUMNS)
        self.assertEqual(len(lines[1].split("\t")), 32)

    def test_probe_dev_guard_refuses_without_override_and_allows_with_override(self):
        log = self.tmp / "dev.tsv"
        env = dict(self.env, TINSHELL_DEV="1", SHELL_MEM_PROBE_LOG=str(log))
        result = subprocess.run([str(SCRIPT), "probe"], env=env, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 2)
        self.assertIn("development-isolation", result.stderr)
        self.assertFalse(log.exists())
        self.assertFalse((self.tmp / "systemctl.log").exists())

        env.update({
            "SHELL_MEM_PROBE_UNIT": "dev-shell.service",
            "SHELL_MEM_PROBE_ROUTE": str(self.route),
        })
        result = subprocess.run([str(SCRIPT), "probe"], env=env, capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(log.exists())

        scan = subprocess.run([str(SCRIPT), "scan", "0.05"], env=self.env | {"TINSHELL_DEV": "1"},
                              capture_output=True, text=True, timeout=15)
        self.assertEqual(scan.returncode, 2)
        self.assertIn("development-isolation", scan.stderr)

    def test_probe_and_scan_reject_bad_arguments(self):
        self.assertEqual(self.run_cli("probe", "extra").returncode, 2)
        self.assertEqual(self.run_cli("scan", "--bad-flag").returncode, 2)
        self.assertEqual(self.run_cli("scan", "0").returncode, 2)
        self.assertEqual(self.run_cli("scan", "nan").returncode, 2)

    def run_scan(self, argv, tty=False, no_color=False):
        module = self.load_module()
        module.find_shell_pid = lambda unit=None: os.getpid()
        output = TtyBuffer() if tty else io.StringIO()
        stdin = io.StringIO("")
        old_env = dict(os.environ)
        os.environ.update(self.env)
        os.environ.pop("NO_COLOR", None)
        if no_color:
            os.environ["NO_COLOR"] = "1"
        old_stdin = sys.stdin
        try:
            sys.stdin = stdin
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
                rc = module.main(argv)
        finally:
            sys.stdin = old_stdin
            os.environ.clear()
            os.environ.update(old_env)
        return rc, output.getvalue()

    def test_scan_legacy_bare_invocation_writes_xdg_report(self):
        rc, output = self.run_scan(["0.05"])
        self.assertEqual(rc, 0)
        lines = output.strip().splitlines()
        report = pathlib.Path(lines[-1])
        self.assertTrue(report.is_absolute())
        self.assertEqual(report.parent, self.state / "tinshell" / "perf-scans")
        self.assertTrue(report.name.startswith("tinshell-perf-"))
        self.assertTrue(report.name.endswith(".html"))
        text = report.read_text(encoding="utf-8")
        self.assertIn("Generated by tinshell-perf", text)
        self.assertIn("read-only", text)
        self.assertIn("t=0.0s cpu=", output)

    def test_scan_subcommand_and_out_path(self):
        out = self.tmp / "reports" / "chosen.html"
        rc, output = self.run_scan(["scan", "0.05", "--out", str(out)])
        self.assertEqual(rc, 0)
        self.assertTrue(out.exists())
        self.assertEqual(output.strip().splitlines()[-1], str(out))
        self.assertIn("Generated by tinshell-perf", out.read_text(encoding="utf-8"))
        self.assertFalse((self.state / "tinshell" / "perf-scans").exists())

        out2 = self.tmp / "eq.html"
        rc, _ = self.run_scan(["scan", "0.05", f"--out={out2}"])
        self.assertEqual(rc, 0)
        self.assertTrue(out2.exists())

    def test_scan_tty_no_color_and_non_tty_dashboard(self):
        rc, tty_output = self.run_scan(["scan", "0.05"], tty=True, no_color=True)
        self.assertEqual(rc, 0)
        self.assertIn("tinshell perf scan", tty_output)
        self.assertIn("proc RSS", tty_output)
        self.assertIn("cgroup chg", tty_output)
        self.assertNotIn("\x1b[1;36m", tty_output)
        self.assertNotIn("\x1b[31m", tty_output)
        self.assertTrue(tty_output.strip().splitlines()[-1].endswith(".html"))

    def test_terminal_dashboard_frame_lines_share_consistent_style(self):
        module = self.load_module()
        sample = {
            "cpu_current": 1.0, "cpu_avg": 2.0, "cpu_peak": 3.0,
            "host_cpu": 4.0, "host_cpu_avg": 5.0, "host_cpu_peak": 6.0,
            "rss_kb": 1000, "rss_min_kb": 900, "rss_max_kb": 1100,
            "cgroup_bytes": 2 * 1024 * 1024, "cgroup_min_bytes": 1024 * 1024,
            "cgroup_max_bytes": 3 * 1024 * 1024, "threads": 10, "fds": 20,
            "load": [1.0, 2.0, 3.0], "journal_errors": 0, "journal_error_delta": 0,
            "anon_mib": 1.0, "file_mib": 2.0, "kernel_mib": 3.0, "slab_mib": 4.0,
            "voluntary_ctxt_switches": 1, "nonvoluntary_ctxt_switches": 2,
            "run_delay_ms": 3.0,
        }
        old_env = dict(os.environ)
        output = TtyBuffer()
        old_stdout = sys.stdout
        try:
            os.environ.update(self.env)
            os.environ.pop("NO_COLOR", None)
            os.environ["TERM"] = "xterm-256color"
            sys.stdout = output
            module.render_terminal(sample, 3.0, None, 123, True, True, unit="tinshell-shell.service")
        finally:
            sys.stdout = old_stdout
            os.environ.clear()
            os.environ.update(old_env)
        ansi = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")
        frame = re.compile(r"[\u2500-\u257f]")
        rows = output.getvalue().split("\r\n")
        self.assertEqual(len(rows), 21)
        styles = set()
        for row in rows:
            self.assertEqual(len(ansi.sub("", row)), 78)
            active = ""
            for token in re.findall(r"\x1b\[[0-9;?]*[A-Za-z]|[^\x1b]", row):
                if token.startswith("\x1b["):
                    if token.endswith("m"):
                        active = token
                elif frame.match(token):
                    styles.add(active)
        self.assertEqual(styles, {"\x1b[2m"})
        self.assertIn("\x1b[2m│", output.getvalue())
        self.assertIn("\x1b[2m┌─", output.getvalue())

    def test_scan_samples_rss_and_cgroup_from_same_pid(self):
        module = self.load_module()
        pid = os.getpid()
        module.find_shell_pid = lambda unit=None: pid
        fake_cgroup = self.tmp / "fake-cgroup"
        fake_cgroup.mkdir()
        (fake_cgroup / "memory.current").write_text(str(64 * 1024 * 1024), encoding="utf-8")
        (fake_cgroup / "memory.stat").write_text(
            "anon {}\nfile {}\nkernel {}\nslab {}\n".format(
                40 * 1024 * 1024,
                10 * 1024 * 1024,
                8 * 1024 * 1024,
                2 * 1024 * 1024,
            ),
            encoding="utf-8",
        )
        seen_pids = []

        def fake_resolve(target):
            seen_pids.append(target)
            return str(fake_cgroup)

        module.resolve_cgroup_dir = fake_resolve
        module.proc_rss_kb = lambda target: 153280
        output = io.StringIO()
        old_env = dict(os.environ)
        os.environ.update(self.env)
        os.environ.pop("NO_COLOR", None)
        old_stdin = sys.stdin
        try:
            sys.stdin = io.StringIO("")
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
                rc = module.main(["scan", "0.05", "--headless", "--no-html"])
        finally:
            sys.stdin = old_stdin
            os.environ.clear()
            os.environ.update(old_env)
        self.assertEqual(rc, 0)
        summary = json.loads(output.getvalue().strip().splitlines()[-1])
        self.assertEqual(summary["pid"], pid)
        self.assertEqual(summary["rss_kb"], 153280)
        self.assertEqual(summary["rss_min_kb"], 153280)
        self.assertEqual(summary["rss_max_kb"], 153280)
        self.assertEqual(summary["cgroup_bytes"], 64 * 1024 * 1024)
        self.assertEqual(summary["cgroup_min_bytes"], 64 * 1024 * 1024)
        self.assertEqual(summary["anon_mib"], 40.0)
        self.assertEqual(summary["file_mib"], 10.0)
        self.assertEqual(summary["kernel_mib"], 8.0)
        self.assertEqual(summary["slab_mib"], 2.0)
        self.assertTrue(seen_pids)
        self.assertEqual(set(seen_pids), {pid})

        rc, plain = self.run_scan(["scan", "0.05"], tty=False)
        self.assertEqual(rc, 0)
        self.assertIn("t=0.0s cpu=", plain)
        self.assertNotIn("tinshell perf scan", plain)

    def parse_ndjson(self, output):
        lines = [line for line in output.splitlines() if line.strip()]
        records = [json.loads(line) for line in lines]
        self.assertTrue(records, "no NDJSON records")
        samples = [r for r in records if r.get("type") == "sample"]
        summaries = [r for r in records if r.get("type") == "summary"]
        self.assertEqual(len(summaries), 1)
        self.assertIs(records[-1], summaries[0])
        return records, samples, summaries[0]

    def check_html_balanced(self, src):
        void = {"meta", "br", "hr", "img", "input", "link"}

        class Parser(html.parser.HTMLParser):
            def __init__(self):
                super().__init__(convert_charrefs=True)
                self.stack = []
                self.err = []

            def handle_starttag(self, tag, attrs):
                if tag not in void:
                    self.stack.append(tag)

            def handle_endtag(self, tag):
                if tag in void:
                    return
                if not self.stack or self.stack[-1] != tag:
                    self.err.append(tag)
                else:
                    self.stack.pop()

        parser = Parser()
        parser.feed(src)
        parser.close()
        self.assertTrue(src.lstrip().lower().startswith("<!doctype html>"))
        self.assertEqual(parser.stack, [], src[:200])
        self.assertEqual(parser.err, [])

    def test_scan_headless_default_emits_single_summary_line(self):
        for tty in (True, False):
            for argv in (
                ["scan", "0.05", "--headless", "--no-html"],
                ["scan", "0.05", "--format", "json", "--no-html"],
            ):
                rc, output = self.run_scan(argv, tty=tty)
                self.assertEqual(rc, 0)
                self.assertNotIn("\x1b", output)
                lines = [line for line in output.splitlines() if line.strip()]
                self.assertEqual(len(lines), 1, output)
                summary = json.loads(lines[0])
                self.assertEqual(summary["type"], "summary")
                self.assertEqual(summary["reason"], "duration reached")
                self.assertGreaterEqual(summary["sample_count"], 1)
                self.assertEqual(summary["duration"], 0.05)
                self.assertGreater(summary["elapsed"], 0.0)
                self.assertIsNone(summary["html_path"])
                self.assertFalse((self.state / "tinshell" / "perf-scans").exists())
                for key in (
                    "cpu_avg", "cpu_peak", "host_cpu", "host_cpu_avg",
                    "host_cpu_peak", "host_load", "rss_kb", "rss_min_kb",
                    "rss_max_kb", "cgroup_bytes", "cgroup_min_bytes",
                    "cgroup_max_bytes", "anon_mib", "file_mib", "kernel_mib",
                    "slab_mib", "threads", "fds",
                    "voluntary_ctxt_switches_total",
                    "nonvoluntary_ctxt_switches_total", "run_delay_ms_total",
                    "journal_errors", "journal_error_delta",
                ):
                    self.assertIn(key, summary)
                self.assertNotIn("route_ping_ms", summary)
                self.assertNotIn("ipc_ping_ms", summary)

    def test_scan_samples_emits_ndjson_stream_plus_summary(self):
        for tty in (True, False):
            for argv in (
                ["scan", "0.05", "--headless", "--samples", "--no-html"],
                ["scan", "0.05", "--format", "json", "--samples", "--no-html"],
            ):
                rc, output = self.run_scan(argv, tty=tty)
                self.assertEqual(rc, 0)
                self.assertNotIn("\x1b", output)
                records, samples, summary = self.parse_ndjson(output)
                self.assertGreaterEqual(len(samples), 1)
                self.assertEqual(summary["reason"], "duration reached")
                self.assertEqual(summary["sample_count"], len(samples))
                self.assertIsNone(summary["html_path"])
                sample = samples[0]
                for key in (
                    "ts", "elapsed", "cpu_current", "cpu_avg", "cpu_peak",
                    "host_cpu", "host_load", "rss_kb", "cgroup_bytes",
                    "threads", "fds", "journal_errors",
                    "anon_mib", "file_mib", "kernel_mib", "slab_mib",
                    "voluntary_ctxt_switches", "nonvoluntary_ctxt_switches",
                    "voluntary_ctxt_switches_delta", "nonvoluntary_ctxt_switches_delta",
                    "run_delay_ms", "run_delay_ms_delta",
                ):
                    self.assertIn(key, sample)

    def test_scan_headless_writes_html_summary_path(self):
        out = self.tmp / "headless.html"
        rc, output = self.run_scan(["scan", "0.05", "--format", "json", "--out", str(out)])
        self.assertEqual(rc, 0)
        records, samples, summary = self.parse_ndjson(output)
        self.assertEqual(len(records), 1)
        self.assertEqual(samples, [])
        self.assertGreaterEqual(summary["sample_count"], 1)
        self.assertEqual(summary["html_path"], str(out.resolve()))
        self.assertTrue(out.exists())
        text = out.read_text(encoding="utf-8")
        self.assertIn("Memory breakdown", text)
        self.assertIn("Ctxt vol", text)
        self.assertIn("Run delay", text)
        self.check_html_balanced(text)

    def test_scan_html_report_uses_dark_theme_and_self_contained_assets(self):
        out = self.tmp / "dark.html"
        rc, output = self.run_scan(["scan", "0.05", "--headless", "--out", str(out)])
        self.assertEqual(rc, 0)
        text = out.read_text(encoding="utf-8")
        self.check_html_balanced(text)
        self.assertIn("color-scheme: dark", text)
        self.assertIn("background: #0e131b", text)
        self.assertIn("color: #e8eef5", text)
        self.assertIn("background: #151d28", text)
        self.assertIn("border: 1px solid #263244", text)
        self.assertIn("tbody tr:nth-child(even)", text)
        self.assertIn("tbody tr:hover", text)
        self.assertIn('class="cards"', text)
        self.assertEqual(text.count("<svg "), 2)
        self.assertIn('fill="#5aa2f5"', text)
        self.assertIn('stroke="#34d399"', text)
        self.assertIn('stroke="#2a3648"', text)
        self.assertIn('fill="#9fb0c4"', text)
        self.assertIn("<table>", text)
        self.assertIn("Per-second samples", text)
        self.assertNotIn("http://", text)
        self.assertNotIn("https://", text)
        self.assertNotIn("<link", text)
        self.assertNotIn("<script", text)

    def test_scan_no_html_and_format_text(self):
        rc, output = self.run_scan(["scan", "0.05", "--no-html"])
        self.assertEqual(rc, 0)
        self.assertIn("t=0.0s cpu=", output)
        self.assertNotIn(".html", output)
        self.assertFalse((self.state / "tinshell" / "perf-scans").exists())

        out = self.tmp / "text.html"
        rc, output = self.run_scan(["scan", "0.05", "--format", "text", "--out", str(out)])
        self.assertEqual(rc, 0)
        self.assertIn("t=0.0s cpu=", output)
        self.assertNotIn('"type":"sample"', output)
        self.assertTrue(out.exists())

    def test_scan_rejects_bad_new_arguments(self):
        for argv in (
            ("scan", "--headless", "--format", "text"),
            ("scan", "--samples"),
            ("scan", "--samples", "--format", "text"),
            ("scan", "--format", "xml"),
            ("scan", "--no-html", "--out", "/tmp/x.html"),
            ("scan", "--unit"),
            ("scan", "--unit", "bad unit"),
            ("scan", "--route"),
            ("scan", "--format", "json", "--format", "json"),
        ):
            result = self.run_cli(*argv)
            self.assertEqual(result.returncode, 2, argv)

    def test_scan_unit_missing_fails_cleanly_and_dev_override_allows_dev_unit(self):
        result = self.run_cli("scan", "--unit", "definitely-missing.service", "0.05", "--no-html")
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("Traceback", result.stderr)
        self.assertIn("definitely-missing.service", result.stderr)

        result = self.run_cli(
            "scan", "--unit", "dev-instance", "0.05", "--headless", "--no-html",
            extra_env={"TINSHELL_DEV": "1"},
        )
        self.assertNotEqual(result.returncode, 2)
        self.assertNotIn("development-isolation", result.stderr)
        self.assertIn("dev-instance.service", result.stderr)

        result = self.run_cli("scan", "--format", "json", "0.05", extra_env={"TINSHELL_DEV": "1"})
        self.assertEqual(result.returncode, 2)
        self.assertIn("development-isolation", result.stderr)

    def test_scan_unit_in_header_and_html(self):
        out = self.tmp / "unit.html"
        rc, output = self.run_scan(
            ["scan", "0.05", "--unit", "dev-unit", "--out", str(out)],
            tty=True,
            no_color=True,
        )
        self.assertEqual(rc, 0)
        self.assertIn("tinshell perf scan · dev-unit.service", output)
        self.assertIn("unit dev-unit.service", out.read_text(encoding="utf-8"))

    def test_scan_latency_adds_ping_latency_fields_and_summary_aggregates(self):
        out = self.tmp / "latency.html"
        rc, output = self.run_scan(
            [
                "scan", "0.05", "--headless", "--samples", "--latency",
                "--route", str(self.route), "--out", str(out),
            ]
        )
        self.assertEqual(rc, 0)
        records, samples, summary = self.parse_ndjson(output)
        sample = samples[0]
        self.assertIsInstance(sample["route_ping_ms"], int)
        ipc = sample["ipc_ping_ms"]
        self.assertEqual(set(ipc), {"dock", "promptd", "notifications", "clipboard"})
        for app, value in ipc.items():
            self.assertIsInstance(value, int, app)
        route = summary["route_ping_ms"]
        self.assertIsInstance(route["min"], int)
        self.assertIsInstance(route["max"], int)
        self.assertIsInstance(route["avg"], float)
        self.assertEqual(route["count"], len(samples))
        self.assertEqual(set(summary["ipc_ping_ms"]), set(IPC_APPS))
        for app, agg in summary["ipc_ping_ms"].items():
            self.assertIsInstance(agg["min"], int, app)
            self.assertEqual(agg["count"], len(samples), app)
        log = (self.tmp / "route.log").read_text(encoding="utf-8")
        for app in ("dock", "promptd", "notifications", "clipboard"):
            self.assertIn(f"--no-start {app} ping", log)
        self.assertTrue(out.exists())
        self.check_html_balanced(out.read_text(encoding="utf-8"))

    def test_scan_latency_missing_route_yields_null(self):
        rc, output = self.run_scan(
            ["scan", "0.05", "--headless", "--samples", "--no-html", "--latency",
             "--route", str(self.tmp / "no-such-route")]
        )
        self.assertEqual(rc, 0)
        _, samples, summary = self.parse_ndjson(output)
        sample = samples[0]
        self.assertIsNone(sample["route_ping_ms"])
        self.assertEqual(
            sample["ipc_ping_ms"],
            {"dock": None, "promptd": None, "notifications": None, "clipboard": None},
        )
        self.assertIsNone(summary["route_ping_ms"])
        self.assertEqual(
            summary["ipc_ping_ms"],
            {"dock": None, "promptd": None, "notifications": None, "clipboard": None},
        )


if __name__ == "__main__":
    unittest.main()
