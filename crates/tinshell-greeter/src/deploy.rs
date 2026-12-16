//! Config deployment rules under the greeter directory.
//!
//! The live greeter config is a seed: deploy writes it when absent and keeps
//! an existing file unless forced. The config defaults, schema inputs and
//! payload files (greetd config, compositor config, handoff script, PAM stack)
//! are replaced on every deploy because those readers have no merge channel.

use std::path::Path;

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
    if destination.exists() && !force {
        return Ok(SeedOutcome::Preserved);
    }
    let bytes = std::fs::read(source)?;
    let replaced = destination.exists();
    tinshell_fs::write_atomic(destination, &bytes)?;
    Ok(if replaced {
        SeedOutcome::Replaced
    } else {
        SeedOutcome::Created
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_preserves_existing_unless_forced() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-greeter-deploy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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
        assert_eq!(
            seed_config(&source, &destination, true).unwrap(),
            SeedOutcome::Replaced
        );
        assert_eq!(
            std::fs::read_to_string(&destination).unwrap(),
            "{\"a\":1}\n"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
