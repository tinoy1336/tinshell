//! Path resolution for tinshell v2.
//!
//! Production paths match tinshell v1. Development runs require isolated XDG
//! directories and explicit path overrides, and refuse to resolve any live
//! tinshell v1 path. Internal runtime files use `v2-` names while developing
//! beside a live shell.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use thiserror::Error;

/// Selects production paths or development isolation checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deployment {
    Production,
    Development,
}

/// Errors from environment path resolution.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum PathError {
    #[error("{0} is not set")]
    MissingHome(&'static str),
    #[error("{name} must be an absolute path: {value}")]
    RelativeOverride { name: &'static str, value: String },
    #[error("development instance refuses live path for {field}: {path}")]
    LivePathDenied { field: &'static str, path: PathBuf },
    #[error("XDG_RUNTIME_DIR is not set")]
    MissingRuntimeDir,
}

/// Read-only lookup used to resolve paths.
pub trait Env {
    fn get(&self, key: &str) -> Option<String>;
}

/// Environment backed by the process environment.
pub struct SystemEnv;

impl Env for SystemEnv {
    fn get(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }
}

/// Deterministic environment for tests and isolated launchers.
#[derive(Debug, Default, Clone)]
pub struct MapEnv {
    values: BTreeMap<String, String>,
}

impl MapEnv {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.values.insert(key.to_string(), value.into());
        self
    }

    pub fn insert(&mut self, key: &str, value: impl Into<String>) {
        self.values.insert(key.to_string(), value.into());
    }
}

impl Env for MapEnv {
    fn get(&self, key: &str) -> Option<String> {
        self.values.get(key).cloned()
    }
}

/// Resolved directories and files used by the shell and its apps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub deployment: Deployment,
    pub home: PathBuf,
    pub config_home: PathBuf,
    pub state_home: PathBuf,
    pub data_home: PathBuf,
    pub cache_home: PathBuf,
    pub runtime_home: PathBuf,
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub clipboard_dir: PathBuf,
    pub notes_dir: PathBuf,
    pub notes_export_dir: PathBuf,
    pub local_index_dir: PathBuf,
    pub var_dir: PathBuf,
    pub run_dir: PathBuf,
    pub greeter_dir: PathBuf,
    pub splash_dir: PathBuf,
    pub crash_log: PathBuf,
    pub applets_socket: PathBuf,
    debug_log_dir: Option<PathBuf>,
    route_lock_dir: Option<PathBuf>,
    greeter_state_file: Option<PathBuf>,
}

impl Paths {
    /// Resolve paths from the process environment.
    pub fn from_env() -> Result<Self, PathError> {
        Self::resolve(&SystemEnv)
    }

    /// Resolve paths from an arbitrary environment source.
    pub fn resolve(env: &dyn Env) -> Result<Self, PathError> {
        let home = PathBuf::from(
            env.get("HOME")
                .filter(|value| !value.is_empty())
                .ok_or(PathError::MissingHome("HOME"))?,
        );
        let deployment = match env.get("TINSHELL_DEV").as_deref() {
            Some("1") => Deployment::Development,
            _ => Deployment::Production,
        };

        let config_home = xdg_base(env, "XDG_CONFIG_HOME", &home.join(".config"));
        let state_home = xdg_base(env, "XDG_STATE_HOME", &home.join(".local/state"));
        let data_home = xdg_base(env, "XDG_DATA_HOME", &home.join(".local/share"));
        let cache_home = xdg_base(env, "XDG_CACHE_HOME", &home.join(".cache"));
        let runtime_home = match env.get("XDG_RUNTIME_DIR") {
            Some(value) if value.starts_with('/') => PathBuf::from(value),
            _ => return Err(PathError::MissingRuntimeDir),
        };

        let config_dir = override_or(env, "TINSHELL_CONFIG_DIR", config_home.join("tinshell"))?;
        let state_dir = override_or(env, "TINSHELL_STATE_DIR", state_home.join("tinshell"))?;
        let data_dir = override_or(env, "TINSHELL_DATA_DIR", data_home.join("tinshell"))?;
        let cache_dir = override_or(env, "TINSHELL_CACHE_DIR", cache_home.join("tinshell"))?;
        let runtime_dir = override_or(env, "TINSHELL_RUNTIME_DIR", runtime_home.join("tinshell"))?;
        let clipboard_dir =
            override_or(env, "TINSHELL_CLIPBOARD_DIR", data_home.join("clipboard"))?;
        let notes_dir = data_home.join("notes");
        let notes_export_dir = home.join("Notes");
        let local_index_dir = data_dir.join("local-index");
        let var_dir = override_or(env, "TINSHELL_VAR_DIR", PathBuf::from("/var/lib/tinshell"))?;
        let run_dir = override_or(env, "TINSHELL_RUN_DIR", PathBuf::from("/run/tinshell"))?;
        let greeter_dir = override_or(
            env,
            "TINSHELL_GREETER_DIR",
            PathBuf::from("/etc/greetd/tinshell-greeter"),
        )?;
        let splash_dir = override_or(
            env,
            "TINSHELL_SPLASH_DIR",
            PathBuf::from("/usr/local/src/tinshell-splash"),
        )?;
        let crash_log = override_or(
            env,
            "TINSHELL_CRASH_LOG",
            PathBuf::from("/tmp/tinshell-crashes.log"),
        )?;
        let default_socket = if deployment == Deployment::Development {
            runtime_dir.join("applets.sock")
        } else {
            run_dir.join("applets.sock")
        };
        let applets_socket = override_or(env, "TINSHELL_APPLETS_SOCKET", default_socket)?;
        let debug_log_dir = optional_abs(env, "TINSHELL_DEBUG_LOG_DIR")?;
        let route_lock_dir = optional_abs(env, "TINSHELL_ROUTE_LOCK_DIR")?;
        let greeter_state_file = optional_abs(env, "TINSHELL_GREETER_STATE_FILE")?;

        let paths = Self {
            deployment,
            home,
            config_home,
            state_home,
            data_home,
            cache_home,
            runtime_home,
            config_dir,
            state_dir,
            data_dir,
            cache_dir,
            runtime_dir,
            clipboard_dir,
            notes_dir,
            notes_export_dir,
            local_index_dir,
            var_dir,
            run_dir,
            greeter_dir,
            splash_dir,
            crash_log,
            applets_socket,
            debug_log_dir,
            route_lock_dir,
            greeter_state_file,
        };
        if paths.deployment == Deployment::Development {
            paths.check_development_isolation()?;
        }
        Ok(paths)
    }

    /// Live config file for one app: `<config_dir>/<app>.json`.
    pub fn config_file(&self, app: &str) -> PathBuf {
        self.config_dir.join(format!("{app}.json"))
    }

    /// State directory for one app: `<state_dir>/apps/<app>`.
    pub fn app_state_dir(&self, app: &str) -> PathBuf {
        self.state_dir.join("apps").join(app)
    }

    /// State file for one app: `<state_dir>/apps/<app>/<file>`.
    pub fn state_file(&self, app: &str, file: &str) -> PathBuf {
        self.app_state_dir(app).join(file)
    }

    /// Lazy loaded-set memory. Production keeps the v1 names; development uses
    /// `v2-` names so a live shell's files cannot collide.
    pub fn lazy_loaded_path(&self, instance: Option<&str>) -> PathBuf {
        let prefix = self.internal_prefix();
        let name = match instance {
            Some(instance) => format!("{prefix}lazy-loaded-{instance}.json"),
            None => format!("{prefix}lazy-loaded.json"),
        };
        self.runtime_dir.join(name)
    }

    /// Exclusive restore claim for a lazy app.
    pub fn restore_claim_path(&self, app: &str) -> PathBuf {
        self.runtime_dir
            .join(format!("{}restore-claim-{app}", self.internal_prefix()))
    }

    /// Router cold-start lock file, keyed by the first app in the request.
    pub fn route_lock_path(&self, first_app: &str) -> PathBuf {
        if let Some(dir) = &self.route_lock_dir {
            return dir.join(format!("tinshell-route-{first_app}.lock"));
        }
        if self.deployment == Deployment::Development {
            self.runtime_dir
                .join("locks")
                .join(format!("route-{first_app}.lock"))
        } else {
            PathBuf::from(format!("/tmp/tinshell-route-{first_app}.lock"))
        }
    }

    /// Per-app debug log file.
    pub fn debug_log_path(&self, app: &str) -> PathBuf {
        if let Some(dir) = &self.debug_log_dir {
            return dir.join(format!("tinshell-{app}-debug.log"));
        }
        if self.deployment == Deployment::Development {
            return self.runtime_dir.join("logs").join(format!("{app}.log"));
        }
        let shared = matches!(
            app,
            "dock" | "notifications" | "keyboard" | "clipboard" | "launcher"
        );
        if shared {
            PathBuf::from("/tmp/tinshell-debug.log")
        } else {
            PathBuf::from(format!("/tmp/tinshell-{app}-debug.log"))
        }
    }

    /// Greeter last-user file.
    pub fn greeter_last_user_path(&self) -> PathBuf {
        if let Some(path) = &self.greeter_state_file {
            return path.clone();
        }
        self.greeter_dir.join("last-user")
    }

    /// Interface socket path for the current deployment.
    pub fn applets_socket_path(&self) -> &Path {
        &self.applets_socket
    }

    /// Command IPC socket for an instance. Development names carry the
    /// internal prefix so a live instance socket cannot collide.
    pub fn instance_socket_path(&self, instance: &str) -> PathBuf {
        self.runtime_dir.join(format!(
            "{}instance-{instance}.sock",
            self.internal_prefix()
        ))
    }

    fn internal_prefix(&self) -> &'static str {
        match self.deployment {
            Deployment::Production => "",
            Deployment::Development => "v2-",
        }
    }

    fn check_development_isolation(&self) -> Result<(), PathError> {
        let fields = [
            ("config_dir", &self.config_dir),
            ("state_dir", &self.state_dir),
            ("data_dir", &self.data_dir),
            ("cache_dir", &self.cache_dir),
            ("runtime_dir", &self.runtime_dir),
            ("clipboard_dir", &self.clipboard_dir),
            ("notes_dir", &self.notes_dir),
            ("local_index_dir", &self.local_index_dir),
            ("var_dir", &self.var_dir),
            ("run_dir", &self.run_dir),
            ("greeter_dir", &self.greeter_dir),
            ("crash_log", &self.crash_log),
            ("applets_socket", &self.applets_socket),
        ];
        for (field, path) in fields {
            if self.is_live_path(path) {
                return Err(PathError::LivePathDenied {
                    field,
                    path: path.clone(),
                });
            }
        }
        Ok(())
    }

    fn is_live_path(&self, path: &Path) -> bool {
        let home = &self.home;
        let live_roots = [
            home.join(".config/tinshell"),
            home.join(".local/state/tinshell"),
            home.join(".local/share/tinshell"),
            home.join(".local/share/clipboard"),
            home.join(".local/share/notes"),
            home.join(".cache/tinshell"),
            home.join(".cache/tinshell-bundle"),
            PathBuf::from("/var/lib/tinshell"),
            PathBuf::from("/run/tinshell"),
            PathBuf::from("/etc/greetd"),
            PathBuf::from("/etc/pam.d/greetd"),
            PathBuf::from("/usr/local/src/tinshell-splash"),
        ];
        if live_roots.iter().any(|root| path.starts_with(root)) {
            return true;
        }
        if path.starts_with("/tmp/tinshell-") || path == Path::new("/tmp/tinshell-crashes.log") {
            return true;
        }
        if let Ok(rest) = path.strip_prefix("/run/user") {
            let text = rest.to_string_lossy();
            if text.split('/').any(|part| part == "tinshell") {
                return true;
            }
        }
        false
    }
}

fn xdg_base(env: &dyn Env, name: &str, fallback: &Path) -> PathBuf {
    match env.get(name) {
        Some(value) if value.starts_with('/') => PathBuf::from(value),
        _ => fallback.to_path_buf(),
    }
}

fn optional_abs(env: &dyn Env, name: &'static str) -> Result<Option<PathBuf>, PathError> {
    match env.get(name) {
        Some(value) if value.is_empty() => Ok(None),
        Some(value) if value.starts_with('/') => Ok(Some(PathBuf::from(value))),
        Some(value) => Err(PathError::RelativeOverride { name, value }),
        None => Ok(None),
    }
}

fn override_or(env: &dyn Env, name: &'static str, fallback: PathBuf) -> Result<PathBuf, PathError> {
    match optional_abs(env, name)? {
        Some(path) => Ok(path),
        None => Ok(fallback),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_env(home: &str) -> MapEnv {
        MapEnv::new()
            .with("HOME", home)
            .with("XDG_CONFIG_HOME", format!("{home}/.config"))
            .with("XDG_STATE_HOME", format!("{home}/.local/state"))
            .with("XDG_DATA_HOME", format!("{home}/.local/share"))
            .with("XDG_CACHE_HOME", format!("{home}/.cache"))
            .with("XDG_RUNTIME_DIR", format!("{home}/.run"))
    }

    #[test]
    fn production_paths_match_switchover_layout() {
        let env = base_env("/home/tester");
        let paths = Paths::resolve(&env).unwrap();
        assert_eq!(paths.deployment, Deployment::Production);
        assert_eq!(
            paths.config_file("dock"),
            PathBuf::from("/home/tester/.config/tinshell/dock.json")
        );
        assert_eq!(
            paths.state_file("dock", "state.json"),
            PathBuf::from("/home/tester/.local/state/tinshell/apps/dock/state.json")
        );
        assert_eq!(
            paths.clipboard_dir,
            PathBuf::from("/home/tester/.local/share/clipboard")
        );
        assert_eq!(
            paths.notes_dir,
            PathBuf::from("/home/tester/.local/share/notes")
        );
        assert_eq!(
            paths.local_index_dir,
            PathBuf::from("/home/tester/.local/share/tinshell/local-index")
        );
        assert_eq!(paths.var_dir, PathBuf::from("/var/lib/tinshell"));
        assert_eq!(paths.run_dir, PathBuf::from("/run/tinshell"));
        assert_eq!(
            paths.greeter_dir,
            PathBuf::from("/etc/greetd/tinshell-greeter")
        );
        assert_eq!(
            paths.applets_socket,
            PathBuf::from("/run/tinshell/applets.sock")
        );
        assert_eq!(paths.crash_log, PathBuf::from("/tmp/tinshell-crashes.log"));
        assert_eq!(
            paths.route_lock_path("notes"),
            PathBuf::from("/tmp/tinshell-route-notes.lock")
        );
        assert_eq!(
            paths.debug_log_path("dock"),
            PathBuf::from("/tmp/tinshell-debug.log")
        );
        assert_eq!(
            paths.debug_log_path("notes"),
            PathBuf::from("/tmp/tinshell-notes-debug.log")
        );
        assert_eq!(
            paths.lazy_loaded_path(None),
            PathBuf::from("/home/tester/.run/tinshell/lazy-loaded.json")
        );
        assert_eq!(
            paths.lazy_loaded_path(Some("dock")),
            PathBuf::from("/home/tester/.run/tinshell/lazy-loaded-dock.json")
        );
        assert_eq!(
            paths.restore_claim_path("notes"),
            PathBuf::from("/home/tester/.run/tinshell/restore-claim-notes")
        );
        assert_eq!(
            paths.instance_socket_path("shell"),
            PathBuf::from("/home/tester/.run/tinshell/instance-shell.sock")
        );
    }

    #[test]
    fn development_isolated_xdg_paths_allow_distinct_overrides() {
        let env = MapEnv::new()
            .with("HOME", "/home/tester")
            .with("TINSHELL_DEV", "1")
            .with("XDG_CONFIG_HOME", "/tmp/dev/cfg")
            .with("XDG_STATE_HOME", "/tmp/dev/state")
            .with("XDG_DATA_HOME", "/tmp/dev/data")
            .with("XDG_CACHE_HOME", "/tmp/dev/cache")
            .with("XDG_RUNTIME_DIR", "/tmp/dev/run")
            .with("TINSHELL_VAR_DIR", "/tmp/dev/var")
            .with("TINSHELL_RUN_DIR", "/tmp/dev/runroot")
            .with("TINSHELL_GREETER_DIR", "/tmp/dev/greeter")
            .with("TINSHELL_CRASH_LOG", "/tmp/dev/crash.log");
        let paths = Paths::resolve(&env).unwrap();
        assert_eq!(paths.deployment, Deployment::Development);
        assert_eq!(
            paths.config_file("dock"),
            PathBuf::from("/tmp/dev/cfg/tinshell/dock.json")
        );
        assert_eq!(
            paths.state_file("dock", "state.json"),
            PathBuf::from("/tmp/dev/state/tinshell/apps/dock/state.json")
        );
        assert_eq!(
            paths.applets_socket,
            PathBuf::from("/tmp/dev/run/tinshell/applets.sock")
        );
        assert_eq!(
            paths.route_lock_path("notes"),
            PathBuf::from("/tmp/dev/run/tinshell/locks/route-notes.lock")
        );
        assert_eq!(
            paths.debug_log_path("dock"),
            PathBuf::from("/tmp/dev/run/tinshell/logs/dock.log")
        );
        assert_eq!(
            paths.lazy_loaded_path(None),
            PathBuf::from("/tmp/dev/run/tinshell/v2-lazy-loaded.json")
        );
        assert_eq!(
            paths.restore_claim_path("notes"),
            PathBuf::from("/tmp/dev/run/tinshell/v2-restore-claim-notes")
        );
        assert_eq!(
            paths.instance_socket_path("shell"),
            PathBuf::from("/tmp/dev/run/tinshell/v2-instance-shell.sock")
        );
        assert_eq!(
            paths.greeter_last_user_path(),
            PathBuf::from("/tmp/dev/greeter/last-user")
        );
    }

    #[test]
    fn development_refuses_live_config_path() {
        let mut env = base_env("/home/tester");
        env.insert("TINSHELL_DEV", "1");
        env.insert("XDG_RUNTIME_DIR", "/tmp/dev/run");
        env.insert("XDG_STATE_HOME", "/tmp/dev/state");
        env.insert("XDG_DATA_HOME", "/tmp/dev/data");
        env.insert("XDG_CACHE_HOME", "/tmp/dev/cache");
        let err = Paths::resolve(&env).unwrap_err();
        assert_eq!(
            err,
            PathError::LivePathDenied {
                field: "config_dir",
                path: PathBuf::from("/home/tester/.config/tinshell"),
            }
        );
    }

    #[test]
    fn development_refuses_machine_global_paths() {
        let mut env = MapEnv::new()
            .with("HOME", "/home/tester")
            .with("TINSHELL_DEV", "1")
            .with("XDG_CONFIG_HOME", "/tmp/dev/cfg")
            .with("XDG_STATE_HOME", "/tmp/dev/state")
            .with("XDG_DATA_HOME", "/tmp/dev/data")
            .with("XDG_CACHE_HOME", "/tmp/dev/cache")
            .with("XDG_RUNTIME_DIR", "/tmp/dev/run");
        env.insert("TINSHELL_VAR_DIR", "/var/lib/tinshell");
        let err = Paths::resolve(&env).unwrap_err();
        assert_eq!(
            err,
            PathError::LivePathDenied {
                field: "var_dir",
                path: PathBuf::from("/var/lib/tinshell"),
            }
        );
    }

    #[test]
    fn explicit_overrides_win_and_must_be_absolute() {
        let env = MapEnv::new()
            .with("HOME", "/home/tester")
            .with("XDG_CONFIG_HOME", "relative/config")
            .with("XDG_STATE_HOME", "/s")
            .with("XDG_DATA_HOME", "/d")
            .with("XDG_CACHE_HOME", "/c")
            .with("XDG_RUNTIME_DIR", "/r")
            .with("TINSHELL_CONFIG_DIR", "/override/config")
            .with("TINSHELL_APPLETS_SOCKET", "/override/applets.sock");
        let paths = Paths::resolve(&env).unwrap();
        assert_eq!(paths.config_home, PathBuf::from("/home/tester/.config"));
        assert_eq!(paths.config_dir, PathBuf::from("/override/config"));
        assert_eq!(
            paths.applets_socket,
            PathBuf::from("/override/applets.sock")
        );

        let bad = MapEnv::new()
            .with("HOME", "/home/tester")
            .with("XDG_RUNTIME_DIR", "/r")
            .with("TINSHELL_VAR_DIR", "relative/var");
        assert_eq!(
            Paths::resolve(&bad).unwrap_err(),
            PathError::RelativeOverride {
                name: "TINSHELL_VAR_DIR",
                value: "relative/var".to_string(),
            }
        );
    }

    #[test]
    fn missing_home_and_runtime_directory_are_errors() {
        let no_home = MapEnv::new().with("XDG_RUNTIME_DIR", "/r");
        assert_eq!(
            Paths::resolve(&no_home).unwrap_err(),
            PathError::MissingHome("HOME")
        );
        let no_runtime = MapEnv::new().with("HOME", "/home/tester");
        assert_eq!(
            Paths::resolve(&no_runtime).unwrap_err(),
            PathError::MissingRuntimeDir
        );
    }
}
