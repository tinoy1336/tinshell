import hashlib
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"


def run(cmd, cwd=None, env=None):
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, check=False)


class PathGateTests(unittest.TestCase):
    def make_repo(self, tmp: Path):
        result = run(["git", "init", "-q"], cwd=tmp)
        self.assertEqual(result.returncode, 0, result.stderr)
        run(["git", "config", "user.email", "test@example.com"], cwd=tmp)
        run(["git", "config", "user.name", "Test"], cwd=tmp)

    def track(self, tmp: Path, files: dict):
        for rel, content in files.items():
            path = tmp / rel
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content, encoding="utf-8")
        result = run(["git", "add", "."], cwd=tmp)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_clean_repository_passes(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            self.make_repo(tmp)
            self.track(
                tmp,
                {
                    "README.md": "Paths: ~, $HOME, __HOME__, /etc, /usr, /var, /tmp, relative/file\n",
                    "scripts/tool.sh": "#!/usr/bin/env bash\necho \"$HOME/x\"\n",
                },
            )
            result = run([sys.executable, str(SCRIPTS / "check-paths.py"), "--root", str(tmp)])
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("0 hit(s)", result.stdout)

    def test_detectors_report_hits_and_allowlist_supports_exception(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            self.make_repo(tmp)
            self.track(
                tmp,
                {
                    "doc.md": "\n".join(
                        [
                            "/home/" + "alice/notes",
                            "~/" + "dev/tinshell/file",
                            "/run/user/" + "1000/socket",
                            "/home/" + "1234/file",
                        ]
                    )
                    + "\n",
                    ".portability-allow.txt": "doc.md:1|foreign-home|generated sample\n",
                },
            )
            result = run([sys.executable, str(SCRIPTS / "check-paths.py"), "--root", str(tmp)])
            self.assertEqual(result.returncode, 1)
            self.assertIn("doc.md:2: D2 checkout-location", result.stdout)
            self.assertIn("doc.md:3: D3 runtime-id", result.stdout)
            self.assertIn("doc.md:4: D4 foreign-uid-home", result.stdout)
            self.assertNotIn("doc.md:1:", result.stdout)
            self.assertIn("1 accepted", result.stdout)

    def test_stale_allowlist_entry_is_reported(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            self.make_repo(tmp)
            self.track(tmp, {"doc.md": "clean\n", ".portability-allow.txt": "doc.md:1|foreign-home|unused\n"})
            result = run([sys.executable, str(SCRIPTS / "check-paths.py"), "--root", str(tmp)])
            self.assertEqual(result.returncode, 0)
            self.assertIn("stale .portability-allow.txt entry", result.stdout)


class BuildStampTests(unittest.TestCase):
    def test_write_check_reports_changed_added_and_removed_sources(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            root = tmp / "repo"
            stamp = tmp / "stamp.json"
            (root / "crates" / "demo" / "src").mkdir(parents=True)
            (root / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
            (root / "Cargo.lock").write_text("version = 3\n", encoding="utf-8")
            (root / "crates" / "demo" / "Cargo.toml").write_text("[package]\n", encoding="utf-8")
            lib = root / "crates" / "demo" / "src" / "lib.rs"
            lib.write_text("pub fn a() {}\n", encoding="utf-8")

            write = run(
                [
                    sys.executable,
                    str(SCRIPTS / "build_stamp.py"),
                    "write",
                    "--root",
                    str(root),
                    "--stamp",
                    str(stamp),
                ]
            )
            self.assertEqual(write.returncode, 0, write.stderr)
            check = run(
                [
                    sys.executable,
                    str(SCRIPTS / "build_stamp.py"),
                    "check",
                    "--root",
                    str(root),
                    "--stamp",
                    str(stamp),
                ]
            )
            self.assertEqual(check.returncode, 0, check.stderr)

            lib.write_text("pub fn b() {}\n", encoding="utf-8")
            changed = run(
                [
                    sys.executable,
                    str(SCRIPTS / "build_stamp.py"),
                    "check",
                    "--root",
                    str(root),
                    "--stamp",
                    str(stamp),
                ]
            )
            self.assertEqual(changed.returncode, 1)
            self.assertIn("changed: crates/demo/src/lib.rs", changed.stderr)

            extra = root / "crates" / "demo" / "src" / "extra.rs"
            extra.write_text("pub fn c() {}\n", encoding="utf-8")
            added = run(
                [
                    sys.executable,
                    str(SCRIPTS / "build_stamp.py"),
                    "check",
                    "--root",
                    str(root),
                    "--stamp",
                    str(stamp),
                ]
            )
            self.assertEqual(added.returncode, 1)
            self.assertIn("added: crates/demo/src/extra.rs", added.stderr)

            extra.unlink()
            lib.unlink()
            removed = run(
                [
                    sys.executable,
                    str(SCRIPTS / "build_stamp.py"),
                    "check",
                    "--root",
                    str(root),
                    "--stamp",
                    str(stamp),
                ]
            )
            self.assertEqual(removed.returncode, 1)
            self.assertIn("removed: crates/demo/src/lib.rs", removed.stderr)

            missing = run(
                [
                    sys.executable,
                    str(SCRIPTS / "build_stamp.py"),
                    "check",
                    "--root",
                    str(root),
                    "--stamp",
                    str(tmp / "absent.json"),
                ]
            )
            self.assertEqual(missing.returncode, 1)
            self.assertIn("build stamp missing", missing.stderr)


    def test_crate_asset_changes_invalidate_the_stamp(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            root = tmp / "repo"
            stamp = tmp / "stamp.json"
            asset = root / "crates" / "demo" / "assets" / "image.png"
            asset.parent.mkdir(parents=True)
            (root / "crates" / "demo" / "src").mkdir(parents=True)
            (root / "crates" / "demo" / "Cargo.toml").write_text("[package]\n", encoding="utf-8")
            (root / "crates" / "demo" / "src" / "lib.rs").write_text("pub fn a() {}\n", encoding="utf-8")
            asset.write_bytes(b"one")
            write = run([sys.executable, str(SCRIPTS / "build_stamp.py"), "write", "--root", str(root), "--stamp", str(stamp)])
            self.assertEqual(write.returncode, 0, write.stderr)
            asset.write_bytes(b"two")
            check = run([sys.executable, str(SCRIPTS / "build_stamp.py"), "check", "--root", str(root), "--stamp", str(stamp)])
            self.assertEqual(check.returncode, 1)
            self.assertIn("changed: crates/demo/assets/image.png", check.stderr)

class SnapshotTests(unittest.TestCase):
    def restore_snapshot(self, backup, targets, extra=()):
        command = [
            sys.executable,
            str(SCRIPTS / "snapshot.py"),
            "restore",
            "--backup-dir",
            str(backup),
        ]
        for target in targets:
            command.extend(["--path", str(target)])
        command.extend(extra)
        return run(command)

    def test_create_and_restore_files_symlinks_and_absent_paths(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            installed = tmp / "installed"
            installed.mkdir()
            regular = installed / "route"
            regular.write_text("v1\n", encoding="utf-8")
            os.chmod(regular, 0o750)
            old_file_ns = 1_600_000_000_123_456_789
            os.utime(regular, ns=(old_file_ns, old_file_ns))
            link = installed / "link"
            os.symlink("/old/target", link)
            old_link_ns = 1_610_000_000_987_654_321
            os.utime(link, ns=(old_link_ns, old_link_ns), follow_symlinks=False)
            absent = installed / "missing"

            backup = tmp / "backup"
            create = run(
                [
                    sys.executable,
                    str(SCRIPTS / "snapshot.py"),
                    "create",
                    "--backup-dir",
                    str(backup),
                    "--path",
                    str(regular),
                    "--path",
                    str(link),
                    "--path",
                    str(absent),
                ]
            )
            self.assertEqual(create.returncode, 0, create.stderr)

            regular.write_text("v2\n", encoding="utf-8")
            link.unlink()
            os.symlink("/new/target", link)
            absent.write_text("created\n", encoding="utf-8")

            targets = [regular, link, absent]
            dry = self.restore_snapshot(backup, targets, ["--link-root", "/old", "--dry-run"])
            self.assertEqual(dry.returncode, 0, dry.stderr)
            self.assertEqual(regular.read_text(encoding="utf-8"), "v2\n")

            restore = self.restore_snapshot(backup, targets, ["--link-root", "/old"])
            self.assertEqual(restore.returncode, 0, restore.stderr)
            self.assertEqual(regular.read_text(encoding="utf-8"), "v1\n")
            self.assertEqual(regular.stat().st_mode & 0o777, 0o750)
            self.assertEqual(regular.stat().st_mtime_ns, old_file_ns)
            self.assertEqual(os.readlink(link), "/old/target")
            self.assertEqual(link.lstat().st_mtime_ns, old_link_ns)
            self.assertFalse(absent.exists())

    def test_restore_removes_created_dirs_and_keeps_preexisting_and_unrelated(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            root = tmp / "root"
            keepdir = root / "keepdir"
            keepdir.mkdir(parents=True)
            existing = keepdir / "existing.txt"
            existing.write_text("old\n", encoding="utf-8")
            unrelated = root / "unrelated"
            unrelated.mkdir()
            (unrelated / "keep.txt").write_text("keep\n", encoding="utf-8")

            chain_target = root / "created" / "a" / "b" / "new.txt"
            pre_new_target = keepdir / "newsub" / "new.txt"
            nonempty_target = root / "nonempty" / "new" / "new.txt"
            backup = tmp / "backup"
            create = run(
                [
                    sys.executable,
                    str(SCRIPTS / "snapshot.py"),
                    "create",
                    "--backup-dir",
                    str(backup),
                    "--path",
                    str(existing),
                    "--path",
                    str(chain_target),
                    "--path",
                    str(pre_new_target),
                    "--path",
                    str(nonempty_target),
                ]
            )
            self.assertEqual(create.returncode, 0, create.stderr)
            manifest = json.loads((backup / "manifest.json").read_text(encoding="utf-8"))
            self.assertEqual(manifest["version"], 2)
            created = set(manifest["created_dirs"])
            self.assertIn(str(root / "created"), created)
            self.assertIn(str(root / "created" / "a" / "b"), created)
            self.assertIn(str(keepdir / "newsub"), created)
            self.assertIn(str(root / "nonempty"), created)
            self.assertNotIn(str(root), created)
            self.assertNotIn(str(keepdir), created)

            existing.write_text("changed\n", encoding="utf-8")
            for target in (chain_target, pre_new_target, nonempty_target):
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text("created\n", encoding="utf-8")
            (root / "nonempty" / "other.txt").write_text("unrelated\n", encoding="utf-8")

            restore = self.restore_snapshot(
                backup, [existing, chain_target, pre_new_target, nonempty_target]
            )
            self.assertEqual(restore.returncode, 0, restore.stderr)
            self.assertEqual(existing.read_text(encoding="utf-8"), "old\n")
            self.assertFalse((root / "created").exists())
            self.assertTrue(keepdir.is_dir())
            self.assertFalse((keepdir / "newsub").exists())
            self.assertTrue((root / "nonempty").is_dir())
            self.assertFalse((root / "nonempty" / "new").exists())
            self.assertEqual((root / "nonempty" / "other.txt").read_text(encoding="utf-8"), "unrelated\n")
            self.assertEqual((unrelated / "keep.txt").read_text(encoding="utf-8"), "keep\n")

    def test_restore_accepts_v1_manifest_and_refuses_bad_manifests(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            target = tmp / "file"
            target.write_text("original\n", encoding="utf-8")
            os.chmod(target, 0o640)
            backup = tmp / "backup"
            create = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "create", "--backup-dir", str(backup), "--path", str(target)]
            )
            self.assertEqual(create.returncode, 0, create.stderr)

            manifest_path = backup / "manifest.json"
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
            manifest["version"] = 1
            manifest.pop("created_dirs", None)
            for entry in manifest["entries"]:
                entry.pop("mtime_ns", None)
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            target.write_text("changed\n", encoding="utf-8")
            restore = self.restore_snapshot(backup, [target])
            self.assertEqual(restore.returncode, 0, restore.stderr)
            self.assertEqual(target.read_text(encoding="utf-8"), "original\n")
            self.assertEqual(target.stat().st_mode & 0o777, 0o640)

            manifest["version"] = 3
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            unsupported = self.restore_snapshot(backup, [target])
            self.assertEqual(unsupported.returncode, 1)
            self.assertIn("unsupported shape", unsupported.stderr)

            manifest_path.write_text(json.dumps({"version": 2, "entries": [{"kind": "file"}]}), encoding="utf-8")
            malformed_entry = self.restore_snapshot(backup, [target])
            self.assertEqual(malformed_entry.returncode, 1)
            self.assertIn("unsupported shape", malformed_entry.stderr)

            manifest_path.write_text("{bad", encoding="utf-8")
            unreadable = self.restore_snapshot(backup, [target])
            self.assertEqual(unreadable.returncode, 1)
            self.assertIn("manifest unreadable", unreadable.stderr)

            manifest_path.unlink()
            missing = self.restore_snapshot(backup, [target])
            self.assertEqual(missing.returncode, 1)
            self.assertIn("manifest missing", missing.stderr)

    def test_tampered_backup_blob_fails_restore(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            target = tmp / "file"
            target.write_text("original\n", encoding="utf-8")
            backup = tmp / "backup"
            create = run(
                [
                    sys.executable,
                    str(SCRIPTS / "snapshot.py"),
                    "create",
                    "--backup-dir",
                    str(backup),
                    "--path",
                    str(target),
                ]
            )
            self.assertEqual(create.returncode, 0)
            for blob in backup.glob("*.blob"):
                blob.write_text("tampered\n", encoding="utf-8")
            restore = self.restore_snapshot(backup, [target])
            self.assertEqual(restore.returncode, 1)
            self.assertIn("digest mismatch", restore.stderr)

    def test_hostile_manifest_is_rejected_before_writes(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            allowed = tmp / "allowed"
            allowed.write_text("original\n", encoding="utf-8")
            outside = tmp / "outside"
            outside.write_text("outside\n", encoding="utf-8")
            link_root = tmp / "repo"
            link_root.mkdir()
            backup = tmp / "backup"
            create = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "create", "--backup-dir", str(backup), "--path", str(allowed)]
            )
            self.assertEqual(create.returncode, 0, create.stderr)
            manifest_path = backup / "manifest.json"
            base = json.loads(manifest_path.read_text(encoding="utf-8"))

            def fresh():
                return json.loads(json.dumps(base))

            def assert_rejected(manifest, needle):
                allowed.write_text("changed\n", encoding="utf-8")
                manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
                result = self.restore_snapshot(backup, [allowed], ["--link-root", str(link_root)])
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn(needle, result.stderr)
                self.assertEqual(allowed.read_text(encoding="utf-8"), "changed\n")
                self.assertEqual(outside.read_text(encoding="utf-8"), "outside\n")

            manifest = fresh()
            manifest["entries"][0]["path"] = str(outside)
            assert_rejected(manifest, "outside allowed targets")

            manifest = fresh()
            manifest["entries"][0]["path"] = "../outside"
            assert_rejected(manifest, "not absolute")

            manifest = fresh()
            manifest["entries"][0]["backup"] = "/etc/passwd"
            assert_rejected(manifest, "invalid backup name")

            manifest = fresh()
            manifest["entries"][0]["backup"] = "../0000.blob"
            assert_rejected(manifest, "invalid backup name")

            manifest = fresh()
            entry = manifest["entries"][0]
            entry["kind"] = "symlink"
            entry["target"] = "/etc/passwd"
            entry.pop("backup", None)
            entry.pop("sha256", None)
            assert_rejected(manifest, "outside allowed link roots")

            manifest = fresh()
            entry = manifest["entries"][0]
            entry["kind"] = "symlink"
            entry["target"] = "../../etc/passwd"
            entry.pop("backup", None)
            entry.pop("sha256", None)
            assert_rejected(manifest, "escapes its directory")

            manifest = fresh()
            manifest["entries"][0]["mode"] = 0o4755
            assert_rejected(manifest, "special permission bits")

            manifest = fresh()
            manifest["created_dirs"] = [str(outside)]
            assert_rejected(manifest, "created directory is outside allowed targets")

            manifest = fresh()
            manifest["created_dirs"] = ["/"]
            assert_rejected(manifest, "created directory is invalid")

            manifest = fresh()
            manifest["created_dirs"] = [str(allowed)]
            assert_rejected(manifest, "matches an allowed target")

            manifest = fresh()
            manifest["entries"][0]["mode"] = 0o666
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            allowed.write_text("changed\n", encoding="utf-8")
            clamped = self.restore_snapshot(backup, [allowed], ["--link-root", str(link_root)])
            self.assertEqual(clamped.returncode, 0, clamped.stderr)
            self.assertEqual(allowed.stat().st_mode & 0o777, 0o644)

            manifest_path.write_text(json.dumps(base), encoding="utf-8")
            os.chmod(manifest_path, 0o666)
            allowed.write_text("changed\n", encoding="utf-8")
            writable_manifest = self.restore_snapshot(backup, [allowed], ["--link-root", str(link_root)])
            self.assertEqual(writable_manifest.returncode, 1)
            self.assertIn("manifest is group or world writable", writable_manifest.stderr)
            self.assertEqual(allowed.read_text(encoding="utf-8"), "changed\n")
            os.chmod(manifest_path, 0o600)

            os.chmod(backup, 0o777)
            writable_dir = self.restore_snapshot(backup, [allowed], ["--link-root", str(link_root)])
            self.assertEqual(writable_dir.returncode, 1)
            self.assertIn("backup directory is group or world writable", writable_dir.stderr)
            os.chmod(backup, 0o700)

            blob = backup / "0000.blob"
            real_blob = tmp / "victim-blob"
            real_blob.write_bytes(blob.read_bytes())
            blob.unlink()
            blob.symlink_to(real_blob)
            symlink_blob = self.restore_snapshot(backup, [allowed], ["--link-root", str(link_root)])
            self.assertEqual(symlink_blob.returncode, 1)
            self.assertIn("backup file unreadable", symlink_blob.stderr)
            self.assertEqual(allowed.read_text(encoding="utf-8"), "changed\n")
            blob.unlink()
            blob.write_bytes(real_blob.read_bytes())
            os.chmod(blob, 0o600)

            victim_manifest = tmp / "victim-manifest.json"
            victim_manifest.write_text(json.dumps(base), encoding="utf-8")
            manifest_path.unlink()
            manifest_path.symlink_to(victim_manifest)
            symlink_manifest = self.restore_snapshot(backup, [allowed], ["--link-root", str(link_root)])
            self.assertEqual(symlink_manifest.returncode, 1)
            self.assertEqual(allowed.read_text(encoding="utf-8"), "changed\n")
            manifest_path.unlink()
            manifest_path.write_text(json.dumps(base), encoding="utf-8")
            os.chmod(manifest_path, 0o600)

            backup_link = tmp / "backup-link"
            backup_link.symlink_to(backup)
            link_result = run(
                [
                    sys.executable,
                    str(SCRIPTS / "snapshot.py"),
                    "restore",
                    "--backup-dir",
                    str(backup_link),
                    "--path",
                    str(allowed),
                    "--link-root",
                    str(link_root),
                ]
            )
            self.assertEqual(link_result.returncode, 1)
            self.assertIn("contains a symlink", link_result.stderr)
            self.assertEqual(allowed.read_text(encoding="utf-8"), "changed\n")

    def test_create_refuses_preexisting_symlinks_and_uses_owner_only_files(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            target = tmp / "target"
            target.write_text("original\n", encoding="utf-8")
            victim = tmp / "victim"
            victim.write_text("secret\n", encoding="utf-8")

            backup = tmp / "backup"
            backup.mkdir()
            (backup / "0000.blob").symlink_to(victim)
            create = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "create", "--backup-dir", str(backup), "--path", str(target)]
            )
            self.assertEqual(create.returncode, 1)
            self.assertIn("could not create", create.stderr)
            self.assertEqual(victim.read_text(encoding="utf-8"), "secret\n")
            self.assertFalse((backup / "manifest.json").exists())

            backup_manifest = tmp / "backup-manifest"
            backup_manifest.mkdir()
            (backup_manifest / "manifest.json").symlink_to(victim)
            create_manifest = run(
                [
                    sys.executable,
                    str(SCRIPTS / "snapshot.py"),
                    "create",
                    "--backup-dir",
                    str(backup_manifest),
                    "--path",
                    str(target),
                ]
            )
            self.assertEqual(create_manifest.returncode, 1)
            self.assertIn("could not create", create_manifest.stderr)
            self.assertEqual(victim.read_text(encoding="utf-8"), "secret\n")

            fresh = tmp / "fresh"
            create_fresh = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "create", "--backup-dir", str(fresh), "--path", str(target)]
            )
            self.assertEqual(create_fresh.returncode, 0, create_fresh.stderr)
            self.assertEqual(fresh.stat().st_mode & 0o777, 0o700)
            self.assertEqual((fresh / "0000.blob").stat().st_mode & 0o777, 0o600)
            self.assertEqual((fresh / "manifest.json").stat().st_mode & 0o777, 0o600)

            writable = tmp / "writable"
            writable.mkdir()
            os.chmod(writable, 0o777)
            create_writable = run(
                [
                    sys.executable,
                    str(SCRIPTS / "snapshot.py"),
                    "create",
                    "--backup-dir",
                    str(writable),
                    "--path",
                    str(target),
                ]
            )
            self.assertEqual(create_writable.returncode, 1)
            self.assertIn("backup directory is group or world writable", create_writable.stderr)
            self.assertFalse((writable / "manifest.json").exists())

            link_target = tmp / "real-backup"
            link_target.mkdir()
            backup_link = tmp / "backup-link"
            backup_link.symlink_to(link_target)
            create_link = run(
                [
                    sys.executable,
                    str(SCRIPTS / "snapshot.py"),
                    "create",
                    "--backup-dir",
                    str(backup_link),
                    "--path",
                    str(target),
                ]
            )
            self.assertEqual(create_link.returncode, 1)
            self.assertIn("contains a symlink", create_link.stderr)
            self.assertFalse((link_target / "manifest.json").exists())

    def test_restore_never_removes_symlinked_created_dir(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            target = tmp / "created" / "file"
            backup = tmp / "backup"
            create = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "create", "--backup-dir", str(backup), "--path", str(target)]
            )
            self.assertEqual(create.returncode, 0, create.stderr)
            outside = tmp / "outside-dir"
            outside.mkdir()
            keep = outside / "keep.txt"
            keep.write_text("keep\n", encoding="utf-8")
            (tmp / "created").symlink_to(outside)
            restore = self.restore_snapshot(backup, [target])
            self.assertEqual(restore.returncode, 0, restore.stderr)
            self.assertTrue((tmp / "created").is_symlink())
            self.assertEqual(keep.read_text(encoding="utf-8"), "keep\n")


class TestIsolationGateTests(unittest.TestCase):
    def run_gate(self, root: Path):
        return run([sys.executable, str(SCRIPTS / "tests" / "check_test_isolation.py"), "--root", str(root)])

    def test_clean_tests_and_production_code_pass(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            root = Path(tmp_name)
            src = root / "crates" / "demo" / "src"
            src.mkdir(parents=True)
            (src / "lib.rs").write_text(
                "pub fn live() { let _ = std::process::Command::new(\"wl-copy\"); }\n"
                "#[cfg(test)]\nmod tests {\n"
                "    #[test]\n    fn uses_injected_runner() { let _ = std::process::Command::new(\"timeout\"); }\n"
                "}\n",
                encoding="utf-8",
            )
            scripts_tests = root / "scripts" / "tests"
            scripts_tests.mkdir(parents=True)
            (scripts_tests / "sample.sh").write_text(
                "#!/usr/bin/env bash\ncat >\"$tmp/bin/notify-send\" <<'EOF'\n#!/bin/sh\nexit 0\nEOF\n",
                encoding="utf-8",
            )
            result = self.run_gate(root)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("0 hit(s)", result.stdout)

    def test_direct_live_tool_and_socket_hits_fail(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            root = Path(tmp_name)
            src = root / "crates" / "demo" / "src"
            src.mkdir(parents=True)
            (src / "lib.rs").write_text(
                "#[cfg(test)]\nmod tests {\n"
                "    #[test]\n    fn bad() { let _ = std::process::Command::new(\"notify-send\"); }\n"
                "}\n",
                encoding="utf-8",
            )
            (src / "flow_tests.rs").write_text(
                "#[test]\nfn bad() { let _ = tinshell_ipc::send_call(\"/run/tinshell/applets.sock\", 1, call); }\n"
                "#[test]\nfn bad_prompt() { let _ = send_call(\"promptd.sock\", 1, call); }\n",
                encoding="utf-8",
            )
            scripts_tests = root / "scripts" / "tests"
            scripts_tests.mkdir(parents=True)
            (scripts_tests / "sample.sh").write_text("systemctl --user restart tinshell-shell\n", encoding="utf-8")
            result = self.run_gate(root)
            self.assertEqual(result.returncode, 1)
            self.assertIn("lib.rs:4: live-tool: direct notify-send spawn in test", result.stderr)
            self.assertIn("flow_tests.rs:2: live-socket: live runtime socket in test", result.stderr)
            self.assertIn("flow_tests.rs:4: live-socket: live runtime socket in test", result.stderr)
            self.assertIn("sample.sh:1: live-tool: direct systemctl invocation in test", result.stderr)


class PalettePinTests(unittest.TestCase):
    def test_committed_palette_matches_pin_digest(self):
        pin = json.loads((SCRIPTS / "palette" / "pin.json").read_text(encoding="utf-8"))
        palette = (SCRIPTS / "palette" / "palette.json").read_bytes()
        self.assertEqual(hashlib.sha256(palette).hexdigest(), pin["palette"]["sha256"])

    def test_pin_check_accepts_repo_pin_and_rejects_bad_shapes(self):
        pin = SCRIPTS / "palette" / "pin.json"
        good = run([sys.executable, str(SCRIPTS / "lib" / "palette_pin_check.py"), str(pin)])
        self.assertEqual(good.returncode, 0, good.stderr)
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            bad = tmp / "bad.json"
            bad.write_text('{"renderer":{"package":"x","version":"1"},"palette":{"revision":"1","sha256":"short"}}')
            result = run([sys.executable, str(SCRIPTS / "lib" / "palette_pin_check.py"), str(bad)])
            self.assertEqual(result.returncode, 2)
            broken = tmp / "broken.json"
            broken.write_text("{bad")
            result = run([sys.executable, str(SCRIPTS / "lib" / "palette_pin_check.py"), str(broken)])
            self.assertEqual(result.returncode, 2)


if __name__ == "__main__":
    unittest.main()
