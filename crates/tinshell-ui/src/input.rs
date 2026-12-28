//! Pointer, touch, scroll and key state routing over a [`HitMap`].

use tinshell_draw::Point;

use crate::hit::{HitMap, WidgetId};
use crate::scroll::ScrollSource;

/// Maximum interval between two primary presses that counts as a double click.
pub const DOUBLE_CLICK_MS: u64 = 400;

/// Keyboard modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_key: bool,
}

impl From<tinshell_window::KeyModifiers> for Modifiers {
    fn from(modifiers: tinshell_window::KeyModifiers) -> Self {
        Self {
            shift: modifiers.shift,
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            super_key: modifiers.super_key,
        }
    }
}

impl From<&tinshell_window::KeyModifiers> for Modifiers {
    fn from(modifiers: &tinshell_window::KeyModifiers) -> Self {
        Self::from(*modifiers)
    }
}

/// Key identity independent of the Wayland seat keymap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Character(char),
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u32),
}

impl Key {
    /// Map an X11 keysym to the shared key identity. Named editing, navigation
    /// and modifier keysyms map only to keys; printable keysyms map to a
    /// character.
    pub fn from_keysym(keysym: u32) -> Option<Self> {
        let key = match keysym {
            0xff0d | 0xff8d => Key::Enter,
            0xff1b => Key::Escape,
            0xff08 => Key::Backspace,
            0xffff => Key::Delete,
            0xff09 | 0xfe20 => Key::Tab,
            0xff51 | 0xff96 => Key::Left,
            0xff53 | 0xff98 => Key::Right,
            0xff52 | 0xff97 => Key::Up,
            0xff54 | 0xff99 => Key::Down,
            0xff50 | 0xff95 => Key::Home,
            0xff57 | 0xff9c => Key::End,
            0xff55 | 0xff9a => Key::PageUp,
            0xff56 | 0xff9b => Key::PageDown,
            0xffbe..=0xffce => Key::Function(keysym - 0xffbe + 1),
            0x0020..=0x007e | 0x00a0..=0x00ff => Key::Character(char::from_u32(keysym)?),
            // X11 encodes other Unicode characters as 0x01000000 + codepoint.
            0x0100_0100..=0x0110_ffff => {
                let ch = char::from_u32(keysym - 0x0100_0000)?;
                if ch.is_control() {
                    return None;
                }
                Key::Character(ch)
            }
            _ => return None,
        };
        Some(key)
    }
}

/// Pointer button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerButton {
    Left,
    Middle,
    Right,
    Other(u32),
}

/// Device that produced an input event. Touch motion never moves the pointer
/// cursor and never changes hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSource {
    Pointer,
    Touch,
}

/// Input event passed to [`UiInput::dispatch`].
#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    PointerMove {
        point: Point,
        source: InputSource,
    },
    PointerDown {
        point: Point,
        button: PointerButton,
        source: InputSource,
    },
    PointerUp {
        point: Point,
        button: PointerButton,
        source: InputSource,
    },
    PointerLeave {
        source: InputSource,
    },
    Scroll {
        point: Point,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
    },
    Key {
        key: Key,
        modifiers: Modifiers,
        pressed: bool,
    },
}

/// High-level effect produced by one input event.
#[derive(Debug, Clone, PartialEq)]
pub enum InputEffect {
    None,
    Hover(Option<WidgetId>),
    Press(WidgetId),
    Click(WidgetId),
    Scroll {
        target: WidgetId,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
    },
    Key {
        target: Option<WidgetId>,
        key: Key,
        modifiers: Modifiers,
        pressed: bool,
    },
}

/// Key event with its modifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: Key,
    pub modifiers: Modifiers,
    pub pressed: bool,
}

/// Focus order derived from the focusable regions of a hit map.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FocusCycle {
    order: Vec<WidgetId>,
}

impl FocusCycle {
    /// Collect focusable hit regions in registration order.
    pub fn from_hits(hits: &HitMap) -> Self {
        let order = hits
            .regions()
            .iter()
            .filter(|region| region.focusable)
            .map(|region| region.id)
            .collect();
        Self { order }
    }

    pub fn order(&self) -> &[WidgetId] {
        &self.order
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Next focusable widget after `current`, wrapping at the end.
    pub fn next(&self, current: Option<WidgetId>) -> Option<WidgetId> {
        if self.order.is_empty() {
            return None;
        }
        let Some(current) = current else {
            return self.order.first().copied();
        };
        match self.order.iter().position(|id| *id == current) {
            Some(index) => Some(self.order[(index + 1) % self.order.len()]),
            None => self.order.first().copied(),
        }
    }

    /// Previous focusable widget before `current`, wrapping at the start.
    pub fn previous(&self, current: Option<WidgetId>) -> Option<WidgetId> {
        if self.order.is_empty() {
            return None;
        }
        let Some(current) = current else {
            return self.order.last().copied();
        };
        match self.order.iter().position(|id| *id == current) {
            Some(index) => Some(self.order[(index + self.order.len() - 1) % self.order.len()]),
            None => self.order.last().copied(),
        }
    }
}

/// Persistent hover, focus, press and touch state for one UI surface.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UiInput {
    pub pointer: Option<Point>,
    pub touch_point: Option<Point>,
    pub hovered: Option<WidgetId>,
    pub focused: Option<WidgetId>,
    pub pressed: Option<WidgetId>,
}

impl UiInput {
    pub fn new() -> Self {
        Self::default()
    }

    /// True when a real pointer (not touch) rests over `id`.
    pub fn pointer_over(&self, hits: &HitMap, id: WidgetId) -> bool {
        self.pointer
            .and_then(|point| hits.hit(point))
            .is_some_and(|hit| hit == id)
    }

    /// Cursor role under the live pointer, or default when the pointer is out.
    pub fn cursor_role(&self, hits: &HitMap) -> crate::hit::CursorRole {
        self.pointer
            .map(|point| hits.cursor_at(point))
            .unwrap_or_default()
    }

    /// Move focus to the next focusable region in `hits`.
    pub fn focus_next(&mut self, hits: &HitMap) -> Option<WidgetId> {
        let cycle = FocusCycle::from_hits(hits);
        self.focused = cycle.next(self.focused);
        self.focused
    }

    /// Move focus to the previous focusable region in `hits`.
    pub fn focus_previous(&mut self, hits: &HitMap) -> Option<WidgetId> {
        let cycle = FocusCycle::from_hits(hits);
        self.focused = cycle.previous(self.focused);
        self.focused
    }

    /// Route one event through the current frame hit map.
    pub fn dispatch(&mut self, event: &InputEvent, hits: &HitMap) -> InputEffect {
        match event {
            InputEvent::PointerMove { point, source } => {
                if *source == InputSource::Touch {
                    self.touch_point = Some(*point);
                    return InputEffect::None;
                }
                self.pointer = Some(*point);
                let next = hits.hit(*point);
                if next != self.hovered {
                    self.hovered = next;
                    InputEffect::Hover(next)
                } else {
                    InputEffect::None
                }
            }
            InputEvent::PointerLeave { source } => {
                if *source == InputSource::Touch {
                    self.touch_point = None;
                    return InputEffect::None;
                }
                self.pointer = None;
                if self.hovered.take().is_some() {
                    return InputEffect::Hover(None);
                }
                InputEffect::None
            }
            InputEvent::PointerDown { point, .. } => {
                let target = hits.hit(*point);
                self.focused = hits.resolve_focus(target);
                self.pressed = target;
                match target {
                    Some(id) => InputEffect::Press(id),
                    None => InputEffect::None,
                }
            }
            InputEvent::PointerUp { point, .. } => {
                let target = hits.hit(*point);
                let pressed = self.pressed.take();
                match (pressed, target) {
                    (Some(pressed), Some(released)) if pressed == released => {
                        InputEffect::Click(released)
                    }
                    _ => InputEffect::None,
                }
            }
            InputEvent::Scroll {
                point,
                dx,
                dy,
                source,
                stop,
                timestamp_ms,
            } => match hits.scroll_target(*point) {
                Some(target) => InputEffect::Scroll {
                    target,
                    dx: *dx,
                    dy: *dy,
                    source: *source,
                    stop: *stop,
                    timestamp_ms: *timestamp_ms,
                },
                None => InputEffect::None,
            },
            InputEvent::Key {
                key,
                modifiers,
                pressed,
            } => InputEffect::Key {
                target: self.focused,
                key: *key,
                modifiers: *modifiers,
                pressed: *pressed,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hit::{HitMap, HitRegion};
    use tinshell_draw::{Point, Rect};

    fn map() -> HitMap {
        let mut map = HitMap::new();
        map.push(HitRegion::new(WidgetId(1), Rect::new(0.0, 0.0, 100.0, 100.0)).scrollable());
        map.push(HitRegion::new(WidgetId(2), Rect::new(10.0, 10.0, 20.0, 20.0)).focusable());
        map
    }

    #[test]
    fn focus_cycle_wraps_through_focusable_regions() {
        let map = map();
        let cycle = FocusCycle::from_hits(&map);
        assert_eq!(cycle.order(), &[WidgetId(2)]);
        assert_eq!(cycle.next(None), Some(WidgetId(2)));
        assert_eq!(cycle.next(Some(WidgetId(2))), Some(WidgetId(2)));
        let mut input = UiInput::new();
        assert_eq!(input.focus_next(&map), Some(WidgetId(2)));
        assert_eq!(input.focus_previous(&map), Some(WidgetId(2)));
        let empty = HitMap::new();
        input.focused = None;
        assert_eq!(input.focus_next(&empty), None);
    }

    #[test]
    fn pointer_motion_hovers_and_touch_motion_does_not() {
        let hits = map();
        let mut input = UiInput::new();
        let touch = input.dispatch(
            &InputEvent::PointerMove {
                point: Point::new(15.0, 15.0),
                source: InputSource::Touch,
            },
            &hits,
        );
        assert_eq!(touch, InputEffect::None);
        assert_eq!(input.pointer, None);
        assert_eq!(input.touch_point, Some(Point::new(15.0, 15.0)));
        let hover = input.dispatch(
            &InputEvent::PointerMove {
                point: Point::new(15.0, 15.0),
                source: InputSource::Pointer,
            },
            &hits,
        );
        assert_eq!(hover, InputEffect::Hover(Some(WidgetId(2))));
        assert_eq!(input.hovered, Some(WidgetId(2)));
        assert!(input.pointer_over(&hits, WidgetId(2)));
    }

    #[test]
    fn press_and_release_on_same_region_clicks_and_focuses() {
        let hits = map();
        let mut input = UiInput::new();
        let down = input.dispatch(
            &InputEvent::PointerDown {
                point: Point::new(12.0, 12.0),
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &hits,
        );
        assert_eq!(down, InputEffect::Press(WidgetId(2)));
        assert_eq!(input.focused, Some(WidgetId(2)));
        let up = input.dispatch(
            &InputEvent::PointerUp {
                point: Point::new(12.0, 12.0),
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &hits,
        );
        assert_eq!(up, InputEffect::Click(WidgetId(2)));
        assert!(input.pressed.is_none());
        let miss = input.dispatch(
            &InputEvent::PointerDown {
                point: Point::new(12.0, 12.0),
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &hits,
        );
        assert_eq!(miss, InputEffect::Press(WidgetId(2)));
        let away = input.dispatch(
            &InputEvent::PointerUp {
                point: Point::new(50.0, 50.0),
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &hits,
        );
        assert_eq!(away, InputEffect::None);
    }

    #[test]
    fn click_outside_clears_focus_and_scroll_routes_to_topmost_scrollable() {
        let hits = map();
        let mut input = UiInput::new();
        input.dispatch(
            &InputEvent::PointerDown {
                point: Point::new(12.0, 12.0),
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &hits,
        );
        assert_eq!(input.focused, Some(WidgetId(2)));
        input.dispatch(
            &InputEvent::PointerDown {
                point: Point::new(200.0, 200.0),
                button: PointerButton::Left,
                source: InputSource::Pointer,
            },
            &hits,
        );
        assert_eq!(input.focused, None);
        let scroll = input.dispatch(
            &InputEvent::Scroll {
                point: Point::new(12.0, 12.0),
                dx: 0.0,
                dy: 3.0,
                source: ScrollSource::Wheel,
                stop: false,
                timestamp_ms: 0,
            },
            &hits,
        );
        assert_eq!(
            scroll,
            InputEffect::Scroll {
                target: WidgetId(1),
                dx: 0.0,
                dy: 3.0,
                source: ScrollSource::Wheel,
                stop: false,
                timestamp_ms: 0,
            }
        );
    }

    #[test]
    fn keysyms_map_to_shared_keys() {
        assert_eq!(Key::from_keysym(0xff0d), Some(Key::Enter));
        assert_eq!(Key::from_keysym(0xff1b), Some(Key::Escape));
        assert_eq!(Key::from_keysym(0xff51), Some(Key::Left));
        assert_eq!(Key::from_keysym(0xfe20), Some(Key::Tab));
        assert_eq!(Key::from_keysym(0xffbe), Some(Key::Function(1)));
        assert_eq!(Key::from_keysym(u32::from('a')), Some(Key::Character('a')));
        assert_eq!(Key::from_keysym(0x00e9), Some(Key::Character('é')));
        assert_eq!(Key::from_keysym(0x0100_0101), Some(Key::Character('ā')));
        assert_eq!(Key::from_keysym(0), None);
    }

    #[test]
    fn modifier_and_noncharacter_keysyms_do_not_become_text() {
        for keysym in [
            0xffe1,
            0xffe3,
            0xffe5,
            0xffe7,
            0xffe9,
            0xffeb,
            0xffed,
            0xffee,
            0xfe03,
            0xfe50,
            0xff7e,
            0x0100_0000,
            0x7f,
            0x9f,
        ] {
            assert_eq!(Key::from_keysym(keysym), None, "keysym {keysym:#x}");
        }
        assert_eq!(Key::from_keysym(0x00a0), Some(Key::Character('\u{a0}')));
    }

    #[test]
    fn key_events_report_current_focus() {
        let hits = map();
        let mut input = UiInput::new();
        input.focused = Some(WidgetId(2));
        let effect = input.dispatch(
            &InputEvent::Key {
                key: Key::Character('a'),
                modifiers: Modifiers::default(),
                pressed: true,
            },
            &hits,
        );
        assert_eq!(
            effect,
            InputEffect::Key {
                target: Some(WidgetId(2)),
                key: Key::Character('a'),
                modifiers: Modifiers::default(),
                pressed: true,
            }
        );
    }
}
