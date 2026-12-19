//! Lock screen fallback planning, PAM authentication and wallpaper sync.

use std::path::Path;

use tinshell_applets::domains::fs::run_bounded;
use tinshell_services::auth::Authenticator;

use crate::auth_failure::{AuthFailureMessage, describe_pam_report};
use crate::login::LoginCardState;

/// Marker class carried by the minimal lock surface.
pub const LOCK_FALLBACK_CLASS: &str = "greeter-lock-fallback";
pub const LOCK_MINIMAL_TITLE: &str = "Locked";
pub const LOCK_MINIMAL_HINT: &str = "The lock screen failed to load.";
/// Prefix on the wallpaper daemon query line carrying the image path.
pub const AWWW_IMAGE_PREFIX: &str = "currently displaying: image: ";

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

/// Result of one lock authentication attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockAuthOutcome {
    Unlocked,
    Failed(AuthFailureMessage),
}

/// Build and submit the lock card through the supplied PAM backend.
pub fn submit_lock_card<A: Authenticator + ?Sized>(
    card: &mut LoginCardState,
    auth: &mut A,
) -> Option<LockAuthOutcome> {
    let submission = card.submit()?;
    let username = if submission.user.trim().is_empty() {
        crate::login::owner_user_name()
    } else {
        submission.user
    };
    Some(authenticate_lock(
        auth,
        card,
        &username,
        &submission.password,
    ))
}

/// Authenticate the process owner for the lock screen through the supplied
/// PAM backend and update the card on failure.
pub fn authenticate_lock<A: Authenticator + ?Sized>(
    auth: &mut A,
    card: &mut LoginCardState,
    username: &str,
    password: &str,
) -> LockAuthOutcome {
    card.set_busy(true);
    let report = auth.authenticate(username, password);
    if report.outcome.is_success() {
        return LockAuthOutcome::Unlocked;
    }
    let failure = describe_pam_report(&report, true);
    card.set_busy(false);
    card.auth_failed(&failure.text, failure.detail.as_deref());
    LockAuthOutcome::Failed(failure)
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

/// Query command used before locking to learn the current wallpaper.
pub const AWWW_QUERY_COMMAND: [&str; 2] = ["awww", "query"];

/// Parse the wallpaper currently displayed by the wallpaper daemon.
pub fn parse_awww_wallpaper(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        line.trim()
            .strip_prefix(AWWW_IMAGE_PREFIX)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_string)
    })
}

/// Run the awww query through an injected command runner and parse its path.
pub fn query_awww_wallpaper_with(
    runner: &mut dyn FnMut(&[&str]) -> Option<String>,
) -> Option<String> {
    let output = runner(&AWWW_QUERY_COMMAND)?;
    parse_awww_wallpaper(&output)
}

/// Best-effort wallpaper query bounded to two seconds.
pub fn query_awww_wallpaper() -> Option<String> {
    let output = run_bounded(AWWW_QUERY_COMMAND[0], &AWWW_QUERY_COMMAND[1..], 2000).ok()?;
    if !output.success {
        return None;
    }
    parse_awww_wallpaper(&output.stdout)
}

/// Copy a wallpaper over the deployed greeter wallpaper in place.
///
/// The lock runs as the session user while the greeter directory is owned by
/// the greeter account, so the destination is truncated in place instead of
/// renamed through its directory.
pub fn sync_wallpaper_in_place(source: &Path, destination: &Path) -> std::io::Result<()> {
    let bytes = std::fs::read(source)?;
    std::fs::write(destination, bytes)
}

#[cfg(test)]
mod tests {
    use tinshell_services::pam::{PamOutcome, PamReport};

    use super::*;
    use crate::auth_failure::AuthFailureKind;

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
        assert_eq!(outcome, LockAuthOutcome::Unlocked);
        assert_eq!(ok.calls, vec![("owner".to_string(), "secret".to_string())]);
        assert!(card.busy);

        let mut failed_card = LoginCardState::new(true, "", "", Vec::new(), None);
        let mut fail = StubAuth::new(PamOutcome::AuthFailed, "Authentication failure");
        let outcome = authenticate_lock(&mut fail, &mut failed_card, "owner", "wrong");
        match outcome {
            LockAuthOutcome::Failed(message) => {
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
            LockAuthOutcome::Failed(message) => {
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
    fn wallpaper_query_parses_displayed_image_and_sync_truncates_in_place() {
        let output = "output: DP-1\ncurrently displaying: image: /tmp/wall one.png\n";
        assert_eq!(
            parse_awww_wallpaper(output).as_deref(),
            Some("/tmp/wall one.png")
        );
        assert!(parse_awww_wallpaper("no image").is_none());
        let queried = query_awww_wallpaper_with(&mut |argv| {
            assert_eq!(argv, ["awww", "query"]);
            Some("currently displaying: image: /tmp/current.png\n".into())
        });
        assert_eq!(queried.as_deref(), Some("/tmp/current.png"));
        assert!(query_awww_wallpaper_with(&mut |_| None).is_none());

        let dir =
            std::env::temp_dir().join(format!("tinshell-greeter-wallpaper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("source.png");
        let destination = dir.join("wallpaper.png");
        std::fs::write(&source, b"new-wallpaper").unwrap();
        std::fs::write(&destination, b"old-longer-wallpaper-bytes").unwrap();
        sync_wallpaper_in_place(&source, &destination).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"new-wallpaper");
        let _ = std::fs::remove_dir_all(dir);
    }
}
