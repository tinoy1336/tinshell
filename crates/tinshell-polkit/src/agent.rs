//! Polkit agent registration state.

use tinshell_services::PolkitSubject;

/// Registration state for the agent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentState {
    pub registered: bool,
    pub subject: Option<PolkitSubject>,
    pub locale: Option<String>,
}

impl AgentState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a registration for the given active session id.
    pub fn register(&mut self, session_id: &str, locale: &str) -> PolkitSubject {
        let subject = PolkitSubject::unix_session(session_id);
        self.registered = true;
        self.subject = Some(subject.clone());
        self.locale = Some(locale.to_string());
        subject
    }

    pub fn unregister(&mut self) {
        self.registered = false;
        self.subject = None;
        self.locale = None;
    }

    /// Human-readable subject kind and id.
    pub fn subject_text(&self) -> Option<String> {
        self.subject
            .as_ref()
            .map(|subject| format!("{}:{}", subject.kind, subject.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_services::POLKIT_SUBJECT_KIND;

    #[test]
    fn register_uses_unix_session_subject_kind() {
        let mut state = AgentState::new();
        let subject = state.register("7", "en_CA.UTF-8");
        assert_eq!(subject.kind, POLKIT_SUBJECT_KIND);
        assert_eq!(subject.session_id(), Some("7"));
        assert_eq!(state.subject_text().as_deref(), Some("unix-session:7"));
        state.unregister();
        assert!(!state.registered);
        assert!(state.subject_text().is_none());
    }
}
