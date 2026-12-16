//! Greeter applet strip host, local domains and logind power actions.

use tinshell_applets::Applet;

/// Domains the greeter binds in process, before any user session exists.
pub const LOCAL_DOMAINS: &[&str] = &[
    "battery",
    "brightness",
    "cpu",
    "system",
    "power-profile",
    "tlp",
    "power-supply-events",
    "volume",
    "fs",
];

/// Domains read from the session applets socket.
pub const SESSION_SOCKET_DOMAINS: &[&str] = &["mpris", "media-window"];

/// Power actions the greeter calls directly on logind.
pub const POWER_ACTIONS: &[&str] = &["sleep", "hibernate", "reboot", "shutdown"];

/// Greeter strip configuration and hosted applets.
pub struct StripHost {
    pub applets: Vec<Box<dyn Applet>>,
    pub margin_bottom: f64,
}

impl StripHost {
    pub fn new(margin_bottom: f64) -> Self {
        Self {
            applets: Vec::new(),
            margin_bottom,
        }
    }

    /// True when the greeter answers this domain in process.
    pub fn is_local_domain(domain: &str) -> bool {
        LOCAL_DOMAINS.contains(&domain)
    }

    /// True when the domain travels over the session applets socket.
    pub fn is_session_domain(domain: &str) -> bool {
        SESSION_SOCKET_DOMAINS.contains(&domain)
    }
}

/// logind Manager method for a greeter power action. Session actions such as
/// lock and logout return none because the greeter has no session to end.
pub fn logind_method(action: &str) -> Option<&'static str> {
    match action {
        "sleep" => Some("Suspend"),
        "hibernate" => Some("Hibernate"),
        "reboot" => Some("Reboot"),
        "shutdown" => Some("PowerOff"),
        _ => None,
    }
}

/// Volume cell policy: the lock mode reads the live sink; before login there
/// is no session audio and the cell reports no sink.
pub fn volume_available(is_lock: bool) -> bool {
    is_lock
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_session_domains_are_split() {
        for domain in LOCAL_DOMAINS {
            assert!(StripHost::is_local_domain(domain), "{domain}");
            assert!(!StripHost::is_session_domain(domain), "{domain}");
        }
        for domain in SESSION_SOCKET_DOMAINS {
            assert!(StripHost::is_session_domain(domain), "{domain}");
            assert!(!StripHost::is_local_domain(domain), "{domain}");
        }
        assert!(StripHost::is_local_domain("battery"));
        assert!(StripHost::is_local_domain("volume"));
        assert!(StripHost::is_session_domain("mpris"));
    }

    #[test]
    fn power_actions_map_to_logind_methods() {
        assert_eq!(logind_method("sleep"), Some("Suspend"));
        assert_eq!(logind_method("hibernate"), Some("Hibernate"));
        assert_eq!(logind_method("reboot"), Some("Reboot"));
        assert_eq!(logind_method("shutdown"), Some("PowerOff"));
        assert_eq!(logind_method("lock"), None);
        assert_eq!(logind_method("logout"), None);
        assert!(!volume_available(false));
        assert!(volume_available(true));
        let host = StripHost::new(8.0);
        assert_eq!(host.margin_bottom, 8.0);
        assert!(host.applets.is_empty());
    }
}
