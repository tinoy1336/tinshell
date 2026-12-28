//! Lock session lifecycle and surface fallback planning.

/// Marker class carried by the minimal lock surface.
pub const LOCK_FALLBACK_CLASS: &str = "greeter-lock-fallback";
pub const LOCK_MINIMAL_TITLE: &str = "Locked";
pub const LOCK_MINIMAL_HINT: &str = "The lock screen failed to load.";

/// What a lock surface can build from its card and strip parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockSurfacePlan {
    Full,
    CardOnly,
    Minimal { reason: String },
}

impl LockSurfacePlan {
    pub fn is_minimal(&self) -> bool {
        matches!(self, LockSurfacePlan::Minimal { .. })
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            LockSurfacePlan::Minimal { reason } => Some(reason),
            _ => None,
        }
    }
}

/// Decide the window composition for one monitor. A failing card yields the
/// minimal surface; a failing strip only drops the strip.
pub fn lock_surface_plan(card: Result<(), String>, strip: Result<(), String>) -> LockSurfacePlan {
    if let Err(reason) = card {
        return LockSurfacePlan::Minimal {
            reason: format!("login card: {reason}"),
        };
    }
    match strip {
        Ok(()) => LockSurfacePlan::Full,
        Err(_) => LockSurfacePlan::CardOnly,
    }
}

/// Effect requested from the lock host after a lock lifecycle event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockEffect {
    None,
    DeferQuit,
    QuitNow,
}

/// Bookkeeping for one lock session lifetime.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LockController {
    unlocked: bool,
    deferred_quit_pending: bool,
    failed: Option<String>,
}

impl LockController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_unlocked(&self) -> bool {
        self.unlocked
    }

    pub fn is_failed(&self) -> bool {
        self.failed.is_some()
    }

    pub fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// Emitted synchronously by the session-lock client before the unlock
    /// request round-trips; quitting here would kill the client before the
    /// compositor sees the unlock, so the host quit is deferred.
    pub fn on_unlocked(&mut self) -> LockEffect {
        self.unlocked = true;
        self.deferred_quit_pending = true;
        LockEffect::DeferQuit
    }

    /// Consume the deferred quit once the unlock round-trip has completed.
    pub fn take_deferred_quit(&mut self) -> bool {
        std::mem::take(&mut self.deferred_quit_pending)
    }

    /// The compositor refused the lock request.
    pub fn on_lock_failed(&mut self, reason: impl Into<String>) -> LockEffect {
        self.failed = Some(reason.into());
        LockEffect::QuitNow
    }
}

#[cfg(test)]
mod tests {
    use tinshell_services::auth::Authenticator;
    use tinshell_services::pam::{PamOutcome, PamReport};

    use super::*;
    use crate::auth::{AuthOutcome, authenticate_lock};
    use crate::auth_failure::AuthFailureKind;
    use crate::login::LoginCardState;

    struct StubAuth {
        report: PamReport,
        calls: Vec<(String, String)>,
    }

    impl StubAuth {
        fn new(outcome: PamOutcome, message: &str) -> Self {
            Self {
                report: PamReport {
                    outcome,
                    code: 0,
                    message: message.to_string(),
                },
                calls: Vec::new(),
            }
        }
    }

    impl Authenticator for StubAuth {
        fn authenticate(&mut self, username: &str, password: &str) -> PamReport {
            self.calls
                .push((username.to_string(), password.to_string()));
            self.report.clone()
        }
    }

    #[test]
    fn card_failure_uses_minimal_surface_and_strip_failure_keeps_card() {
        assert_eq!(lock_surface_plan(Ok(()), Ok(())), LockSurfacePlan::Full);
        assert_eq!(
            lock_surface_plan(Ok(()), Err("strip broken".into())),
            LockSurfacePlan::CardOnly
        );
        let plan = lock_surface_plan(Err("card broken".into()), Ok(()));
        assert_eq!(
            plan,
            LockSurfacePlan::Minimal {
                reason: "login card: card broken".into()
            }
        );
        assert!(plan.is_minimal());
        assert_eq!(plan.error(), Some("login card: card broken"));
        assert_eq!(LOCK_FALLBACK_CLASS, "greeter-lock-fallback");
    }

    #[test]
    fn lock_authentication_success_and_failure_update_the_card() {
        let mut card = LoginCardState::new(true, "", "", Vec::new(), None);
        let mut ok = StubAuth::new(PamOutcome::Success, "success");
        let outcome = authenticate_lock(&mut ok, &mut card, "owner", "secret");
        assert_eq!(outcome, AuthOutcome::Unlocked);
        assert_eq!(ok.calls, vec![("owner".to_string(), "secret".to_string())]);
        assert!(card.busy);

        let mut failed_card = LoginCardState::new(true, "", "", Vec::new(), None);
        let mut fail = StubAuth::new(PamOutcome::AuthFailed, "Authentication failure");
        let outcome = authenticate_lock(&mut fail, &mut failed_card, "owner", "wrong");
        match outcome {
            AuthOutcome::AuthFailed(message) => {
                assert_eq!(message.kind, AuthFailureKind::Credentials);
                assert_eq!(message.text, "Wrong password. Try again.");
            }
            other => panic!("expected failure, got {other:?}"),
        }
        assert!(!failed_card.busy);
        assert!(failed_card.error_state);
        assert_eq!(
            failed_card.status.as_ref().unwrap().text,
            "Wrong password. Try again."
        );
        let mut expired = StubAuth::new(PamOutcome::NewAuthTokenRequired, "expired");
        let mut expired_card = LoginCardState::new(true, "", "", Vec::new(), None);
        match authenticate_lock(&mut expired, &mut expired_card, "owner", "secret") {
            AuthOutcome::AuthFailed(message) => {
                assert_eq!(message.kind, AuthFailureKind::Expired);
            }
            other => panic!("expected expired failure, got {other:?}"),
        }
    }

    #[test]
    fn unlocked_signal_defers_quit_until_the_roundtrip_returns() {
        let mut controller = LockController::new();
        assert_eq!(controller.on_unlocked(), LockEffect::DeferQuit);
        assert!(controller.take_deferred_quit());
        assert!(!controller.take_deferred_quit());
        let mut failed = LockController::new();
        assert_eq!(failed.on_lock_failed("refused"), LockEffect::QuitNow);
        assert!(failed.is_failed());
        assert_eq!(failed.failure(), Some("refused"));
        assert!(!failed.take_deferred_quit());
    }

    #[test]
    fn wallpaper_query_uses_shared_parser() {
        let output =
            ": eDP-1: 1440x900, scale: 2, currently displaying: image: /tmp/wall one.png\n";
        assert_eq!(
            crate::wallpaper::parse_awww_wallpaper(output).as_deref(),
            Some("/tmp/wall one.png")
        );
        assert!(crate::wallpaper::parse_awww_wallpaper("no image").is_none());
        let queried = crate::wallpaper::query_awww_wallpaper_with(&mut |argv| {
            assert_eq!(argv, ["awww", "query"]);
            Some(": eDP-1: 1x1, currently displaying: image: /tmp/current.png\n".into())
        });
        assert_eq!(queried.as_deref(), Some("/tmp/current.png"));
        assert!(crate::wallpaper::query_awww_wallpaper_with(&mut |_| None).is_none());
    }
}
