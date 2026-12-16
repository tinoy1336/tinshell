//! Map PAM and greetd failure strings to lines the login card can show.

/// Classification used to keep a specific PAM notice over a generic retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthFailureKind {
    Credentials,
    Expired,
    Locked,
    Service,
    Other,
}

/// Card-facing failure message and optional raw evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthFailureMessage {
    pub kind: AuthFailureKind,
    pub text: String,
    pub detail: Option<String>,
}

const RETRY_LOGIN: &str = "Wrong username or password. Try again.";
const RETRY_LOCK: &str = "Wrong password. Try again.";
const EXPIRED: &str = "This password has expired. Change it from a text console, then log in.";
const LOCKED: &str = "This account is locked. An administrator has to unlock it.";
const SERVICE: &str = "The login service is unavailable.";
const UNRECOGNISED: &str = "Login failed. Try again.";

fn single_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn pam_code(raw: &str) -> Option<&str> {
    let after = raw.rsplit_once(':')?.1.trim();
    let mut chars = after.chars();
    let first = chars.next()?;
    if !first.is_ascii_uppercase() {
        return None;
    }
    if !chars.all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_') {
        return None;
    }
    Some(after)
}

fn in_codes(code: &str, codes: &[&str]) -> bool {
    codes.contains(&code)
}

fn looks_credential_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "authentication failure",
        "login incorrect",
        "incorrect password",
        "permission denied",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Map a raw greetd or PAM string to the card's failure wording.
pub fn describe_auth_failure(raw: &str, lock: bool) -> AuthFailureMessage {
    let trimmed = raw.trim();
    let retry = if lock { RETRY_LOCK } else { RETRY_LOGIN };
    if trimmed.is_empty() {
        return AuthFailureMessage {
            kind: AuthFailureKind::Credentials,
            text: retry.to_string(),
            detail: None,
        };
    }
    if trimmed
        .to_ascii_lowercase()
        .starts_with("new auth token required")
    {
        return AuthFailureMessage {
            kind: AuthFailureKind::Expired,
            text: EXPIRED.to_string(),
            detail: None,
        };
    }
    if let Some(code) = pam_code(trimmed) {
        let retry_codes = [
            "AUTH_ERR",
            "MAXTRIES",
            "USER_UNKNOWN",
            "PERM_DENIED",
            "CRED_INSUFFICIENT",
            "TRY_AGAIN",
            "IGNORE",
            "CONV_AGAIN",
            "AUTHTOK_DISABLE_AGING",
        ];
        let expired_codes = [
            "NEW_AUTHTOK_REQD",
            "AUTHTOK_EXPIRED",
            "ACCT_EXPIRED",
            "CRED_EXPIRED",
        ];
        let locked_codes = ["AUTHTOK_LOCK_BUSY", "AUTHTOK_RECOVERY_ERR"];
        let service_codes = [
            "ABORT",
            "AUTHINFO_UNAVAIL",
            "AUTHTOK_ERR",
            "BAD_ITEM",
            "BUF_ERR",
            "CONV_ERR",
            "CRED_UNAVAIL",
            "INCOMPLETE",
            "MODULE_UNKNOWN",
            "NO_MODULE_DATA",
            "OPEN_ERR",
            "SERVICE_ERR",
            "SESSION_ERR",
            "SYMBOL_ERR",
            "SYSTEM_ERR",
        ];
        if in_codes(code, &retry_codes) {
            return AuthFailureMessage {
                kind: AuthFailureKind::Credentials,
                text: retry.to_string(),
                detail: None,
            };
        }
        if in_codes(code, &expired_codes) {
            return AuthFailureMessage {
                kind: AuthFailureKind::Expired,
                text: EXPIRED.to_string(),
                detail: None,
            };
        }
        if in_codes(code, &locked_codes) {
            return AuthFailureMessage {
                kind: AuthFailureKind::Locked,
                text: LOCKED.to_string(),
                detail: None,
            };
        }
        if in_codes(code, &service_codes) {
            return AuthFailureMessage {
                kind: AuthFailureKind::Service,
                text: SERVICE.to_string(),
                detail: Some(single_line(trimmed)),
            };
        }
        return AuthFailureMessage {
            kind: AuthFailureKind::Other,
            text: UNRECOGNISED.to_string(),
            detail: Some(single_line(trimmed)),
        };
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("locked") {
        return AuthFailureMessage {
            kind: AuthFailureKind::Locked,
            text: single_line(trimmed),
            detail: None,
        };
    }
    if lower.contains("expired") {
        return AuthFailureMessage {
            kind: AuthFailureKind::Expired,
            text: EXPIRED.to_string(),
            detail: None,
        };
    }
    if looks_credential_text(trimmed) {
        return AuthFailureMessage {
            kind: AuthFailureKind::Credentials,
            text: retry.to_string(),
            detail: None,
        };
    }
    AuthFailureMessage {
        kind: AuthFailureKind::Other,
        text: single_line(trimmed),
        detail: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(message: &AuthFailureMessage) -> String {
        match &message.detail {
            Some(detail) => format!("{} + {detail}", message.text),
            None => message.text.clone(),
        }
    }

    #[test]
    fn credential_failures_use_retry_wording() {
        assert_eq!(
            shown(&describe_auth_failure("pam_authenticate: AUTH_ERR", false)),
            "Wrong username or password. Try again."
        );
        assert_eq!(
            shown(&describe_auth_failure(
                "pam_authenticate: USER_UNKNOWN",
                false
            )),
            "Wrong username or password. Try again."
        );
        assert_eq!(
            shown(&describe_auth_failure("pam_authenticate: AUTH_ERR", true)),
            "Wrong password. Try again."
        );
        assert_eq!(
            shown(&describe_auth_failure("Authentication failure", false)),
            "Wrong username or password. Try again."
        );
        assert_eq!(
            shown(&describe_auth_failure("", false)),
            "Wrong username or password. Try again."
        );
        assert_eq!(
            shown(&describe_auth_failure("   ", false)),
            "Wrong username or password. Try again."
        );
    }

    #[test]
    fn expired_and_locked_accounts_get_actionable_lines() {
        assert_eq!(
            shown(&describe_auth_failure(
                "pam_authenticate: AUTHTOK_EXPIRED",
                false
            )),
            "This password has expired. Change it from a text console, then log in."
        );
        assert_eq!(
            shown(&describe_auth_failure(
                "new auth token required: pam_chauthtok: NEW_AUTHTOK_REQD",
                false
            )),
            "This password has expired. Change it from a text console, then log in."
        );
        assert_eq!(
            shown(&describe_auth_failure(
                "The account is locked due to 9 failed logins.",
                false
            )),
            "The account is locked due to 9 failed logins."
        );
        assert_eq!(
            describe_auth_failure("The account is locked due to 9 failed logins.", false).kind,
            AuthFailureKind::Locked
        );
        assert_eq!(
            shown(&describe_auth_failure(
                "The account is locked.\n\nAsk an administrator.",
                false
            )),
            "The account is locked. Ask an administrator."
        );
    }

    #[test]
    fn stack_failures_keep_raw_evidence_and_unknown_codes_stay_visible() {
        assert_eq!(
            shown(&describe_auth_failure("pam_start: SERVICE_ERR", false)),
            "The login service is unavailable. + pam_start: SERVICE_ERR"
        );
        assert_eq!(
            shown(&describe_auth_failure(
                "abort error: pam_authenticate: ABORT",
                false
            )),
            "The login service is unavailable. + abort error: pam_authenticate: ABORT"
        );
        assert_eq!(
            shown(&describe_auth_failure(
                "pam_authenticate: NOT_A_CODE",
                false
            )),
            "Login failed. Try again. + pam_authenticate: NOT_A_CODE"
        );
        assert_eq!(
            shown(&describe_auth_failure("connection reset", false)),
            "connection reset"
        );
        assert_eq!(
            describe_auth_failure("connection reset", false).kind,
            AuthFailureKind::Other
        );
    }
}
