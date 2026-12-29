//! Smart Enter, indentation and Backspace edits for raw note text.

use super::*;
use crate::markdown::{BlockContext, BlockKind, ParsedLine};
use crate::render::NoteEdit;

const INDENT_UNIT: &str = "  ";

#[derive(Debug, Clone)]
struct LineTypingInfo {
    leading_spaces: usize,
    content_start: usize,
    block: BlockKind,
    continuation: String,
    marker_block: bool,
    first_quote_end: usize,
    content_empty: bool,
}

fn line_bounds(chars: &[char], cursor: usize) -> (usize, usize) {
    let start = chars[..cursor]
        .iter()
        .rposition(|ch| *ch == '\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let end = chars[cursor..]
        .iter()
        .position(|ch| *ch == '\n')
        .map(|offset| cursor + offset)
        .unwrap_or(chars.len());
    (start, end)
}

fn line_start_at(chars: &[char], index: usize) -> usize {
    let index = index.min(chars.len());
    chars[..index]
        .iter()
        .rposition(|ch| *ch == '\n')
        .map(|pos| pos + 1)
        .unwrap_or(0)
}

fn line_end_at(chars: &[char], start: usize) -> usize {
    chars[start..]
        .iter()
        .position(|ch| *ch == '\n')
        .map(|offset| start + offset)
        .unwrap_or(chars.len())
}

fn block_context_before(chars: &[char], line_start: usize) -> BlockContext {
    let mut context = BlockContext::default();
    let prefix: String = chars[..line_start].iter().collect();
    for line in prefix.split('\n') {
        let trimmed = line.trim_start();
        if context.in_code {
            if trimmed.starts_with("```") {
                context.in_code = false;
            }
        } else if trimmed.starts_with("```") {
            context.in_code = true;
        }
    }
    context
}

fn analyze_line(line: &str, context: BlockContext) -> LineTypingInfo {
    let chars: Vec<char> = line.chars().collect();
    let leading_spaces = chars.iter().take_while(|ch| **ch == ' ').count();
    let leading_whitespace = chars
        .iter()
        .take_while(|ch| **ch == ' ' || **ch == '\t')
        .count();
    let parsed = ParsedLine::parse(line, context);
    let block = parsed.block;
    let marker_block = matches!(
        block,
        BlockKind::List { .. } | BlockKind::Checkbox { .. } | BlockKind::Quote { .. }
    );
    if !marker_block {
        let indent: String = chars[..leading_whitespace].iter().collect();
        let continuation = if line.trim().is_empty() {
            String::new()
        } else {
            indent
        };
        return LineTypingInfo {
            leading_spaces,
            content_start: leading_whitespace,
            block,
            continuation,
            marker_block: false,
            first_quote_end: 0,
            content_empty: false,
        };
    }
    let indent: String = chars[..leading_spaces].iter().collect();
    let mut first_quote_end = 0;
    let (content_start, continuation) = match block {
        BlockKind::List {
            ordered: true,
            number,
            ..
        } => {
            let mut digits_end = leading_spaces;
            while digits_end < chars.len() && chars[digits_end].is_ascii_digit() {
                digits_end += 1;
            }
            let delimiter = chars.get(digits_end).copied().unwrap_or('.');
            (
                parsed.content_start,
                format!("{indent}{}{delimiter} ", number.saturating_add(1)),
            )
        }
        BlockKind::List { ordered: false, .. } => {
            let marker = chars.get(leading_spaces).copied().unwrap_or('-');
            (parsed.content_start, format!("{indent}{marker} "))
        }
        BlockKind::Checkbox { .. } => (parsed.content_start, format!("{indent}- [ ] ")),
        BlockKind::Quote { level } => {
            let mut quote_end = leading_spaces;
            if quote_end < chars.len() && chars[quote_end] == '>' {
                quote_end += 1;
                if quote_end < chars.len() && chars[quote_end] == ' ' {
                    quote_end += 1;
                }
            }
            first_quote_end = quote_end;
            let mut prefix: String = chars[..parsed.content_start].iter().collect();
            if !prefix.ends_with([' ', '\t']) {
                prefix.push(' ');
            }
            let _ = level;
            (parsed.content_start, prefix)
        }
        _ => unreachable!("marker block checked above"),
    };
    let content_start = content_start.min(chars.len());
    let content_empty = chars[content_start..]
        .iter()
        .collect::<String>()
        .trim()
        .is_empty();
    LineTypingInfo {
        leading_spaces,
        content_start,
        block,
        continuation,
        marker_block: true,
        first_quote_end,
        content_empty,
    }
}

fn map_single_position(pos: usize, start: usize, removed: usize, inserted: usize) -> usize {
    if removed == 0 {
        if pos >= start { pos + inserted } else { pos }
    } else if pos <= start {
        pos
    } else if pos < start + removed {
        start + inserted
    } else {
        pos - removed + inserted
    }
}

fn map_position(pos: usize, edits: &[(usize, usize, usize)]) -> usize {
    let mut mapped = pos;
    for &(start, removed, inserted) in edits {
        if pos < start {
            break;
        }
        if removed == 0 {
            mapped += inserted;
        } else if pos <= start {
            // A caret at the edit start stays before the remaining text.
        } else if pos < start + removed {
            mapped -= pos - start;
            mapped += inserted;
        } else {
            mapped = mapped + inserted - removed;
        }
    }
    mapped
}

impl NoteEditor {
    fn apply_smart_edit(
        &mut self,
        now_ms: u64,
        start: usize,
        end: usize,
        replacement: &str,
        cursor: usize,
    ) -> bool {
        if self.buffer.splice(start, end, replacement).is_none() {
            return false;
        }
        let caret = cursor.min(self.buffer.char_count());
        self.buffer.set_cursor(caret);
        self.buffer.clear_selection();
        let inserted = replacement.chars().count();
        self.on_standalone_user_edit_with_edit(
            now_ms,
            Some(NoteEdit {
                start_char: start,
                removed_chars: end.saturating_sub(start),
                inserted_chars: inserted,
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        true
    }

    /// Continue the current indentation or list/quote marker on Enter, or
    /// clear an empty marker line. Returns false to fall through to a plain
    /// newline.
    pub(super) fn smart_enter(&mut self, now_ms: u64) -> bool {
        if self.buffer.selection().is_some() {
            return false;
        }
        let chars: Vec<char> = self.buffer.text().chars().collect();
        let cursor = self.buffer.cursor();
        let (line_start, line_end) = line_bounds(&chars, cursor);
        let line: String = chars[line_start..line_end].iter().collect();
        let context = block_context_before(&chars, line_start);
        let info = analyze_line(&line, context);
        if info.marker_block && info.content_empty {
            return self.apply_smart_edit(now_ms, line_start, line_end, "", line_start);
        }
        if info.continuation.is_empty() || cursor < line_start + info.content_start {
            return false;
        }
        let insertion = format!("\n{}", info.continuation);
        let caret = cursor + insertion.chars().count();
        self.apply_smart_edit(now_ms, cursor, cursor, &insertion, caret)
    }

    /// Drop one indent level or block marker at a line or content start
    /// before falling through to a normal character delete or line join.
    pub(super) fn smart_backspace(&mut self, now_ms: u64) -> bool {
        if self.buffer.selection().is_some() {
            return false;
        }
        let chars: Vec<char> = self.buffer.text().chars().collect();
        let cursor = self.buffer.cursor();
        let (line_start, line_end) = line_bounds(&chars, cursor);
        let line: String = chars[line_start..line_end].iter().collect();
        let context = block_context_before(&chars, line_start);
        let info = analyze_line(&line, context);
        let relative = cursor.saturating_sub(line_start);
        let at_line_start = relative == 0;
        let at_content_start = relative == info.content_start;
        if !at_line_start && !at_content_start {
            return false;
        }
        if info.marker_block {
            if info.leading_spaces > 0 {
                let removed = info.leading_spaces.min(INDENT_UNIT.len());
                let caret = map_single_position(cursor, line_start, removed, 0);
                return self.apply_smart_edit(now_ms, line_start, line_start + removed, "", caret);
            }
            if matches!(info.block, BlockKind::Quote { level } if level > 1)
                && info.first_quote_end > 0
            {
                let removed = info.first_quote_end;
                let caret = map_single_position(cursor, line_start, removed, 0);
                return self.apply_smart_edit(now_ms, line_start, line_start + removed, "", caret);
            }
            let removed = info.content_start;
            if removed == 0 {
                return false;
            }
            let caret = map_single_position(cursor, line_start, removed, 0);
            return self.apply_smart_edit(now_ms, line_start, line_start + removed, "", caret);
        }
        if info.leading_spaces > 0 {
            let removed = info.leading_spaces.min(INDENT_UNIT.len());
            let caret = map_single_position(cursor, line_start, removed, 0);
            return self.apply_smart_edit(now_ms, line_start, line_start + removed, "", caret);
        }
        false
    }

    /// Indent or outdent the current line, or every selected line, by one
    /// level as one undoable raw edit.
    pub(super) fn handle_tab_indent(&mut self, outdent: bool, now_ms: u64) -> NoteKeyAction {
        let chars: Vec<char> = self.buffer.text().chars().collect();
        let cursor = self.buffer.cursor();
        let selection = self.buffer.selection();
        let (first_start, last_start) = match selection {
            Some((start, end)) => {
                let first = line_start_at(&chars, start);
                let last = line_start_at(&chars, end.saturating_sub(1));
                (first, last)
            }
            None => {
                let start = line_start_at(&chars, cursor);
                (start, start)
            }
        };
        let mut lines = Vec::new();
        let mut start = first_start;
        loop {
            let end = line_end_at(&chars, start);
            lines.push((start, end));
            if start >= last_start || end >= chars.len() {
                break;
            }
            start = end + 1;
        }
        let mut edits: Vec<(usize, usize, usize)> = Vec::new();
        let mut new_lines: Vec<String> = Vec::new();
        for &(line_start, line_end) in &lines {
            let line: String = chars[line_start..line_end].iter().collect();
            if outdent {
                let leading = chars[line_start..line_end]
                    .iter()
                    .take_while(|ch| **ch == ' ')
                    .count();
                let removed = leading.min(INDENT_UNIT.len());
                if removed > 0 {
                    edits.push((line_start, removed, 0));
                    new_lines.push(line.chars().skip(removed).collect());
                } else {
                    new_lines.push(line);
                }
            } else {
                edits.push((line_start, 0, INDENT_UNIT.len()));
                new_lines.push(format!("{INDENT_UNIT}{line}"));
            }
        }
        if edits.is_empty() {
            return NoteKeyAction::Handled;
        }
        let span_start = lines[0].0;
        let span_end = lines.last().map(|(_, end)| *end).unwrap_or(span_start);
        let old_span: String = chars[span_start..span_end].iter().collect();
        let new_span = new_lines.join("\n");
        if new_span == old_span {
            return NoteKeyAction::Handled;
        }
        let (original_anchor, original_cursor) = match selection {
            Some((start, end)) => {
                if cursor == start {
                    (end, cursor)
                } else {
                    (start, cursor)
                }
            }
            None => (cursor, cursor),
        };
        if self
            .buffer
            .splice(span_start, span_end, &new_span)
            .is_none()
        {
            return NoteKeyAction::Handled;
        }
        let count = self.buffer.char_count();
        match selection {
            Some(_) => {
                let anchor = map_position(original_anchor, &edits).min(count);
                let caret = map_position(original_cursor, &edits).min(count);
                self.buffer.set_selection(anchor, caret);
            }
            None => {
                let caret = map_position(original_cursor, &edits).min(count);
                self.buffer.set_cursor(caret);
                self.buffer.clear_selection();
            }
        }
        self.on_standalone_user_edit_with_edit(
            now_ms,
            Some(NoteEdit {
                start_char: span_start,
                removed_chars: span_end - span_start,
                inserted_chars: new_span.chars().count(),
            }),
        );
        self.arm_save_timer(now_ms);
        self.reset_blink(now_ms);
        NoteKeyAction::Handled
    }
}
