//! Deployment rules for files under of the greeter directory and greetd
//! payload paths.
//!
//! The live greeter config is a seed: deploy writes it when absent and keeps
//! an existing file unless forced. Config defaults, schema mirrors and payload
//! files (greetd config, compositor config, handoff script, PAM stack) are
//! replaced on every deploy because those readers have no merge channel.

use std::path::{Path, PathBuf};

/// greetd daemon config deployed as a payload.
pub const GREETD_CONFIG_PATH: &str = "/etc/greetd/config.toml";
/// Greeter compositor config deployed as a payload.
pub const GREETER_LUA_PATH: &str = "/etc/greetd/greeter.lua";
/// Login handoff script deployed as a payload.
pub const HANDOFF_SCRIPT_PATH: &str = "/etc/greetd/greeter-handoff.sh";
/// PAM stack for greetd deployed as a payload.
pub const PAM_GREETD_PATH: &str = "/etc/pam.d/greetd";
/// Installed greeter login entry point.
pub const GREETER_BUNDLE_PATH: &str = "/etc/greetd/tinshell-greeter.sh";
/// Stamp sidecar beside the installed greeter entry.
pub const GREETER_BUNDLE_STAMP_PATH: &str = "/etc/greetd/tinshell-greeter.sh.stamp.json";

/// Outcome of one config seed step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeedOutcome {
    Created,
    Preserved,
    Replaced,
}

/// Seed `destination` from `source`. An existing file is preserved unless
/// `force` is true; a replaced or created file is written atomically.
pub fn seed_config(source: &Path, destination: &Path, force: bool) -> std::io::Result<SeedOutcome> {
    seed_config_with_superseded(source, destination, force).map(|(outcome, _)| outcome)
}

/// Seed a config and return the bytes of the replaced file, when one existed,
/// so the caller can report the superseded digest.
pub fn seed_config_with_superseded(
    source: &Path,
    destination: &Path,
    force: bool,
) -> std::io::Result<(SeedOutcome, Option<Vec<u8>>)> {
    if destination.exists() && !force {
        return Ok((SeedOutcome::Preserved, None));
    }
    let bytes = std::fs::read(source)?;
    let superseded = if destination.exists() {
        Some(std::fs::read(destination)?)
    } else {
        None
    };
    tinshell_fs::write_atomic(destination, &bytes)?;
    Ok((
        if superseded.is_some() {
            SeedOutcome::Replaced
        } else {
            SeedOutcome::Created
        },
        superseded,
    ))
}

/// Outcome of replacing one payload file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadOutcome {
    Created,
    Replaced { superseded: Vec<u8> },
}

/// Replace one payload file atomically and return the superseded bytes.
pub fn replace_payload(source: &Path, destination: &Path) -> std::io::Result<PayloadOutcome> {
    let bytes = std::fs::read(source)?;
    let superseded = if destination.exists() {
        Some(std::fs::read(destination)?)
    } else {
        None
    };
    tinshell_fs::write_atomic(destination, &bytes)?;
    Ok(match superseded {
        Some(superseded) => PayloadOutcome::Replaced { superseded },
        None => PayloadOutcome::Created,
    })
}

/// Outcome of refreshing the deployed dock config mirror.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MirrorOutcome {
    Refreshed,
    KeptUnreadable { source: PathBuf },
}

/// Copy the live dock config over the deployed mirror. The mirror is always
/// replaced when its source is readable and left untouched when it is not.
pub fn mirror_dock_config(source: &Path, destination: &Path) -> MirrorOutcome {
    match std::fs::read(source) {
        Ok(bytes) => match tinshell_fs::write_atomic(destination, &bytes) {
            Ok(()) => MirrorOutcome::Refreshed,
            Err(_) => MirrorOutcome::KeptUnreadable {
                source: source.to_path_buf(),
            },
        },
        Err(_) => MirrorOutcome::KeptUnreadable {
            source: source.to_path_buf(),
        },
    }
}

/// Resolve the live dock config path for deploy. `TINSHELL_DOCK_CONFIG` wins,
/// otherwise the invoking user's home supplies the config directory path.
pub fn resolve_dock_live_path(
    env: &dyn tinshell_paths::Env,
    invoking_home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = env
        .get("TINSHELL_DOCK_CONFIG")
        .filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    invoking_home.map(|home| home.join(".config/tinshell/dock.json"))
}

/// Deployed greeter file names relative to the greeter directory.
pub fn greeter_config_files() -> &'static [&'static str] {
    &[
        "config.json",
        "config.defaults.json",
        "config.schema.json",
        "dock/config.json",
        "dock/config.defaults.json",
        "dock/config.schema.json",
        "last-user",
        "wallpaper.png",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::MapEnv;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-greeter-deploy-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn seed_preserves_existing_unless_forced() {
        let dir = scratch("seed");
        let source = dir.join("defaults.json");
        let destination = dir.join("live/config.json");
        std::fs::write(&source, b"{\"a\":1}\n").unwrap();

        assert_eq!(
            seed_config(&source, &destination, false).unwrap(),
            SeedOutcome::Created
        );
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "{\"a\":1}\n"
        );
        std::fs::write(&destination, b"{\"a\":2}\n").unwrap();
        assert_eq!(
            seed_config(&source, &destination, false).unwrap(),
            SeedOutcome::Preserved
        );
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "{\"a\":2}\n"
        );
        let (outcome, superseded) =
            seed_config_with_superseded(&source, &destination, true).unwrap();
        assert_eq!(outcome, SeedOutcome::Replaced);
        assert_eq!(superseded.as_deref(), Some(&b"{\"a\":2}\n"[..]));
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "{\"a\":1}\n"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn payload_replaces_and_reports_superseded_bytes() {
        let dir = scratch("payload");
        let source = dir.join("greeter.lua");
        let destination = dir.join("deployed/greeter.lua");
        std::fs::write(&source, b"new lua\n").unwrap();
        assert_eq!(
            replace_payload(&source, &destination).unwrap(),
            PayloadOutcome::Created
        );
        std::fs::write(&destination, b"old lua").unwrap();
        match replace_payload(&source, &destination).unwrap() {
            PayloadOutcome::Replaced { superseded } => assert_eq!(superseded, b"old lua"),
            other => panic!("expected replacement, got {other:?}"),
        }
        assert_eq!(std::fs::read(&destination).unwrap(), b"new lua\n");
        assert_eq!(GREETD_CONFIG_PATH, "/etc/greetd/config.toml");
        assert_eq!(PAM_GREETD_PATH, "/etc/pam.d/greetd");
        assert_eq!(HANDOFF_SCRIPT_PATH, "/etc/greetd/greeter-handoff.sh");
        assert_eq!(GREETER_LUA_PATH, "/etc/greetd/greeter.lua");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dock_mirror_refreshes_only_when_source_is_readable() {
        let dir = scratch("mirror");
        let source = dir.join("live/dock.json");
        let destination = dir.join("greeter/dock/config.json");
        assert_eq!(
            mirror_dock_config(&source, &destination),
            MirrorOutcome::KeptUnreadable {
                source: source.clone()
            }
        );
        assert!(!destination.exists());
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"{\"layout\":{\"iconSize\":20}}\n").unwrap();
        assert_eq!(
            mirror_dock_config(&source, &destination),
            MirrorOutcome::Refreshed
        );
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"{\"layout\":{\"iconSize\":20}}\n"
        );
        std::fs::write(&source, b"{\"layout\":{\"iconSize\":24}}\n").unwrap();
        assert_eq!(
            mirror_dock_config(&source, &destination),
            MirrorOutcome::Refreshed
        );
        assert_eq!(
            std::fs::read(&destination).unwrap(),
            b"{\"layout\":{\"iconSize\":24}}\n"
        );
        assert_eq!(greeter_config_files().len(), 8);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dock_live_path_prefers_explicit_override_then_invoking_home() {
        let env = MapEnv::new().with("TINSHELL_DOCK_CONFIG", "/tmp/custom-dock.json");
        assert_eq!(
            resolve_dock_live_path(&env, Some(Path::new("/home/alice"))).as_deref(),
            Some(Path::new("/tmp/custom-dock.json"))
        );
        let empty = MapEnv::new();
        assert_eq!(
            resolve_dock_live_path(&empty, Some(Path::new("/home/alice"))).as_deref(),
            Some(Path::new("/home/alice/.config/tinshell/dock.json"))
        );
        assert!(resolve_dock_live_path(&empty, None).is_none());
    }
}
