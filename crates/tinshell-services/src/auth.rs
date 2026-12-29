//! Authentication interface over system libpam for the greeter lock screen
//! and promptd.

use crate::pam::{self, AccountCheck, PamCredentials, PamReport};

/// PAM service used by the in-session lock screen.
pub const LOCK_PAM_SERVICE: &str = "astal-auth";
/// greetd's PAM service name for the login screen.
pub const GREETER_LOGIN_SERVICE: &str = "greetd";

/// Process owner's numeric user id from the kernel.
#[allow(unsafe_code)]
pub fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and returns the process owner id.
    unsafe { libc::getuid() }
}

/// Account name from the password database for one numeric user id.
#[allow(unsafe_code)]
pub fn user_name_for_uid(uid: u32) -> Option<String> {
    let mut size: usize = 1024;
    for _ in 0..5 {
        let mut entry = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut buffer = vec![0 as libc::c_char; size];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: entry and buffer are writable and sized for getpwuid_r's contract.
        let code = unsafe {
            libc::getpwuid_r(
                uid,
                entry.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut result,
            )
        };
        if code == libc::ERANGE {
            size *= 2;
            continue;
        }
        if code != 0 || result.is_null() {
            return None;
        }
        // SAFETY: getpwuid_r returned success, so entry is fully initialized.
        let entry = unsafe { entry.assume_init() };
        if entry.pw_name.is_null() {
            return None;
        }
        // SAFETY: pw_name is a non-null NUL-terminated string in the live buffer.
        let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) }
            .to_str()
            .ok()?;
        return (!name.is_empty()).then(|| name.to_string());
    }
    None
}

/// Process owner's account name from the password database.
/// The lock screen and promptd authenticate the process owner rather than
/// trusting the mutable `USER` environment variable.
pub fn current_user_name() -> Option<String> {
    user_name_for_uid(current_uid())
}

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

    /// Account-stage policy for this PAM service.
    /// `astal-auth` carries only `auth include login`, so its account stage falls
    /// through to `pam_deny`; greetd owns the full login stack.
    pub fn account_check(&self) -> AccountCheck {
        if self.service == GREETER_LOGIN_SERVICE {
            AccountCheck::AfterAuth
        } else {
            AccountCheck::Skip
        }
    }
}

impl Authenticator for PamAuthenticator {
    fn authenticate(&mut self, username: &str, password: &str) -> PamReport {
        pam::authenticate_detailed_with(
            &self.service,
            &PamCredentials {
                username: username.to_string(),
                password: password.to_string(),
            },
            self.account_check(),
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
    fn auth_only_and_greetd_services_pick_the_matching_account_policy() {
        assert_eq!(PamAuthenticator::lock().account_check(), AccountCheck::Skip);
        assert_eq!(
            PamAuthenticator::new(GREETER_LOGIN_SERVICE).account_check(),
            AccountCheck::AfterAuth
        );
    }

    #[test]
    fn current_user_name_is_nonempty() {
        let name = current_user_name().expect("process owner resolves");
        assert!(!name.trim().is_empty());
    }

    #[test]
    fn current_user_name_matches_process_uid_lookup() {
        assert_eq!(current_user_name(), user_name_for_uid(current_uid()));
    }

    #[test]
    fn unknown_uid_has_no_account_name() {
        assert!(user_name_for_uid(u32::MAX).is_none());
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
