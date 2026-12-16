//! Login session entries and desktop-field cleaning.

/// Session protocol family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionType {
    Wayland,
    X11,
}

impl SessionType {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionType::Wayland => "wayland",
            SessionType::X11 => "x11",
        }
    }
}

/// One login session offered by the greeter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    /// `.desktop` basename, e.g. `hyprland.desktop`; also the config key.
    pub id: String,
    pub name: String,
    pub exec: Vec<String>,
    pub env: Vec<String>,
    pub session_type: SessionType,
}

impl SessionEntry {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        exec: Vec<String>,
        desktop_names: &str,
        session_type: SessionType,
    ) -> Self {
        let name = name.into();
        let desktop = desktop_names
            .split(';')
            .find(|part| !part.is_empty())
            .unwrap_or(&name);
        let env = vec![
            format!("XDG_SESSION_TYPE={}", session_type.as_str()),
            format!("XDG_SESSION_DESKTOP={name}"),
            format!("XDG_CURRENT_DESKTOP={desktop}"),
        ];
        Self {
            id: id.into(),
            name,
            exec,
            env,
            session_type,
        }
    }
}

/// Remove freedesktop Exec field codes and collapse `%%` to `%`.
pub fn clean_exec(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('%') => {
                chars.next();
                out.push('%');
            }
            Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'i' | 'c' | 'k' | 'v' | 'm') => {
                chars.next();
            }
            Some(_) | None => out.push('%'),
        }
    }
    out.trim().to_string()
}

/// Split an Exec line into argv after cleaning field codes.
pub fn parse_exec(raw: &str) -> Vec<String> {
    clean_exec(raw)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Default selection index: the configured session id when present, else the
/// first entry.
pub fn default_selection(sessions: &[SessionEntry], default_id: &str) -> Option<usize> {
    sessions
        .iter()
        .position(|entry| entry.id == default_id)
        .or_else(|| (!sessions.is_empty()).then_some(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_field_codes_are_removed_and_double_percent_kept() {
        assert_eq!(clean_exec("hyprland %U"), "hyprland");
        assert_eq!(clean_exec("app --percent=100%% %f"), "app --percent=100%");
        assert_eq!(parse_exec("  sway  %F "), vec!["sway"]);
    }

    #[test]
    fn session_env_sets_the_three_greetd_variables() {
        let entry = SessionEntry::new(
            "hyprland.desktop",
            "Hyprland",
            vec!["Hyprland".into()],
            "Hyprland;",
            SessionType::Wayland,
        );
        assert_eq!(
            entry.env,
            vec![
                "XDG_SESSION_TYPE=wayland",
                "XDG_SESSION_DESKTOP=Hyprland",
                "XDG_CURRENT_DESKTOP=Hyprland"
            ]
        );
        assert_eq!(SessionType::X11.as_str(), "x11");
    }

    #[test]
    fn default_selection_prefers_configured_session_then_first() {
        let sessions = vec![
            SessionEntry::new(
                "a.desktop",
                "A",
                vec!["a".into()],
                "A",
                SessionType::Wayland,
            ),
            SessionEntry::new(
                "b.desktop",
                "B",
                vec!["b".into()],
                "B",
                SessionType::Wayland,
            ),
        ];
        assert_eq!(default_selection(&sessions, "b.desktop"), Some(1));
        assert_eq!(default_selection(&sessions, "missing"), Some(0));
        assert_eq!(default_selection(&[], "b.desktop"), None);
    }
}
