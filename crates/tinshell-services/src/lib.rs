//! Service clients and protocol interfaces for tinshell v2.
//!
//! This crate owns the fixed external names for D-Bus services, the PAM
//! authentication wrapper, the Hyprland command and event socket client, the
//! systemd command builders, and the client traits apps use to call
//! notifications, portal and polkit. Command routing lives in
//! `tinshell-ipc` (`RouterIo`).
//!
//! Production names match the names other software already knows. Development
//! names carry a tag and never match production names.

pub mod auth;
pub mod dbus;
pub mod fs_watch;
pub mod greetd;
pub mod hyprland;
pub mod media_preview;
pub mod pam;
pub mod portal;
pub mod settings;
pub mod systemd;

#[cfg(test)]
mod test_support;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// External D-Bus names, object paths and interfaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceNames {
    pub notifications_bus: String,
    pub notifications_path: String,
    pub notifications_interface: String,
    pub portal_backend_bus: String,
    pub portal_object_path: String,
    pub portal_file_chooser_interface: String,
    pub portal_request_interface: String,
    pub polkit_authority_bus: String,
    pub polkit_authority_path: String,
    pub polkit_authority_interface: String,
    pub polkit_agent_bus: String,
    pub polkit_agent_path: String,
    pub polkit_agent_interface: String,
    pub polkit_helper_socket: String,
    pub mpris_bus: String,
}

impl ServiceNames {
    /// Names used at switchover.
    pub fn production() -> Self {
        Self {
            notifications_bus: "org.freedesktop.Notifications".to_string(),
            notifications_path: "/org/freedesktop/Notifications".to_string(),
            notifications_interface: "org.freedesktop.Notifications".to_string(),
            portal_backend_bus: "org.freedesktop.impl.portal.desktop.tinshell-portal".to_string(),
            portal_object_path: "/org/freedesktop/portal/desktop".to_string(),
            portal_file_chooser_interface: "org.freedesktop.impl.portal.FileChooser".to_string(),
            portal_request_interface: "org.freedesktop.impl.portal.Request".to_string(),
            polkit_authority_bus: "org.freedesktop.PolicyKit1".to_string(),
            polkit_authority_path: "/org/freedesktop/PolicyKit1/Authority".to_string(),
            polkit_authority_interface: "org.freedesktop.PolicyKit1.Authority".to_string(),
            polkit_agent_bus: "io.Astal.polkit".to_string(),
            polkit_agent_path: "/org/freedesktop/PolicyKit1/AuthenticationAgent".to_string(),
            polkit_agent_interface: "org.freedesktop.PolicyKit1.AuthenticationAgent".to_string(),
            polkit_helper_socket: "/run/polkit/agent-helper.socket".to_string(),
            mpris_bus: "org.mpris.MediaPlayer2.player".to_string(),
        }
    }

    /// Names for a development instance, all distinct from production names.
    pub fn development(tag: &str) -> Self {
        Self {
            notifications_bus: format!("org.tinshell.v2dev.{tag}.Notifications"),
            notifications_path: "/org/freedesktop/Notifications".to_string(),
            notifications_interface: "org.freedesktop.Notifications".to_string(),
            portal_backend_bus: format!("org.tinshell.v2dev.{tag}.portal"),
            portal_object_path: "/org/freedesktop/portal/desktop".to_string(),
            portal_file_chooser_interface: "org.freedesktop.impl.portal.FileChooser".to_string(),
            portal_request_interface: "org.freedesktop.impl.portal.Request".to_string(),
            polkit_authority_bus: "org.freedesktop.PolicyKit1".to_string(),
            polkit_authority_path: "/org/freedesktop/PolicyKit1/Authority".to_string(),
            polkit_authority_interface: "org.freedesktop.PolicyKit1.Authority".to_string(),
            polkit_agent_bus: format!("io.Astal.v2dev.{tag}.polkit"),
            polkit_agent_path: "/org/freedesktop/PolicyKit1/AuthenticationAgent".to_string(),
            polkit_agent_interface: "org.freedesktop.PolicyKit1.AuthenticationAgent".to_string(),
            polkit_helper_socket: "/run/polkit/agent-helper.socket".to_string(),
            mpris_bus: format!("org.tinshell.v2dev.{tag}.player"),
        }
    }
}

/// Polkit subject kind used by `polkit status` and `polkit register`.
pub const POLKIT_SUBJECT_KIND: &str = "unix-session";

/// Applets backend namespace.
pub const APPLETS_NAMESPACE: &str = "applets";

/// Service call failure.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ServiceError {
    #[error("{0} is unavailable: {1}")]
    Unavailable(String, String),
    #[error("permission denied: {0}")]
    Denied(String),
    #[error("{0}")]
    Failed(String),
    #[error("cancelled")]
    Cancelled,
}

/// Notification urgency tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

impl Urgency {
    /// D-Bus hint byte value: 0 low, 1 normal, 2 critical.
    pub const fn hint_byte(self) -> u8 {
        match self {
            Urgency::Low => 0,
            Urgency::Normal => 1,
            Urgency::Critical => 2,
        }
    }
}

/// Notification action paired with its identifier and label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAction {
    pub id: String,
    pub label: String,
}

/// One notification sent through the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    pub app_name: String,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<NotificationAction>,
    pub urgency: Urgency,
    pub image_path: Option<String>,
    pub category: Option<String>,
}

impl Notification {
    pub fn new(
        app_name: impl Into<String>,
        summary: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            app_name: app_name.into(),
            replaces_id: 0,
            app_icon: String::new(),
            summary: summary.into(),
            body: body.into(),
            actions: Vec::new(),
            urgency: Urgency::Normal,
            image_path: None,
            category: None,
        }
    }
}

/// Client interface for `org.freedesktop.Notifications`.
pub trait NotificationClient {
    fn notify(&self, notification: &Notification) -> Result<u32, ServiceError>;
    fn close(&self, id: u32) -> Result<(), ServiceError>;
    fn capabilities(&self) -> Result<Vec<String>, ServiceError>;
}

/// Portal response codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum PortalResponseCode {
    Success = 0,
    Cancelled = 1,
    Other = 2,
}

impl PortalResponseCode {
    pub const fn code(self) -> u32 {
        self as u32
    }

    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(PortalResponseCode::Success),
            1 => Some(PortalResponseCode::Cancelled),
            2 => Some(PortalResponseCode::Other),
            _ => None,
        }
    }
}

/// One file-chooser backend request.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalFileChooserRequest {
    pub handle: String,
    pub app_id: String,
    pub parent_window: String,
    pub title: String,
    pub options: BTreeMap<String, Value>,
}

/// File-chooser backend reply: response code and results dictionary.
#[derive(Debug, Clone, PartialEq)]
pub struct PortalFileChooserReply {
    pub response: PortalResponseCode,
    pub results: BTreeMap<String, Value>,
}

/// Backend interface for the file-chooser portal.
pub trait PortalFileChooserBackend {
    fn open_file(
        &self,
        request: &PortalFileChooserRequest,
    ) -> Result<PortalFileChooserReply, ServiceError>;
    fn save_file(
        &self,
        request: &PortalFileChooserRequest,
    ) -> Result<PortalFileChooserReply, ServiceError>;
    fn save_files(
        &self,
        request: &PortalFileChooserRequest,
    ) -> Result<PortalFileChooserReply, ServiceError>;
    fn close(&self, handle: &str) -> Result<(), ServiceError>;
}

/// Polkit authentication subject.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolkitSubject {
    pub kind: String,
    pub id: String,
}

impl PolkitSubject {
    /// A `unix-session` subject with the session id detail.
    pub fn unix_session(session_id: impl Into<String>) -> Self {
        Self {
            kind: POLKIT_SUBJECT_KIND.to_string(),
            id: session_id.into(),
        }
    }

    /// The `session-id` detail value.
    pub fn session_id(&self) -> Option<&str> {
        (self.kind == POLKIT_SUBJECT_KIND).then_some(self.id.as_str())
    }
}

/// Agent registration status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolkitStatus {
    pub registered: bool,
    pub subject: Option<PolkitSubject>,
}

/// Client interface for the polkit authentication agent.
pub trait PolkitAgentClient {
    fn status(&self) -> Result<PolkitStatus, ServiceError>;
    fn register(&self, subject: &PolkitSubject, locale: &str) -> Result<(), ServiceError>;
    fn unregister(&self) -> Result<(), ServiceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_service_names_match_external_contract() {
        let names = ServiceNames::production();
        assert_eq!(names.notifications_bus, "org.freedesktop.Notifications");
        assert_eq!(names.notifications_path, "/org/freedesktop/Notifications");
        assert_eq!(
            names.portal_backend_bus,
            "org.freedesktop.impl.portal.desktop.tinshell-portal"
        );
        assert_eq!(names.portal_object_path, "/org/freedesktop/portal/desktop");
        assert_eq!(names.polkit_authority_bus, "org.freedesktop.PolicyKit1");
        assert_eq!(
            names.polkit_authority_path,
            "/org/freedesktop/PolicyKit1/Authority"
        );
        assert_eq!(
            names.polkit_agent_path,
            "/org/freedesktop/PolicyKit1/AuthenticationAgent"
        );
        assert_eq!(
            names.polkit_helper_socket,
            "/run/polkit/agent-helper.socket"
        );
        assert_eq!(names.mpris_bus, "org.mpris.MediaPlayer2.player");
        assert_eq!(APPLETS_NAMESPACE, "applets");
    }

    #[test]
    fn development_service_names_differ_from_production() {
        let production = ServiceNames::production();
        let development = ServiceNames::development("dock");
        assert_ne!(development.notifications_bus, production.notifications_bus);
        assert_ne!(
            development.portal_backend_bus,
            production.portal_backend_bus
        );
        assert_ne!(development.polkit_agent_bus, production.polkit_agent_bus);
        assert_ne!(development.mpris_bus, production.mpris_bus);
        assert_ne!(
            development.notifications_bus,
            ServiceNames::development("notes").notifications_bus
        );
    }

    #[test]
    fn urgency_hint_bytes_follow_tiers() {
        assert_eq!(Urgency::Low.hint_byte(), 0);
        assert_eq!(Urgency::Normal.hint_byte(), 1);
        assert_eq!(Urgency::Critical.hint_byte(), 2);
    }

    #[test]
    fn portal_response_codes_round_trip() {
        for code in [
            PortalResponseCode::Success,
            PortalResponseCode::Cancelled,
            PortalResponseCode::Other,
        ] {
            assert_eq!(PortalResponseCode::from_code(code.code()), Some(code));
        }
        assert_eq!(PortalResponseCode::from_code(3), None);
        assert_eq!(PortalResponseCode::Cancelled.code(), 1);
    }

    #[test]
    fn polkit_subject_uses_unix_session_kind() {
        let subject = PolkitSubject::unix_session("7");
        assert_eq!(subject.kind, "unix-session");
        assert_eq!(subject.session_id(), Some("7"));
        let other = PolkitSubject {
            kind: "session".into(),
            id: "7".into(),
        };
        assert_eq!(other.session_id(), None);
    }
}
