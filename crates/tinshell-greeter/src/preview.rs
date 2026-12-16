//! Windowed preview mode helpers. Preview runs in the live session with no
//! greetd, PAM or session lock.

use crate::login::{LoginCardState, LoginSubmission};

/// Default preview window width.
pub const PREVIEW_WIDTH: f64 = 960.0;
/// Default preview window height.
pub const PREVIEW_HEIGHT: f64 = 640.0;
/// Preview window title shown by the windowed prototype.
pub const PREVIEW_WINDOW_TITLE: &str = "TINSHELL greeter (preview)";

/// Status line a preview submission reports instead of starting a session.
pub fn preview_submit_message(submission: &LoginSubmission) -> String {
    match &submission.session {
        Some(session) => format!(
            "Preview: would start {} ({}) as {}",
            session.name,
            session.session_type.as_str(),
            submission.user
        ),
        None => "Preview: unlock (PAM not invoked)".to_string(),
    }
}

/// Apply the preview submission feedback to a card.
pub fn apply_preview_submission(card: &mut LoginCardState, submission: &LoginSubmission) {
    card.preview_submission_message(submission);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{SessionEntry, SessionType};

    #[test]
    fn preview_message_names_session_and_user() {
        let submission = LoginSubmission {
            user: "alice".into(),
            password: String::new(),
            session: Some(SessionEntry::new(
                "hyprland.desktop",
                "Hyprland",
                vec!["start-hyprland".into()],
                "Hyprland",
                SessionType::Wayland,
            )),
        };
        assert_eq!(
            preview_submit_message(&submission),
            "Preview: would start Hyprland (wayland) as alice"
        );
        let mut card = LoginCardState::new(false, "", "", Vec::new(), None);
        apply_preview_submission(&mut card, &submission);
        assert!(!card.busy);
        assert_eq!(
            card.status.as_ref().unwrap().text,
            "Preview: would start Hyprland (wayland) as alice"
        );
        let lock = LoginSubmission {
            user: "owner".into(),
            password: String::new(),
            session: None,
        };
        assert_eq!(
            preview_submit_message(&lock),
            "Preview: unlock (PAM not invoked)"
        );
        assert_eq!(PREVIEW_WINDOW_TITLE, "TINSHELL greeter (preview)");
        assert_eq!((PREVIEW_WIDTH, PREVIEW_HEIGHT), (960.0, 640.0));
    }
}
