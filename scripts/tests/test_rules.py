import importlib.util
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "gen-hypr-rules.py"
DATA = ROOT / "scripts" / "hypr-rules.json"


def load_module():
    spec = importlib.util.spec_from_file_location("gen_hypr_rules", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


class RulesGeneratorTests(unittest.TestCase):
    def setUp(self):
        self.module = load_module()
        self.data = json.loads(DATA.read_text(encoding="utf-8"))
        self.fragments = self.module.render_fragments(self.data)

    def test_fragment_names_match_fixed_width_order(self):
        names = sorted(name for name, _ in self.fragments)
        self.assertEqual(
            names,
            [
                "00-placeholder.lua",
                "005-shell.lua",
                "010-dock.lua",
                "020-launcher.lua",
                "030-notifications.lua",
                "040-keyboard.lua",
                "050-clipboard.lua",
                "060-promptd.lua",
                "070-session.lua",
                "080-notes.lua",
                "090-files.lua",
                "100-media.lua",
                "110-portal.lua",
                "120-annotate.lua",
            ],
        )

    def test_render_is_deterministic_and_passes_self_checks(self):
        self.assertEqual(self.fragments, self.module.render_fragments(self.data))
        self.assertEqual(self.module.self_consistency_problems(self.fragments), [])
        self.assertEqual(self.module.duplicate_key_problems(self.fragments), [])

    def test_fragments_use_v2_installed_commands_and_no_checkout_path(self):
        contents = {name: content for name, content in self.fragments}
        self.assertIn('bin .. "/" .. "tinshell-route launcher toggle"', contents["020-launcher.lua"])
        self.assertIn('bin .. "/" .. "tinshell-ensure-screengrab"', contents["010-dock.lua"])
        self.assertIn('hl.bind("SUPER + B", hl.dsp.exec_cmd(bin .. "/" .. "tinshell-restart-shell"))', contents["005-shell.lua"])
        self.assertIn('hl.bind("SUPER + SHIFT + B", hl.dsp.exec_cmd(bin .. "/" .. "tinshell-rebuild-restart"))', contents["005-shell.lua"])
        self.assertIn('bin .. "/" .. "tinshell-route notes fresh"', contents["080-notes.lua"])
        self.assertNotIn("ags -i", "\n".join(contents.values()))
        self.assertNotIn("/home/", "\n".join(contents.values()))
        self.assertNotIn("\bhl.", contents["00-placeholder.lua"])

    def test_window_rule_selectors_and_sizes_match_data(self):
        notes = dict(self.fragments)["080-notes.lua"]
        self.assertIn('match = { class = "^(io\\\\.Astal\\\\.notes)$" }', notes)
        self.assertIn("size = { notesW, notesH }", notes)
        self.assertIn('configMapSize("notes", 250, 250)', notes)
        self.assertIn('hl.on("hyprland.start", function()', dict(self.fragments)["005-shell.lua"])
        self.assertIn('namespace = "dock-.*"', dict(self.fragments)["010-dock.lua"])
        media = dict(self.fragments)["100-media.lua"]
        self.assertIn('match = { title = "^media-6$" }, move = { 560, 200 }', media)

    def test_fallbacks_match_crate_config_defaults(self):
        for owner in self.data["owners"]:
            for rule in owner.get("window", []):
                if "size" not in rule:
                    continue
                app = rule["size"]["app"]
                defaults = json.loads(
                    (ROOT / "crates" / f"tinshell-{app}" / "config.defaults.json").read_text(
                        encoding="utf-8"
                    )
                )
                window = defaults.get("window", {})
                width = window.get("width")
                height = window.get("height")
                if width is None:
                    width = window.get("defaultWidth")
                    height = window.get("defaultHeight")
                self.assertEqual(rule["size"]["fallback"], [width, height], app)

    def test_identity_names_exist_in_window_crate(self):
        window_source = (ROOT / "crates" / "tinshell-window" / "src" / "lib.rs").read_text(
            encoding="utf-8"
        )
        for name in (
            "dock-pill",
            "dock-menu",
            "dock-menu-scrim",
            "dock-corner",
            "launcher",
            "notifications-centre",
            "notifications-popup",
            "keyboard-main",
            "clipboard-picker",
            "promptd",
            "session-overlay",
            "io.Astal.notes",
            "io.Astal.files",
            "io.Astal.annotate",
            "io.Astal.media",
            "io.Astal.portal",
        ):
            self.assertIn(f'"{name}"', window_source)

    def test_duplicate_normalized_keys_fail_validation(self):
        data = json.loads(DATA.read_text(encoding="utf-8"))
        dock = next(owner for owner in data["owners"] if owner["owner"] == "dock")
        dock["bind"].append(
            {"keys": "SHIFT + 0 + SUPER", "dispatch": {"kind": "focus", "workspace": 10}}
        )
        with self.assertRaises(ValueError):
            self.module.validate_owner(dock)

    def test_duplicate_key_across_owners_fails_check(self):
        data = json.loads(DATA.read_text(encoding="utf-8"))
        dock = next(owner for owner in data["owners"] if owner["owner"] == "dock")
        dock["bind"].append(
            {"keys": "SHIFT + SUPER + V", "cmd": "tinshell-route clipboard toggle"}
        )
        with tempfile.TemporaryDirectory() as tmp:
            data_path = Path(tmp) / "rules.json"
            data_path.write_text(json.dumps(data), encoding="utf-8")
            result = subprocess.run(
                [sys.executable, str(SCRIPT), "--check", "--data", str(data_path), "--target", tmp],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn("already bound", result.stderr)

    def test_write_then_check_detects_stale_missing_and_extra_fragments(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "rules"
            write = subprocess.run(
                [sys.executable, str(SCRIPT), "--target", str(target)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(write.returncode, 0, write.stderr)
            check = subprocess.run(
                [sys.executable, str(SCRIPT), "--check", "--target", str(target)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(check.returncode, 0, check.stderr)
            (target / "010-dock.lua").write_text("stale\n", encoding="utf-8")
            stale = subprocess.run(
                [sys.executable, str(SCRIPT), "--check", "--target", str(target)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(stale.returncode, 1)
            self.assertIn("010-dock.lua: stale", stale.stderr)
            (target / "099-old.lua").write_text("-- old\n", encoding="utf-8")
            extra = subprocess.run(
                [sys.executable, str(SCRIPT), "--check", "--target", str(target)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(extra.returncode, 1)
            self.assertIn("099-old.lua", extra.stderr)
            rewrite = subprocess.run(
                [sys.executable, str(SCRIPT), "--target", str(target)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(rewrite.returncode, 0)
            self.assertFalse((target / "099-old.lua").exists())
            (target / "080-notes.lua").unlink()
            missing = subprocess.run(
                [sys.executable, str(SCRIPT), "--check", "--target", str(target)],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(missing.returncode, 1)
            self.assertIn("080-notes.lua: missing", missing.stderr)


if __name__ == "__main__":
    unittest.main()
