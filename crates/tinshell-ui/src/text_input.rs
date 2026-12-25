//! Single-line text editing state and drawing.

use tinshell_draw::{Canvas, CornerRadii, Rect, TextStyleWeight};

use crate::input::{Key, Modifiers};
use crate::style::UiStyle;
use crate::text::{TextAlign, draw_text, measure_text, style_text};
use crate::text_edit_menu::TextClipboard;

/// Character index at the start of the word before `cursor`, skipping any
/// whitespace between the cursor and that word.
pub fn prev_word_boundary(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut index = cursor.min(chars.len());
    while index > 0 && chars[index - 1].is_whitespace() {
        index -= 1;
    }
    while index > 0 && !chars[index - 1].is_whitespace() {
        index -= 1;
    }
    index
}

/// Character index at the start of the word after `cursor`, skipping the
/// word under the cursor and following whitespace.
pub fn next_word_boundary(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut index = cursor.min(len);
    while index < len && !chars[index].is_whitespace() {
        index += 1;
    }
    while index < len && chars[index].is_whitespace() {
        index += 1;
    }
    index
}

/// Character range of the word or whitespace run under `cursor`.
pub fn word_range_at(text: &str, cursor: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let mut index = cursor.min(chars.len());
    if index == chars.len()
        || (index > 0 && chars[index].is_whitespace() && !chars[index - 1].is_whitespace())
    {
        index -= 1;
    }
    let whitespace = chars[index].is_whitespace();
    let mut start = index;
    while start > 0 && chars[start - 1].is_whitespace() == whitespace {
        start -= 1;
    }
    let mut end = index + 1;
    while end < chars.len() && chars[end].is_whitespace() == whitespace {
        end += 1;
    }
    Some((start, end))
}

/// Character index after the word removed by Ctrl+Delete at `cursor`.
pub fn delete_word_forward_boundary(text: &str, cursor: usize) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut index = cursor.min(len);
    if index >= len {
        return index;
    }
    if chars[index].is_whitespace() {
        while index < len && chars[index].is_whitespace() {
            index += 1;
        }
        while index < len && !chars[index].is_whitespace() {
            index += 1;
        }
        return index;
    }
    let at_word_start = index == 0 || chars[index - 1].is_whitespace();
    while index < len && !chars[index].is_whitespace() {
        index += 1;
    }
    if at_word_start {
        while index < len && chars[index].is_whitespace() {
            index += 1;
        }
    }
    index
}

/// Horizontal scroll offset for a single-line field that keeps the caret
/// visible while pinning long text to its tail.
pub fn entry_scroll_offset(total_width: f64, viewport_width: f64, cursor_x: f64) -> f64 {
    if viewport_width <= 0.0 || total_width <= viewport_width {
        return 0.0;
    }
    (cursor_x - viewport_width).clamp(0.0, total_width - viewport_width)
}

/// Single-line editable text field.
#[derive(Debug, Clone, PartialEq)]
pub struct TextInput {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    pub masked: bool,
    pub mask_char: char,
    pub placeholder: String,
}

impl Default for TextInput {
    fn default() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            anchor: None,
            masked: false,
            mask_char: '\u{2022}',
            placeholder: String::new(),
        }
    }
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
            anchor: None,
            masked: false,
            mask_char: '\u{2022}',
            placeholder: String::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Ordered selection endpoints in character indices.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else if anchor < self.cursor {
            Some((anchor, self.cursor))
        } else {
            Some((self.cursor, anchor))
        }
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.char_count();
    }

    /// Selected text in character order.
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        let text: String = self.text.chars().skip(start).take(end - start).collect();
        (!text.is_empty()).then_some(text)
    }

    /// Insert existing text at the cursor, replacing any selection.
    pub fn insert_text(&mut self, text: &str) {
        if self.selection().is_some() {
            self.delete_selection();
        }
        let index = self.byte_index(self.cursor);
        self.text.insert_str(index, text);
        self.cursor += text.chars().count();
        self.anchor = None;
    }

    /// Cut the selection, returning the removed text.
    pub fn cut_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        self.delete_selection();
        Some(text)
    }

    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = cursor.min(self.char_count());
        self.anchor = None;
    }

    pub fn set_selection(&mut self, anchor: usize, cursor: usize) {
        let count = self.char_count();
        self.anchor = Some(anchor.min(count));
        self.cursor = cursor.min(count);
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection() else {
            return false;
        };
        let start_byte = self.byte_index(start);
        let end_byte = self.byte_index(end);
        self.text.replace_range(start_byte..end_byte, "");
        self.cursor = start;
        self.anchor = None;
        true
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.chars().count();
        self.anchor = None;
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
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

    /// Insert one character at the cursor, replacing any selection.
    pub fn insert_char(&mut self, ch: char) {
        if self.selection().is_some() {
            self.delete_selection();
        }
        let index = self.byte_index(self.cursor);
        self.text.insert(index, ch);
        self.cursor += 1;
        self.anchor = None;
    }

    /// Remove the character before the cursor.
    pub fn backspace(&mut self) -> bool {
        if self.selection().is_some() {
            return self.delete_selection();
        }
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
        if self.selection().is_some() {
            return self.delete_selection();
        }
        if self.cursor >= self.char_count() {
            return false;
        }
        let index = self.byte_index(self.cursor);
        self.text.remove(index);
        true
    }

    /// Remove the word before the cursor, or the selection.
    pub fn delete_word_backward(&mut self) -> bool {
        if self.selection().is_some() {
            return self.delete_selection();
        }
        let target = prev_word_boundary(&self.text, self.cursor);
        if target == self.cursor {
            return false;
        }
        let start = self.byte_index(target);
        let end = self.byte_index(self.cursor);
        self.text.replace_range(start..end, "");
        self.cursor = target;
        self.anchor = None;
        true
    }

    /// Remove the word after the cursor, or the selection.
    pub fn delete_word_forward(&mut self) -> bool {
        if self.selection().is_some() {
            return self.delete_selection();
        }
        let target = delete_word_forward_boundary(&self.text, self.cursor);
        if target == self.cursor {
            return false;
        }
        let start = self.byte_index(self.cursor);
        let end = self.byte_index(target);
        self.text.replace_range(start..end, "");
        self.anchor = None;
        true
    }

    pub fn move_word_left(&mut self, extend: bool) -> bool {
        if let Some((start, _)) = self.selection()
            && !extend
        {
            self.cursor = start;
            self.anchor = None;
            return true;
        }
        let target = prev_word_boundary(&self.text, self.cursor);
        if target == self.cursor {
            return false;
        }
        self.set_anchor(extend);
        self.cursor = target;
        true
    }

    pub fn move_word_right(&mut self, extend: bool) -> bool {
        if let Some((_, end)) = self.selection()
            && !extend
        {
            self.cursor = end;
            self.anchor = None;
            return true;
        }
        let target = next_word_boundary(&self.text, self.cursor);
        if target == self.cursor {
            return false;
        }
        self.set_anchor(extend);
        self.cursor = target;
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

    fn set_anchor(&mut self, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
    }

    fn extend_left(&mut self, extend: bool) -> bool {
        if let Some((start, _)) = self.selection()
            && !extend
        {
            self.cursor = start;
            self.anchor = None;
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        self.set_anchor(extend);
        self.cursor -= 1;
        true
    }

    fn extend_right(&mut self, extend: bool) -> bool {
        if let Some((_, end)) = self.selection()
            && !extend
        {
            self.cursor = end;
            self.anchor = None;
            return true;
        }
        if self.cursor >= self.char_count() {
            return false;
        }
        self.set_anchor(extend);
        self.cursor += 1;
        true
    }

    /// Apply one editing key with clipboard shortcuts. Masked fields refuse
    /// copy and cut while still accepting paste.
    pub fn handle_key_with_clipboard(
        &mut self,
        key: &Key,
        modifiers: &Modifiers,
        clipboard: &mut dyn TextClipboard,
    ) -> bool {
        if modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && let Key::Character(ch) = key
        {
            match ch.to_ascii_lowercase() {
                'c' => {
                    if !self.masked
                        && let Some(text) = self.selected_text()
                    {
                        clipboard.write_text(&text);
                    }
                    return false;
                }
                'x' => {
                    if !self.masked
                        && let Some(text) = self.selected_text()
                    {
                        clipboard.write_text(&text);
                        return self.delete_selection();
                    }
                    return false;
                }
                'v' => {
                    if let Some(text) = clipboard.read_text()
                        && !text.is_empty()
                    {
                        self.insert_text(&text);
                        return true;
                    }
                    return false;
                }
                _ => {}
            }
        }
        self.handle_key(key, modifiers)
    }

    /// Apply one editing key. Returns true when the text or cursor changed.
    pub fn handle_key(&mut self, key: &Key, modifiers: &Modifiers) -> bool {
        if modifiers.alt || modifiers.super_key {
            return false;
        }
        if modifiers.ctrl {
            return match key {
                Key::Character('a') | Key::Character('A') => {
                    let before = (self.cursor, self.anchor);
                    self.select_all();
                    before != (self.cursor, self.anchor)
                }
                Key::Backspace => self.delete_word_backward(),
                Key::Delete => self.delete_word_forward(),
                Key::Left => self.move_word_left(modifiers.shift),
                Key::Right => self.move_word_right(modifiers.shift),
                _ => false,
            };
        }
        let extend = modifiers.shift;
        match key {
            Key::Character(ch) if !ch.is_control() => {
                self.insert_char(*ch);
                true
            }
            Key::Backspace => self.backspace(),
            Key::Delete => self.delete(),
            Key::Left => self.extend_left(extend),
            Key::Right => self.extend_right(extend),
            Key::Home => {
                let changed = self.cursor != 0;
                self.set_anchor(extend);
                self.cursor = 0;
                changed
            }
            Key::End => {
                let end = self.char_count();
                let changed = self.cursor != end;
                self.set_anchor(extend);
                self.cursor = end;
                changed
            }
            _ => false,
        }
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn mask_char(mut self, mask_char: char) -> Self {
        self.mask_char = mask_char;
        self
    }

    /// Text as painted: masked fields show one mask character per character.
    pub fn visible_text(&self) -> String {
        if self.masked {
            self.mask_char.to_string().repeat(self.char_count())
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

    struct MemoryClipboard(String);

    impl TextClipboard for MemoryClipboard {
        fn read_text(&mut self) -> Option<String> {
            (!self.0.is_empty()).then(|| self.0.clone())
        }

        fn write_text(&mut self, text: &str) {
            self.0 = text.to_string();
        }
    }

    #[test]
    fn word_editing_and_selection_follow_gtk_conventions() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        let mut input = TextInput::with_text("hello world  ");
        assert!(input.handle_key(&Key::Backspace, &ctrl));
        assert_eq!(input.text(), "hello ");
        assert!(input.handle_key(&Key::Backspace, &ctrl));
        assert_eq!(input.text(), "");
        input.set_text("one two three");
        input.set_cursor(6);
        assert!(input.handle_key(&Key::Delete, &ctrl));
        assert_eq!(input.text(), "one tw three");
        input.set_text("one two three");
        input.set_cursor(0);
        assert!(input.handle_key(&Key::Right, &ctrl));
        assert_eq!(input.cursor(), 4);
        assert!(input.handle_key(&Key::Right, &ctrl_shift));
        assert_eq!(input.selection(), Some((4, 8)));
        assert!(input.handle_key(&Key::Left, &ctrl));
        assert_eq!(input.cursor(), 4);
        assert_eq!(input.selection(), None);
        assert!(input.handle_key(&Key::Left, &ctrl_shift));
        assert_eq!(input.selection(), Some((0, 4)));
    }

    #[test]
    fn clipboard_shortcuts_respect_masking_and_insert_pasted_text() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let mut clipboard = MemoryClipboard("paste".into());
        let mut input = TextInput::with_text("secret ");
        input.set_selection(0, 7);
        assert!(!input.handle_key_with_clipboard(&Key::Character('c'), &ctrl, &mut clipboard));
        assert_eq!(clipboard.0, "secret ");
        assert!(input.handle_key_with_clipboard(&Key::Character('x'), &ctrl, &mut clipboard));
        assert_eq!(clipboard.0, "secret ");
        assert_eq!(input.text(), "");
        assert!(input.handle_key_with_clipboard(&Key::Character('v'), &ctrl, &mut clipboard));
        assert_eq!(input.text(), "secret ");
        let mut masked = TextInput::with_text("pw").masked(true);
        masked.select_all();
        assert!(!masked.handle_key_with_clipboard(&Key::Character('c'), &ctrl, &mut clipboard));
        assert!(!masked.handle_key_with_clipboard(&Key::Character('x'), &ctrl, &mut clipboard));
        assert_eq!(masked.text(), "pw");
        assert_eq!(clipboard.0, "secret ");
        masked.select_all();
        assert!(masked.handle_key_with_clipboard(&Key::Character('v'), &ctrl, &mut clipboard));
        assert_eq!(masked.text(), "secret ");
    }

    #[test]
    fn word_range_at_covers_the_word_under_a_clicked_boundary() {
        assert_eq!(word_range_at("alpha beta gamma", 7), Some((6, 10)));
        assert_eq!(word_range_at("alpha beta gamma", 10), Some((6, 10)));
        assert_eq!(word_range_at("alpha beta gamma", 14), Some((11, 16)));
        assert_eq!(word_range_at("alpha beta gamma", 16), Some((11, 16)));
        assert_eq!(word_range_at("alpha\nbeta", 5), Some((0, 5)));
        assert_eq!(word_range_at("", 0), None);
    }

    #[test]
    fn entry_scroll_offset_follows_cursor_and_pins_tail() {
        assert_eq!(entry_scroll_offset(100.0, 200.0, 100.0), 0.0);
        assert_eq!(entry_scroll_offset(500.0, 200.0, 0.0), 0.0);
        assert_eq!(entry_scroll_offset(500.0, 200.0, 50.0), 0.0);
        assert_eq!(entry_scroll_offset(500.0, 200.0, 320.0), 120.0);
        assert_eq!(entry_scroll_offset(500.0, 200.0, 500.0), 300.0);
        assert_eq!(entry_scroll_offset(500.0, 0.0, 500.0), 0.0);
    }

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
