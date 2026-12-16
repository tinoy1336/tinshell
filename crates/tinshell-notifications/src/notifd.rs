//! Notification entries, live stack, history and inhibitor set.

use std::collections::BTreeSet;

use tinshell_services::Urgency;

/// One notification tracked by the daemon.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationEntry {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    pub body: String,
    pub urgency: Urgency,
    pub live: bool,
}

/// In-memory notification state. Persistence of unresolved entries belongs to
/// the daemon transport added by the app implementation.
#[derive(Debug, Default, Clone)]
pub struct NotificationStore {
    next_id: u32,
    entries: Vec<NotificationEntry>,
    inhibitors: BTreeSet<String>,
}

impl NotificationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(
        &mut self,
        app_name: impl Into<String>,
        summary: impl Into<String>,
        body: impl Into<String>,
        urgency: Urgency,
    ) -> u32 {
        self.next_id += 1;
        let id = self.next_id;
        self.entries.push(NotificationEntry {
            id,
            app_name: app_name.into(),
            summary: summary.into(),
            body: body.into(),
            urgency,
            live: true,
        });
        id
    }

    /// Newest-first live entries.
    pub fn live_entries(&self) -> Vec<&NotificationEntry> {
        self.entries
            .iter()
            .rev()
            .filter(|entry| entry.live)
            .collect()
    }

    /// Newest-first full history.
    pub fn history(&self) -> Vec<&NotificationEntry> {
        self.entries.iter().rev().collect()
    }

    /// Take an entry off the live stack while keeping its history row.
    pub fn dismiss(&mut self, id: u32) -> bool {
        match self.entries.iter_mut().find(|entry| entry.id == id) {
            Some(entry) if entry.live => {
                entry.live = false;
                true
            }
            _ => false,
        }
    }

    /// Dismiss and drop an entry from history.
    pub fn forget(&mut self, id: u32) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.id != id);
        before != self.entries.len()
    }

    /// Dismiss every live entry and wipe history.
    pub fn close_all(&mut self) {
        self.entries.clear();
    }

    pub fn add_inhibitor(&mut self, app_id: impl Into<String>) -> bool {
        self.inhibitors.insert(app_id.into())
    }

    pub fn remove_inhibitor(&mut self, app_id: &str) -> bool {
        self.inhibitors.remove(app_id)
    }

    pub fn clear_inhibitors(&mut self) {
        self.inhibitors.clear();
    }

    pub fn inhibitors(&self) -> Vec<&str> {
        self.inhibitors.iter().map(String::as_str).collect()
    }

    /// True when popups are suppressed for `app_name`.
    pub fn popup_suppressed(&self, app_name: &str, dnd: bool, centre_open: bool) -> bool {
        dnd || centre_open || self.inhibitors.contains(app_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismiss_keeps_history_and_forget_drops_it() {
        let mut store = NotificationStore::new();
        let first = store.push("app", "one", "body", Urgency::Normal);
        let second = store.push("app", "two", "body", Urgency::Critical);
        assert_eq!(store.live_entries().len(), 2);
        assert_eq!(store.live_entries()[0].id, second);
        assert!(store.dismiss(second));
        assert!(!store.dismiss(second));
        assert_eq!(store.live_entries().len(), 1);
        assert_eq!(store.history().len(), 2);
        assert_eq!(store.history()[0].id, second);
        assert_eq!(store.history()[1].id, first);
        assert!(store.forget(second));
        assert_eq!(store.history().len(), 1);
        store.close_all();
        assert!(store.history().is_empty());
    }

    #[test]
    fn inhibitors_and_dnd_suppress_popups() {
        let mut store = NotificationStore::new();
        assert!(store.add_inhibitor("chat"));
        assert!(!store.add_inhibitor("chat"));
        assert!(store.popup_suppressed("chat", false, false));
        assert!(!store.popup_suppressed("other", false, false));
        assert!(store.popup_suppressed("other", true, false));
        assert!(store.popup_suppressed("other", false, true));
        assert!(store.remove_inhibitor("chat"));
        assert!(!store.remove_inhibitor("chat"));
        store.add_inhibitor("second");
        store.clear_inhibitors();
        assert!(store.inhibitors().is_empty());
    }
}
