//! Multi-line editable text buffer with selection and line navigation.

use crate::input::{Key, Modifiers};
use crate::text_edit_menu::TextClipboard;
use crate::text_input::{delete_word_forward_boundary, next_word_boundary, prev_word_boundary};

/// Character-indexed text state shared by editors and multi-line fields.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextBuffer {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    pub masked: bool,
}

impl TextBuffer {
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
        }
    }

    pub fn masked(mut self, masked: bool) -> Self {
        self.masked = masked;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn set_cursor(&mut self, index: usize) {
        self.cursor = index.min(self.char_count());
        self.anchor = None;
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

    /// Select a character range with the cursor at the end.
    pub fn select_range(&mut self, start: usize, end: usize) {
        let count = self.char_count();
        let start = start.min(count);
        let end = end.min(count);
        self.anchor = Some(start);
        self.cursor = end.max(start);
    }

    /// Set both selection endpoints directly, clamping each to the text.
    pub fn set_selection(&mut self, anchor: usize, cursor: usize) {
        let count = self.char_count();
        self.anchor = Some(anchor.min(count));
        self.cursor = cursor.min(count);
    }

    /// Move the cursor to a character index, optionally extending selection.
    pub fn move_cursor_to(&mut self, index: usize, extend: bool) -> bool {
        let target = index.min(self.char_count());
        let before = (self.cursor, self.anchor);
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = target;
        (self.cursor, self.anchor) != before
    }

    /// Selected text in character order.
    pub fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection()?;
        let text: String = self.text.chars().skip(start).take(end - start).collect();
        (!text.is_empty()).then_some(text)
    }

    /// Cut the selection, returning the removed text.
    pub fn cut_selection(&mut self) -> Option<String> {
        let text = self.selected_text()?;
        self.delete_selection();
        Some(text)
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Replace the buffer contents and place the cursor at the end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.char_count();
        self.anchor = None;
    }

    fn byte_index(&self, char_index: usize) -> usize {
        self.text
            .char_indices()
            .nth(char_index)
            .map(|(index, _)| index)
            .unwrap_or(self.text.len())
    }

    pub fn insert_char(&mut self, ch: char) {
        self.insert_str(ch.encode_utf8(&mut [0u8; 4]));
    }

    /// Insert text at the cursor, replacing any selection.
    pub fn insert_str(&mut self, text: &str) {
        if self.selection().is_some() {
            self.delete_selection();
        }
        let index = self.byte_index(self.cursor);
        self.text.insert_str(index, text);
        self.cursor += text.chars().count();
        self.anchor = None;
    }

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

    /// Replace `start..end` with `replacement` and return the removed text.
    pub fn splice(&mut self, start: usize, end: usize, replacement: &str) -> Option<String> {
        let count = self.char_count();
        if start > end || end > count {
            return None;
        }
        let start_byte = self.byte_index(start);
        let end_byte = self.byte_index(end);
        let removed = self.text[start_byte..end_byte].to_string();
        self.text.replace_range(start_byte..end_byte, replacement);
        self.cursor = start + replacement.chars().count();
        self.anchor = None;
        Some(removed)
    }

    pub fn move_left(&mut self, extend: bool) -> bool {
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

    pub fn move_right(&mut self, extend: bool) -> bool {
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

    fn set_anchor(&mut self, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
    }

    pub fn line_col(&self, char_index: usize) -> (usize, usize) {
        let index = char_index.min(self.char_count());
        let mut line = 0;
        let mut column = 0;
        for (pos, ch) in self.text.chars().enumerate() {
            if pos >= index {
                break;
            }
            if ch == '\n' {
                line += 1;
                column = 0;
            } else {
                column += 1;
            }
        }
        (line, column)
    }

    pub fn line_count(&self) -> usize {
        self.text.chars().filter(|ch| *ch == '\n').count() + 1
    }

    pub fn line_start(&self, char_index: usize) -> usize {
        let index = char_index.min(self.char_count());
        let mut start = 0;
        for (pos, ch) in self.text.chars().enumerate() {
            if pos >= index {
                break;
            }
            if ch == '\n' {
                start = pos + 1;
            }
        }
        start
    }

    pub fn line_end(&self, char_index: usize) -> usize {
        let index = char_index.min(self.char_count());
        for (pos, ch) in self.text.chars().enumerate().skip(index) {
            if ch == '\n' {
                return pos;
            }
        }
        self.char_count()
    }

    pub fn move_line_up(&mut self, extend: bool) -> bool {
        let (line, column) = self.line_col(self.cursor);
        if line == 0 {
            return false;
        }
        let start = self.line_start(self.cursor);
        let previous_start = self.line_start(start.saturating_sub(1));
        let previous_end = start.saturating_sub(1);
        let previous_len = previous_end - previous_start;
        self.set_anchor(extend);
        self.cursor = previous_start + column.min(previous_len);
        true
    }

    pub fn move_line_down(&mut self, extend: bool) -> bool {
        let (line, column) = self.line_col(self.cursor);
        if line + 1 >= self.line_count() {
            let target = self.line_end(self.cursor);
            if target == self.cursor {
                return false;
            }
            self.set_anchor(extend);
            self.cursor = target;
            return true;
        }
        let end = self.line_end(self.cursor);
        let next_start = end + 1;
        let next_end = self.line_end(next_start);
        self.set_anchor(extend);
        self.cursor = next_start + column.min(next_end - next_start);
        true
    }

    pub fn move_home(&mut self, extend: bool) -> bool {
        let target = self.line_start(self.cursor);
        let changed = target != self.cursor;
        self.set_anchor(extend);
        self.cursor = target;
        changed
    }

    pub fn move_end(&mut self, extend: bool) -> bool {
        let target = self.line_end(self.cursor);
        let changed = target != self.cursor;
        self.set_anchor(extend);
        self.cursor = target;
        changed
    }

    /// Apply one editing key with clipboard shortcuts.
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
                        self.insert_str(&text);
                        return true;
                    }
                    return false;
                }
                _ => {}
            }
        }
        self.handle_key(key, modifiers)
    }

    /// Apply one editing key. Returns true when text, cursor or selection
    /// changed.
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
            Key::Character(_) => false,
            Key::Enter => {
                self.insert_char('\n');
                true
            }
            Key::Backspace => self.backspace(),
            Key::Delete => self.delete(),
            Key::Left => self.move_left(extend),
            Key::Right => self.move_right(extend),
            Key::Up => self.move_line_up(extend),
            Key::Down => self.move_line_down(extend),
            Key::Home => self.move_home(extend),
            Key::End => self.move_end(extend),
            Key::Escape | Key::Tab | Key::PageUp | Key::PageDown | Key::Function(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_insert_delete_and_selection_work() {
        let mut buffer = TextBuffer::with_text("héllo");
        assert_eq!(buffer.char_count(), 5);
        buffer.set_cursor(1);
        buffer.insert_char('x');
        assert_eq!(buffer.text(), "hxéllo");
        assert!(buffer.backspace());
        assert_eq!(buffer.text(), "héllo");
        buffer.select_all();
        assert_eq!(buffer.selection(), Some((0, 5)));
        assert!(buffer.delete_selection());
        assert_eq!(buffer.text(), "");
        assert_eq!(buffer.cursor(), 0);
        assert!(!buffer.delete_selection());
    }

    #[test]
    fn line_navigation_and_splice_preserve_indices() {
        let mut buffer = TextBuffer::with_text("alpha\nbeta\ngamma");
        assert_eq!(buffer.line_count(), 3);
        assert_eq!(buffer.line_col(8), (1, 2));
        buffer.set_cursor(8);
        assert!(buffer.move_line_down(false));
        assert_eq!(buffer.cursor(), 13);
        assert!(buffer.move_home(false));
        assert_eq!(buffer.cursor(), 11);
        assert!(buffer.move_line_up(false));
        assert_eq!(buffer.cursor(), 6);
        let removed = buffer.splice(0, 5, "A").unwrap();
        assert_eq!(removed, "alpha");
        assert_eq!(buffer.text(), "A\nbeta\ngamma");
    }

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
    fn word_delete_move_and_clipboard_shortcuts() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let mut buffer = TextBuffer::with_text("alpha beta gamma");
        assert!(buffer.handle_key(&Key::Backspace, &ctrl));
        assert_eq!(buffer.text(), "alpha beta ");
        buffer.set_text("alpha beta gamma");
        buffer.set_cursor(0);
        assert!(buffer.handle_key(&Key::Right, &ctrl));
        assert_eq!(buffer.cursor(), 6);
        assert!(buffer.handle_key(&Key::Delete, &ctrl));
        assert_eq!(buffer.text(), "alpha gamma");
        let mut clipboard = MemoryClipboard("clip".into());
        let mut masked = TextBuffer::with_text("hidden").masked(true);
        masked.select_all();
        assert!(!masked.handle_key_with_clipboard(&Key::Character('c'), &ctrl, &mut clipboard));
        assert_eq!(clipboard.0, "clip");
        assert!(masked.handle_key_with_clipboard(&Key::Character('v'), &ctrl, &mut clipboard));
        assert_eq!(masked.text(), "clip");
        buffer.select_all();
        assert!(!buffer.handle_key_with_clipboard(&Key::Character('c'), &ctrl, &mut clipboard));
        assert_eq!(clipboard.0, "alpha gamma");
        assert!(buffer.handle_key_with_clipboard(&Key::Character('x'), &ctrl, &mut clipboard));
        assert_eq!(buffer.text(), "");
        assert!(buffer.handle_key_with_clipboard(&Key::Character('v'), &ctrl, &mut clipboard));
        assert_eq!(buffer.text(), "alpha gamma");
    }

    #[test]
    fn absolute_cursor_moves_select_ranges_and_extend_selection() {
        let mut buffer = TextBuffer::with_text("alpha beta");
        buffer.select_range(6, 10);
        assert_eq!(buffer.cursor(), 10);
        assert_eq!(buffer.selection(), Some((6, 10)));
        assert!(buffer.move_cursor_to(9, true));
        assert_eq!(buffer.selection(), Some((6, 9)));
        assert!(buffer.move_cursor_to(2, false));
        assert_eq!(buffer.cursor(), 2);
        assert_eq!(buffer.selection(), None);
        assert!(!buffer.move_cursor_to(2, false));
    }

    #[test]
    fn down_at_last_line_moves_to_line_end_and_extends_selection() {
        let mut buffer = TextBuffer::with_text("alpha\nbeta");
        buffer.set_cursor(7);
        assert!(buffer.handle_key(&Key::Down, &Modifiers::default()));
        assert_eq!(buffer.cursor(), 10);
        assert!(!buffer.handle_key(&Key::Down, &Modifiers::default()));
        assert_eq!(buffer.cursor(), 10);

        buffer.set_cursor(7);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert!(buffer.handle_key(&Key::Down, &shift));
        assert_eq!(buffer.cursor(), 10);
        assert_eq!(buffer.selection(), Some((7, 10)));
        buffer.set_cursor(0);
        assert!(!buffer.handle_key(&Key::Up, &Modifiers::default()));
        assert_eq!(buffer.cursor(), 0);
        buffer.set_cursor(7);
        assert!(buffer.handle_key(&Key::Home, &Modifiers::default()));
        assert_eq!(buffer.cursor(), 6);
        assert!(buffer.handle_key(&Key::End, &Modifiers::default()));
        assert_eq!(buffer.cursor(), 10);
    }

    #[test]
    fn shift_selection_and_ctrl_a_are_handled() {
        let mut buffer = TextBuffer::with_text("abc");
        buffer.set_cursor(0);
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert!(buffer.handle_key(&Key::Right, &shift));
        assert!(buffer.handle_key(&Key::Right, &shift));
        assert_eq!(buffer.selection(), Some((0, 2)));
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert!(buffer.handle_key(&Key::Character('a'), &ctrl));
        assert_eq!(buffer.selection(), Some((0, 3)));
        assert!(!buffer.handle_key(&Key::Character('a'), &ctrl));
        assert!(!buffer.handle_key(&Key::Character('x'), &ctrl));
    }
}
