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
    def test_create_and_restore_files_symlinks_and_absent_paths(self):
        with tempfile.TemporaryDirectory() as tmp_name:
            tmp = Path(tmp_name)
            installed = tmp / "installed"
            installed.mkdir()
            regular = installed / "route"
            regular.write_text("v1\n", encoding="utf-8")
            os.chmod(regular, 0o750)
            link = installed / "link"
            os.symlink("/old/target", link)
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

            dry = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup), "--dry-run"]
            )
            self.assertEqual(dry.returncode, 0, dry.stderr)
            self.assertEqual(regular.read_text(encoding="utf-8"), "v2\n")

            restore = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
            )
            self.assertEqual(restore.returncode, 0, restore.stderr)
            self.assertEqual(regular.read_text(encoding="utf-8"), "v1\n")
            self.assertEqual(regular.stat().st_mode & 0o777, 0o750)
            self.assertEqual(os.readlink(link), "/old/target")
            self.assertFalse(absent.exists())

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
            restore = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
            )
            self.assertEqual(restore.returncode, 1)
            self.assertIn("digest mismatch", restore.stderr)


class PalettePinTests(unittest.TestCase):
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
