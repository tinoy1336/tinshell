//! Notification entries, live stack, history, expiry and inhibitor set.

use std::collections::{BTreeMap, BTreeSet};

use tinshell_services::{NotificationAction, Urgency};

use crate::style::NotificationStyle;

/// One D-Bus hint value kept with a notification.
#[derive(Debug, Clone, PartialEq)]
pub enum HintValue {
    Byte(u8),
    Int(i64),
    UInt(u64),
    Double(f64),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
}

impl HintValue {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            HintValue::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            HintValue::Byte(value) => Some(i64::from(*value)),
            HintValue::Int(value) => Some(*value),
            HintValue::UInt(value) => i64::try_from(*value).ok(),
            HintValue::Double(value) => Some(*value as i64),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            HintValue::Byte(value) => Some(f64::from(*value)),
            HintValue::Int(value) => Some(*value as f64),
            HintValue::UInt(value) => Some(*value as f64),
            HintValue::Double(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            HintValue::String(value) => Some(value.as_str()),
            _ => None,
        }
    }

    pub fn debug_text(&self) -> String {
        match self {
            HintValue::Byte(value) => value.to_string(),
            HintValue::Int(value) => value.to_string(),
            HintValue::UInt(value) => value.to_string(),
            HintValue::Double(value) => value.to_string(),
            HintValue::Bool(value) => value.to_string(),
            HintValue::String(value) => value.clone(),
            HintValue::Bytes(value) => format!("<{} bytes>", value.len()),
        }
    }
}

/// One notification tracked by the daemon.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationEntry {
    pub id: u32,
    pub app_name: String,
    pub app_icon: String,
    pub desktop_entry: Option<String>,
    pub summary: String,
    pub body: String,
    pub urgency: Urgency,
    pub live: bool,
    pub time: i64,
    pub actions: Vec<NotificationAction>,
    pub hints: BTreeMap<String, HintValue>,
    pub image: Option<String>,
    pub resident: bool,
    pub transient: bool,
    pub expire_timeout: i32,
    pub sender: Option<String>,
    pub category: Option<String>,
    pub sound_name: Option<String>,
    pub sound_file: Option<String>,
    pub suppress_sound: bool,
    pub x: i32,
    pub y: i32,
}

impl NotificationEntry {
    pub fn is_critical(&self) -> bool {
        self.urgency == Urgency::Critical
    }

    /// Name used by the centre grouping and the empty app label fallback.
    pub fn app_label(&self) -> &str {
        if !self.app_name.is_empty() {
            &self.app_name
        } else if let Some(desktop) = self.desktop_entry.as_deref() {
            if !desktop.is_empty() {
                desktop
            } else {
                "Unknown"
            }
        } else {
            "Unknown"
        }
    }

    pub fn hint(&self, key: &str) -> Option<&HintValue> {
        self.hints.get(key)
    }

    /// Progress-bar fraction from the `value` hint, clamped to 0..1.
    pub fn progress_fraction(&self) -> Option<f64> {
        let value = self.hint("value")?.as_f64()?;
        (value >= 0.0).then(|| (value / 100.0).clamp(0.0, 1.0))
    }
}

/// Incoming notification arguments before assignment to an entry.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NotificationInput {
    pub app_name: String,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<NotificationAction>,
    pub hints: BTreeMap<String, HintValue>,
    pub expire_timeout: i32,
    pub sender: Option<String>,
}

impl NotificationInput {
    pub fn new(
        app_name: impl Into<String>,
        summary: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            app_name: app_name.into(),
            summary: summary.into(),
            body: body.into(),
            ..Self::default()
        }
    }

    fn parse_hints(&self) -> ParsedHints {
        let mut parsed = ParsedHints::default();
        if let Some(value) = self.hints.get("urgency") {
            parsed.urgency = match value.as_i64() {
                Some(2) => Urgency::Critical,
                Some(0) => Urgency::Low,
                Some(_) => Urgency::Normal,
                None => match value.as_str() {
                    Some("critical") => Urgency::Critical,
                    Some("low") => Urgency::Low,
                    _ => Urgency::Normal,
                },
            };
        }
        parsed.resident = self
            .hints
            .get("resident")
            .and_then(HintValue::as_bool)
            .unwrap_or(false);
        parsed.transient = self
            .hints
            .get("transient")
            .and_then(HintValue::as_bool)
            .unwrap_or(false);
        parsed.suppress_sound = self
            .hints
            .get("suppress-sound")
            .and_then(HintValue::as_bool)
            .unwrap_or(false);
        parsed.desktop_entry = self
            .hints
            .get("desktop-entry")
            .and_then(HintValue::as_str)
            .map(str::to_string);
        parsed.image = self
            .hints
            .get("image-path")
            .and_then(HintValue::as_str)
            .map(str::to_string);
        parsed.category = self
            .hints
            .get("category")
            .and_then(HintValue::as_str)
            .map(str::to_string);
        parsed.sound_name = self
            .hints
            .get("sound-name")
            .and_then(HintValue::as_str)
            .map(str::to_string);
        parsed.sound_file = self
            .hints
            .get("sound-file")
            .and_then(HintValue::as_str)
            .map(str::to_string);
        parsed.x = self.hints.get("x").and_then(HintValue::as_i64).unwrap_or(0) as i32;
        parsed.y = self.hints.get("y").and_then(HintValue::as_i64).unwrap_or(0) as i32;
        parsed
    }

    fn into_entry(self, id: u32, now_ms: i64) -> NotificationEntry {
        let parsed = self.parse_hints();
        NotificationEntry {
            id,
            app_name: self.app_name,
            app_icon: self.app_icon,
            desktop_entry: parsed.desktop_entry,
            summary: self.summary,
            body: self.body,
            urgency: parsed.urgency,
            live: true,
            time: now_ms.div_euclid(1000),
            actions: self.actions,
            hints: self.hints,
            image: parsed.image,
            resident: parsed.resident,
            transient: parsed.transient,
            expire_timeout: self.expire_timeout,
            sender: self.sender,
            category: parsed.category,
            sound_name: parsed.sound_name,
            sound_file: parsed.sound_file,
            suppress_sound: parsed.suppress_sound,
            x: parsed.x,
            y: parsed.y,
        }
    }
}

struct ParsedHints {
    urgency: Urgency,
    resident: bool,
    transient: bool,
    suppress_sound: bool,
    desktop_entry: Option<String>,
    image: Option<String>,
    category: Option<String>,
    sound_name: Option<String>,
    sound_file: Option<String>,
    x: i32,
    y: i32,
}

impl Default for ParsedHints {
    fn default() -> Self {
        Self {
            urgency: Urgency::Normal,
            resident: false,
            transient: false,
            suppress_sound: false,
            desktop_entry: None,
            image: None,
            category: None,
            sound_name: None,
            sound_file: None,
            x: 0,
            y: 0,
        }
    }
}

/// Notification close reasons from `org.freedesktop.Notifications`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum ClosedReason {
    Expired = 1,
    DismissedByUser = 2,
    Closed = 3,
    Undefined = 4,
}

impl ClosedReason {
    pub const fn code(self) -> u32 {
        self as u32
    }

    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            1 => Some(Self::Expired),
            2 => Some(Self::DismissedByUser),
            3 => Some(Self::Closed),
            4 => Some(Self::Undefined),
            _ => None,
        }
    }
}

/// Signals the daemon emits after a state change.
#[derive(Debug, Clone, PartialEq)]
pub enum DaemonSignal {
    ActionInvoked { id: u32, action_key: String },
    NotificationClosed { id: u32, reason: ClosedReason },
}

/// Handler for an in-process notification action.
pub type ActionHandler = Box<dyn FnMut(&NotificationEntry) + Send>;

/// Outcome of accepting one notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptedNotification {
    pub id: u32,
    pub replaced: bool,
    pub popup_shown: bool,
}

/// Outcome of invoking a notification action or the default click.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvokeOutcome {
    /// The in-process handler ran.
    HandledInProcess,
    /// An `ActionInvoked` signal is queued for the sender.
    Signalled,
    /// No live notification matched the id.
    Missing,
    /// The action id is not declared by the notification.
    UnknownAction,
    /// The card click had no default action and dismissed the notification.
    Dismissed,
}

/// In-memory notification state shared by the daemon, popups and centre.
#[derive(Default)]
pub struct NotificationStore {
    next_id: u32,
    entries: Vec<NotificationEntry>,
    popup_ids: Vec<u32>,
    inhibitors: Vec<String>,
    expiry: BTreeMap<u32, u64>,
    signals: Vec<DaemonSignal>,
    action_handlers: BTreeMap<String, ActionHandler>,
}

impl std::fmt::Debug for NotificationStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NotificationStore")
            .field("next_id", &self.next_id)
            .field("entries", &self.entries)
            .field("popup_ids", &self.popup_ids)
            .field("inhibitors", &self.inhibitors)
            .field("expiry", &self.expiry)
            .field("signals", &self.signals)
            .field("action_handlers", &self.action_handlers.len())
            .finish()
    }
}

impl NotificationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn next_id(&self) -> u32 {
        self.next_id
    }

    /// Compatibility helper for simple live entries.
    pub fn push(
        &mut self,
        app_name: impl Into<String>,
        summary: impl Into<String>,
        body: impl Into<String>,
        urgency: Urgency,
    ) -> u32 {
        self.next_id += 1;
        let id = self.next_id;
        let mut hints = BTreeMap::new();
        hints.insert("urgency".to_string(), HintValue::Byte(urgency.hint_byte()));
        let input = NotificationInput {
            app_name: app_name.into(),
            summary: summary.into(),
            body: body.into(),
            hints,
            ..NotificationInput::default()
        };
        let entry = input.into_entry(id, 0);
        self.entries.push(entry);
        id
    }

    /// Accept a new notification or replace a live one.
    pub fn accept(
        &mut self,
        input: NotificationInput,
        now_ms: i64,
        style: &NotificationStyle,
        centre_open: bool,
        dnd: bool,
    ) -> AcceptedNotification {
        let replace_index = (input.replaces_id != 0)
            .then(|| {
                self.entries
                    .iter()
                    .position(|entry| entry.id == input.replaces_id && entry.live)
            })
            .flatten();
        let (id, replaced, show_popup) = match replace_index {
            Some(index) => {
                let id = self.entries[index].id;
                let existing_had_popup = self.popup_ids.contains(&id);
                let entry = input.into_entry(id, now_ms);
                let urgency = entry.urgency;
                self.entries[index] = entry;
                if existing_had_popup {
                    self.arm_expiry(id, urgency, now_ms, style);
                } else {
                    self.expiry.remove(&id);
                }
                (id, true, existing_had_popup)
            }
            None => {
                self.next_id = self.next_id.saturating_add(1);
                let id = self.next_id;
                let entry = input.into_entry(id, now_ms);
                let show = should_show_popup(&entry, centre_open, dnd, !self.inhibitors.is_empty());
                self.entries.push(entry);
                if show {
                    let max = style.popup_max_visible.max(1);
                    self.popup_ids.retain(|candidate| *candidate != id);
                    self.popup_ids.insert(0, id);
                    self.popup_ids.truncate(max);
                    let urgency = self
                        .entries
                        .last()
                        .map(|entry| entry.urgency)
                        .unwrap_or(Urgency::Normal);
                    self.arm_expiry(id, urgency, now_ms, style);
                }
                (id, false, show)
            }
        };
        AcceptedNotification {
            id,
            replaced,
            popup_shown: show_popup,
        }
    }

    fn arm_expiry(&mut self, id: u32, urgency: Urgency, now_ms: i64, style: &NotificationStyle) {
        match style.timeout_ms(urgency) {
            Some(timeout) => {
                let deadline = (now_ms.max(0) as u64).saturating_add(timeout);
                self.expiry.insert(id, deadline);
            }
            None => {
                self.expiry.remove(&id);
            }
        }
    }

    /// Restore unresolved entries without showing popups. Expiry timers are
    /// re-armed so restored entries still clear themselves.
    pub fn seed(
        &mut self,
        entries: Vec<NotificationEntry>,
        now_ms: i64,
        style: &NotificationStyle,
    ) -> usize {
        if entries.is_empty() {
            return 0;
        }
        self.popup_ids.clear();
        self.expiry.clear();
        let mut restored = entries;
        for entry in &mut restored {
            entry.live = true;
        }
        restored.sort_by_key(|entry| entry.time);
        self.next_id = restored
            .iter()
            .map(|entry| entry.id)
            .max()
            .unwrap_or(0)
            .max(self.next_id);
        self.entries = restored;
        let armed: Vec<(u32, Urgency)> = self
            .entries
            .iter()
            .map(|entry| (entry.id, entry.urgency))
            .collect();
        for (id, urgency) in armed {
            self.arm_expiry(id, urgency, now_ms, style);
        }
        self.entries.len()
    }

    /// Newest-first live entries.
    pub fn live_entries(&self) -> Vec<&NotificationEntry> {
        self.entries
            .iter()
            .rev()
            .filter(|entry| entry.live)
            .collect()
    }

    /// Chronological unresolved entries for persistence.
    pub fn unresolved_entries(&self) -> Vec<NotificationEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.live)
            .cloned()
            .collect()
    }

    pub fn entry(&self, id: u32) -> Option<&NotificationEntry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn live_entry(&self, id: u32) -> Option<&NotificationEntry> {
        self.entries
            .iter()
            .find(|entry| entry.id == id && entry.live)
    }

    /// Newest-first full history.
    pub fn history(&self) -> Vec<&NotificationEntry> {
        self.entries.iter().rev().collect()
    }

    pub fn history_iter(&self) -> impl Iterator<Item = &NotificationEntry> {
        self.entries.iter().rev()
    }

    pub fn popup_ids(&self) -> &[u32] {
        &self.popup_ids
    }

    /// Popup entries in stack order (newest first).
    pub fn popup_entries(&self) -> Vec<&NotificationEntry> {
        self.popup_ids
            .iter()
            .filter_map(|id| self.live_entry(*id))
            .collect()
    }

    pub fn expiry_deadline(&self, id: u32) -> Option<u64> {
        self.expiry.get(&id).copied()
    }

    pub fn next_expiry_ms(&self) -> Option<u64> {
        self.expiry.values().copied().min()
    }

    /// Take an entry off the live stack while keeping its history row.
    pub fn dismiss(&mut self, id: u32) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if !entry.live {
            return false;
        }
        entry.live = false;
        self.popup_ids.retain(|candidate| *candidate != id);
        self.expiry.remove(&id);
        self.signals.push(DaemonSignal::NotificationClosed {
            id,
            reason: ClosedReason::DismissedByUser,
        });
        true
    }

    /// Resolve an entry because its popup timer elapsed.
    pub fn expire(&mut self, id: u32) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if !entry.live {
            self.expiry.remove(&id);
            return false;
        }
        entry.live = false;
        self.popup_ids.retain(|candidate| *candidate != id);
        self.expiry.remove(&id);
        self.signals.push(DaemonSignal::NotificationClosed {
            id,
            reason: ClosedReason::Expired,
        });
        true
    }

    /// Expire every entry whose deadline has passed, ordered by deadline.
    pub fn expire_due(&mut self, now_ms: i64) -> Vec<u32> {
        let now = now_ms.max(0) as u64;
        let mut due: Vec<(u64, u32)> = self
            .expiry
            .iter()
            .filter(|(_, deadline)| **deadline <= now)
            .map(|(id, deadline)| (*deadline, *id))
            .collect();
        due.sort();
        let mut expired = Vec::new();
        for (_, id) in due {
            if self.expire(id) {
                expired.push(id);
            }
        }
        expired
    }

    /// Handle `CloseNotification` from the client.
    pub fn close_by_client(&mut self, id: u32) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) else {
            return false;
        };
        if !entry.live {
            return false;
        }
        entry.live = false;
        self.popup_ids.retain(|candidate| *candidate != id);
        self.expiry.remove(&id);
        self.signals.push(DaemonSignal::NotificationClosed {
            id,
            reason: ClosedReason::Closed,
        });
        true
    }

    /// Dismiss and drop an entry from history.
    pub fn forget(&mut self, id: u32) -> bool {
        let existed = self.entries.iter().any(|entry| entry.id == id);
        if !existed {
            return false;
        }
        let was_live = self.live_entry(id).is_some();
        if was_live {
            self.dismiss(id);
        }
        self.entries.retain(|entry| entry.id != id);
        self.popup_ids.retain(|candidate| *candidate != id);
        self.expiry.remove(&id);
        true
    }

    /// Dismiss every live entry and wipe history.
    pub fn close_all(&mut self) {
        let live_ids: Vec<u32> = self
            .entries
            .iter()
            .rev()
            .filter(|entry| entry.live)
            .map(|entry| entry.id)
            .collect();
        for id in live_ids {
            self.dismiss(id);
        }
        self.entries.clear();
        self.popup_ids.clear();
        self.expiry.clear();
    }

    pub fn register_action_handler(
        &mut self,
        action_id: impl Into<String>,
        handler: ActionHandler,
    ) {
        self.action_handlers.insert(action_id.into(), handler);
    }

    /// Run an action by id, or the default action when omitted.
    pub fn invoke(
        &mut self,
        id: u32,
        action_id: Option<&str>,
        hide_on_action: bool,
    ) -> InvokeOutcome {
        let Some(entry) = self.live_entry(id).cloned() else {
            return InvokeOutcome::Missing;
        };
        let action = match action_id {
            Some(action) => {
                if !entry.actions.iter().any(|candidate| candidate.id == action) {
                    return InvokeOutcome::UnknownAction;
                }
                Some(action.to_string())
            }
            None => entry
                .actions
                .iter()
                .find(|candidate| candidate.id.eq_ignore_ascii_case("default"))
                .map(|candidate| candidate.id.clone()),
        };
        let Some(action) = action else {
            self.dismiss(id);
            return InvokeOutcome::Dismissed;
        };
        let handled = if let Some(handler) = self.action_handlers.get_mut(&action) {
            handler(&entry);
            true
        } else {
            self.signals.push(DaemonSignal::ActionInvoked {
                id,
                action_key: action.clone(),
            });
            false
        };
        if hide_on_action {
            self.popup_ids.retain(|candidate| *candidate != id);
        }
        if !entry.resident {
            self.dismiss(id);
        }
        if handled {
            InvokeOutcome::HandledInProcess
        } else {
            InvokeOutcome::Signalled
        }
    }

    pub fn take_signals(&mut self) -> Vec<DaemonSignal> {
        std::mem::take(&mut self.signals)
    }

    pub fn add_inhibitor(&mut self, app_id: impl Into<String>) -> bool {
        let app_id = app_id.into();
        if self.inhibitors.contains(&app_id) {
            return false;
        }
        self.inhibitors.push(app_id);
        true
    }

    pub fn remove_inhibitor(&mut self, app_id: &str) -> bool {
        let before = self.inhibitors.len();
        self.inhibitors.retain(|candidate| candidate != app_id);
        before != self.inhibitors.len()
    }

    pub fn clear_inhibitors(&mut self) {
        self.inhibitors.clear();
    }

    pub fn inhibitors(&self) -> Vec<&str> {
        self.inhibitors.iter().map(String::as_str).collect()
    }

    /// True when the popup gate blocks a non-critical notification.
    pub fn popup_suppressed(&self, _app_name: &str, dnd: bool, centre_open: bool) -> bool {
        dnd || centre_open || !self.inhibitors.is_empty()
    }

    pub fn should_show_popup(
        &self,
        entry: &NotificationEntry,
        dnd: bool,
        centre_open: bool,
    ) -> bool {
        should_show_popup(entry, centre_open, dnd, !self.inhibitors.is_empty())
    }
}

fn should_show_popup(
    entry: &NotificationEntry,
    centre_open: bool,
    dnd: bool,
    inhibited: bool,
) -> bool {
    if centre_open {
        return false;
    }
    if dnd || inhibited {
        return entry.urgency == Urgency::Critical;
    }
    true
}

/// Independent copy of the popup gate for callers holding only state flags.
pub fn popup_gate(
    entry: &NotificationEntry,
    dnd: bool,
    centre_open: bool,
    inhibited: bool,
) -> bool {
    should_show_popup(entry, centre_open, dnd, inhibited)
}

/// Active inhibitor set keyed for UI checks.
pub fn inhibited_ids(inhibitors: &[String]) -> BTreeSet<&str> {
    inhibitors.iter().map(String::as_str).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use tinshell_config::ConfigStore;

    fn style() -> NotificationStyle {
        NotificationStyle::from_config(&ConfigStore::new(
            "/tmp/finn-notifd-test-never-written.json",
            config::schema(),
            config::defaults(),
        ))
    }

    fn input(app: &str, summary: &str, urgency: Urgency) -> NotificationInput {
        let mut input = NotificationInput::new(app, summary, "body");
        input
            .hints
            .insert("urgency".to_string(), HintValue::Byte(urgency.hint_byte()));
        input
    }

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
        let signals = store.take_signals();
        assert!(signals.contains(&DaemonSignal::NotificationClosed {
            id: second,
            reason: ClosedReason::DismissedByUser,
        }));
    }

    #[test]
    fn inhibitors_and_dnd_suppress_non_critical_popups_but_not_critical() {
        let mut store = NotificationStore::new();
        assert!(store.add_inhibitor("chat"));
        assert!(!store.add_inhibitor("chat"));
        assert!(store.popup_suppressed("other", false, false));
        assert!(store.popup_suppressed("other", false, false));
        assert!(store.popup_suppressed("other", true, false));
        assert!(store.popup_suppressed("other", false, true));
        let normal = NotificationInput::new("app", "s", "b");
        let critical = input("app", "s", Urgency::Critical);
        let normal_entry = normal.into_entry(1, 0);
        let critical_entry = critical.into_entry(2, 0);
        assert!(!store.should_show_popup(&normal_entry, false, false));
        assert!(store.should_show_popup(&critical_entry, false, false));
        assert!(store.should_show_popup(&critical_entry, true, false));
        assert!(!store.should_show_popup(&critical_entry, false, true));
        assert!(store.remove_inhibitor("chat"));
        assert!(!store.remove_inhibitor("chat"));
        store.add_inhibitor("second");
        store.clear_inhibitors();
        assert!(store.inhibitors().is_empty());
    }

    #[test]
    fn expiry_tiers_use_config_and_ignore_client_timeout() {
        let style = style();
        let mut store = NotificationStore::new();
        let mut normal = NotificationInput::new("app", "normal", "body");
        normal.expire_timeout = 1;
        let accepted = store.accept(normal, 1_000, &style, false, false);
        assert_eq!(store.expiry_deadline(accepted.id), Some(16_000));
        let low = input("app", "low", Urgency::Low);
        let accepted_low = store.accept(low, 1_000, &style, false, false);
        assert_eq!(store.expiry_deadline(accepted_low.id), Some(9_000));
        let critical = input("app", "critical", Urgency::Critical);
        let accepted_critical = store.accept(critical, 1_000, &style, false, false);
        assert_eq!(store.expiry_deadline(accepted_critical.id), None);
        assert_eq!(store.popup_ids().len(), 3);
        assert!(store.expire_due(8_999).is_empty());
        assert_eq!(store.expire_due(9_000), vec![accepted_low.id]);
        assert!(store.live_entry(accepted_low.id).is_none());
        assert_eq!(store.expire_due(16_000), vec![accepted.id]);
        assert!(store.live_entry(accepted_critical.id).is_some());
        let signals = store.take_signals();
        assert_eq!(
            signals[0],
            DaemonSignal::NotificationClosed {
                id: accepted_low.id,
                reason: ClosedReason::Expired
            }
        );
        assert_eq!(store.history().len(), 3);
        assert_eq!(store.history()[0].id, accepted_critical.id);
        assert!(store.history()[0].live);
        assert!(!store.entry(accepted.id).unwrap().live);
        assert!(!store.entry(accepted_low.id).unwrap().live);
    }

    #[test]
    fn limits_visible_popups_and_replaces_in_place() {
        let mut style = style();
        style.popup_max_visible = 2;
        let mut store = NotificationStore::new();
        let first = store
            .accept(
                input("app", "one", Urgency::Normal),
                1_000,
                &style,
                false,
                false,
            )
            .id;
        let second = store
            .accept(
                input("app", "two", Urgency::Normal),
                1_001,
                &style,
                false,
                false,
            )
            .id;
        let third = store
            .accept(
                input("app", "three", Urgency::Normal),
                1_002,
                &style,
                false,
                false,
            )
            .id;
        assert_eq!(store.popup_ids(), &[third, second]);
        assert!(!store.popup_ids().contains(&first));
        // Re-sending a notification whose popup was pushed out does not pop it.
        let mut resend = input("app", "two-updated", Urgency::Normal);
        resend.replaces_id = second;
        let replaced = store.accept(resend, 2_000, &style, false, false);
        assert!(replaced.replaced);
        assert_eq!(replaced.id, second);
        assert_eq!(store.popup_ids(), &[third, second]);
        assert_eq!(store.entry(second).unwrap().summary, "two-updated");
        assert_eq!(store.expiry_deadline(second), Some(17_000));
        assert_eq!(store.history().len(), 3);
        // Replacing a resolved id creates a new notification.
        store.dismiss(third);
        let mut resurrect = input("app", "new", Urgency::Normal);
        resurrect.replaces_id = third;
        let outcome = store.accept(resurrect, 3_000, &style, false, false);
        assert!(!outcome.replaced);
        assert_ne!(outcome.id, third);
    }

    #[test]
    fn gate_suppresses_arrivals_without_arming_expiry() {
        let style = style();
        let mut store = NotificationStore::new();
        store.add_inhibitor("anything");
        let normal = store.accept(
            input("app", "normal", Urgency::Normal),
            1_000,
            &style,
            false,
            false,
        );
        assert!(!normal.popup_shown);
        assert_eq!(store.expiry_deadline(normal.id), None);
        let critical = store.accept(
            input("app", "critical", Urgency::Critical),
            1_000,
            &style,
            false,
            false,
        );
        assert!(critical.popup_shown);
        let centre = store.accept(
            input("app", "centre", Urgency::Critical),
            1_000,
            &style,
            true,
            false,
        );
        assert!(!centre.popup_shown);
        let dnd = store.accept(
            input("app", "dnd", Urgency::Critical),
            1_000,
            &style,
            false,
            true,
        );
        assert!(dnd.popup_shown);
    }

    #[test]
    fn seeded_entries_keep_history_order_and_rearm_expiry() {
        let style = style();
        let mut store = NotificationStore::new();
        let mut old = input("app", "old", Urgency::Normal).into_entry(5, 1_000_000);
        old.live = false;
        let newer = input("app", "new", Urgency::Low).into_entry(8, 2_000_000);
        let critical = input("app", "crit", Urgency::Critical).into_entry(9, 3_000_000);
        assert_eq!(store.seed(vec![newer, old, critical], 4_000_000, &style), 3);
        assert!(store.popup_ids().is_empty());
        assert_eq!(store.next_id(), 9);
        let history: Vec<u32> = store.history().iter().map(|e| e.id).collect();
        assert_eq!(history, vec![9, 8, 5]);
        assert!(store.live_entries().iter().all(|e| e.live));
        assert_eq!(store.expiry_deadline(5), Some(4_015_000));
        assert_eq!(store.expiry_deadline(8), Some(4_008_000));
        assert_eq!(store.expiry_deadline(9), None);
    }

    #[test]
    fn action_invocation_uses_in_process_handler_and_dismisses() {
        let style = style();
        let mut store = NotificationStore::new();
        let mut input = NotificationInput::new("app", "saved", "file.png");
        input.actions.push(NotificationAction {
            id: "preview".into(),
            label: "Preview".into(),
        });
        let id = store.accept(input, 1_000, &style, false, false).id;
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let capture = seen.clone();
        store.register_action_handler(
            "preview",
            Box::new(move |entry| capture.lock().unwrap().push(entry.body.clone())),
        );
        assert_eq!(
            store.invoke(id, Some("preview"), true),
            InvokeOutcome::HandledInProcess
        );
        assert_eq!(&*seen.lock().unwrap(), &vec!["file.png".to_string()]);
        assert!(store.live_entry(id).is_none());
        assert!(store.popup_ids().is_empty());
        assert!(store.entry(id).is_some());
    }

    #[test]
    fn default_action_click_falls_back_to_dismiss() {
        let style = style();
        let mut store = NotificationStore::new();
        let plain = store
            .accept(
                input("app", "plain", Urgency::Normal),
                1_000,
                &style,
                false,
                false,
            )
            .id;
        assert_eq!(store.invoke(plain, None, true), InvokeOutcome::Dismissed);
        assert!(store.live_entry(plain).is_none());
        let mut with_default = NotificationInput::new("app", "with", "body");
        with_default.actions.push(NotificationAction {
            id: "default".into(),
            label: "Open".into(),
        });
        let id = store.accept(with_default, 2_000, &style, false, false).id;
        assert_eq!(store.invoke(id, None, true), InvokeOutcome::Signalled);
        assert!(store.take_signals().iter().any(|signal| {
            *signal
                == DaemonSignal::ActionInvoked {
                    id,
                    action_key: "default".into(),
                }
        }));
    }

    #[test]
    fn resident_action_keeps_entry_live_and_removes_popup() {
        let style = style();
        let mut store = NotificationStore::new();
        let mut input = NotificationInput::new("app", "resident", "body");
        input.hints.insert("resident".into(), HintValue::Bool(true));
        input.actions.push(NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        let id = store.accept(input, 1_000, &style, false, false).id;
        assert_eq!(
            store.invoke(id, Some("open"), true),
            InvokeOutcome::Signalled
        );
        assert!(store.live_entry(id).is_some());
        assert!(store.popup_ids().is_empty());
        assert_eq!(store.expiry_deadline(id), Some(16_000));
    }
}
