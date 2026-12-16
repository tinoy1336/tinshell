//! App identity, resolved paths and deployment names.

use std::path::PathBuf;

use tinshell_paths::{Deployment, Env, PathError, Paths};
use tinshell_services::ServiceNames;
use tinshell_window::{LayerNamespace, WindowAppId, WindowIdentity};

/// App identity and process paths resolved for one deployment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIdentity {
    app: String,
    deployment: Deployment,
    instance: String,
    window: WindowIdentity,
    services: ServiceNames,
}

impl AppIdentity {
    /// Production names for an app in the shell instance.
    pub fn production(app: impl Into<String>) -> Self {
        Self {
            app: app.into(),
            deployment: Deployment::Production,
            instance: "shell".to_string(),
            window: WindowIdentity::production(),
            services: ServiceNames::production(),
        }
    }

    /// Development names under an instance tag. The tag is used for D-Bus
    /// names and layer namespaces so a development run never collides with a
    /// live instance.
    pub fn development(app: impl Into<String>, instance: impl Into<String>) -> Self {
        let instance = instance.into();
        Self {
            app: app.into(),
            deployment: Deployment::Development,
            window: WindowIdentity::development(&instance),
            services: ServiceNames::development(&instance),
            instance,
        }
    }

    pub fn app(&self) -> &str {
        &self.app
    }

    pub fn deployment(&self) -> Deployment {
        self.deployment
    }

    pub fn instance(&self) -> &str {
        &self.instance
    }

    pub fn window_identity(&self) -> &WindowIdentity {
        &self.window
    }

    pub fn service_names(&self) -> &ServiceNames {
        &self.services
    }

    /// Layer namespace for a role in this deployment.
    pub fn layer_namespace(&self, role: LayerNamespace) -> String {
        self.window.layer_namespace(role)
    }

    /// XDG app id for a toplevel in this deployment.
    pub fn app_id(&self, app: WindowAppId) -> String {
        self.window.app_id(app)
    }
}

/// Identity and resolved paths for one app process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEnv {
    pub identity: AppIdentity,
    pub paths: Paths,
}

impl AppEnv {
    /// Resolve paths and deployment names. Development runs use the
    /// `TINSHELL_HOST_INSTANCE` override when set, otherwise `default_instance`.
    pub fn resolve(app: &str, default_instance: &str, env: &dyn Env) -> Result<Self, AppError> {
        let paths = Paths::resolve(env)?;
        let identity = match paths.deployment {
            Deployment::Production => AppIdentity::production(app),
            Deployment::Development => {
                let instance = env
                    .get("TINSHELL_HOST_INSTANCE")
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| default_instance.to_string());
                AppIdentity::development(app, instance)
            }
        };
        Ok(Self { identity, paths })
    }

    /// Command IPC socket for this process instance.
    pub fn socket_path(&self) -> PathBuf {
        self.paths.instance_socket_path(self.identity.instance())
    }
}

/// Paths resolved for one app entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub paths: Paths,
}

impl AppPaths {
    pub fn resolve(env: &dyn Env) -> Result<Self, PathError> {
        Ok(Self {
            paths: Paths::resolve(env)?,
        })
    }

    pub fn config_file(&self, app: &str) -> PathBuf {
        self.paths.config_file(app)
    }

    pub fn state_file(&self, app: &str, file: &str) -> PathBuf {
        self.paths.state_file(app, file)
    }

    pub fn socket_path(&self, instance: &str) -> PathBuf {
        self.paths.instance_socket_path(instance)
    }
}

/// Entry errors shared by app scaffolds.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("app '{app}' requires a development instance for development names")]
    MissingDevelopmentInstance { app: String },
    #[error("path resolution failed: {0}")]
    Paths(#[from] PathError),
    #[error("config error: {0}")]
    Config(String),
    #[error("runtime error: {0}")]
    Runtime(String),
}

impl From<tinshell_config::ConfigError> for AppError {
    fn from(error: tinshell_config::ConfigError) -> Self {
        AppError::Config(error.to_string())
    }
}
