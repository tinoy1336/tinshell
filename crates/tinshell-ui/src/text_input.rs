//! Single-line text editing state and drawing.

use tinshell_draw::{Canvas, CornerRadii, Rect, TextStyleWeight};

use crate::input::{Key, Modifiers};
use crate::style::UiStyle;
use crate::text::{TextAlign, draw_text, measure_text, style_text};

/// Single-line editable text field.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextInput {
    text: String,
    cursor: usize,
    pub masked: bool,
    pub placeholder: String,
}

impl TextInput {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        Self {
            text,
            cursor,
            masked: false,
            placeholder: String::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.chars().count();
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    fn byte_index(&self, char_index: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_index)
            .map(|(index, _)| index)
            .unwrap_or(self.text.len())
    }

    /// Insert one character at the cursor.
    pub fn insert_char(&mut self, ch: char) {
        let index = self.byte_index(self.cursor);
        self.text.insert(index, ch);
        self.cursor += 1;
    }

    /// Remove the character before the cursor.
    pub fn backspace(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        let index = self.byte_index(self.cursor);
        self.text.remove(index);
        true
    }

    /// Remove the character after the cursor.
    pub fn delete(&mut self) -> bool {
        if self.cursor >= self.char_count() {
            return false;
        }
        let index = self.byte_index(self.cursor);
        self.text.remove(index);
        true
    }

    pub fn move_left(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        true
    }

    pub fn move_right(&mut self) -> bool {
        if self.cursor >= self.char_count() {
            return false;
        }
        self.cursor += 1;
        true
    }

    pub fn move_home(&mut self) -> bool {
        let changed = self.cursor != 0;
        self.cursor = 0;
        changed
    }

    pub fn move_end(&mut self) -> bool {
        let end = self.char_count();
        let changed = self.cursor != end;
        self.cursor = end;
        changed
    }

    /// Apply one editing key. Returns true when the text or cursor changed.
    pub fn handle_key(&mut self, key: &Key, modifiers: &Modifiers) -> bool {
        if modifiers.ctrl || modifiers.alt || modifiers.super_key {
            return false;
        }
        match key {
            Key::Character(ch) if !ch.is_control() => {
                self.insert_char(*ch);
                true
            }
            Key::Backspace => self.backspace(),
            Key::Delete => self.delete(),
            Key::Left => self.move_left(),
            Key::Right => self.move_right(),
            Key::Home => self.move_home(),
            Key::End => self.move_end(),
            _ => false,
        }
    }

    /// Text as painted: masked fields show one dot per character.
    pub fn visible_text(&self) -> String {
        if self.masked {
            "\u{2022}".repeat(self.char_count())
        } else {
            self.text.clone()
        }
    }

    /// Paint the field, its text or placeholder, and the cursor when focused.
    pub fn draw(&self, canvas: &Canvas, rect: Rect, style: &UiStyle, focused: bool) {
        canvas.fill_rounded_rect(rect, CornerRadii::uniform(style.row_radius), style.surface);
        canvas.stroke_rounded_rect(
            rect,
            CornerRadii::uniform(style.row_radius),
            if focused {
                style.accent
            } else {
                style.hairline
            },
            if focused { style.focus_ring } else { 1.0 },
        );
        let pad_x = style.row_padding.1;
        let inner = Rect::new(
            rect.x + pad_x,
            rect.y,
            (rect.width - pad_x * 2.0).max(0.0),
            rect.height,
        );
        let text_style = style_text(style, style.body_size, style.ink, TextStyleWeight::Normal);
        if self.text.is_empty() {
            if !self.placeholder.is_empty() {
                let hint = style_text(
                    style,
                    style.body_size,
                    style.ink_faint,
                    TextStyleWeight::Normal,
                );
                draw_text(canvas, inner, &self.placeholder, &hint, TextAlign::Left);
            }
        } else {
            draw_text(
                canvas,
                inner,
                &self.visible_text(),
                &text_style,
                TextAlign::Left,
            );
        }
        if focused {
            let prefix: String = self.visible_text().chars().take(self.cursor).collect();
            let width = measure_text(canvas, &prefix, &text_style).logical_width;
            let cursor_height = style.body_size + 4.0;
            let y = rect.y + (rect.height - cursor_height) / 2.0;
            canvas.fill_rect(
                Rect::new(inner.x + width + 1.0, y, 1.5, cursor_height),
                style.accent,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_handles_unicode_cursor_and_delete() {
        let mut input = TextInput::new();
        for ch in "héllo".chars() {
            input.insert_char(ch);
        }
        assert_eq!(input.text(), "héllo");
        assert_eq!(input.char_count(), 5);
        assert!(input.backspace());
        assert_eq!(input.text(), "héll");
        input.move_home();
        assert!(input.delete());
        assert_eq!(input.text(), "éll");
        input.move_end();
        assert!(!input.move_right());
        assert!(input.handle_key(&Key::Character('!'), &Modifiers::default()));
        assert_eq!(input.text(), "éll!");
    }

    #[test]
    fn masked_field_hides_text_and_control_modifiers_are_ignored() {
        let mut input = TextInput::with_text("secret");
        input.masked = true;
        assert_eq!(input.visible_text().chars().count(), 6);
        assert!(!input.visible_text().contains('s'));
        assert!(!input.handle_key(
            &Key::Character('x'),
            &Modifiers {
                ctrl: true,
                ..Modifiers::default()
            }
        ));
        assert_eq!(input.text(), "secret");
    }
}
