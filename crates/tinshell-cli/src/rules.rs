//! Hyprland rule and bind fragment generator.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

const PLACEHOLDER: &str = "00-placeholder.lua";
const ORDER_NOTE: &[&str] = &[
    "-- The compositor config requires this directory with a wildcard require.",
    "-- Files load in filename order and a later window rule overrides an earlier",
    "-- one for the same key.",
];
const BIND_NOTE: &[&str] = &[
    "-- A keybind is selected by modifier and key, not by declaration order.",
    "-- The check rejects a key declared twice.",
];
const START_NOTE: &[&str] =
    &["-- Commands run from the compositor start hook, not while the config loads."];

mod cli;
mod files;
mod render;
mod validate;

pub use cli::*;
use files::*;
use render::*;
use validate::*;
#[cfg(test)]
mod tests {
    use super::*;

    fn data_path() -> PathBuf {
        crate::common::tree_root().join("scripts/hypr-rules.json")
    }

    #[test]
    fn renders_fixed_width_fragments_and_placeholder() {
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        let mut names: Vec<String> = fragments.iter().map(|(name, _)| name.clone()).collect();
        names.sort();
        assert_eq!(
            names,
            vec![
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
            ]
        );
        assert!(fragments.iter().all(|(_, content)| content.ends_with('\n')));
        let placeholder = fragments
            .iter()
            .find(|(name, _)| name == PLACEHOLDER)
            .unwrap();
        assert!(!placeholder.1.contains("hl."));
    }

    #[test]
    fn render_is_deterministic_and_passes_self_checks() {
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        let second = render_fragments(&data).unwrap();
        assert_eq!(fragments, second);
        assert!(self_consistency_problems(&fragments).is_empty());
        assert!(duplicate_key_problems(&fragments).is_empty());
    }

    #[test]
    fn fragments_match_documented_bind_and_rule_shapes() {
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        let find = |name: &str| {
            fragments
                .iter()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, content)| content.clone())
                .unwrap()
        };
        let launcher = find("020-launcher.lua");
        assert!(launcher.contains("bin .. \"/\" .. \"tinshell-route launcher toggle\""));
        let dock = find("010-dock.lua");
        assert!(dock.contains("bin .. \"/\" .. \"tinshell-ensure-screengrab\""));
        assert!(dock.contains("namespace = \"dock-.*\""));
        let notes = find("080-notes.lua");
        assert!(notes.contains("class = \"^(io\\\\.Astal\\\\.notes)$\""));
        assert!(notes.contains("configMapSize(\"notes\", 250, 250)"));
        let shell = find("005-shell.lua");
        assert!(shell.contains("hl.on(\"hyprland.start\", function()"));
        let media = find("100-media.lua");
        assert!(media.contains("match = { title = \"^media-6$\" }, move = { 560, 200 }"));
    }

    #[test]
    fn duplicate_normalized_keys_fail_validation() {
        let mut data: Value =
            serde_json::from_str(&fs::read_to_string(data_path()).unwrap()).unwrap();
        let owners = data
            .get_mut("owners")
            .and_then(Value::as_array_mut)
            .unwrap();
        let dock = owners
            .iter_mut()
            .find(|owner| owner.get("owner").and_then(Value::as_str) == Some("dock"))
            .unwrap();
        dock.get_mut("bind")
            .and_then(Value::as_array_mut)
            .unwrap()
            .push(serde_json::json!({
                "keys": "SHIFT + 0 + SUPER",
                "dispatch": {"kind": "focus", "workspace": 10}
            }));
        let error = validate_owner(dock).unwrap_err();
        assert!(error.contains("duplicate bind"));
    }

    #[test]
    fn write_then_check_detects_stale_missing_and_extra_fragments() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-rules-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = dir.join("rules");
        let data = load_data(&data_path()).unwrap();
        let fragments = render_fragments(&data).unwrap();
        write_fragments(&target, &fragments).unwrap();
        assert!(local_problems(&target, &fragments).is_empty());
        fs::write(target.join("010-dock.lua"), b"stale\n").unwrap();
        let stale = local_problems(&target, &fragments);
        assert!(
            stale
                .iter()
                .any(|problem| problem.contains("010-dock.lua: stale"))
        );
        fs::write(target.join("099-old.lua"), b"-- old\n").unwrap();
        let extra = local_problems(&target, &fragments);
        assert!(extra.iter().any(|problem| problem.contains("099-old.lua")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_key_across_owners_is_reported() {
        let fragments = vec![
            (
                "010-dock.lua".to_string(),
                "hl.bind(\"SUPER + SHIFT + V\", hl.dsp.exec_cmd(bin .. \"/\" .. \"x\"))\n"
                    .to_string(),
            ),
            (
                "050-clipboard.lua".to_string(),
                "hl.bind(\"SHIFT + SUPER + V\", hl.dsp.exec_cmd(bin .. \"/\" .. \"y\"))\n"
                    .to_string(),
            ),
        ];
        let problems = duplicate_key_problems(&fragments);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("already bound"));
    }
}
