//! Run mode resolution for the greeter entry.

use tinshell_paths::Env;

use crate::auth_failure::AuthFailureKind;

/// The product a greeter process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    Login,
    Lock,
    PreviewLogin,
    PreviewLock,
}

impl RunMode {
    /// Resolve from `TINSHELL_GREETER_MODE` and `TINSHELL_GREETER_PREVIEW`.
    /// Preview accepts `1`, `login` and `lock`; other values leave login mode.
    pub fn resolve(lock_mode: bool, preview: Option<&str>) -> Self {
        if lock_mode {
            return RunMode::Lock;
        }
        match preview.map(str::trim) {
            Some("1") | Some("login") => RunMode::PreviewLogin,
            Some("lock") => RunMode::PreviewLock,
            _ => RunMode::Login,
        }
    }

    /// Resolve from the process environment interface.
    pub fn from_env(env: &dyn Env) -> Self {
        let lock_mode = env.get("TINSHELL_GREETER_MODE").as_deref() == Some("lock");
        let preview = env.get("TINSHELL_GREETER_PREVIEW");
        Self::resolve(lock_mode, preview.as_deref())
    }

    /// Diagnostic product label reported by `greeter debug build`.
    pub fn product_label(self) -> &'static str {
        match self {
            RunMode::Login => "greetd",
            RunMode::Lock => "lock",
            RunMode::PreviewLogin => "preview",
            RunMode::PreviewLock => "preview-lock",
        }
    }

    pub fn is_lock(self) -> bool {
        matches!(self, RunMode::Lock | RunMode::PreviewLock)
    }

    pub fn is_preview(self) -> bool {
        matches!(self, RunMode::PreviewLogin | RunMode::PreviewLock)
    }
}

/// Parse a preview value: `1` or `login` for the login preview, `lock` for the lock preview.
pub fn preview_mode_arg(value: &str) -> Option<RunMode> {
    match value {
        "login" | "1" => Some(RunMode::PreviewLogin),
        "lock" => Some(RunMode::PreviewLock),
        _ => None,
    }
}

/// Failure wording context for the mode's auth card.
pub fn failure_kind_for(raw: &str, mode: RunMode) -> AuthFailureKind {
    crate::auth_failure::describe_auth_failure(raw, mode.is_lock()).kind
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::MapEnv;

    #[test]
    fn preview_accepts_one_login_and_lock_and_ignores_other_values() {
        assert_eq!(RunMode::resolve(false, Some("1")), RunMode::PreviewLogin);
        assert_eq!(
            RunMode::resolve(false, Some("login")),
            RunMode::PreviewLogin
        );
        assert_eq!(RunMode::resolve(false, Some("lock")), RunMode::PreviewLock);
        assert_eq!(RunMode::resolve(false, None), RunMode::Login);
        assert_eq!(RunMode::resolve(false, Some("other")), RunMode::Login);
        assert_eq!(RunMode::resolve(true, Some("lock")), RunMode::Lock);
        assert_eq!(preview_mode_arg("1"), Some(RunMode::PreviewLogin));
        assert_eq!(preview_mode_arg("login"), Some(RunMode::PreviewLogin));
        assert_eq!(preview_mode_arg("lock"), Some(RunMode::PreviewLock));
        assert_eq!(preview_mode_arg("other"), None);
        assert_eq!(RunMode::resolve(false, Some(" 1 ")), RunMode::PreviewLogin);
        assert_eq!(RunMode::resolve(false, Some("harness")), RunMode::Login);
    }

    #[test]
    fn from_env_reads_mode_and_preview_variables() {
        let lock = MapEnv::new().with("TINSHELL_GREETER_MODE", "lock");
        assert_eq!(RunMode::from_env(&lock), RunMode::Lock);
        let preview = MapEnv::new().with("TINSHELL_GREETER_PREVIEW", "lock");
        assert_eq!(RunMode::from_env(&preview), RunMode::PreviewLock);
        let plain = MapEnv::new();
        assert_eq!(RunMode::from_env(&plain), RunMode::Login);
        let harness = MapEnv::new().with("TINSHELL_GREETER_HARNESS", "1");
        assert_eq!(RunMode::from_env(&harness), RunMode::Login);
        let preview_one = MapEnv::new().with("TINSHELL_GREETER_PREVIEW", "1");
        assert_eq!(RunMode::from_env(&preview_one), RunMode::PreviewLogin);
        let preview_login = MapEnv::new().with("TINSHELL_GREETER_PREVIEW", "login");
        assert_eq!(RunMode::from_env(&preview_login), RunMode::PreviewLogin);
        assert_eq!(RunMode::Lock.product_label(), "lock");
        assert_eq!(RunMode::PreviewLogin.product_label(), "preview");
        assert!(RunMode::Lock.is_lock());
        assert!(RunMode::PreviewLogin.is_preview());
    }
}
