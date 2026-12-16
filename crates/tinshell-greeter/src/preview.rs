//! Windowed preview mode helpers. Preview runs in the live session with no
//! greetd, PAM or session lock.

use crate::login::{LoginCardState, LoginSubmission};

/// Status line a preview submission reports instead of starting a session.
pub fn preview_submit_message(submission: &LoginSubmission) -> String {
    let session = match &submission.session {
        Some(session) => format!("{} ({})", session.name, session.session_type.as_str()),
        None => "lock".to_string(),
    };
    format!("Preview: would start {session} as {}", submission.user)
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
    }
}
