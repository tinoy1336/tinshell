use tinshell_config::ConfigStore;

use crate::style::NotificationStyle;

/// Style derived from the shipped defaults without touching the disk.
pub(crate) fn style() -> NotificationStyle {
    NotificationStyle::from_config(&ConfigStore::new(
        "/tmp/tinshell-notifications-test-never-written.json",
        crate::config::schema(),
        crate::config::defaults(),
    ))
}
