//! Login session entries, desktop-file parsing and session selection.

use std::path::{Path, PathBuf};

/// Wayland session desktop directories.
pub const WAYLAND_SESSION_DIR: &str = "/usr/share/wayland-sessions";
/// X11 session desktop directories.
pub const X11_SESSION_DIR: &str = "/usr/share/xsessions";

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

/// Parse the `Desktop Entry` keys of one `.desktop` file.
pub fn parse_desktop_text(
    text: &str,
    id: &str,
    session_type: SessionType,
    locale: Option<&str>,
    available: &dyn Fn(&str) -> bool,
) -> Option<SessionEntry> {
    let mut in_entry = false;
    let mut values: Vec<(String, String)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        values.push((key.trim().to_string(), value.trim().to_string()));
    }
    let lookup = |key: &str| -> Option<String> {
        if let Some(locale) = locale {
            let mut candidates = Vec::new();
            let base = locale.split('.').next().unwrap_or(locale);
            candidates.push(base.to_string());
            if let Some((language, _)) = base.split_once('_') {
                candidates.push(language.to_string());
            }
            for candidate in candidates {
                let localized = format!("{key}[{candidate}]");
                if let Some((_, value)) = values.iter().find(|(name, _)| *name == localized) {
                    return Some(value.clone());
                }
            }
        }
        values
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
    };
    let name = lookup("Name").unwrap_or_default();
    let exec = lookup("Exec").unwrap_or_default();
    if name.is_empty() || exec.is_empty() {
        return None;
    }
    let try_exec = lookup("TryExec").unwrap_or_default();
    let probe = if try_exec.is_empty() {
        exec.split_whitespace()
            .next()
            .unwrap_or_default()
            .trim_matches(|ch| ch == '"' || ch == '\'')
            .to_string()
    } else {
        try_exec
            .trim_matches(|ch| ch == '"' || ch == '\'')
            .to_string()
    };
    if !available(&probe) {
        return None;
    }
    let argv = parse_exec(&exec);
    if argv.is_empty() {
        return None;
    }
    let desktop_names = lookup("DesktopNames").unwrap_or_else(|| name.clone());
    Some(SessionEntry::new(
        id,
        name,
        argv,
        &desktop_names,
        session_type,
    ))
}

/// Scan one session directory for available entries sorted by id.
pub fn scan_dir(
    dir: &Path,
    session_type: SessionType,
    locale: Option<&str>,
    available: &dyn Fn(&str) -> bool,
) -> Vec<SessionEntry> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext == "desktop")
        })
        .collect();
    files.sort();
    let mut sessions = Vec::new();
    for path in files {
        let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(entry) = parse_desktop_text(&text, id, session_type, locale, available) {
            sessions.push(entry);
        }
    }
    sessions
}

/// Program lookup used for the TryExec gate.
pub fn program_available(probe: &str, path_env: Option<&str>) -> bool {
    if probe.is_empty() {
        return false;
    }
    let path = Path::new(probe);
    if path.is_absolute() {
        return path.exists();
    }
    if probe.contains('/') {
        return path.exists();
    }
    let Some(path_env) = path_env else {
        return false;
    };
    path_env
        .split(':')
        .filter(|part| !part.is_empty())
        .any(|part| Path::new(part).join(probe).exists())
}

/// Scan session directories, wayland first then x11.
pub fn scan_sessions(
    wayland_dir: &Path,
    x11_dir: &Path,
    locale: Option<&str>,
    available: &dyn Fn(&str) -> bool,
) -> Vec<SessionEntry> {
    let mut sessions = scan_dir(wayland_dir, SessionType::Wayland, locale, available);
    sessions.extend(scan_dir(x11_dir, SessionType::X11, locale, available));
    sessions
}

/// Locale used for localized `Name[...]` keys.
pub fn current_locale() -> Option<String> {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key)
            && !value.is_empty()
            && value != "C"
            && value != "POSIX"
        {
            return Some(value);
        }
    }
    None
}

/// Enumerate the installed login sessions with their availability gate.
pub fn load_sessions() -> Vec<SessionEntry> {
    let path_env = std::env::var("PATH").ok();
    let locale = current_locale();
    let available = |probe: &str| program_available(probe, path_env.as_deref());
    scan_sessions(
        Path::new(WAYLAND_SESSION_DIR),
        Path::new(X11_SESSION_DIR),
        locale.as_deref(),
        &available,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch_dir() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-greeter-sessions-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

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

    #[test]
    fn desktop_parse_uses_locale_tryexec_and_exec_cleanup() {
        let text = "\
[Desktop Entry]
Name=Hyprland
Name[de]=Hyprland DE
Exec=Hyprland %U
TryExec=Hyprland
DesktopNames=Hyprland;niri
";
        let entry = parse_desktop_text(
            text,
            "hyprland.desktop",
            SessionType::Wayland,
            Some("de_DE.UTF-8"),
            &|probe| probe == "Hyprland",
        )
        .unwrap();
        assert_eq!(entry.name, "Hyprland DE");
        assert_eq!(entry.exec, vec!["Hyprland"]);
        assert_eq!(
            entry.env,
            vec![
                "XDG_SESSION_TYPE=wayland",
                "XDG_SESSION_DESKTOP=Hyprland DE",
                "XDG_CURRENT_DESKTOP=Hyprland"
            ]
        );
        assert!(
            parse_desktop_text(
                text,
                "hyprland.desktop",
                SessionType::Wayland,
                None,
                &|probe| probe == "missing"
            )
            .is_none()
        );
    }

    #[test]
    fn scan_filters_unavailable_sessions_and_keeps_wayland_before_x11() {
        let dir = scratch_dir();
        let wayland = dir.join("wayland");
        let x11 = dir.join("xsessions");
        std::fs::create_dir_all(&wayland).unwrap();
        std::fs::create_dir_all(&x11).unwrap();
        std::fs::write(
            wayland.join("b.desktop"),
            "[Desktop Entry]\nName=B\nExec=b\nDesktopNames=B\n",
        )
        .unwrap();
        std::fs::write(
            wayland.join("a.desktop"),
            "[Desktop Entry]\nName=A\nExec=a --flag %U\nTryExec=a\n",
        )
        .unwrap();
        std::fs::write(
            wayland.join("hidden.desktop"),
            "[Desktop Entry]\nName=Hidden\nExec=hidden\nTryExec=uwsm\n",
        )
        .unwrap();
        std::fs::write(wayland.join("not-a-session.txt"), "ignored").unwrap();
        std::fs::write(
            x11.join("xterm.desktop"),
            "[Desktop Entry]\nName=Xterm\nExec=xterm\n",
        )
        .unwrap();
        let sessions = scan_sessions(&wayland, &x11, None, &|probe| probe != "uwsm");
        let ids: Vec<&str> = sessions.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, vec!["a.desktop", "b.desktop", "xterm.desktop"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn program_availability_checks_absolute_and_path_entries() {
        assert!(!program_available("", Some("/bin")));
        assert!(program_available("/bin/sh", None));
        assert!(!program_available(
            "definitely-not-a-program-xyz",
            Some("/bin")
        ));
    }
}
