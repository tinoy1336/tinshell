//! Pointer and touch gestures for keyboard keys.

use std::collections::{BTreeMap, BTreeSet};

use tinshell_draw::Point;
use tinshell_ui::{InputEvent, InputSource, UiInput, WidgetId};

use crate::geometry::{KeyTarget, KeyboardFrame};

/// Horizontal drag distance that turns a swipe key into a swipe.
pub const SWIPE_THRESHOLD: f64 = 30.0;

/// Gesture action emitted for the app controller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyboardInputEvent {
    /// Run the key's press action.
    KeyActivate { widget: WidgetId, target: KeyTarget },
    /// Stop repeat for a released key.
    KeyRelease { widget: WidgetId, target: KeyTarget },
    /// Send a swipe symbol directly.
    Swipe { widget: WidgetId, keysym: String },
    /// Tap the centre gutter.
    GapTap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Contact {
    Pointer,
    Touch(u64),
}

#[derive(Debug, Clone)]
struct ActivePress {
    widget: WidgetId,
    target: KeyTarget,
    start_x: f64,
    swiped: bool,
    is_swipe: bool,
    swipe_keysym: Option<String>,
}

/// Hover, pressed and drag state for one keyboard window.
#[derive(Debug, Default)]
pub struct KeyboardInput {
    ui: UiInput,
    active: BTreeMap<Contact, ActivePress>,
    touch_points: BTreeMap<u64, Point>,
}

impl KeyboardInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// Hovered widget under the pointer. Touch never sets hover.
    pub fn hovered(&self) -> Option<WidgetId> {
        self.ui.hovered
    }

    /// Widgets held down by any pointer or touch contact.
    pub fn pressed_widgets(&self) -> BTreeSet<WidgetId> {
        self.active
            .values()
            .filter(|press| matches!(press.target, KeyTarget::Key(_)))
            .map(|press| press.widget)
            .collect()
    }

    /// True while any contact holds `widget`.
    pub fn is_pressed(&self, widget: WidgetId) -> bool {
        self.active
            .values()
            .any(|press| press.widget == widget && matches!(press.target, KeyTarget::Key(_)))
    }

    /// Number of active presses across pointer and touch contacts.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Route one shared UI input event.
    pub fn handle_event(
        &mut self,
        event: &InputEvent,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        match event {
            InputEvent::PointerMove { point, source } => {
                let _ = self.ui.dispatch(event, &frame.hits);
                let contact = contact_for(*source, 0);
                if *source == InputSource::Touch {
                    self.touch_points.insert(0, *point);
                }
                self.update_drag(contact, *point, frame)
            }
            InputEvent::PointerDown { point, source, .. } => {
                let contact = contact_for(*source, 0);
                if *source == InputSource::Touch {
                    self.touch_points.insert(0, *point);
                }
                self.down(contact, *point, frame)
            }
            InputEvent::PointerUp { point, source, .. } => {
                let contact = contact_for(*source, 0);
                if *source == InputSource::Touch {
                    self.touch_points.remove(&0);
                }
                self.up(contact, *point, frame)
            }
            InputEvent::PointerLeave { source } => {
                let _ = self.ui.dispatch(event, &frame.hits);
                if *source == InputSource::Touch {
                    self.touch_points.remove(&0);
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// Touch contact down.
    pub fn touch_down(
        &mut self,
        contact: u64,
        point: Point,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        self.touch_points.insert(contact, point);
        self.down(Contact::Touch(contact), point, frame)
    }

    /// Touch contact motion.
    pub fn touch_move(
        &mut self,
        contact: u64,
        point: Point,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        self.touch_points.insert(contact, point);
        let _ = self.ui.dispatch(
            &InputEvent::PointerMove {
                point,
                source: InputSource::Touch,
            },
            &frame.hits,
        );
        self.update_drag(Contact::Touch(contact), point, frame)
    }

    /// Touch contact up.
    pub fn touch_up(
        &mut self,
        contact: u64,
        point: Point,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        self.touch_points.remove(&contact);
        self.up(Contact::Touch(contact), point, frame)
    }

    /// Touch contact cancelled by the compositor. Releases a held key so
    /// repeat stops, without tapping the gutter or a swipe key.
    pub fn touch_cancel(&mut self, contact: u64) -> Vec<KeyboardInputEvent> {
        self.touch_points.remove(&contact);
        let Some(press) = self.active.remove(&Contact::Touch(contact)) else {
            return Vec::new();
        };
        match press.target {
            KeyTarget::GapSpace => Vec::new(),
            KeyTarget::Key(_) if press.is_swipe => Vec::new(),
            KeyTarget::Key(_) => vec![KeyboardInputEvent::KeyRelease {
                widget: press.widget,
                target: press.target,
            }],
        }
    }

    fn down(
        &mut self,
        contact: Contact,
        point: Point,
        frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        let Some((widget, target)) = frame.target_at(point) else {
            self.active.remove(&contact);
            return Vec::new();
        };
        let (is_swipe, swipe_keysym) = match target {
            KeyTarget::Key(index) => match frame.keys.get(index) {
                Some(placement) => match placement.key.swipe_keysym.as_deref() {
                    Some(keysym) if !keysym.is_empty() => (true, Some(keysym.to_string())),
                    _ => (false, None),
                },
                None => (false, None),
            },
            KeyTarget::GapSpace => (false, None),
        };
        self.active.insert(
            contact,
            ActivePress {
                widget,
                target,
                start_x: point.x,
                swiped: false,
                is_swipe,
                swipe_keysym,
            },
        );
        let mut events = Vec::new();
        if matches!(target, KeyTarget::Key(_)) && !is_swipe {
            events.push(KeyboardInputEvent::KeyActivate { widget, target });
        }
        events
    }

    fn update_drag(
        &mut self,
        contact: Contact,
        point: Point,
        _frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        let Some(press) = self.active.get_mut(&contact) else {
            return Vec::new();
        };
        if !press.is_swipe || press.swiped {
            return Vec::new();
        }
        if (point.x - press.start_x).abs() <= SWIPE_THRESHOLD {
            return Vec::new();
        }
        press.swiped = true;
        let Some(keysym) = press.swipe_keysym.clone() else {
            return Vec::new();
        };
        vec![KeyboardInputEvent::Swipe {
            widget: press.widget,
            keysym,
        }]
    }

    fn up(
        &mut self,
        contact: Contact,
        _point: Point,
        _frame: &KeyboardFrame,
    ) -> Vec<KeyboardInputEvent> {
        let Some(press) = self.active.remove(&contact) else {
            return Vec::new();
        };
        match press.target {
            KeyTarget::GapSpace => vec![KeyboardInputEvent::GapTap],
            KeyTarget::Key(_) => {
                if press.is_swipe {
                    if press.swiped {
                        Vec::new()
                    } else {
                        vec![KeyboardInputEvent::KeyActivate {
                            widget: press.widget,
                            target: press.target,
                        }]
                    }
                } else {
                    vec![KeyboardInputEvent::KeyRelease {
                        widget: press.widget,
                        target: press.target,
                    }]
                }
            }
        }
    }
}

fn contact_for(source: InputSource, touch_id: u64) -> Contact {
    match source {
        InputSource::Pointer => Contact::Pointer,
        InputSource::Touch => Contact::Touch(touch_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::build_frame;
    use crate::layout::LayoutLayer;
    use tinshell_ui::PointerButton;

    const WIDTH: f64 = 1440.0;

    fn standard() -> KeyboardFrame {
        build_frame("standard", LayoutLayer::Base, WIDTH, WIDTH, 0.375).unwrap()
    }

    fn thumbs() -> KeyboardFrame {
        build_frame("thumbs", LayoutLayer::Base, WIDTH, WIDTH, 0.375).unwrap()
    }

    fn center(rect: tinshell_draw::Rect) -> Point {
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    }

    #[test]
    fn regular_key_presses_on_down_and_releases_on_up() {
        let frame = standard();
        let key = frame.find_label("a").unwrap();
        let key_index = frame.keys.iter().position(|k| k.id == key.id).unwrap();
        let point = center(key.rect);
        let mut input = KeyboardInput::new();
        let down = input.handle_event(
            &InputEvent::PointerDown {
                point,
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert_eq!(
            down,
            vec![KeyboardInputEvent::KeyActivate {
                widget: key.id,
                target: KeyTarget::Key(key_index)
            }]
        );
        assert!(input.is_pressed(key.id));
        let up = input.handle_event(
            &InputEvent::PointerUp {
                point,
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert_eq!(
            up,
            vec![KeyboardInputEvent::KeyRelease {
                widget: key.id,
                target: KeyTarget::Key(key_index)
            }]
        );
        assert!(input.pressed_widgets().is_empty());
    }

    #[test]
    fn hover_tracks_pointer_only() {
        let frame = standard();
        let key = frame.find_label("a").unwrap();
        let point = center(key.rect);
        let mut input = KeyboardInput::new();
        input.handle_event(
            &InputEvent::PointerMove {
                point,
                source: InputSource::Touch,
            },
            &frame,
        );
        assert_eq!(input.hovered(), None);
        input.handle_event(
            &InputEvent::PointerMove {
                point,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert_eq!(input.hovered(), Some(key.id));
        input.handle_event(
            &InputEvent::PointerLeave {
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert_eq!(input.hovered(), None);
    }

    #[test]
    fn swipe_key_taps_on_release_and_swipes_past_threshold() {
        let frame = thumbs();
        let key = frame.find_label("?!").unwrap();
        let start = center(key.rect);
        let mut input = KeyboardInput::new();
        let down = input.handle_event(
            &InputEvent::PointerDown {
                point: start,
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert!(down.is_empty());
        assert!(input.is_pressed(key.id));
        let small = input.handle_event(
            &InputEvent::PointerMove {
                point: Point::new(start.x + 20.0, start.y),
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert!(small.is_empty());
        let swipe = input.handle_event(
            &InputEvent::PointerMove {
                point: Point::new(start.x + 31.0, start.y),
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert_eq!(
            swipe,
            vec![KeyboardInputEvent::Swipe {
                widget: key.id,
                keysym: "exclam".to_string()
            }]
        );
        let up = input.handle_event(
            &InputEvent::PointerUp {
                point: Point::new(start.x + 31.0, start.y),
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert!(up.is_empty());
        assert!(input.pressed_widgets().is_empty());

        let tap_down = input.handle_event(
            &InputEvent::PointerDown {
                point: start,
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert!(tap_down.is_empty());
        let tap_up = input.handle_event(
            &InputEvent::PointerUp {
                point: start,
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        let key_index = frame.keys.iter().position(|k| k.id == key.id).unwrap();
        assert_eq!(
            tap_up,
            vec![KeyboardInputEvent::KeyActivate {
                widget: key.id,
                target: KeyTarget::Key(key_index)
            }]
        );
    }

    #[test]
    fn gap_spacer_sends_space_on_release() {
        let frame = thumbs();
        let spacer = frame.spacers.first().unwrap();
        let point = center(spacer.rect);
        let mut input = KeyboardInput::new();
        let down = input.handle_event(
            &InputEvent::PointerDown {
                point,
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert!(down.is_empty());
        assert!(!input.is_pressed(spacer.id));
        let up = input.handle_event(
            &InputEvent::PointerUp {
                point,
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &frame,
        );
        assert_eq!(up, vec![KeyboardInputEvent::GapTap]);
    }

    #[test]
    fn simultaneous_pointer_and_touch_presses_are_independent() {
        let frame = standard();
        let key_a = frame.find_label("a").unwrap();
        let key_s = frame.find_label("s").unwrap();
        let point_a = center(key_a.rect);
        let point_s = center(key_s.rect);
        let mut input = KeyboardInput::new();
        let auth = frame.keys.iter().position(|k| k.id == key_a.id).unwrap();
        let sath = frame.keys.iter().position(|k| k.id == key_s.id).unwrap();
        assert_eq!(
            input.touch_down(7, point_a, &frame),
            vec![KeyboardInputEvent::KeyActivate {
                widget: key_a.id,
                target: KeyTarget::Key(auth)
            }]
        );
        assert_eq!(
            input.touch_down(8, point_s, &frame),
            vec![KeyboardInputEvent::KeyActivate {
                widget: key_s.id,
                target: KeyTarget::Key(sath)
            }]
        );
        assert_eq!(input.active_count(), 2);
        assert_eq!(
            input.touch_up(7, point_a, &frame),
            vec![KeyboardInputEvent::KeyRelease {
                widget: key_a.id,
                target: KeyTarget::Key(auth)
            }]
        );
        assert!(input.is_pressed(key_s.id));
        assert!(input.touch_up(8, point_s, &frame).len() == 1);
        assert!(input.pressed_widgets().is_empty());
    }

    #[test]
    fn touch_drag_swipes_without_setting_hover() {
        let frame = thumbs();
        let key = frame.find_label("?!").unwrap();
        let start = center(key.rect);
        let mut input = KeyboardInput::new();
        assert!(input.touch_down(1, start, &frame).is_empty());
        assert!(input.hovered().is_none());
        let events = input.touch_move(1, Point::new(start.x - 35.0, start.y), &frame);
        assert_eq!(
            events,
            vec![KeyboardInputEvent::Swipe {
                widget: key.id,
                keysym: "exclam".to_string()
            }]
        );
        assert!(input.hovered().is_none());
        assert!(
            input
                .touch_up(1, Point::new(start.x - 35.0, start.y), &frame)
                .is_empty()
        );
    }
}
