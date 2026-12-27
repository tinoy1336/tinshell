//! Window input routing for the launcher.

use tinshell_app::{
    AxisSource, InputSource, KeyModifiers, PointerKind, RuntimeEvent, TouchPhase, WindowEvent,
};
use tinshell_draw::Point;
use tinshell_ui::input::{Key, Modifiers};
use tinshell_ui::scroll::ScrollSource;

use crate::app::LauncherApp;
use crate::scroll::ScrollUnit;
use crate::window::KeyOutcome;

const PRIMARY_POINTER_BUTTON: u32 = 0x110;

/// Map a keysym and UTF-8 text into the launcher key identity.
pub fn map_window_key(keysym: Option<u32>, utf8: Option<&str>) -> Option<Key> {
    match keysym.and_then(Key::from_keysym) {
        Some(Key::Character(keysym_char)) => {
            if let Some(text) = utf8
                && !text.is_empty()
            {
                let mut chars = text.chars();
                if let (Some(ch), None) = (chars.next(), chars.next())
                    && !ch.is_control()
                {
                    return Some(Key::Character(ch));
                }
            }
            Some(Key::Character(keysym_char))
        }
        Some(key) => Some(key),
        None => {
            let text = utf8?;
            let ch = text.chars().next()?;
            match ch {
                '\r' => Some(Key::Enter),
                '\t' => Some(Key::Tab),
                '\u{8}' | '\u{7f}' => Some(Key::Backspace),
                '\u{1b}' => Some(Key::Escape),
                other if !other.is_control() => Some(Key::Character(other)),
                _ => None,
            }
        }
    }
}

fn map_axis_source(source: AxisSource) -> ScrollSource {
    match source {
        AxisSource::Wheel => ScrollSource::Wheel,
        AxisSource::Finger => ScrollSource::Finger,
        AxisSource::Continuous => ScrollSource::Continuous,
        AxisSource::Unknown => ScrollSource::Unknown,
    }
}

/// Map runtime key modifiers to the UI input modifiers.
pub fn map_modifiers(modifiers: &KeyModifiers) -> Modifiers {
    Modifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        super_key: modifiers.super_key,
    }
}

impl LauncherApp {
    pub fn consume_runtime_events(&mut self, events: Vec<RuntimeEvent>) -> bool {
        let mut changed = false;
        for event in events {
            if let RuntimeEvent::Window(event) = event {
                changed |= self.handle_window_event(&event);
            }
        }
        changed
    }

    /// Route one window event into the launcher window model.
    pub fn handle_window_event(&mut self, event: &WindowEvent) -> bool {
        if matches!(
            event,
            WindowEvent::Key { pressed: true, .. }
                | WindowEvent::Pointer {
                    kind: PointerKind::Press(_),
                    ..
                }
                | WindowEvent::Touch {
                    phase: TouchPhase::Down,
                    ..
                }
        ) {
            self.window.cancel_flicks();
        }
        match event {
            WindowEvent::Configure {
                window,
                width,
                height,
            } => {
                self.window_id = Some(*window);
                if *width > 0 && *height > 0 {
                    self.surface_size = (*width as f64, *height as f64);
                }
                true
            }
            WindowEvent::Close(_) => {
                self.window.focused = false;
                self.pressed_pointer = None;
                self.hide();
                self.persist_history();
                true
            }
            WindowEvent::Focus { focused, .. } => {
                self.window.focused = *focused;
                if *focused {
                    self.window.reset_cursor_blink(self.host_now_ms);
                }
                if !*focused {
                    self.pressed_pointer = None;
                    self.window_context(|window, _| window.pointer_leave());
                    if self.window.visible {
                        self.hide();
                        self.persist_history();
                        return true;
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
                let mapped = map_modifiers(modifiers);
                self.modifiers = mapped;
                if !*pressed {
                    return false;
                }
                let text = utf8.as_deref();
                let printable = !mapped.ctrl && !mapped.alt && !mapped.super_key;
                if printable
                    && let Some(text) = text
                    && text.chars().count() > 1
                    && text.chars().all(|ch| !ch.is_control())
                {
                    for ch in text.chars() {
                        let outcome = self.key(Key::Character(ch), mapped);
                        if matches!(outcome, KeyOutcome::Hide) {
                            break;
                        }
                    }
                    return true;
                }
                let Some(key) = map_window_key(*keysym, text) else {
                    return false;
                };
                let _ = self.key(key, mapped);
                true
            }
            WindowEvent::Pointer {
                kind, source, x, y, ..
            } => {
                if *source == InputSource::Touch && !matches!(kind, PointerKind::Motion) {
                    return false;
                }
                let point = Point::new(*x, *y);
                match kind {
                    PointerKind::Enter | PointerKind::Motion => {
                        if !self.window.visible {
                            return false;
                        }
                        let size = self.surface_size;
                        let dragging = self.window_context(|window, ctx| {
                            if window.pointer_drag_text(point, size.0, size.1, ctx.config) {
                                return true;
                            }
                            window.pointer_move(point, size.0, size.1, ctx.config);
                            false
                        });
                        if dragging {
                            self.flush_pending_effects();
                            self.persist_history();
                        }
                        true
                    }
                    PointerKind::Leave => {
                        self.pressed_pointer = None;
                        self.window_context(|window, _| window.pointer_leave());
                        true
                    }
                    PointerKind::Press(button) if *button == PRIMARY_POINTER_BUTTON => {
                        self.pressed_pointer = Some((*x, *y));
                        if self.window.visible {
                            let size = self.surface_size;
                            self.window_context(|window, ctx| {
                                window.pointer_press_text(point, size.0, size.1, ctx.config);
                            });
                        }
                        true
                    }
                    PointerKind::Release(button) if *button == PRIMARY_POINTER_BUTTON => {
                        let press = self.pressed_pointer.take();
                        let dragged =
                            self.window_context(|window, _| window.pointer_release_text());
                        if dragged {
                            self.flush_pending_effects();
                            self.persist_history();
                            return true;
                        }
                        if press.is_none() || !self.window.visible {
                            return false;
                        }
                        self.click_at(point, self.modifiers.shift)
                    }
                    PointerKind::Axis { dy, .. } => {
                        if !self.window.visible || *dy == 0.0 {
                            return false;
                        }
                        self.window.cancel_flicks();
                        let size = self.surface_size;
                        self.window_context(|window, ctx| {
                            window.handle_scroll(
                                point,
                                *dy,
                                ScrollUnit::Wheel,
                                size.0,
                                size.1,
                                ctx.config,
                            )
                        });
                        true
                    }
                    PointerKind::ScrollAxis {
                        dx,
                        dy,
                        source,
                        stop,
                        timestamp_ms,
                    } => {
                        if !self.window.visible {
                            return false;
                        }
                        let source = map_axis_source(*source);
                        let size = self.surface_size;
                        self.window.anim_clock_ms = *timestamp_ms;
                        self.window.touchpad_scroll(
                            point,
                            *dx,
                            *dy,
                            source,
                            *stop,
                            *timestamp_ms,
                            size.0,
                            size.1,
                            &self.config,
                        );
                        true
                    }
                    _ => false,
                }
            }
            WindowEvent::Touch { phase, x, y, .. } => {
                let point = Point::new(*x, *y);
                match phase {
                    TouchPhase::Down => {
                        self.pressed_pointer = Some((*x, *y));
                        true
                    }
                    TouchPhase::Motion => {
                        if !self.window.visible {
                            return false;
                        }
                        let size = self.surface_size;
                        self.window_context(|window, ctx| {
                            window.pointer_move(point, size.0, size.1, ctx.config)
                        });
                        true
                    }
                    TouchPhase::Up => {
                        if self.pressed_pointer.take().is_none() || !self.window.visible {
                            return false;
                        }
                        self.click_at(point, self.modifiers.shift)
                    }
                    TouchPhase::Cancel => {
                        self.pressed_pointer = None;
                        self.window_context(|window, _| window.pointer_leave());
                        true
                    }
                }
            }
            _ => false,
        }
    }

    fn click_at(&mut self, point: Point, shift: bool) -> bool {
        let size = self.surface_size;
        let activation =
            self.window_context(|window, ctx| window.click(point, shift, size.0, size.1, ctx));
        if let Some(activation) = activation {
            self.execute_activation(&activation);
        } else {
            self.flush_pending_effects();
            self.persist_history();
        }
        true
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod integration_tests;
