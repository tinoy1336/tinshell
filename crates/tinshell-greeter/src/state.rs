//! Last submitted username persistence for the login screen.

use tinshell_paths::Paths;

/// Read the last submitted username, or an empty string when absent or
/// unreadable.
pub fn read_last_user(paths: &Paths) -> String {
    let Ok(contents) = std::fs::read_to_string(paths.greeter_last_user_path()) else {
        return String::new();
    };
    contents.trim().to_string()
}

/// Persist the last submitted username. An empty name writes nothing.
pub fn write_last_user(paths: &Paths, user: &str) -> bool {
    if user.is_empty() {
        return false;
    }
    let path = paths.greeter_last_user_path();
    tinshell_fs::write_atomic(&path, format!("{user}\n").as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_user_round_trips_and_empty_write_is_ignored() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-greeter-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        let paths = tinshell_paths::Paths::resolve(&env).unwrap();
        assert_eq!(read_last_user(&paths), "");
        assert!(!write_last_user(&paths, ""));
        assert!(write_last_user(&paths, "alice"));
        assert_eq!(
            std::fs::read_to_string(paths.greeter_last_user_path()).unwrap(),
            "alice\n"
        );
        assert_eq!(read_last_user(&paths), "alice");
        let override_path = dir.join("override/last-user");
        let env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            )
            .with(
                "TINSHELL_GREETER_STATE_FILE",
                override_path.to_string_lossy(),
            );
        let overridden = tinshell_paths::Paths::resolve(&env).unwrap();
        assert_eq!(overridden.greeter_last_user_path(), override_path);
        assert!(write_last_user(&overridden, "bob"));
        assert_eq!(std::fs::read_to_string(&override_path).unwrap(), "bob\n");
        assert_eq!(read_last_user(&overridden), "bob");
        let _ = std::fs::remove_dir_all(dir);
    }
}
