//! Development-isolated run entry and explicit production switchover gate.

use std::fs;
use std::path::{Path, PathBuf};

use tinshell_paths::{Deployment, Env, MapEnv, PathError, Paths, SystemEnv};
use tinshell_window::WindowIdentity;

use crate::config::SliceConfig;
use crate::dock::DockGeometry;

pub const DEV_INSTANCE: &str = "slice";
pub const PRODUCTION_ENV: &str = "TINSHELL_SLICE_PRODUCTION";

#[derive(Debug, thiserror::Error)]
pub enum EntryError {
    #[error("development run requires an absolute isolated directory")]
    MissingIsolatedDir,
    #[error("isolated directory must be absolute: {0}")]
    RelativeIsolatedDir(PathBuf),
    #[error("production names require --production and --allow-production")]
    ProductionNotExplicit,
    #[error("{PRODUCTION_ENV}=1 is required for production names")]
    MissingProductionEnv,
    #[error("path error: {0}")]
    Path(#[from] PathError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Requested deployment for the slice run entry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EntryRequest {
    pub production: bool,
    pub allow_production: bool,
    pub isolated_dir: Option<PathBuf>,
}

/// Resolved identity and paths for the slice process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SliceEntry {
    pub deployment: Deployment,
    pub identity: WindowIdentity,
    pub paths: Paths,
}

impl SliceEntry {
    pub fn dock_namespace(&self) -> String {
        self.identity
            .layer_namespace(tinshell_window::LayerNamespace::DockPill)
    }

    pub fn menu_namespace(&self) -> String {
        self.identity
            .layer_namespace(tinshell_window::LayerNamespace::DockMenu)
    }

    pub fn card_app_id(&self) -> String {
        self.identity.app_id(tinshell_window::WindowAppId::Files)
    }

    /// Create the isolated development directories before a live run.
    pub fn prepare_directories(&self) -> Result<(), EntryError> {
        if self.deployment == Deployment::Production {
            return Ok(());
        }
        for dir in [
            &self.paths.config_dir,
            &self.paths.state_dir,
            &self.paths.data_dir,
            &self.paths.cache_dir,
            &self.paths.runtime_dir,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

fn isolated_paths(isolated_dir: &Path) -> Paths {
    let env = MapEnv::new()
        .with("HOME", isolated_dir.join("home").to_string_lossy())
        .with(
            "XDG_CONFIG_HOME",
            isolated_dir.join("config").to_string_lossy(),
        )
        .with(
            "XDG_STATE_HOME",
            isolated_dir.join("state").to_string_lossy(),
        )
        .with("XDG_DATA_HOME", isolated_dir.join("data").to_string_lossy())
        .with(
            "XDG_CACHE_HOME",
            isolated_dir.join("cache").to_string_lossy(),
        )
        .with(
            "XDG_RUNTIME_DIR",
            isolated_dir.join("runtime").to_string_lossy(),
        )
        .with("TINSHELL_DEV", "1")
        .with(
            "TINSHELL_VAR_DIR",
            isolated_dir.join("var").to_string_lossy(),
        )
        .with(
            "TINSHELL_RUN_DIR",
            isolated_dir.join("run").to_string_lossy(),
        )
        .with(
            "TINSHELL_GREETER_DIR",
            isolated_dir.join("greeter").to_string_lossy(),
        )
        .with(
            "TINSHELL_SPLASH_DIR",
            isolated_dir.join("splash").to_string_lossy(),
        )
        .with(
            "TINSHELL_CRASH_LOG",
            isolated_dir.join("crash.log").to_string_lossy(),
        );
    Paths::resolve(&env).expect("isolated slice environment is complete")
}

impl EntryRequest {
    /// Resolve the run entry. Development is the default; production names are
    /// reachable only with both flags and the environment gate.
    pub fn resolve(&self, env: &dyn Env) -> Result<SliceEntry, EntryError> {
        if self.production {
            if !self.allow_production {
                return Err(EntryError::ProductionNotExplicit);
            }
            if env.get(PRODUCTION_ENV).as_deref() != Some("1") {
                return Err(EntryError::MissingProductionEnv);
            }
            let paths = Paths::resolve(env)?;
            return Ok(SliceEntry {
                deployment: Deployment::Production,
                identity: WindowIdentity::production(),
                paths,
            });
        }
        let Some(dir) = &self.isolated_dir else {
            return Err(EntryError::MissingIsolatedDir);
        };
        if !dir.is_absolute() {
            return Err(EntryError::RelativeIsolatedDir(dir.clone()));
        }
        Ok(SliceEntry {
            deployment: Deployment::Development,
            identity: WindowIdentity::development(DEV_INSTANCE),
            paths: isolated_paths(dir),
        })
    }

    pub fn resolve_system(&self) -> Result<SliceEntry, EntryError> {
        self.resolve(&SystemEnv)
    }
}

/// Parse `run` arguments into an entry request.
pub fn parse_run_args(args: &[String]) -> Result<EntryRequest, String> {
    let mut request = EntryRequest::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--isolated-dir" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--isolated-dir needs a path".to_string())?;
                request.isolated_dir = Some(PathBuf::from(value));
                index += 2;
            }
            "--production" => {
                request.production = true;
                index += 1;
            }
            "--allow-production" => {
                request.allow_production = true;
                index += 1;
            }
            other => return Err(format!("unknown run argument: {other}")),
        }
    }
    Ok(request)
}

/// Runtime config path for a slice entry, using the isolated config directory
/// for development and the live config directory for production.
pub fn load_config_for(entry: &SliceEntry) -> Result<SliceConfig, EntryError> {
    let path = entry.paths.config_file("dock");
    if !path.exists() {
        return Ok(SliceConfig::default());
    }
    let text = fs::read_to_string(path)?;
    SliceConfig::from_json(&text).map_err(|error| {
        EntryError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    })
}

/// Width of the sample dock strip in one entry's config.
pub fn sample_dock_width(config: &SliceConfig) -> f64 {
    DockGeometry::for_count(config, crate::dock::DOCK_SLOTS).width
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn development_entry_defaults_to_isolated_paths_and_distinct_names() {
        let request = EntryRequest {
            production: false,
            allow_production: false,
            isolated_dir: Some(PathBuf::from("/tmp/lev-scratch/isolated")),
        };
        let entry = request.resolve(&SystemEnv).unwrap();
        assert_eq!(entry.deployment, Deployment::Development);
        assert_eq!(entry.dock_namespace(), "tinshell-v2-dev-slice-dock-pill");
        assert_eq!(entry.menu_namespace(), "tinshell-v2-dev-slice-dock-menu");
        assert_eq!(entry.card_app_id(), "io.Astal.files.v2dev.slice");
        assert_ne!(entry.dock_namespace(), "dock-pill");
        assert_ne!(entry.menu_namespace(), "dock-menu");
        assert_ne!(entry.card_app_id(), "io.Astal.files");
        assert!(
            entry
                .paths
                .config_file("dock")
                .starts_with("/tmp/lev-scratch/isolated")
        );
        assert!(
            entry
                .paths
                .applets_socket
                .starts_with("/tmp/lev-scratch/isolated")
        );
        assert!(
            entry
                .paths
                .runtime_dir
                .starts_with("/tmp/lev-scratch/isolated")
        );
        assert_eq!(entry.paths.deployment, Deployment::Development);
    }

    #[test]
    fn development_entry_requires_absolute_isolated_directory() {
        let missing = EntryRequest::default();
        assert!(matches!(
            missing.resolve(&SystemEnv).unwrap_err(),
            EntryError::MissingIsolatedDir
        ));
        let relative = EntryRequest {
            production: false,
            allow_production: false,
            isolated_dir: Some(PathBuf::from("relative/dir")),
        };
        assert!(matches!(
            relative.resolve(&SystemEnv).unwrap_err(),
            EntryError::RelativeIsolatedDir(path) if path.as_path() == Path::new("relative/dir")
        ));
    }

    #[test]
    fn production_names_require_both_flags_and_environment_gate() {
        let flag_only = EntryRequest {
            production: true,
            allow_production: false,
            isolated_dir: None,
        };
        assert!(matches!(
            flag_only.resolve(&SystemEnv).unwrap_err(),
            EntryError::ProductionNotExplicit
        ));
        let flags = EntryRequest {
            production: true,
            allow_production: true,
            isolated_dir: None,
        };
        let empty_env = MapEnv::new();
        assert!(matches!(
            flags.resolve(&empty_env).unwrap_err(),
            EntryError::MissingProductionEnv
        ));
        let gated_env = MapEnv::new()
            .with("HOME", "/tmp/lev-scratch/prod-home")
            .with("XDG_CONFIG_HOME", "/tmp/lev-scratch/prod-home/config")
            .with("XDG_STATE_HOME", "/tmp/lev-scratch/prod-home/state")
            .with("XDG_DATA_HOME", "/tmp/lev-scratch/prod-home/data")
            .with("XDG_CACHE_HOME", "/tmp/lev-scratch/prod-home/cache")
            .with("XDG_RUNTIME_DIR", "/tmp/lev-scratch/prod-home/runtime")
            .with(PRODUCTION_ENV, "1");
        let entry = flags.resolve(&gated_env).unwrap();
        assert_eq!(entry.deployment, Deployment::Production);
        assert_eq!(entry.dock_namespace(), "dock-pill");
        assert_eq!(entry.menu_namespace(), "dock-menu");
        assert_eq!(entry.card_app_id(), "io.Astal.files");
    }

    #[test]
    fn run_args_parse_dev_and_production_switches() {
        let args = vec![
            "--isolated-dir".to_string(),
            "/tmp/lev-scratch/run".to_string(),
        ];
        let parsed = parse_run_args(&args).unwrap();
        assert!(!parsed.production);
        assert_eq!(
            parsed.isolated_dir,
            Some(PathBuf::from("/tmp/lev-scratch/run"))
        );
        let prod = parse_run_args(&["--production".to_string(), "--allow-production".to_string()])
            .unwrap();
        assert!(prod.production);
        assert!(prod.allow_production);
        assert!(parse_run_args(&["--bogus".to_string()]).is_err());
        assert!(parse_run_args(&["--isolated-dir".to_string()]).is_err());
    }

    #[test]
    fn development_prepare_creates_only_isolated_directories() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-slice-prepare-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let request = EntryRequest {
            production: false,
            allow_production: false,
            isolated_dir: Some(dir.clone()),
        };
        let entry = request.resolve(&SystemEnv).unwrap();
        entry.prepare_directories().unwrap();
        assert!(entry.paths.runtime_dir.is_dir());
        assert!(entry.paths.config_dir.is_dir());
        assert!(entry.paths.runtime_dir.starts_with(&dir));
        let _ = fs::remove_dir_all(&dir);
    }
}
