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

            restore = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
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
            restore = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
            )
            self.assertEqual(restore.returncode, 0, restore.stderr)
            self.assertEqual(target.read_text(encoding="utf-8"), "original\n")
            self.assertEqual(target.stat().st_mode & 0o777, 0o640)

            manifest["version"] = 3
            manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
            unsupported = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
            )
            self.assertEqual(unsupported.returncode, 1)
            self.assertIn("unsupported shape", unsupported.stderr)

            manifest_path.write_text(json.dumps({"version": 2, "entries": [{"kind": "file"}]}), encoding="utf-8")
            malformed_entry = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
            )
            self.assertEqual(malformed_entry.returncode, 1)
            self.assertIn("unsupported shape", malformed_entry.stderr)

            manifest_path.write_text("{bad", encoding="utf-8")
            unreadable = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
            )
            self.assertEqual(unreadable.returncode, 1)
            self.assertIn("manifest unreadable", unreadable.stderr)

            manifest_path.unlink()
            missing = run(
                [sys.executable, str(SCRIPTS / "snapshot.py"), "restore", "--backup-dir", str(backup)]
            )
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
