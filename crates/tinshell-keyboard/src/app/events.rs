//! Window, tablet and timer event handling for the keyboard app.
use super::*;

impl KeyboardApp {
    /// Start the tablet helper at most once when the app is enabled.
    pub(super) fn ensure_tablet_stream(&mut self) {
        if !self.enabled || self.tablet_stream_started {
            return;
        }
        let _ = self.start_tablet_watchdog();
    }

    /// Drain helper lines waiting in the tablet stream.
    pub fn poll_tablet_stream(&mut self) {
        let lines: Vec<String> = self.tablet_lines_rx.try_iter().collect();
        for line in lines {
            if self.tablet.apply_line(self.now_ms, &line) {
                self.drain_tablet_edges();
            }
        }
    }

    /// Route pointer, touch and key window events to the key surface.
    pub fn handle_window_event(&mut self, event: &WindowEvent) -> bool {
        match event {
            WindowEvent::Configure { width, height, .. } => {
                if *width > 0 {
                    self.window_width = f64::from(*width);
                }
                if *height > 0 {
                    self.surface_height = f64::from(*height);
                }
                self.configured_frame_height = self
                    .frame(self.surface_width())
                    .map(|frame| frame.height)
                    .unwrap_or(0.0);
                true
            }
            WindowEvent::Pointer {
                kind, source, x, y, ..
            } => {
                let Some(frame) = self.frame(self.surface_width()) else {
                    return false;
                };
                let source = match source {
                    tinshell_app::InputSource::Pointer => tinshell_ui::InputSource::Pointer,
                    tinshell_app::InputSource::Touch => tinshell_ui::InputSource::Touch,
                };
                let offset = self.panel_offset(&frame);
                let point = Point::new(*x, *y - offset);
                let event = match kind {
                    PointerKind::Motion | PointerKind::Enter => {
                        InputEvent::PointerMove { point, source }
                    }
                    PointerKind::Press(button) => InputEvent::PointerDown {
                        point,
                        button: pointer_button(*button),
                        source,
                    },
                    PointerKind::Release(button) => InputEvent::PointerUp {
                        point,
                        button: pointer_button(*button),
                        source,
                    },
                    PointerKind::Leave => InputEvent::PointerLeave { source },
                    PointerKind::Axis { .. } | PointerKind::ScrollAxis { .. } => return false,
                };
                self.handle_input_event(&event, &frame);
                true
            }
            WindowEvent::Touch {
                phase, id, x, y, ..
            } => {
                if *id < 0 {
                    return false;
                }
                let Some(frame) = self.frame(self.surface_width()) else {
                    return false;
                };
                let contact = *id as u64;
                let offset = self.panel_offset(&frame);
                let point = Point::new(*x, *y - offset);
                match phase {
                    TouchPhase::Down => {
                        self.touch_down(contact, point, &frame);
                    }
                    TouchPhase::Motion => {
                        self.touch_move(contact, point, &frame);
                    }
                    TouchPhase::Up => {
                        self.touch_up(contact, point, &frame);
                    }
                    TouchPhase::Cancel => {
                        self.touch_cancel(contact, &frame);
                    }
                }
                true
            }
            WindowEvent::Key {
                keysym,
                utf8,
                pressed,
                modifiers,
                ..
            } => {
                let Some(key) = key_from_window_event(*keysym, utf8.as_deref()) else {
                    return false;
                };
                let Some(frame) = self.frame(self.surface_width()) else {
                    return false;
                };
                let modifiers = Modifiers {
                    shift: modifiers.shift,
                    ctrl: modifiers.ctrl,
                    alt: modifiers.alt,
                    super_key: modifiers.super_key,
                };
                self.handle_input_event(
                    &InputEvent::Key {
                        key,
                        modifiers,
                        pressed: *pressed,
                    },
                    &frame,
                );
                true
            }
            _ => false,
        }
    }

    pub(super) fn surface_width(&self) -> f64 {
        if self.window_width > 0.0 {
            self.window_width
        } else {
            self.monitor_width
        }
    }

    pub(super) fn panel_offset(&self, frame: &KeyboardFrame) -> f64 {
        if self.surface_height > frame.height {
            self.surface_height - frame.height
        } else {
            0.0
        }
    }

    pub(super) fn apply_input_events(
        &mut self,
        events: &[KeyboardInputEvent],
        frame: &KeyboardFrame,
    ) {
        for event in events {
            match event {
                KeyboardInputEvent::KeyActivate {
                    target: KeyTarget::Key(index),
                    ..
                } => {
                    if let Some(placement) = frame.keys.get(*index) {
                        let key = placement.key.clone();
                        self.press_key(&key);
                    }
                }
                KeyboardInputEvent::KeyActivate { .. } => {}
                KeyboardInputEvent::KeyRelease { .. } => self.release_key(),
                KeyboardInputEvent::Swipe { keysym, .. } => self.swipe_key(keysym),
                KeyboardInputEvent::GapTap => self.gap_tap(),
            }
        }
    }

    pub(super) fn do_action(&mut self, action: KeyAction) {
        match action {
            KeyAction::Space => self.backend.send_key("space"),
            KeyAction::Backspace => self.backend.send_key("BackSpace"),
            KeyAction::Enter => self.backend.send_key("Return"),
            KeyAction::Tab => self.backend.send_key("Tab"),
            KeyAction::Caps => {
                self.caps = !self.caps;
                self.shift = false;
            }
            KeyAction::Shift => {
                self.shift = !self.shift;
                self.caps = false;
            }
            KeyAction::Symbols => {
                self.symbols = !self.symbols;
                self.emoji = false;
                self.rebuild();
            }
            KeyAction::Layout => {
                let _ = self.next_layout();
            }
            KeyAction::Hide => self.hide_keyboard(),
            KeyAction::Emoji => {
                self.emoji = !self.emoji;
                self.symbols = false;
                self.rebuild();
            }
            KeyAction::Letters => {
                self.symbols = false;
                self.emoji = false;
                self.rebuild();
            }
            KeyAction::Gap => {}
        }
    }

    pub(super) fn start_repeat(&mut self, keysym: &str) {
        let delay = config::repeat_delay_ms(&self.config);
        let rate = config::repeat_rate_hz(&self.config);
        self.repeat.start(keysym, self.now_ms, delay, rate);
    }

    pub(super) fn stop_repeat(&mut self) {
        self.repeat.stop();
    }

    pub(super) fn start_monitor_poll(&mut self) {
        if self.monitor_poll_deadline.is_none() {
            self.monitor_poll_deadline = Some(self.now_ms.saturating_add(2_000));
        }
    }

    pub(super) fn stop_monitor_poll(&mut self) {
        self.monitor_poll_deadline = None;
    }

    pub(super) fn arm_fullscreen_check(&mut self) {
        if self.fullscreen_deadline.is_none() {
            self.fullscreen_deadline = Some(self.now_ms.saturating_add(1_000));
        }
    }

    pub(super) fn disarm_fullscreen_check(&mut self) {
        self.fullscreen_deadline = None;
    }

    pub(super) fn arm_auto_show_check(&mut self) {
        if self.auto_show_deadline.is_none() {
            self.auto_show_deadline = Some(self.now_ms.saturating_add(1_000));
        }
    }

    pub(super) fn disarm_auto_show_check(&mut self) {
        self.auto_show_deadline = None;
    }

    pub(super) fn refresh_text_focus(&mut self) -> bool {
        let active = self.probe.active_window();
        self.fullscreen_now = active
            .as_ref()
            .map(|window| window.fullscreen)
            .unwrap_or(false);
        let class = active
            .as_ref()
            .map(|window| window.class.trim().to_lowercase())
            .unwrap_or_default();
        let apps: Vec<String> = config::auto_text_apps(&self.config)
            .iter()
            .map(|app| app.trim().to_lowercase())
            .collect();
        self.text_focused = !class.is_empty() && apps.contains(&class);
        self.text_app_focused()
    }

    pub(super) fn text_app_focused(&self) -> bool {
        self.text_focused && !self.fullscreen_now
    }

    pub(super) fn drain_tablet_edges(&mut self) {
        let edges: Vec<bool> = {
            let mut queue = self.tablet_edges.borrow_mut();
            queue.drain(..).collect()
        };
        for tablet in edges {
            self.handle_tablet_edge(tablet);
        }
    }

    pub(super) fn handle_tablet_edge(&mut self, tablet: bool) {
        if !tablet {
            self.disarm_auto_show_check();
            self.hide_keyboard();
            return;
        }
        match config::show_mode(&self.config) {
            ShowMode::Hide => self.hide_keyboard(),
            ShowMode::Show => self.show_keyboard(),
            ShowMode::Auto => {
                if self.refresh_text_focus() {
                    self.show_keyboard();
                } else {
                    self.hide_keyboard();
                }
                self.arm_auto_show_check();
            }
        }
    }

    /// Feed one tablet helper line at the current timestamp.
    pub fn feed_tablet_line(&mut self, line: &str) -> bool {
        let applied = self.tablet.apply_line(self.now_ms, line);
        if applied {
            self.drain_tablet_edges();
        }
        applied
    }

    /// Feed a parsed tablet reading at the current timestamp.
    pub fn apply_tablet_state(&mut self, sw: bool, trusted: bool, tilted: bool, lu: bool) {
        self.tablet
            .apply_state(self.now_ms, sw, trusted, tilted, lu);
        self.drain_tablet_edges();
    }
}
