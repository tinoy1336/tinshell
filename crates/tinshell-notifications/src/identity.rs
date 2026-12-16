//! Wayland identity names and layer descriptors for notifications.

use tinshell_services::ServiceNames;

/// Prefix shared by both notification layer namespaces.
pub const NOTIFICATIONS_NAMESPACE_PREFIX: &str = "notifications-";
/// Centre layer namespace.
pub const NOTIFICATIONS_CENTRE_NAMESPACE: &str = "notifications-centre";
/// Popup overlay layer namespace.
pub const NOTIFICATIONS_POPUP_NAMESPACE: &str = "notifications-popup";

/// Compositor blur rule parameters for the notification layers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceBlurRule {
    pub namespace_prefix: &'static str,
    pub blur: bool,
    pub ignore_alpha: f64,
}

/// Blur rule matching both notification layers.
pub fn blur_rule() -> SurfaceBlurRule {
    SurfaceBlurRule {
        namespace_prefix: NOTIFICATIONS_NAMESPACE_PREFIX,
        blur: true,
        ignore_alpha: 0.2,
    }
}

/// Layer-shell attributes without a direct window-crate dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceDescriptor {
    pub namespace: &'static str,
    pub layer: &'static str,
    pub anchors: &'static [&'static str],
    pub keyboard: &'static str,
    pub exclusivity: &'static str,
    pub margin_top: i32,
}

/// Popup overlay layer descriptor.
pub fn popup_descriptor() -> SurfaceDescriptor {
    SurfaceDescriptor {
        namespace: NOTIFICATIONS_POPUP_NAMESPACE,
        layer: "overlay",
        anchors: &["top", "left", "right"],
        keyboard: "none",
        exclusivity: "ignore",
        margin_top: 0,
    }
}

/// Centre layer descriptor.
pub fn centre_descriptor() -> SurfaceDescriptor {
    SurfaceDescriptor {
        namespace: NOTIFICATIONS_CENTRE_NAMESPACE,
        layer: "top",
        anchors: &["top"],
        keyboard: "exclusive",
        exclusivity: "ignore",
        margin_top: 0,
    }
}

/// D-Bus name claimed by the notifications daemon for one deployment.
pub fn daemon_bus_name(names: &ServiceNames) -> &str {
    names.notifications_bus.as_str()
}

/// D-Bus object path served by the notifications daemon.
pub fn daemon_object_path(names: &ServiceNames) -> &str {
    names.notifications_path.as_str()
}

/// Keybind command that toggles the centre.
pub const CENTRE_KEYBIND: &str = "SUPER + TAB";
pub const CENTRE_KEYBIND_COMMAND: &str = "notifications toggle-centre";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_descriptors_match_the_compositor_contract() {
        assert_eq!(NOTIFICATIONS_POPUP_NAMESPACE, "notifications-popup");
        assert_eq!(NOTIFICATIONS_CENTRE_NAMESPACE, "notifications-centre");
        assert_eq!(blur_rule().namespace_prefix, "notifications-");
        assert_eq!(blur_rule().ignore_alpha, 0.2);
        let popup = popup_descriptor();
        assert_eq!(popup.namespace, "notifications-popup");
        assert_eq!(popup.layer, "overlay");
        assert_eq!(popup.anchors, &["top", "left", "right"]);
        assert_eq!(popup.keyboard, "none");
        let centre = centre_descriptor();
        assert_eq!(centre.namespace, "notifications-centre");
        assert_eq!(centre.layer, "top");
        assert_eq!(centre.anchors, &["top"]);
        assert_eq!(centre.keyboard, "exclusive");
    }

    #[test]
    fn daemon_name_uses_deployment_service_names() {
        let production = ServiceNames::production();
        assert_eq!(
            daemon_bus_name(&production),
            "org.freedesktop.Notifications"
        );
        assert_eq!(
            daemon_object_path(&production),
            "/org/freedesktop/Notifications"
        );
        let development = ServiceNames::development("notifications");
        assert_ne!(daemon_bus_name(&development), daemon_bus_name(&production));
        assert_eq!(
            daemon_object_path(&development),
            daemon_object_path(&production)
        );
    }
}
