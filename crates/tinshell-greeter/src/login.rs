//! Login card state shared by the login and lock screens.

use tinshell_ui::TextInput;

use crate::sessions::{SessionEntry, SessionType};

/// Status line severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Error,
}

/// One status line and optional detail line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub text: String,
    pub detail: Option<String>,
    pub kind: StatusKind,
}

impl StatusMessage {
    /// Combined text shown in the status label.
    pub fn label(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}\n{detail}", self.text),
            None => self.text.clone(),
        }
    }
}

/// Validated submission from the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginSubmission {
    pub user: String,
    pub password: String,
    pub session: Option<SessionEntry>,
}

/// Frame-independent login card state.
#[derive(Debug, Clone, PartialEq)]
pub struct LoginCardState {
    pub lock_mode: bool,
    pub user: TextInput,
    pub password: TextInput,
    pub status: Option<StatusMessage>,
    pub busy: bool,
    pub caps_lock: bool,
    pub error_state: bool,
    pub sessions: Vec<SessionEntry>,
    pub selected_session: Option<usize>,
    pub default_user: String,
}

impl LoginCardState {
    pub fn new(
        lock_mode: bool,
        default_user: &str,
        last_user: &str,
        sessions: Vec<SessionEntry>,
        selected_session: Option<usize>,
    ) -> Self {
        let prefill = if lock_mode {
            std::env::var("USER").unwrap_or_default()
        } else if !last_user.is_empty() {
            last_user.to_string()
        } else {
            default_user.trim().to_string()
        };
        Self {
            lock_mode,
            user: TextInput::with_text(prefill),
            password: TextInput::with_text("").masked(true).mask_char('*'),
            status: None,
            busy: false,
            caps_lock: false,
            error_state: false,
            sessions,
            selected_session,
            default_user: default_user.to_string(),
        }
    }

    pub fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some(StatusMessage {
            text: text.into(),
            detail: None,
            kind,
        });
    }

    pub fn set_status_detail(
        &mut self,
        text: impl Into<String>,
        kind: StatusKind,
        detail: Option<String>,
    ) {
        self.status = Some(StatusMessage {
            text: text.into(),
            detail,
            kind,
        });
    }

    pub fn clear_status(&mut self) {
        self.status = None;
    }

    /// Wrong-password state: error text, red mask, focus returns to password.
    pub fn auth_failed(&mut self, message: &str, detail: Option<&str>) {
        let text = if self.caps_lock {
            format!("{message} — Caps Lock is on")
        } else {
            message.to_string()
        };
        self.set_status_detail(text, StatusKind::Error, detail.map(str::to_string));
        self.error_state = true;
    }

    /// First edit after a failure clears the red mask.
    pub fn password_edited(&mut self) {
        self.error_state = false;
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn reset_password(&mut self) {
        self.password.clear();
    }

    /// Validate and build one submission. Failures set the card status.
    pub fn submit(&mut self) -> Option<LoginSubmission> {
        if self.busy {
            return None;
        }
        let user = self.user.text().trim().to_string();
        let user = if user.is_empty() {
            self.default_user.trim().to_string()
        } else {
            user
        };
        if user.is_empty() {
            self.set_status("Enter a username", StatusKind::Info);
            return None;
        }
        let session = if self.lock_mode {
            None
        } else {
            let Some(index) = self.selected_session else {
                self.set_status("No session selected", StatusKind::Error);
                return None;
            };
            let Some(session) = self.sessions.get(index).cloned() else {
                self.set_status("No session selected", StatusKind::Error);
                return None;
            };
            Some(session)
        };
        self.clear_status();
        self.busy = true;
        Some(LoginSubmission {
            user,
            password: self.password.text().to_string(),
            session,
        })
    }

    /// Preview-mode status line for a simulated submission.
    pub fn preview_submission_message(&mut self, submission: &LoginSubmission) {
        let session = submission
            .session
            .as_ref()
            .map(|session| format!("{} ({})", session.name, session.session_type.as_str()))
            .unwrap_or_else(|| "lock".to_string());
        self.set_status(
            format!("Preview: would start {session} as {}", submission.user),
            StatusKind::Info,
        );
        self.busy = false;
    }
}

/// Helper to build a small session list in preview and tests.
pub fn sample_sessions() -> Vec<SessionEntry> {
    vec![SessionEntry::new(
        "hyprland.desktop",
        "Hyprland",
        vec!["start-hyprland".into()],
        "Hyprland",
        SessionType::Wayland,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn submission_validates_user_session_and_busy_state() {
        let sessions = sample_sessions();
        let mut card = LoginCardState::new(false, "", "", sessions, Some(0));
        card.user.clear();
        card.set_busy(false);
        assert_eq!(card.submit(), None);
        assert_eq!(
            card.status,
            Some(StatusMessage {
                text: "Enter a username".into(),
                detail: None,
                kind: StatusKind::Info,
            })
        );
        card.user.set_text("alice");
        let submission = card.submit().unwrap();
        assert_eq!(submission.user, "alice");
        assert_eq!(submission.session.unwrap().id, "hyprland.desktop");
        assert!(card.busy);
        assert_eq!(card.submit(), None);
        card.set_busy(false);
        card.selected_session = None;
        card.clear_status();
        assert_eq!(card.submit(), None);
        assert_eq!(card.status.as_ref().unwrap().kind, StatusKind::Error);
    }

    #[test]
    fn auth_failure_sets_error_state_and_caps_lock_suffix() {
        let mut card = LoginCardState::new(true, "", "", Vec::new(), None);
        card.caps_lock = true;
        card.auth_failed("Wrong password. Try again.", None);
        assert!(card.error_state);
        assert_eq!(
            card.status.as_ref().unwrap().text,
            "Wrong password. Try again. — Caps Lock is on"
        );
        card.password_edited();
        assert!(!card.error_state);
        assert_eq!(card.password.visible_text(), "");
    }
}
