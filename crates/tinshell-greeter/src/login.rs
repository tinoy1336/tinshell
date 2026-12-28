//! Login and lock card state shared by the login, lock and preview screens.

use tinshell_draw::Point;
use tinshell_ui::{Key, Modifiers, SystemTextClipboard, TextCaretPulse, TextInput, WidgetId};

use crate::config::GreeterSettings;
use crate::render::{
    CardLayout, ID_EYE, ID_PASSWORD, ID_SESSION_BASE, ID_SUBMIT, ID_USER, hit_map,
};
use crate::sessions::{SessionEntry, SessionType};

/// Status line severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Error,
}

/// One status line and optional detail line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub text: String,
    pub detail: Option<String>,
    pub kind: StatusKind,
}

impl StatusMessage {
    /// Combined text shown in the status label.
    pub fn label(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{}\n{detail}", self.text),
            None => self.text.clone(),
        }
    }
}

/// Validated submission from the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginSubmission {
    pub user: String,
    pub password: String,
    pub session: Option<SessionEntry>,
}

/// Keyboard focus target inside the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CardFocus {
    #[default]
    User,
    Password,
    Submit,
}

/// Result of routing one card input event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardAction {
    None,
    Submit,
    Escape,
    FocusChanged(CardFocus),
    SessionSelected(usize),
    PasswordVisibility(bool),
}

/// Frame-independent login card state.
#[derive(Debug, Clone, PartialEq)]
pub struct LoginCardState {
    pub lock_mode: bool,
    pub user: TextInput,
    pub password: TextInput,
    pub status: Option<StatusMessage>,
    pub busy: bool,
    pub caps_lock: bool,
    pub error_state: bool,
    pub sessions: Vec<SessionEntry>,
    pub selected_session: Option<usize>,
    pub default_user: String,
    pub last_user: String,
    pub focus: CardFocus,
    pub hovered: Option<WidgetId>,
    pub caret_pulse: TextCaretPulse,
    pub pointer_field: Option<CardFocus>,
}

/// Account name for the lock screen, resolved from the password database.
pub(crate) fn owner_user_name() -> String {
    tinshell_services::auth::current_user_name()
        .or_else(|| std::env::var("USER").ok())
        .unwrap_or_default()
}

impl LoginCardState {
    pub fn new(
        lock_mode: bool,
        default_user: &str,
        last_user: &str,
        sessions: Vec<SessionEntry>,
        selected_session: Option<usize>,
    ) -> Self {
        let prefill = if lock_mode {
            owner_user_name()
        } else if !last_user.is_empty() {
            last_user.to_string()
        } else {
            default_user.trim().to_string()
        };
        let focus = if prefill.is_empty() && !lock_mode {
            CardFocus::User
        } else {
            CardFocus::Password
        };
        Self {
            lock_mode,
            user: TextInput::with_text(prefill.clone()),
            password: TextInput::with_text("").masked(true).mask_char('*'),
            status: None,
            busy: false,
            caps_lock: false,
            error_state: false,
            sessions,
            selected_session,
            default_user: default_user.to_string(),
            last_user: last_user.to_string(),
            focus,
            hovered: None,
            caret_pulse: TextCaretPulse::default(),
            pointer_field: None,
        }
    }

    /// Restart the caret blink after focus or edit input.
    pub fn touch_caret(&mut self, now_ms: u64) {
        self.caret_pulse.touch(now_ms);
    }

    pub fn caret_opacity(&self, now_ms: u64) -> f64 {
        self.caret_pulse.opacity(now_ms)
    }

    pub fn caret_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.caret_pulse.next_deadline_ms(now_ms)
    }

    /// Start a pointer press on a field: focus it, place the caret and arm
    /// drag selection. Returns true when a text field took the press.
    pub fn pointer_press_field(&mut self, point: Point, layout: &CardLayout) -> bool {
        if self.busy {
            return false;
        }
        let map = hit_map(layout, self);
        match map.hit(point).map(|id| id.0) {
            Some(ID_USER) if !self.lock_mode => {
                self.focus = CardFocus::User;
                if let Some(rect) = layout.user_field {
                    crate::render::field_press_at_x(&mut self.user, rect, point.x);
                }
                self.pointer_field = Some(CardFocus::User);
                true
            }
            Some(ID_PASSWORD) => {
                self.focus = CardFocus::Password;
                crate::render::field_press_at_x(&mut self.password, layout.password_field, point.x);
                self.pointer_field = Some(CardFocus::Password);
                true
            }
            _ => false,
        }
    }

    /// Extend an active field drag to pointer x.
    pub fn pointer_drag_field(&mut self, point: Point, layout: &CardLayout) -> bool {
        let Some(field) = self.pointer_field else {
            return false;
        };
        match field {
            CardFocus::User if !self.lock_mode => {
                if let Some(rect) = layout.user_field {
                    crate::render::field_drag_to_x(&mut self.user, rect, point.x);
                }
                true
            }
            CardFocus::Password => {
                crate::render::field_drag_to_x(&mut self.password, layout.password_field, point.x);
                true
            }
            _ => false,
        }
    }

    pub fn pointer_release_field(&mut self) -> bool {
        self.pointer_field.take().is_some()
    }

    /// Build the login card state from live settings and last-user state.
    pub fn from_settings(
        settings: &GreeterSettings,
        lock_mode: bool,
        last_user: &str,
        sessions: Vec<SessionEntry>,
    ) -> Self {
        let selected = if lock_mode {
            None
        } else {
            crate::sessions::default_selection(&sessions, &settings.default_session)
        };
        let mut card = Self::new(
            lock_mode,
            &settings.default_user,
            last_user,
            sessions,
            selected,
        );
        if !lock_mode && !settings.user_field_visible {
            card.focus = CardFocus::Password;
        }
        card
    }

    /// Apply settings that affect focus when the user field is hidden.
    pub fn apply_settings(&mut self, settings: &GreeterSettings) {
        if !self.lock_mode && !settings.user_field_visible && self.focus == CardFocus::User {
            self.focus = CardFocus::Password;
        }
    }

    pub fn set_status(&mut self, text: impl Into<String>, kind: StatusKind) {
        self.status = Some(StatusMessage {
            text: text.into(),
            detail: None,
            kind,
        });
    }

    pub fn set_status_detail(
        &mut self,
        text: impl Into<String>,
        kind: StatusKind,
        detail: Option<String>,
    ) {
        self.status = Some(StatusMessage {
            text: text.into(),
            detail,
            kind,
        });
    }

    pub fn clear_status(&mut self) {
        self.status = None;
    }

    /// Wrong-password state: error text, red mask, focus returns to password
    /// with its contents selected like GtkEntry select-on-focus.
    pub fn auth_failed(&mut self, message: &str, detail: Option<&str>) {
        let text = if self.caps_lock {
            format!("{message} — Caps Lock is on")
        } else {
            message.to_string()
        };
        self.set_status_detail(text, StatusKind::Error, detail.map(str::to_string));
        self.error_state = true;
        self.focus_field(CardFocus::Password);
    }

    fn focus_field(&mut self, target: CardFocus) {
        self.focus = target;
        match target {
            CardFocus::User => self.user.select_all(),
            CardFocus::Password => self.password.select_all(),
            CardFocus::Submit => {}
        }
    }

    /// First edit after a failure clears the red mask.
    pub fn password_edited(&mut self) {
        self.error_state = false;
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    pub fn reset_password(&mut self) {
        self.password.clear();
        self.password_edited();
        self.focus = CardFocus::Password;
    }

    /// Clear status and password, as the Escape key does on the screen.
    pub fn escape(&mut self) {
        self.clear_status();
        self.reset_password();
    }

    pub fn set_caps_lock(&mut self, caps_lock: bool) {
        self.caps_lock = caps_lock;
    }

    pub fn password_visible(&self) -> bool {
        !self.password.masked
    }

    pub fn set_password_visible(&mut self, visible: bool) {
        self.password.masked = !visible;
    }

    pub fn toggle_password_visibility(&mut self) -> bool {
        let visible = !self.password_visible();
        self.password.masked = !visible;
        visible
    }

    /// True when the card shows the session button row.
    pub fn picker_visible(&self, settings: &GreeterSettings) -> bool {
        !self.lock_mode && settings.session_picker_visible && self.sessions.len() != 1
    }

    /// Move pointer hover to the widget under a logical point.
    pub fn pointer_move(&mut self, point: Point, layout: &CardLayout) {
        let map = hit_map(layout, self);
        let hit = map.hit(point);
        self.hovered = hit.filter(|id| {
            id.0 == ID_EYE
                || id.0 == ID_SUBMIT
                || (id.0 >= ID_SESSION_BASE
                    && (id.0 - ID_SESSION_BASE) < self.sessions.len() as u64)
        });
    }

    pub fn pointer_leave(&mut self) {
        self.hovered = None;
    }

    /// Route one pointer click at a logical point.
    pub fn click(&mut self, point: Point, layout: &CardLayout) -> CardAction {
        let map = hit_map(layout, self);
        let Some(id) = map.hit(point) else {
            return CardAction::None;
        };
        match id.0 {
            ID_USER if !self.busy && !self.lock_mode => {
                self.focus = CardFocus::User;
                if let Some(rect) = layout.user_field {
                    crate::render::field_press_at_x(&mut self.user, rect, point.x);
                }
                CardAction::FocusChanged(self.focus)
            }
            ID_USER => CardAction::None,
            ID_PASSWORD if !self.busy => {
                self.focus = CardFocus::Password;
                crate::render::field_press_at_x(&mut self.password, layout.password_field, point.x);
                CardAction::FocusChanged(self.focus)
            }
            ID_PASSWORD => CardAction::None,
            ID_EYE => {
                let visible = self.toggle_password_visibility();
                if !self.busy {
                    self.focus = CardFocus::Password;
                }
                CardAction::PasswordVisibility(visible)
            }
            ID_SUBMIT if !self.busy => {
                self.focus = CardFocus::Submit;
                CardAction::Submit
            }
            ID_SUBMIT => CardAction::None,
            value if value >= ID_SESSION_BASE => {
                let index = (value - ID_SESSION_BASE) as usize;
                if index < self.sessions.len() {
                    self.selected_session = Some(index);
                    CardAction::SessionSelected(index)
                } else {
                    CardAction::None
                }
            }
            _ => CardAction::None,
        }
    }

    /// Route one key event through the focused field.
    pub fn handle_key(
        &mut self,
        key: Key,
        modifiers: &Modifiers,
        caps_lock: bool,
        settings: &GreeterSettings,
    ) -> CardAction {
        if key == Key::Escape {
            self.escape();
            return CardAction::Escape;
        }
        if self.busy {
            return CardAction::None;
        }
        let user_visible = !self.lock_mode && settings.user_field_visible;
        if matches!(self.focus, CardFocus::Password | CardFocus::Submit)
            || (self.focus == CardFocus::User && !user_visible)
        {
            self.set_caps_lock(caps_lock);
        }
        match key {
            Key::Tab => {
                let shift = modifiers.shift;
                let next = match (self.focus, user_visible) {
                    (CardFocus::User, true) => CardFocus::Password,
                    (CardFocus::Password, true) => CardFocus::User,
                    (_, _) => CardFocus::Password,
                };
                let next = if shift {
                    match (self.focus, user_visible) {
                        (CardFocus::Password, true) => CardFocus::User,
                        (_, _) => CardFocus::Password,
                    }
                } else {
                    next
                };
                self.focus_field(next);
                return CardAction::FocusChanged(next);
            }
            Key::Enter => {
                return match self.focus {
                    CardFocus::User if user_visible => {
                        self.focus_field(CardFocus::Password);
                        CardAction::FocusChanged(self.focus)
                    }
                    CardFocus::User => {
                        self.focus_field(CardFocus::Password);
                        CardAction::FocusChanged(self.focus)
                    }
                    CardFocus::Password | CardFocus::Submit => CardAction::Submit,
                };
            }
            _ => {}
        }
        let target = self.focus;
        let mut clipboard = SystemTextClipboard;
        match target {
            CardFocus::User if user_visible => {
                let _ = self
                    .user
                    .handle_key_with_clipboard(&key, modifiers, &mut clipboard);
                CardAction::None
            }
            CardFocus::Password | CardFocus::User | CardFocus::Submit => {
                let changed =
                    self.password
                        .handle_key_with_clipboard(&key, modifiers, &mut clipboard);
                if changed {
                    self.password_edited();
                }
                CardAction::None
            }
        }
    }

    /// Validate and build one submission. Failures set the card status.
    pub fn submit(&mut self) -> Option<LoginSubmission> {
        if self.busy {
            return None;
        }
        let user = self.user.text().trim().to_string();
        let user = if user.is_empty() {
            let fallback = if !self.last_user.is_empty() {
                &self.last_user
            } else {
                &self.default_user
            };
            fallback.trim().to_string()
        } else {
            user
        };
        if user.is_empty() {
            self.set_status("Enter a username", StatusKind::Info);
            if !self.lock_mode {
                self.focus = CardFocus::User;
            }
            return None;
        }
        let session = if self.lock_mode {
            None
        } else {
            let Some(index) = self.selected_session else {
                self.set_status("No session selected", StatusKind::Error);
                return None;
            };
            let Some(session) = self.sessions.get(index).cloned() else {
                self.set_status("No session selected", StatusKind::Error);
                return None;
            };
            Some(session)
        };
        self.clear_status();
        self.busy = true;
        Some(LoginSubmission {
            user,
            password: self.password.text().to_string(),
            session,
        })
    }

    /// Preview-mode status line for a simulated submission.
    pub fn preview_submission_message(&mut self, submission: &LoginSubmission) {
        let message = crate::preview::preview_submit_message(submission);
        self.set_status(message, StatusKind::Info);
        self.busy = false;
    }
}

/// Helper to build a small session list in preview and tests.
pub fn sample_sessions() -> Vec<SessionEntry> {
    vec![SessionEntry::new(
        "hyprland.desktop",
        "Hyprland",
        vec!["start-hyprland".into()],
        "Hyprland",
        SessionType::Wayland,
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{CardScene, layout_for_screen, widget_centre};
    use crate::theme::GreeterPalette;

    fn settings() -> GreeterSettings {
        GreeterSettings::default()
    }

    fn layout_for(state: &LoginCardState, settings: &GreeterSettings) -> CardLayout {
        let palette = GreeterPalette::mirrored_defaults();
        let scene = CardScene {
            state,
            settings,
            palette: &palette,
            clock_time: "12:00".into(),
            clock_date: "Sat, Aug 8".into(),
            focus: state.focus,
            hovered: state.hovered,
            password_visible: state.password_visible(),
            unlocking: 0.0,
            caret_opacity: 1.0,
        };
        layout_for_screen(&scene, 1440.0, 900.0)
    }

    #[test]
    fn submission_validates_user_session_and_busy_state() {
        let sessions = sample_sessions();
        let mut card = LoginCardState::new(false, "", "", sessions, Some(0));
        card.user.clear();
        card.last_user.clear();
        card.set_busy(false);
        assert_eq!(card.submit(), None);
        assert_eq!(
            card.status,
            Some(StatusMessage {
                text: "Enter a username".into(),
                detail: None,
                kind: StatusKind::Info,
            })
        );
        card.user.set_text("alice");
        let submission = card.submit().unwrap();
        assert_eq!(submission.user, "alice");
        assert_eq!(submission.session.unwrap().id, "hyprland.desktop");
        assert!(card.busy);
        assert_eq!(card.submit(), None);
        card.set_busy(false);
        card.selected_session = None;
        card.clear_status();
        assert_eq!(card.submit(), None);
        assert_eq!(card.status.as_ref().unwrap().kind, StatusKind::Error);
    }

    #[test]
    fn auth_failure_sets_error_state_and_caps_lock_suffix() {
        let mut card = LoginCardState::new(true, "", "", Vec::new(), None);
        card.caps_lock = true;
        card.auth_failed("Wrong password. Try again.", None);
        assert!(card.error_state);
        assert_eq!(
            card.status.as_ref().unwrap().text,
            "Wrong password. Try again. — Caps Lock is on"
        );
        card.password_edited();
        assert!(!card.error_state);
        assert_eq!(card.password.visible_text(), "");
    }

    #[test]
    fn pointer_clicks_focus_fields_toggle_eye_and_pick_session() {
        let settings = settings();
        let sessions = vec![
            sample_sessions().remove(0),
            SessionEntry::new(
                "sway.desktop",
                "Sway",
                vec!["sway".into()],
                "sway",
                SessionType::Wayland,
            ),
        ];
        let mut card = LoginCardState::new(false, "", "", sessions, Some(0));
        card.user.set_text("");
        card.password.set_text("secret");
        let layout = layout_for(&card, &settings);
        let user_point = widget_centre(&layout, WidgetId(ID_USER)).unwrap();
        assert_eq!(
            card.click(user_point, &layout),
            CardAction::FocusChanged(CardFocus::User)
        );
        let eye_point = widget_centre(&layout, WidgetId(ID_EYE)).unwrap();
        assert_eq!(
            card.click(eye_point, &layout),
            CardAction::PasswordVisibility(true)
        );
        assert!(card.password_visible());
        assert_eq!(card.password.visible_text(), "secret");
        assert_eq!(
            card.click(eye_point, &layout),
            CardAction::PasswordVisibility(false)
        );
        let second = widget_centre(&layout, WidgetId(ID_SESSION_BASE + 1)).unwrap();
        assert_eq!(card.click(second, &layout), CardAction::SessionSelected(1));
        assert_eq!(card.selected_session, Some(1));
        let submit = widget_centre(&layout, WidgetId(ID_SUBMIT)).unwrap();
        assert_eq!(card.click(submit, &layout), CardAction::Submit);
        card.pointer_move(eye_point, &layout);
        assert_eq!(card.hovered, Some(WidgetId(ID_EYE)));
        card.pointer_leave();
        assert!(card.hovered.is_none());
    }

    #[test]
    fn clicks_place_caret_in_username_and_masked_password_fields() {
        let settings = settings();
        let mut card = LoginCardState::new(false, "", "", sample_sessions(), Some(0));
        let layout = layout_for(&card, &settings);
        let user_rect = layout.user_field.unwrap();
        let pass_rect = layout.password_field;
        let user_y = user_rect.y + user_rect.height / 2.0;
        let pass_y = pass_rect.y + pass_rect.height / 2.0;
        card.user.set_text("alice");
        let len = card.user.char_count();
        for target in [0usize, 2, len] {
            card.user.set_cursor(target);
            let caret = crate::render::field_caret_x(&card.user, user_rect, target);
            let x = if target == len {
                caret - 0.5
            } else {
                caret + 0.5
            };
            assert_eq!(
                card.click(tinshell_draw::Point::new(x, user_y), &layout),
                CardAction::FocusChanged(CardFocus::User)
            );
            assert_eq!(card.user.cursor(), target);
            assert!(card.user.selection().is_none());
        }
        let trailing_x = crate::render::field_caret_x(&card.user, user_rect, len) + 20.0;
        assert!(trailing_x < user_rect.right());
        assert_eq!(
            card.click(tinshell_draw::Point::new(trailing_x, user_y), &layout),
            CardAction::FocusChanged(CardFocus::User)
        );
        assert_eq!(card.user.cursor(), len);

        card.password.set_text("secret pass");
        let len = card.password.char_count();
        for target in [0usize, 3, len] {
            card.password.set_cursor(target);
            let caret = crate::render::field_caret_x(&card.password, pass_rect, target);
            let x = if target == len {
                caret - 0.5
            } else {
                caret + 0.5
            };
            assert_eq!(
                card.click(tinshell_draw::Point::new(x, pass_y), &layout),
                CardAction::FocusChanged(CardFocus::Password)
            );
            assert_eq!(card.password.cursor(), target);
            assert!(card.password.selection().is_none());
            assert_eq!(card.password.text(), "secret pass");
            assert_eq!(card.password.visible_text(), "***********");
        }
        let trailing_x = crate::render::field_caret_x(&card.password, pass_rect, len) + 20.0;
        assert!(trailing_x < pass_rect.right());
        assert_eq!(
            card.click(tinshell_draw::Point::new(trailing_x, pass_y), &layout),
            CardAction::FocusChanged(CardFocus::Password)
        );
        assert_eq!(card.password.cursor(), len);

        let long = "a very long password value that scrolls the field horizontally";
        card.password.set_text(long);
        let len = card.password.char_count();
        let end_caret = crate::render::field_caret_x(&card.password, pass_rect, len);
        assert_eq!(
            card.click(tinshell_draw::Point::new(end_caret - 0.5, pass_y), &layout),
            CardAction::FocusChanged(CardFocus::Password)
        );
        assert_eq!(card.password.cursor(), len);
        assert_eq!(card.password.text(), long);
        assert_eq!(
            card.password.visible_text(),
            "*".repeat(long.chars().count())
        );
        card.password.set_cursor(20);
        let mid_caret = crate::render::field_caret_x(&card.password, pass_rect, 20);
        assert_eq!(
            card.click(tinshell_draw::Point::new(mid_caret + 0.5, pass_y), &layout),
            CardAction::FocusChanged(CardFocus::Password)
        );
        assert_eq!(card.password.cursor(), 20);
        assert_eq!(card.password.text(), long);

        let mut lock = LoginCardState::new(true, "", "", Vec::new(), None);
        lock.password.set_text("lock-secret");
        lock.password.set_cursor(4);
        let lock_layout = layout_for(&lock, &settings);
        let lock_rect = lock_layout.password_field;
        let caret = crate::render::field_caret_x(&lock.password, lock_rect, 6);
        assert_eq!(
            lock.click(
                tinshell_draw::Point::new(caret + 0.5, lock_rect.y + lock_rect.height / 2.0),
                &lock_layout
            ),
            CardAction::FocusChanged(CardFocus::Password)
        );
        assert_eq!(lock.password.cursor(), 6);
        assert_eq!(lock.password.text(), "lock-secret");
        assert_eq!(lock.password.visible_text(), "***********");
    }

    #[test]
    fn keyboard_edits_fields_tracks_caps_lock_and_submits_on_enter() {
        let settings = settings();
        let mut card = LoginCardState::new(false, "", "", sample_sessions(), Some(0));
        card.user.set_text("");
        let mods = Modifiers::default();
        for ch in "alice".chars() {
            assert_eq!(
                card.handle_key(Key::Character(ch), &mods, false, &settings),
                CardAction::None
            );
        }
        assert_eq!(card.user.text(), "alice");
        assert_eq!(
            card.handle_key(Key::Enter, &mods, false, &settings),
            CardAction::FocusChanged(CardFocus::Password)
        );
        assert_eq!(card.focus, CardFocus::Password);
        card.handle_key(Key::Character('a'), &mods, true, &settings);
        assert!(card.caps_lock);
        assert_eq!(card.password.visible_text(), "*");
        assert_eq!(
            card.handle_key(Key::Backspace, &mods, false, &settings),
            CardAction::None
        );
        assert!(!card.caps_lock);
        assert_eq!(card.password.visible_text(), "");
        card.password.set_text("secret");
        card.auth_failed("Wrong username or password. Try again.", None);
        assert!(card.error_state);
        card.handle_key(Key::Character('x'), &mods, false, &settings);
        assert!(!card.error_state);
        assert_eq!(
            card.handle_key(Key::Enter, &mods, false, &settings),
            CardAction::Submit
        );
        assert_eq!(
            card.handle_key(Key::Escape, &mods, false, &settings),
            CardAction::Escape
        );
        assert_eq!(card.password.text(), "");
        assert!(card.status.is_none());
    }

    #[test]
    fn masked_password_supports_word_editing_and_selection() {
        let settings = GreeterSettings::default();
        let mut card = LoginCardState::new(false, "", "", Vec::new(), None);
        card.focus = CardFocus::Password;
        for ch in "alpha beta".chars() {
            card.handle_key(Key::Character(ch), &Modifiers::default(), false, &settings);
        }
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        card.handle_key(Key::Backspace, &ctrl, false, &settings);
        assert_eq!(card.password.text(), "alpha ");
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        card.handle_key(Key::Left, &shift, false, &settings);
        assert_eq!(card.password.selection(), Some((5, 6)));
        assert!(!card.password.visible_text().contains('a'));
    }

    #[test]
    fn lock_card_has_no_session_picker_and_locks_focus_to_password() {
        let settings = settings();
        let mut card = LoginCardState::new(true, "", "", Vec::new(), None);
        assert!(!card.picker_visible(&settings));
        card.focus = CardFocus::User;
        assert_eq!(
            card.handle_key(Key::Tab, &Modifiers::default(), false, &settings),
            CardAction::FocusChanged(CardFocus::Password)
        );
        let layout = layout_for(&card, &settings);
        assert!(layout.session_buttons.is_empty());
        let submission = {
            card.user.set_text("owner");
            card.submit().unwrap()
        };
        assert!(submission.session.is_none());
    }

    #[test]
    fn lock_card_prefills_the_owner_and_ignores_user_field_clicks() {
        let settings = settings();
        let mut card = LoginCardState::new(true, "", "", Vec::new(), None);
        assert_eq!(card.user.text(), owner_user_name());
        assert!(!card.user.text().is_empty());
        card.password.set_text("wrong");
        card.auth_failed("Wrong password. Try again.", None);
        assert_eq!(card.password.selection(), Some((0, 5)));
        let layout = layout_for(&card, &settings);
        let user_point = widget_centre(&layout, WidgetId(ID_USER)).unwrap();
        assert_eq!(card.click(user_point, &layout), CardAction::None);
        assert_eq!(card.focus, CardFocus::Password);
        let mods = Modifiers::default();
        card.handle_key(Key::Character('x'), &mods, false, &settings);
        assert_eq!(card.password.text(), "x");
        assert!(!card.error_state);
        card.auth_failed("Wrong password. Try again.", None);
        card.focus = CardFocus::User;
        card.reset_password();
        assert_eq!(card.focus, CardFocus::Password);
        assert_eq!(card.password.text(), "");
        assert!(!card.user.text().is_empty());
    }

    #[test]
    fn empty_session_picker_shows_the_empty_label() {
        let settings = settings();
        let card = LoginCardState::new(false, "", "", Vec::new(), None);
        assert!(card.picker_visible(&settings));
        let layout = layout_for(&card, &settings);
        assert!(layout.sessions_empty.is_some());
        let mut one = LoginCardState::new(false, "", "", sample_sessions(), Some(0));
        assert!(!one.picker_visible(&settings));
        one.sessions.push(SessionEntry::new(
            "sway.desktop",
            "Sway",
            vec!["sway".into()],
            "sway",
            SessionType::Wayland,
        ));
        assert!(one.picker_visible(&settings));
    }

    #[test]
    fn pointer_drag_selects_text_and_caret_pulse_tracks_blinks() {
        let settings = settings();
        let mut card = LoginCardState::new(false, "", "alice", sample_sessions(), Some(0));
        card.user.set_text("hello world");
        let layout = layout_for(&card, &settings);
        let user_rect = layout.user_field.unwrap();
        let y = user_rect.y + user_rect.height / 2.0;
        let x5 = crate::render::field_caret_x(&card.user, user_rect, 5);
        let x0 = crate::render::field_caret_x(&card.user, user_rect, 0);
        assert!(card.pointer_press_field(Point::new(x5, y), &layout));
        assert_eq!(card.focus, CardFocus::User);
        assert!(card.pointer_drag_field(Point::new(x0, y), &layout));
        assert_eq!(card.user.selection(), Some((0, 5)));
        assert!(card.pointer_release_field());
        assert!(!card.pointer_release_field());

        card.touch_caret(0);
        assert_eq!(card.caret_opacity(0), 1.0);
        assert_eq!(card.caret_deadline_ms(0), Some(900));
        assert!(card.caret_opacity(1200).abs() < 1e-6);
        assert_eq!(card.caret_deadline_ms(10_000), None);
    }
}
