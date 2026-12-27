//! Single-line text editing state and drawing.

use std::cell::Cell;

use crate::hit::CursorRole;
use crate::pango;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};

use crate::input::{Key, Modifiers};
use crate::style::UiStyle;
use crate::text::{TextAlign, draw_text, style_text};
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

/// Logical x coordinate of a character boundary in one laid-out line of text.
pub fn layout_caret_x(layout: &pango::Layout, text: &str, char_index: usize) -> f64 {
    let count = text.chars().count();
    if char_index == 0 {
        return 0.0;
    }
    let (_, logical) = layout.extents();
    let scale = f64::from(pango::SCALE);
    if char_index >= count {
        return f64::from(logical.width()) / scale;
    }
    let byte = text
        .char_indices()
        .nth(char_index)
        .map(|(offset, _)| offset)
        .unwrap_or(text.len());
    let pos = layout.index_to_pos(byte as i32);
    f64::from(pos.x()) / scale
}

/// Character boundary nearest a logical x in one laid-out line of text.
/// Positions outside the line clamp to the start or end, and positions on a
/// cluster boundary or in a gap follow Pango's trailing-edge rule.
pub fn layout_index_at_x(layout: &pango::Layout, text: &str, x: f64) -> usize {
    let count = text.chars().count();
    if count == 0 || x <= 0.0 {
        return 0;
    }
    let scale = f64::from(pango::SCALE);
    let (_, logical) = layout.extents();
    let width = f64::from(logical.width()) / scale;
    if x >= width {
        return count;
    }
    let y = logical.y() + logical.height() / 2;
    let (_inside, byte, trailing) = layout.xy_to_index((x * scale).round() as i32, y);
    let mut byte = (byte.max(0) as usize).min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    let mut index = text[..byte].chars().count();
    if trailing != 0 && index < count {
        index += 1;
    }
    index.min(count)
}

/// Shared caret width for single-line editable text fields.
pub const ENTRY_CARET_WIDTH: f64 = 1.5;

/// Shared pulsing caret state for single-line editable text fields, using the
/// same GTK blink timeline as Notes and Launcher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TextCaretPulse {
    origin_ms: Option<u64>,
}

impl TextCaretPulse {
    /// Restart the caret pulse from `now_ms` after focus or edit input.
    pub fn touch(&mut self, now_ms: u64) {
        self.origin_ms = Some(now_ms);
    }

    pub fn clear(&mut self) {
        self.origin_ms = None;
    }

    pub fn origin_ms(&self) -> Option<u64> {
        self.origin_ms
    }

    /// Caret alpha at `now_ms`; one while no pulse origin was recorded.
    pub fn opacity(&self, now_ms: u64) -> f64 {
        self.origin_ms
            .map(|origin| tinshell_draw::caret::blink_alpha(now_ms, origin))
            .unwrap_or(1.0)
    }

    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.origin_ms
            .and_then(|origin| tinshell_draw::caret::next_deadline(now_ms, origin))
    }

    /// True while the caret timeline can still schedule another frame.
    pub fn is_animating(&self, now_ms: u64) -> bool {
        self.next_deadline_ms(now_ms).is_some()
    }
}

#[cfg(test)]
mod caret_pulse_tests {
    use super::*;

    #[test]
    fn caret_pulse_timeline_matches_notes_blink_and_rearms_across_cycles() {
        let mut pulse = TextCaretPulse::default();
        assert_eq!(pulse.opacity(0), 1.0);
        assert_eq!(pulse.next_deadline_ms(0), None);
        pulse.touch(0);
        for (now, expected) in [
            (0, 1.0),
            (899, 1.0),
            (1050, 0.5),
            (1200, 0.0),
            (1650, 0.5),
            (1800, 1.0),
        ] {
            assert_eq!(
                pulse.opacity(now),
                tinshell_draw::caret::blink_alpha(now, 0)
            );
            assert!((pulse.opacity(now) - expected).abs() < 1e-6, "at {now}");
        }
        let mut deadline = pulse.next_deadline_ms(0).unwrap();
        let mut samples = Vec::new();
        for _ in 0..1000 {
            assert!(deadline <= 10_000);
            samples.push(deadline);
            let Some(next) = pulse.next_deadline_ms(deadline) else {
                break;
            };
            deadline = next;
        }
        assert!(*samples.last().unwrap() <= 10_000);
        assert!(samples.windows(2).all(|pair| pair[1] > pair[0]));
        assert!(samples.contains(&900));
        assert!(samples.contains(&2100));
        assert!(pulse.is_animating(5_000));
        assert_eq!(pulse.next_deadline_ms(10_000), None);
        pulse.touch(4_000);
        assert_eq!(pulse.opacity(4_000), 1.0);
        assert_eq!(pulse.next_deadline_ms(4_000), Some(4_900));
        pulse.clear();
        assert_eq!(pulse.opacity(4_000), 1.0);
        assert_eq!(pulse.next_deadline_ms(4_000), None);
    }
}

/// Shared pointer cursor role for editable text inputs.
pub const fn text_input_cursor() -> CursorRole {
    CursorRole::Text
}

/// Shared cursor role for an editable text input rectangle.
pub fn text_input_cursor_at(rect: Rect, x: f64, y: f64) -> CursorRole {
    if x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom() {
        text_input_cursor()
    } else {
        CursorRole::Default
    }
}

/// Painted text geometry and styling for one single-line field overlay.
#[derive(Debug, Clone, Copy)]
pub struct TextCaretSpec<'a> {
    /// Text as painted, including mask glyphs; empty for a placeholder-only field.
    pub text: &'a str,
    /// Pango style used to paint `text`.
    pub style: &'a TextStyle,
    /// Text viewport; selection and caret are clipped to this rectangle.
    pub inner: Rect,
    /// Cursor position in character indices.
    pub cursor: usize,
    /// Selection endpoints in character indices, in any order.
    pub selection: Option<(usize, usize)>,
    /// Horizontal scroll offset; text is painted at `inner.x - scroll`.
    pub scroll: f64,
    /// True when the field owns keyboard focus.
    pub focused: bool,
    /// Blink phase; false hides the caret while focused.
    pub caret_visible: bool,
    /// Caret colour.
    pub caret_colour: Paint,
    /// Selection highlight colour.
    pub selection_colour: Paint,
}

/// Shared paint configuration for one single-line editable text field.
/// Callers own the border/background chrome; this paints the placeholder or
/// text, its scroll offset, selection fill and caret through the shared caret
/// spec.
pub struct TextFieldPaint<'a> {
    pub text_style: &'a TextStyle,
    pub inner: Rect,
    pub placeholder: Option<&'a str>,
    pub placeholder_colour: Paint,
    pub focused: bool,
    pub caret_visible: bool,
    /// Pulsing caret opacity in 0..=1; 1 paints a solid caret.
    pub caret_opacity: f64,
    pub caret_colour: Paint,
    pub selection_colour: Paint,
}

/// Paint one single-line text field's text, placeholder, selection and caret
/// using the shared text input and caret primitives. Returns the scroll clamp.
pub fn draw_text_input(canvas: &Canvas, input: &TextInput, paint: &TextFieldPaint<'_>) -> f64 {
    let text = input.text();
    let style = paint.text_style;
    if text.is_empty() {
        if let Some(hint) = paint.placeholder {
            let mut hint_style = style.clone();
            hint_style.colour = paint.placeholder_colour;
            let hint_layout = canvas.pango_layout_logical(hint, &hint_style);
            let hint_metrics = canvas.layout_metrics(&hint_layout);
            let y = paint.inner.y
                + ((paint.inner.height - hint_metrics.logical_height.ceil()) * 0.5).floor();
            let cr = canvas.context();
            let _ = cr.save();
            cr.rectangle(
                paint.inner.x,
                paint.inner.y,
                paint.inner.width,
                paint.inner.height,
            );
            cr.clip();
            if y.fract() == 0.0 {
                canvas.draw_layout_clipped(
                    paint.inner.x,
                    y,
                    -1000.0,
                    y + hint_metrics.ink_y + 0.2,
                    4000.0,
                    4000.0,
                    &hint_layout,
                );
            } else {
                canvas.draw_layout(paint.inner.x, y, &hint_layout);
            }
            let _ = cr.restore();
        }
        draw_text_caret_and_selection_with_opacity(
            canvas,
            &TextCaretSpec {
                text: "",
                style,
                inner: paint.inner,
                cursor: 0,
                selection: None,
                scroll: 0.0,
                focused: paint.focused,
                caret_visible: paint.caret_visible,
                caret_colour: paint.caret_colour,
                selection_colour: paint.selection_colour,
            },
            paint.caret_opacity,
        );
        return 0.0;
    }
    let layout = canvas.pango_layout_logical(text, style);
    let metrics = canvas.layout_metrics(&layout);
    let cursor = input.cursor();
    let scroll = input.scroll_offset(canvas, paint.inner.width, style);
    let line_height = metrics.logical_height.ceil().max(1.0);
    let y = paint.inner.y + ((paint.inner.height - line_height) * 0.5).floor();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        paint.inner.x,
        paint.inner.y,
        paint.inner.width,
        paint.inner.height,
    );
    cr.clip();
    if y.fract() == 0.0 {
        canvas.draw_layout_clipped(
            paint.inner.x - scroll,
            y,
            -1000.0,
            y + metrics.ink_y + 0.25,
            4000.0,
            4000.0,
            &layout,
        );
    } else {
        canvas.draw_layout(paint.inner.x - scroll, y, &layout);
    }
    draw_text_caret_and_selection_with_opacity(
        canvas,
        &TextCaretSpec {
            text,
            style,
            inner: paint.inner,
            cursor,
            selection: input.selection(),
            scroll,
            focused: paint.focused,
            caret_visible: paint.caret_visible,
            caret_colour: paint.caret_colour,
            selection_colour: paint.selection_colour,
        },
        paint.caret_opacity,
    );
    let _ = cr.restore();
    scroll
}

/// Draw the focused selection or caret for a single-line text field.
/// Selection suppresses the caret; positions use the painted text layout,
/// stay clipped to `inner`, and clamp so a scrolled caret stays fully visible.
pub fn draw_text_caret_and_selection(canvas: &Canvas, spec: &TextCaretSpec<'_>) {
    draw_text_caret_and_selection_with_opacity(canvas, spec, 1.0);
}

/// Shared caret/selection painter with a pulsing caret opacity.
pub fn draw_text_caret_and_selection_with_opacity(
    canvas: &Canvas,
    spec: &TextCaretSpec<'_>,
    caret_opacity: f64,
) {
    let layout = canvas.pango_layout_logical(spec.text, spec.style);
    let metrics = canvas.layout_metrics(&layout);
    let count = spec.text.chars().count();
    let line_height = if spec.text.is_empty() || metrics.logical_height.ceil() <= 0.0 {
        let probe = canvas.pango_layout_logical("Ag", spec.style);
        canvas
            .layout_metrics(&probe)
            .logical_height
            .ceil()
            .max(spec.style.size_px + 2.0)
    } else {
        metrics.logical_height.ceil().max(1.0)
    };
    let y = spec.inner.y + ((spec.inner.height - line_height) * 0.5).floor();
    let text_x = spec.inner.x - spec.scroll;
    let selection = spec.selection.and_then(|(start, end)| {
        let start = start.min(count);
        let end = end.min(count);
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        (end > start).then_some((start, end))
    });
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(
        spec.inner.x,
        spec.inner.y,
        spec.inner.width,
        spec.inner.height,
    );
    cr.clip();
    if let Some((start, end)) = selection {
        let x0 = text_x + layout_caret_x(&layout, spec.text, start);
        let x1 = text_x + layout_caret_x(&layout, spec.text, end);
        let left = x0.max(spec.inner.x);
        let right = x1.min(spec.inner.right());
        if right > left {
            canvas.fill_rect(
                Rect::new(left, y, right - left, line_height),
                spec.selection_colour,
            );
        }
    } else if spec.focused && spec.caret_visible && caret_opacity > 0.0 {
        let boundary = layout_caret_x(&layout, spec.text, spec.cursor.min(count));
        let max_x = (spec.inner.right() - ENTRY_CARET_WIDTH).max(spec.inner.x);
        let x = (text_x + boundary).round().clamp(spec.inner.x, max_x);
        tinshell_draw::caret::draw(
            canvas,
            Rect::new(x, y, ENTRY_CARET_WIDTH, line_height),
            spec.caret_colour,
            caret_opacity,
        );
    }
    let _ = cr.restore();
}

/// Single-line editable text field.
#[derive(Debug, Clone, PartialEq)]
pub struct TextInput {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    /// Horizontal scroll held across pointer clicks and drags so the clicked
    /// glyph boundary stays under the pointer after the cursor moves.
    pointer_scroll: Cell<Option<f64>>,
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
            pointer_scroll: Cell::new(None),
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
            pointer_scroll: Cell::new(None),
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
        self.pointer_scroll.set(None);
    }

    pub fn set_selection(&mut self, anchor: usize, cursor: usize) {
        let count = self.char_count();
        self.anchor = Some(anchor.min(count));
        self.cursor = cursor.min(count);
        self.pointer_scroll.set(None);
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Horizontal scroll offset for this field's painted text and cursor.
    pub fn scroll_offset(&self, canvas: &Canvas, viewport_width: f64, style: &TextStyle) -> f64 {
        let display = self.visible_text();
        let layout = canvas.pango_layout_logical(&display, style);
        let total_width = canvas.layout_metrics(&layout).logical_width;
        let cursor = self.cursor.min(display.chars().count());
        let cursor_x = layout_caret_x(&layout, &display, cursor);
        if let Some(stored) = self.pointer_scroll.get() {
            let max_scroll = (total_width - viewport_width).max(0.0);
            let scroll = stored.clamp(0.0, max_scroll);
            if cursor_x >= scroll - 0.5 && cursor_x <= scroll + viewport_width + 0.5 {
                self.pointer_scroll.set(Some(scroll));
                return scroll;
            }
            self.pointer_scroll.set(None);
        }
        entry_scroll_offset(total_width, viewport_width, cursor_x)
    }

    /// Logical x of a character boundary in the painted field, before scrolling.
    pub fn boundary_x(&self, canvas: &Canvas, style: &TextStyle, index: usize) -> f64 {
        let display = self.visible_text();
        let layout = canvas.pango_layout_logical(&display, style);
        layout_caret_x(&layout, &display, index.min(display.chars().count()))
    }

    /// Surface x of a character boundary in `inner`, applying the current scroll.
    pub fn char_x(&self, canvas: &Canvas, inner: Rect, style: &TextStyle, index: usize) -> f64 {
        let scroll = self.scroll_offset(canvas, inner.width, style);
        inner.x + self.boundary_x(canvas, style, index) - scroll
    }

    /// Surface x of the caret in `inner`, applying the current scroll.
    pub fn caret_x(&self, canvas: &Canvas, inner: Rect, style: &TextStyle) -> f64 {
        self.char_x(canvas, inner, style, self.cursor)
    }

    /// Character index under a surface x in the painted field `inner`.
    pub fn index_at_x(&self, canvas: &Canvas, inner: Rect, style: &TextStyle, x: f64) -> usize {
        let display = self.visible_text();
        let scroll = self.scroll_offset(canvas, inner.width, style);
        let layout = canvas.pango_layout_logical(&display, style);
        layout_index_at_x(&layout, &display, x - inner.x + scroll)
    }

    /// Place the caret at a known character boundary and anchor a drag there.
    pub fn begin_pointer_selection(&mut self, index: usize) {
        let index = index.min(self.char_count());
        self.cursor = index;
        self.anchor = Some(index);
    }

    /// Extend the active pointer selection drag to a known boundary.
    pub fn extend_pointer_selection(&mut self, index: usize) {
        let anchor = self.anchor.unwrap_or(self.cursor);
        self.set_selection(anchor, index);
    }

    /// Place the caret at a pointer x and anchor a selection drag there.
    pub fn pointer_press_x(
        &mut self,
        canvas: &Canvas,
        inner: Rect,
        style: &TextStyle,
        x: f64,
    ) -> usize {
        let scroll = self.scroll_offset(canvas, inner.width, style);
        let index = self.index_at_x(canvas, inner, style, x);
        self.cursor = index;
        self.anchor = Some(index);
        self.pointer_scroll.set(Some(scroll));
        index
    }

    /// Extend the active pointer selection drag to a pointer x.
    pub fn pointer_drag_x(
        &mut self,
        canvas: &Canvas,
        inner: Rect,
        style: &TextStyle,
        x: f64,
    ) -> usize {
        let scroll = self.scroll_offset(canvas, inner.width, style);
        let index = self.index_at_x(canvas, inner, style, x);
        let anchor = self.anchor.unwrap_or(self.cursor);
        self.set_selection(anchor, index);
        self.pointer_scroll.set(Some(scroll));
        index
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
        self.pointer_scroll.set(None);
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
        self.pointer_scroll.set(None);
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
            Key::Home | Key::Up => {
                let changed = self.cursor != 0;
                self.set_anchor(extend);
                self.cursor = 0;
                changed
            }
            Key::End | Key::Down => {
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

    /// Draw selection and caret through the shared overlay owner.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_caret_and_selection(
        &self,
        canvas: &Canvas,
        inner: Rect,
        style: &TextStyle,
        focused: bool,
        caret_visible: bool,
        caret_colour: Paint,
        selection_colour: Paint,
    ) {
        let display = self.visible_text();
        let scroll = self.scroll_offset(canvas, inner.width, style);
        draw_text_caret_and_selection(
            canvas,
            &TextCaretSpec {
                text: &display,
                style,
                inner,
                cursor: self.cursor,
                selection: self.selection(),
                scroll,
                focused,
                caret_visible,
                caret_colour,
                selection_colour,
            },
        );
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
        let display = self.visible_text();
        let scroll = self.scroll_offset(canvas, inner.width, &text_style);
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
            let layout = canvas.pango_layout_logical(&display, &text_style);
            let metrics = canvas.layout_metrics(&layout);
            let line_height = metrics.logical_height.ceil().max(1.0);
            let y = inner.y + ((inner.height - line_height) * 0.5).floor();
            let cr = canvas.context();
            let _ = cr.save();
            cr.new_path();
            cr.rectangle(inner.x, inner.y, inner.width, inner.height);
            cr.clip();
            canvas.draw_layout(inner.x - scroll, y, &layout);
            let _ = cr.restore();
        }
        draw_text_caret_and_selection(
            canvas,
            &TextCaretSpec {
                text: if self.text.is_empty() { "" } else { &display },
                style: &text_style,
                inner,
                cursor: self.cursor,
                selection: self.selection(),
                scroll,
                focused,
                caret_visible: true,
                caret_colour: style.accent,
                selection_colour: style.selected,
            },
        );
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

    fn entry_style() -> TextStyle {
        TextStyle::new(14.0, tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0))
    }

    fn red_pixels(bytes: &[u8]) -> usize {
        bytes
            .chunks_exact(4)
            .filter(|px| px[2] > 120 && px[1] < 60 && px[0] < 60 && px[3] > 120)
            .count()
    }

    fn blue_pixels(bytes: &[u8]) -> usize {
        bytes
            .chunks_exact(4)
            .filter(|px| px[0] > 100 && px[1] < 80 && px[2] < 80 && px[3] > 60)
            .count()
    }

    fn render_overlay(spec: &TextCaretSpec<'_>) -> Vec<u8> {
        crate::test_support::render_scaled(1.0, Rect::new(0.0, 0.0, 160.0, 32.0), None, |canvas| {
            draw_text_caret_and_selection(canvas, spec)
        })
    }

    fn measure_input<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
        let (surface, cr) = Canvas::new_surface(1, 1).expect("measure surface");
        let canvas = Canvas::new(&cr);
        let out = draw(&canvas);
        drop(cr);
        drop(surface);
        out
    }

    #[test]
    fn shared_click_mapping_matches_glyph_cells_for_proportional_and_monospace_styles() {
        for (family, size) in [("Sans", 14.0), ("JetBrainsMono Nerd Font", 16.0)] {
            for text in ["draft-name.txt", "resumé shot.png"] {
                measure_input(|canvas| {
                    let mut style = entry_style();
                    style.family = family.to_string();
                    style.size_px = size;
                    let input = TextInput::with_text(text);
                    let display = input.visible_text();
                    let layout = canvas.pango_layout_logical(&display, &style);
                    let inner = Rect::new(30.0, 4.0, 400.0, 26.0);
                    let boundaries: Vec<f64> = (0..=display.chars().count())
                        .map(|index| layout_caret_x(&layout, &display, index))
                        .collect();
                    for index in 0..boundaries.len().saturating_sub(1) {
                        let start = boundaries[index];
                        let end = boundaries[index + 1];
                        assert!(end > start, "glyph cell {index} advances");
                        let left = start + (end - start) * 0.25;
                        let right = start + (end - start) * 0.75;
                        assert_eq!(
                            input.index_at_x(canvas, inner, &style, inner.x + left),
                            index,
                            "{family} {text} left half of cell {index}"
                        );
                        assert_eq!(
                            input.index_at_x(canvas, inner, &style, inner.x + right),
                            index + 1,
                            "{family} {text} right half of cell {index}"
                        );
                    }
                });
            }
        }
    }

    #[test]
    fn shared_click_mapping_covers_start_middle_end_and_trailing_edge() {
        measure_input(|canvas| {
            let style = entry_style();
            let input = TextInput::with_text("alpha beta");
            let display = input.visible_text();
            let layout = canvas.pango_layout_logical(&display, &style);
            let inner = Rect::new(20.0, 4.0, 200.0, 24.0);
            let boundaries: Vec<f64> = (0..=display.chars().count())
                .map(|index| layout_caret_x(&layout, &display, index))
                .collect();
            for (index, boundary) in boundaries.iter().enumerate() {
                assert_eq!(
                    input.index_at_x(canvas, inner, &style, inner.x + boundary),
                    index,
                    "boundary {index}"
                );
            }
            let width = canvas.layout_metrics(&layout).logical_width;
            assert_eq!(layout_index_at_x(&layout, &display, -12.0), 0);
            assert_eq!(
                input.index_at_x(canvas, inner, &style, inner.x + width + 30.0),
                display.chars().count()
            );
            assert_eq!(
                input.index_at_x(canvas, inner, &style, inner.x + boundaries[5]),
                5
            );
            let gap = (boundaries[2] + boundaries[3]) / 2.0;
            assert!(matches!(layout_index_at_x(&layout, &display, gap), 2 | 3));
        });
    }

    #[test]
    fn shared_click_mapping_follows_horizontal_scroll_in_narrow_fields() {
        measure_input(|canvas| {
            let style = entry_style();
            let mut input = TextInput::with_text("a long filename that scrolls past the viewport");
            let inner = Rect::new(10.0, 0.0, 90.0, 24.0);
            assert!(input.scroll_offset(canvas, inner.width, &style) > 0.0);
            let len = input.char_count();
            input.set_cursor(0);
            assert_eq!(input.scroll_offset(canvas, inner.width, &style), 0.0);
            let left = input.index_at_x(canvas, inner, &style, inner.x);
            assert_eq!(left, 0);
            input.set_cursor(len);
            let right = input.index_at_x(canvas, inner, &style, inner.right());
            assert_eq!(right, len);
            let mid = input.index_at_x(canvas, inner, &style, inner.x + inner.width / 2.0);
            assert!(mid > 0 && mid < len, "mid index {mid}");
        });
    }

    #[test]
    fn shared_click_mapping_uses_masked_glyphs_and_empty_placeholder() {
        measure_input(|canvas| {
            let style = entry_style();
            let empty = TextInput::new();
            let inner = Rect::new(0.0, 0.0, 120.0, 24.0);
            assert_eq!(empty.index_at_x(canvas, inner, &style, 80.0), 0);
            let mut masked = TextInput::with_text("secret").masked(true);
            let display = masked.visible_text();
            let layout = canvas.pango_layout_logical(&display, &style);
            for index in 0..=masked.char_count() {
                let boundary = layout_caret_x(&layout, &display, index);
                assert_eq!(
                    masked.index_at_x(canvas, inner, &style, boundary + 0.5),
                    index,
                    "masked boundary {index}"
                );
            }
            assert!(!display.contains('s'));
            masked.set_cursor(masked.char_count());
            let scroll = masked.scroll_offset(canvas, 20.0, &style);
            assert!(scroll > 0.0);
            assert_eq!(
                masked.index_at_x(canvas, Rect::new(0.0, 0.0, 20.0, 24.0), &style, 400.0),
                masked.char_count()
            );
        });
    }

    #[test]
    fn shared_pointer_selection_presses_and_drags_consistently() {
        measure_input(|canvas| {
            let style = entry_style();
            let mut input = TextInput::with_text("alpha beta gamma");
            let inner = Rect::new(4.0, 0.0, 240.0, 24.0);
            let display = input.visible_text();
            let layout = canvas.pango_layout_logical(&display, &style);
            let start = layout_caret_x(&layout, &display, 2) + 0.5;
            let end = layout_caret_x(&layout, &display, 8) + 0.5;
            assert_eq!(
                input.pointer_press_x(canvas, inner, &style, inner.x + start),
                2
            );
            assert!(input.selection().is_none());
            assert_eq!(
                input.pointer_drag_x(canvas, inner, &style, inner.x + end),
                8
            );
            assert_eq!(input.selection(), Some((2, 8)));
            let inner_right = Rect::new(4.0, 0.0, 20.0, 24.0);
            input.set_cursor(0);
            assert_eq!(
                input.pointer_press_x(canvas, inner_right, &style, 400.0),
                input.char_count()
            );
        });
    }

    #[test]
    fn shared_pointer_click_holds_caret_boundary_in_scrolled_padded_fields_at_scale() {
        measure_input(|canvas| {
            let mut style = entry_style();
            style.family = "Sans".to_string();
            style.size_px = 16.0;
            let mut input =
                TextInput::with_text("a-very-long-filename-that-scrolls-past-the-viewport.png");
            let inner = Rect::new(37.0, 4.0, 120.0, 26.0);
            let initial_scroll = input.scroll_offset(canvas, inner.width, &style);
            assert!(initial_scroll > 0.0, "long value starts scrolled to tail");
            let len = input.char_count();
            let boundaries: Vec<f64> = (0..=len)
                .map(|index| input.boundary_x(canvas, &style, index))
                .collect();
            let visible: Vec<usize> = (0..=len)
                .filter(|index| {
                    let x = inner.x + boundaries[*index] - initial_scroll;
                    x >= inner.x && x <= inner.right() - 1.0
                })
                .collect();
            assert!(visible.len() > 4);
            for &target in &visible[1..visible.len() - 1] {
                let expected = inner.x + boundaries[target] - initial_scroll;
                let index = input.pointer_press_x(canvas, inner, &style, expected + 0.4);
                assert_eq!(index, target);
                assert_eq!(input.cursor(), target);
                assert!(input.selection().is_none());
                assert_eq!(
                    input.scroll_offset(canvas, inner.width, &style),
                    initial_scroll,
                    "click keeps the rendered scroll"
                );
                assert!(
                    (input.caret_x(canvas, inner, &style) - expected).abs() <= 0.5,
                    "clicked caret stays under the pointer"
                );
            }
            let start = visible[1];
            let end = visible[3];
            let start_x = inner.x + boundaries[start] - initial_scroll + 0.4;
            let end_x = inner.x + boundaries[end] - initial_scroll + 0.4;
            input.pointer_press_x(canvas, inner, &style, start_x);
            assert_eq!(input.pointer_drag_x(canvas, inner, &style, end_x), end);
            assert_eq!(input.selection(), Some((start, end)));
            assert_eq!(input.anchor, Some(start));

            input.pointer_press_x(canvas, inner, &style, start_x);
            let surface = Rect::new(0.0, 0.0, 180.0, 36.0);
            let caret = Paint::new(1.0, 0.0, 0.0, 1.0);
            let pixels = crate::test_support::render_scaled(2.0, surface, None, |canvas| {
                let paint = TextFieldPaint {
                    text_style: &style,
                    inner,
                    placeholder: None,
                    placeholder_colour: style.colour,
                    focused: true,
                    caret_visible: true,
                    caret_opacity: 1.0,
                    caret_colour: caret,
                    selection_colour: Paint::new(0.0, 0.0, 1.0, 0.3),
                };
                draw_text_input(canvas, &input, &paint);
            });
            let mut min_red = usize::MAX;
            let width_px = 360usize;
            for y in 0..72usize {
                for x in 0..width_px {
                    let offset = (y * width_px + x) * 4;
                    let value = &pixels[offset..offset + 4];
                    if value[2] > 150 && value[1] < 80 && value[0] < 80 && value[3] > 120 {
                        min_red = min_red.min(x);
                    }
                }
            }
            let expected_red = input.caret_x(canvas, inner, &style) * 2.0;
            assert!(min_red != usize::MAX, "scaled caret paints");
            assert!(
                (min_red as f64 - expected_red).abs() <= 3.0,
                "scaled caret pixel {min_red} follows logical boundary {expected_red}"
            );
        });
    }

    #[test]
    fn shared_caret_overlay_tracks_focus_selection_scroll_and_masking() {
        let style = entry_style();
        let caret = Paint::new(1.0, 0.0, 0.0, 1.0);
        let selection = Paint::new(0.0, 0.0, 1.0, 0.7);
        let inner = Rect::new(8.0, 4.0, 100.0, 20.0);
        let base = TextCaretSpec {
            text: "alpha beta",
            style: &style,
            inner,
            cursor: 5,
            selection: None,
            scroll: 0.0,
            focused: true,
            caret_visible: true,
            caret_colour: caret,
            selection_colour: selection,
        };
        assert!(red_pixels(&render_overlay(&base)) > 0);
        assert_eq!(
            red_pixels(&render_overlay(&TextCaretSpec {
                focused: false,
                ..base
            })),
            0
        );
        assert_eq!(
            red_pixels(&render_overlay(&TextCaretSpec {
                caret_visible: false,
                ..base
            })),
            0
        );
        let selected = render_overlay(&TextCaretSpec {
            selection: Some((1, 6)),
            ..base
        });
        assert_eq!(red_pixels(&selected), 0);
        assert!(blue_pixels(&selected) > 0);
        let empty = TextCaretSpec {
            text: "",
            cursor: 0,
            ..base
        };
        assert!(red_pixels(&render_overlay(&empty)) > 0);
        let long_text = "a long text that scrolls past the viewport";
        let scroll = measure_input(|canvas| {
            let layout = canvas.pango_layout_logical(long_text, &style);
            (canvas.layout_metrics(&layout).logical_width - inner.width).max(0.0)
        });
        assert!(scroll > 0.0);
        let scrolled = TextCaretSpec {
            text: long_text,
            cursor: long_text.chars().count(),
            scroll,
            ..base
        };
        let pixels = render_overlay(&scrolled);
        assert!(red_pixels(&pixels) > 0);
        let inner_right = inner.right() as usize;
        let width = 160usize;
        let mut inside_right = 0;
        for y in 0..32usize {
            for x in (inner_right.saturating_sub(3))..inner_right {
                let index = (y * width + x) * 4;
                let px = &pixels[index..index + 4];
                if px[2] > 120 && px[1] < 60 && px[0] < 60 && px[3] > 120 {
                    inside_right += 1;
                }
            }
        }
        assert!(inside_right > 0, "scrolled caret stays inside viewport");

        let mut masked = TextInput::with_text("secret").masked(true);
        masked.set_cursor(3);
        let display = masked.visible_text();
        let expected = measure_input(|canvas| {
            let layout = canvas.pango_layout_logical(&display, &style);
            inner.x + layout_caret_x(&layout, &display, 3)
        });
        assert!(masked.selection().is_none());
        let masked_pixels = crate::test_support::render_scaled(
            1.0,
            Rect::new(0.0, 0.0, 160.0, 32.0),
            None,
            |canvas| {
                masked
                    .draw_caret_and_selection(canvas, inner, &style, true, true, caret, selection);
            },
        );
        let mut min_red_x = usize::MAX;
        for y in 0..32usize {
            for x in 0..160usize {
                let index = (y * 160 + x) * 4;
                let px = &masked_pixels[index..index + 4];
                if px[2] > 120 && px[1] < 60 && px[0] < 60 && px[3] > 120 {
                    min_red_x = min_red_x.min(x);
                }
            }
        }
        assert!(min_red_x != usize::MAX);
        assert!(
            (min_red_x as f64 - expected).abs() <= 2.0,
            "masked caret at {min_red_x} expected {expected}"
        );
    }

    #[test]
    fn text_input_draw_shows_focused_caret_and_hides_it_unfocused() {
        let style = UiStyle::builtin();
        let rect = Rect::new(0.0, 0.0, 160.0, 32.0);
        let input = TextInput::with_text("alpha");
        let focused = crate::test_support::render_scaled(1.0, rect, None, |canvas| {
            input.draw(canvas, rect, &style, true);
        });
        let unfocused = crate::test_support::render_scaled(1.0, rect, None, |canvas| {
            input.draw(canvas, rect, &style, false);
        });
        assert_ne!(focused, unfocused);
        let half_height = 16usize;
        let mut focused_accent = 0;
        let mut unfocused_accent = 0;
        for x in 8..152usize {
            let index = (half_height * 160 + x) * 4;
            let px = &focused[index..index + 4];
            if px[0] > 180 && px[1] > 120 && px[2] < 160 {
                focused_accent += 1;
            }
            let px = &unfocused[index..index + 4];
            if px[0] > 180 && px[1] > 120 && px[2] < 160 {
                unfocused_accent += 1;
            }
        }
        assert!(
            focused_accent > 0,
            "focused TextInput draw paints accent caret"
        );
        assert_eq!(unfocused_accent, 0, "unfocused TextInput draw hides caret");
    }

    #[test]
    fn shared_text_input_cursor_role_marks_only_field_rect() {
        assert_eq!(text_input_cursor(), CursorRole::Text);
        let rect = Rect::new(10.0, 5.0, 80.0, 24.0);
        assert_eq!(text_input_cursor_at(rect, 10.0, 5.0), CursorRole::Text);
        assert_eq!(text_input_cursor_at(rect, 50.0, 16.0), CursorRole::Text);
        assert_eq!(text_input_cursor_at(rect, 89.9, 28.9), CursorRole::Text);
        assert_eq!(text_input_cursor_at(rect, 9.9, 16.0), CursorRole::Default);
        assert_eq!(text_input_cursor_at(rect, 90.0, 16.0), CursorRole::Default);
        assert_eq!(text_input_cursor_at(rect, 50.0, 29.0), CursorRole::Default);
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
