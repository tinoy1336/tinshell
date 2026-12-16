//! Authentication interface over system libpam for the greeter lock screen
//! and promptd.

use crate::pam::{self, PamCredentials, PamReport};

/// PAM service used by the in-session lock screen.
pub const LOCK_PAM_SERVICE: &str = "astal-auth";
/// greetd's PAM service name for the login screen.
pub const GREETER_LOGIN_SERVICE: &str = "greetd";

/// Password authentication backend used by the lock screen and tests.
pub trait Authenticator {
    fn authenticate(&mut self, username: &str, password: &str) -> PamReport;
}

/// System libpam authenticator bound to one PAM service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PamAuthenticator {
    pub service: String,
}

impl PamAuthenticator {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    /// Lock screen authenticator using the process owner's PAM service.
    pub fn lock() -> Self {
        Self::new(LOCK_PAM_SERVICE)
    }
}

impl Authenticator for PamAuthenticator {
    fn authenticate(&mut self, username: &str, password: &str) -> PamReport {
        pam::authenticate_detailed(
            &self.service,
            &PamCredentials {
                username: username.to_string(),
                password: password.to_string(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pam::PamOutcome;

    struct StubAuthenticator {
        outcome: PamOutcome,
    }

    impl Authenticator for StubAuthenticator {
        fn authenticate(&mut self, _username: &str, _password: &str) -> PamReport {
            PamReport {
                outcome: self.outcome.clone(),
                code: 0,
                message: "stub".into(),
            }
        }
    }

    #[test]
    fn service_names_match_the_pam_stack() {
        assert_eq!(LOCK_PAM_SERVICE, "astal-auth");
        assert_eq!(GREETER_LOGIN_SERVICE, "greetd");
        assert_eq!(PamAuthenticator::lock().service, "astal-auth");
    }

    #[test]
    fn authenticator_trait_accepts_a_stub_backend() {
        let mut auth = StubAuthenticator {
            outcome: PamOutcome::Success,
        };
        let report = auth.authenticate("owner", "secret");
        assert!(report.outcome.is_success());
        assert_eq!(report.message, "stub");
    }
}
