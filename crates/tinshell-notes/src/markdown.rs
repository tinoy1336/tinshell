//! Pure per-line Markdown parsing and view projection for the note editor.
//!
//! The parser never owns document state. It turns one raw logical line plus
//! its fenced-code context into block metadata, styled raw cells, hidden
//! delimiter ranges and a display projection with raw/display mappings. Raw
//! text remains the only authoritative note content.

/// Inline style flags applied to parsed characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub link: bool,
}

impl InlineStyle {
    fn with_bold(mut self) -> Self {
        self.bold = true;
        self
    }
    fn with_italic(mut self) -> Self {
        self.italic = true;
        self
    }
    fn with_code(mut self) -> Self {
        self.code = true;
        self
    }
    fn with_strike(mut self) -> Self {
        self.strike = true;
        self
    }
    fn with_link(mut self) -> Self {
        self.link = true;
        self
    }
    fn union(mut self, other: Self) -> Self {
        self.bold |= other.bold;
        self.italic |= other.italic;
        self.code |= other.code;
        self.strike |= other.strike;
        self.link |= other.link;
        self
    }
}

/// Fenced code line role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FenceKind {
    Open,
    Close,
}

/// Block-level Markdown construct recognized for one logical line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),
    List {
        ordered: bool,
        number: u32,
        level: usize,
    },
    Checkbox {
        checked: bool,
        level: usize,
    },
    Quote {
        level: usize,
    },
    CodeFence(FenceKind),
    CodeBlockLine,
    Image,
}

impl BlockKind {
    pub fn is_code(self) -> bool {
        matches!(self, Self::CodeBlockLine | Self::CodeFence(_))
    }

    pub fn is_fence(self) -> bool {
        matches!(self, Self::CodeFence(_))
    }

    pub fn list_level(self) -> usize {
        match self {
            Self::List { level, .. } | Self::Checkbox { level, .. } => level,
            _ => 0,
        }
    }

    pub fn quote_level(self) -> usize {
        match self {
            Self::Quote { level } => level,
            _ => 0,
        }
    }

    pub fn heading_level(self) -> Option<u8> {
        match self {
            Self::Heading(level) => Some(level),
            _ => None,
        }
    }
}

/// Fenced-code state carried from one line to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BlockContext {
    pub in_code: bool,
}

/// How a raw character is revealed by the view projection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HideKind {
    Always,
    BlockMarker,
    Token(usize),
    Escape(usize),
}

/// Per-raw-character style and hiding metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    pub hide: Option<HideKind>,
    pub style: InlineStyle,
}

/// One parsed formatting token. Raw indices are local character offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub raw_start: usize,
    pub raw_end: usize,
    pub content_start: usize,
    pub content_end: usize,
    pub style: InlineStyle,
    pub complete: bool,
    pub link: Option<LinkData>,
}

/// Link destination and label range carried by a link token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkData {
    pub destination: String,
    pub label_start: usize,
    pub label_end: usize,
}

/// Checkbox toggle metadata for a task-list line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckboxInfo {
    pub checked: bool,
    pub toggle_char: usize,
    pub marker_start: usize,
    pub marker_end: usize,
}

/// One parsed logical line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLine {
    pub raw_char_len: usize,
    pub block: BlockKind,
    pub content_start: usize,
    pub has_block_marker: bool,
    pub cells: Vec<Cell>,
    pub tokens: Vec<Token>,
    pub escapes: Vec<(usize, usize)>,
    pub checkbox: Option<CheckboxInfo>,
    pub context_after: BlockContext,
}

/// View-only reveal state for one line. Never persisted or recorded in history.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineReveal {
    pub block: bool,
    pub tokens: Vec<bool>,
    pub escapes: Vec<bool>,
}

/// A contiguous styled display-character span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplaySpan {
    pub start: usize,
    pub end: usize,
    pub style: InlineStyle,
}

/// Clickable link region in display character coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkHit {
    pub disp_start: usize,
    pub disp_end: usize,
    pub destination: String,
}

/// Display projection of one raw line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayLine {
    pub text: String,
    pub spans: Vec<DisplaySpan>,
    raw_to_disp: Option<Vec<usize>>,
    disp_to_raw: Option<Vec<usize>>,
    pub raw_char_len: usize,
    pub block: BlockKind,
    pub marker_hidden: bool,
    pub links: Vec<LinkHit>,
    pub checkbox: Option<CheckboxInfo>,
}

impl DisplayLine {
    pub fn raw_to_display(&self, raw_char: usize) -> usize {
        let clamped = raw_char.min(self.raw_char_len);
        self.raw_to_disp
            .as_ref()
            .and_then(|map| map.get(clamped).copied())
            .unwrap_or(clamped)
    }

    pub fn display_to_raw(&self, display_char: usize) -> usize {
        let clamped = display_char.min(self.text.chars().count());
        self.disp_to_raw
            .as_ref()
            .and_then(|map| map.get(clamped).copied())
            .unwrap_or(clamped.min(self.raw_char_len))
    }

    pub fn display_char_len(&self) -> usize {
        self.text.chars().count()
    }

    /// Byte ranges for styled spans suitable for Pango attributes.
    pub fn byte_spans(&self) -> Vec<(usize, usize, InlineStyle)> {
        if self.spans.is_empty() {
            return Vec::new();
        }
        let mut boundaries: Vec<usize> = self.text.char_indices().map(|(index, _)| index).collect();
        boundaries.push(self.text.len());
        self.spans
            .iter()
            .filter_map(|span| {
                let start = *boundaries.get(span.start)?;
                let end = *boundaries.get(span.end)?;
                (end > start).then_some((start, end, span.style))
            })
            .collect()
    }
}

/// Validate and normalize a link destination for external opening.
pub fn safe_link_target(destination: &str) -> Option<String> {
    let trimmed = destination.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let scheme_end = lower.find(':')?;
    let scheme = &lower[..scheme_end];
    if !matches!(scheme, "http" | "https" | "mailto") {
        return None;
    }
    if lower[scheme_end + 1..].is_empty() {
        return None;
    }
    Some(trimmed.to_string())
}

fn blank_cells(len: usize) -> Vec<Cell> {
    vec![
        Cell {
            hide: None,
            style: InlineStyle::default(),
        };
        len
    ]
}

fn set_range_style(cells: &mut [Cell], start: usize, end: usize, style: InlineStyle) {
    let end = end.min(cells.len());
    for cell in cells.iter_mut().take(end).skip(start) {
        cell.style = cell.style.union(style);
    }
}

fn hide_range(cells: &mut [Cell], start: usize, end: usize, hide: HideKind, style: InlineStyle) {
    let end = end.min(cells.len());
    for cell in cells.iter_mut().take(end).skip(start) {
        cell.hide = Some(hide);
        cell.style = cell.style.union(style);
    }
}

fn run_length(chars: &[char], start: usize, end: usize, target: char) -> usize {
    let mut index = start;
    while index < end && chars[index] == target {
        index += 1;
    }
    index - start
}

fn escaped(chars: &[char], index: usize, start: usize) -> bool {
    let mut count = 0usize;
    let mut cursor = index;
    while cursor > start && chars[cursor - 1] == '\\' {
        count += 1;
        cursor -= 1;
    }
    count % 2 == 1
}

fn is_escapable(ch: char) -> bool {
    matches!(
        ch,
        '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '(' | ')' | '#' | '>' | '-' | '+' | '!' | '.'
    )
}

fn closing_backtick_run(chars: &[char], from: usize, end: usize, count: usize) -> Option<usize> {
    let mut index = from;
    while index < end {
        if chars[index] == '`' {
            let run = run_length(chars, index, end, '`');
            if run == count {
                return Some(index);
            }
            index += run;
        } else {
            index += 1;
        }
    }
    None
}

fn skip_code_span(chars: &[char], index: usize, end: usize) -> usize {
    if chars[index] != '`' {
        return index;
    }
    let count = run_length(chars, index, end, '`');
    if let Some(close) = closing_backtick_run(chars, index + count, end, count) {
        close + count
    } else {
        index + count
    }
}

fn find_emphasis_close(
    chars: &[char],
    from: usize,
    end: usize,
    delim: char,
    needed: usize,
) -> Option<usize> {
    let mut index = from;
    while index < end {
        if chars[index] == '\\' && index + 1 < end && is_escapable(chars[index + 1]) {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            index = skip_code_span(chars, index, end);
            continue;
        }
        if chars[index] == delim && !escaped(chars, index, from) {
            let run = run_length(chars, index, end, delim);
            if run >= needed {
                if delim == '_' {
                    let after = index + run;
                    let closes = after >= end || !chars[after].is_alphanumeric();
                    if closes {
                        return Some(after - needed);
                    }
                } else {
                    return Some(index + run - needed);
                }
            }
            index += run;
            continue;
        }
        index += 1;
    }
    None
}

fn underscore_can_open(chars: &[char], index: usize, start: usize) -> bool {
    index == start || !chars[index - 1].is_alphanumeric()
}

fn find_bracket_close(chars: &[char], open: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    while index < end {
        if chars[index] == '\\' && index + 1 < end && is_escapable(chars[index + 1]) {
            index += 2;
            continue;
        }
        match chars[index] {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

fn find_paren_close(chars: &[char], open: usize, end: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    while index < end {
        if chars[index] == '\\' && index + 1 < end && is_escapable(chars[index + 1]) {
            index += 2;
            continue;
        }
        match chars[index] {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn token_with_hidden_markers(
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    opener_start: usize,
    opener_end: usize,
    content_start: usize,
    content_end: usize,
    close_start: usize,
    close_end: usize,
    style: InlineStyle,
    link: Option<LinkData>,
) {
    let id = tokens.len();
    if content_end < content_start {
        return;
    }
    set_range_style(cells, opener_start, close_end, style);
    hide_range(cells, opener_start, opener_end, HideKind::Token(id), style);
    hide_range(cells, close_start, close_end, HideKind::Token(id), style);
    tokens.push(Token {
        raw_start: opener_start,
        raw_end: close_end,
        content_start,
        content_end,
        style,
        complete: true,
        link,
    });
}

fn parse_inline(
    chars: &[char],
    start: usize,
    end: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
    allow_links: bool,
) {
    let mut index = start;
    while index < end {
        if chars[index] == '\\'
            && index + 1 < end
            && is_escapable(chars[index + 1])
            && !escaped(chars, index, start)
        {
            let id = escapes.len();
            escapes.push((index, index + 2));
            cells[index].hide = Some(HideKind::Escape(id));
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            let run = run_length(chars, index, end, '`');
            if let Some(close) = closing_backtick_run(chars, index + run, end, run) {
                let style = InlineStyle::default().with_code();
                let content_start = index + run;
                let content_end = close;
                token_with_hidden_markers(
                    cells,
                    tokens,
                    index,
                    content_start,
                    content_start,
                    content_end,
                    close,
                    close + run,
                    style,
                    None,
                );
                index = close + run;
                continue;
            }
            index += run;
            continue;
        }
        if allow_links && chars[index] == '[' && !escaped(chars, index, start) {
            if let Some(label_close) = find_bracket_close(chars, index, end)
                && label_close + 1 < end
                && chars[label_close + 1] == '('
                && let Some(paren_close) = find_paren_close(chars, label_close + 1, end)
            {
                let destination: String = chars[label_close + 2..paren_close].iter().collect();
                let destination = destination.trim().to_string();
                if !destination.is_empty() {
                    let style = InlineStyle::default().with_link();
                    let id = tokens.len();
                    let label_start = index + 1;
                    let label_end = label_close;
                    token_with_hidden_markers(
                        cells,
                        tokens,
                        index,
                        label_start,
                        label_start,
                        label_end,
                        label_close,
                        paren_close + 1,
                        style,
                        Some(LinkData {
                            destination,
                            label_start,
                            label_end,
                        }),
                    );
                    // Hide the destination and the remaining `](` syntax.
                    hide_range(
                        cells,
                        label_close,
                        paren_close + 1,
                        HideKind::Token(id),
                        style,
                    );
                    parse_inline(chars, label_start, label_end, cells, tokens, escapes, false);
                    index = paren_close + 1;
                    continue;
                }
            }
            index += 1;
            continue;
        }
        if chars[index] == '~' && index + 1 < end && chars[index + 1] == '~' {
            if let Some(close) = find_emphasis_close(chars, index + 2, end, '~', 2) {
                let style = InlineStyle::default().with_strike();
                token_with_hidden_markers(
                    cells,
                    tokens,
                    index,
                    index + 2,
                    index + 2,
                    close,
                    close,
                    close + 2,
                    style,
                    None,
                );
                parse_inline(chars, index + 2, close, cells, tokens, escapes, allow_links);
                index = close + 2;
                continue;
            }
            let mut content_end = end;
            if content_end > index + 3 && chars[content_end - 1] == '~' {
                content_end -= 1;
            }
            let style = InlineStyle::default().with_strike();
            set_range_style(cells, index + 2, content_end, style);
            parse_inline(
                chars,
                index + 2,
                content_end,
                cells,
                tokens,
                escapes,
                allow_links,
            );
            index = end;
            continue;
        }
        if chars[index] == '*' || chars[index] == '_' {
            let delim = chars[index];
            if delim == '_' && !underscore_can_open(chars, index, start) {
                index += 1;
                continue;
            }
            let run = run_length(chars, index, end, delim);
            if run >= 3
                && let Some(close) = find_emphasis_close(chars, index + 3, end, delim, 3)
            {
                let style = InlineStyle::default().with_bold().with_italic();
                token_with_hidden_markers(
                    cells,
                    tokens,
                    index,
                    index + 3,
                    index + 3,
                    close,
                    close,
                    close + 3,
                    style,
                    None,
                );
                parse_inline(chars, index + 3, close, cells, tokens, escapes, allow_links);
                index = close + 3;
                continue;
            }
            if run >= 2 {
                if let Some(close) = find_emphasis_close(chars, index + 2, end, delim, 2)
                    && close > index + 2
                {
                    let style = InlineStyle::default().with_bold();
                    token_with_hidden_markers(
                        cells,
                        tokens,
                        index,
                        index + 2,
                        index + 2,
                        close,
                        close,
                        close + 2,
                        style,
                        None,
                    );
                    parse_inline(chars, index + 2, close, cells, tokens, escapes, allow_links);
                    index = close + 2;
                    continue;
                }
                // Leave one unmatched opener literal so a remaining single
                // delimiter can pair with a closer or apply partial styling.
                index += 1;
                continue;
            }
            if let Some(close) = find_emphasis_close(chars, index + 1, end, delim, 1)
                && close > index + 1
            {
                let style = InlineStyle::default().with_italic();
                token_with_hidden_markers(
                    cells,
                    tokens,
                    index,
                    index + 1,
                    index + 1,
                    close,
                    close,
                    close + 1,
                    style,
                    None,
                );
                parse_inline(chars, index + 1, close, cells, tokens, escapes, allow_links);
                index = close + 1;
                continue;
            }
            // Unmatched single marker stays visible with partial styling.
            let style = InlineStyle::default().with_italic();
            set_range_style(cells, index + 1, end, style);
            parse_inline(chars, index + 1, end, cells, tokens, escapes, allow_links);
            index = end;
            continue;
        }
        index += 1;
    }
}

fn simple_plain_line(raw_line: &str) -> bool {
    let mut first_non_space = None;
    for ch in raw_line.chars() {
        if first_non_space.is_none() && !ch.is_whitespace() {
            first_non_space = Some(ch);
        }
        if matches!(
            ch,
            '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '#' | '>' | '-' | '+' | '!'
        ) {
            return false;
        }
    }
    !matches!(first_non_space, Some(ch) if ch.is_ascii_digit())
}

impl ParsedLine {
    /// Parse one raw logical line with its incoming fenced-code context.
    pub fn parse(raw_line: &str, ctx: BlockContext) -> Self {
        let trimmed_start = raw_line.trim_start();
        let len = raw_line.chars().count();
        let mut tokens = Vec::new();
        let mut escapes = Vec::new();
        let mut checkbox = None;
        let mut context_after = ctx;

        if ctx.in_code {
            if trimmed_start.starts_with("```") {
                let mut cells = blank_cells(len);
                for cell in &mut cells {
                    cell.hide = Some(HideKind::BlockMarker);
                }
                context_after.in_code = false;
                return Self {
                    raw_char_len: len,
                    block: BlockKind::CodeFence(FenceKind::Close),
                    content_start: len,
                    has_block_marker: true,
                    cells,
                    tokens,
                    escapes,
                    checkbox,
                    context_after,
                };
            }
            return Self {
                raw_char_len: len,
                block: BlockKind::CodeBlockLine,
                content_start: 0,
                has_block_marker: false,
                cells: Vec::new(),
                tokens,
                escapes,
                checkbox,
                context_after: BlockContext { in_code: true },
            };
        }

        if trimmed_start.starts_with("```") {
            let mut cells = blank_cells(len);
            for cell in &mut cells {
                cell.hide = Some(HideKind::BlockMarker);
            }
            context_after.in_code = true;
            return Self {
                raw_char_len: len,
                block: BlockKind::CodeFence(FenceKind::Open),
                content_start: len,
                has_block_marker: true,
                cells,
                tokens,
                escapes,
                checkbox,
                context_after,
            };
        }

        if crate::images::parse_image_line(raw_line).is_some() {
            return Self {
                raw_char_len: len,
                block: BlockKind::Image,
                content_start: 0,
                has_block_marker: false,
                cells: Vec::new(),
                tokens,
                escapes,
                checkbox,
                context_after,
            };
        }

        if simple_plain_line(raw_line) {
            return Self {
                raw_char_len: len,
                block: BlockKind::Paragraph,
                content_start: 0,
                has_block_marker: false,
                cells: Vec::new(),
                tokens,
                escapes,
                checkbox,
                context_after,
            };
        }

        let chars: Vec<char> = raw_line.chars().collect();
        let mut cells = blank_cells(len);
        let leading_spaces = chars.iter().take_while(|ch| **ch == ' ').count();
        // Blockquote prefix, supporting repeated `>` nesting.
        let mut quote_index = leading_spaces;
        let mut quote_level = 0usize;
        while quote_index < len && chars[quote_index] == '>' {
            quote_level += 1;
            quote_index += 1;
            if quote_index < len && chars[quote_index] == ' ' {
                quote_index += 1;
            }
        }
        if quote_level > 0 {
            let marker_end = quote_index;
            for cell in cells.iter_mut().take(marker_end) {
                cell.hide = Some(HideKind::BlockMarker);
            }
            parse_inline(
                &chars,
                marker_end,
                len,
                &mut cells,
                &mut tokens,
                &mut escapes,
                true,
            );
            return Self {
                raw_char_len: len,
                block: BlockKind::Quote { level: quote_level },
                content_start: marker_end,
                has_block_marker: true,
                cells,
                tokens,
                escapes,
                checkbox,
                context_after,
            };
        }

        // ATX heading.
        if leading_spaces <= 3 && quote_index < len && chars[quote_index] == '#' {
            let hashes = run_length(&chars, quote_index, len, '#');
            if (1..=6).contains(&hashes) {
                let after = quote_index + hashes;
                if after == len || chars[after] == ' ' || chars[after] == '\t' {
                    let mut marker_end = after;
                    if marker_end < len && chars[marker_end] == ' ' {
                        marker_end += 1;
                    }
                    for cell in cells.iter_mut().take(marker_end) {
                        cell.hide = Some(HideKind::BlockMarker);
                    }
                    parse_inline(
                        &chars,
                        marker_end,
                        len,
                        &mut cells,
                        &mut tokens,
                        &mut escapes,
                        true,
                    );
                    return Self {
                        raw_char_len: len,
                        block: BlockKind::Heading(hashes as u8),
                        content_start: marker_end,
                        has_block_marker: true,
                        cells,
                        tokens,
                        escapes,
                        checkbox,
                        context_after,
                    };
                }
            }
        }

        // Unordered and ordered lists including task-list checkboxes.
        let list_level = (leading_spaces / 2).min(5);
        if leading_spaces < len {
            let marker = chars[leading_spaces];
            let unordered = matches!(marker, '-' | '*' | '+');
            if unordered
                && leading_spaces + 1 < len
                && (chars[leading_spaces + 1] == ' ' || chars[leading_spaces + 1] == '\t')
            {
                let after_bullet = leading_spaces + 2;
                let checkbox_at = after_bullet;
                if checkbox_at + 2 < len
                    && chars[checkbox_at] == '['
                    && chars[checkbox_at + 2] == ']'
                    && matches!(chars[checkbox_at + 1], ' ' | 'x' | 'X')
                    && (checkbox_at + 3 == len
                        || chars[checkbox_at + 3] == ' '
                        || chars[checkbox_at + 3] == '\t')
                {
                    let checked = matches!(chars[checkbox_at + 1], 'x' | 'X');
                    let mut marker_end = checkbox_at + 3;
                    if marker_end < len && chars[marker_end] == ' ' {
                        marker_end += 1;
                    }
                    for cell in cells.iter_mut().take(marker_end) {
                        cell.hide = Some(HideKind::BlockMarker);
                    }
                    checkbox = Some(CheckboxInfo {
                        checked,
                        toggle_char: checkbox_at + 1,
                        marker_start: 0,
                        marker_end,
                    });
                    parse_inline(
                        &chars,
                        marker_end,
                        len,
                        &mut cells,
                        &mut tokens,
                        &mut escapes,
                        true,
                    );
                    return Self {
                        raw_char_len: len,
                        block: BlockKind::Checkbox {
                            checked,
                            level: list_level,
                        },
                        content_start: marker_end,
                        has_block_marker: true,
                        cells,
                        tokens,
                        escapes,
                        checkbox,
                        context_after,
                    };
                }
                let marker_end = (leading_spaces + 2).min(len);
                for cell in cells.iter_mut().take(marker_end) {
                    cell.hide = Some(HideKind::BlockMarker);
                }
                parse_inline(
                    &chars,
                    marker_end,
                    len,
                    &mut cells,
                    &mut tokens,
                    &mut escapes,
                    true,
                );
                return Self {
                    raw_char_len: len,
                    block: BlockKind::List {
                        ordered: false,
                        number: 0,
                        level: list_level,
                    },
                    content_start: marker_end,
                    has_block_marker: true,
                    cells,
                    tokens,
                    escapes,
                    checkbox,
                    context_after,
                };
            }
            if marker.is_ascii_digit() {
                let mut digits_end = leading_spaces;
                while digits_end < len && chars[digits_end].is_ascii_digit() {
                    digits_end += 1;
                }
                if digits_end < len
                    && matches!(chars[digits_end], '.' | ')')
                    && digits_end + 1 < len
                    && (chars[digits_end + 1] == ' ' || chars[digits_end + 1] == '\t')
                {
                    let number: u32 = chars[leading_spaces..digits_end]
                        .iter()
                        .collect::<String>()
                        .parse()
                        .unwrap_or(1);
                    let marker_end = digits_end + 2;
                    for cell in cells.iter_mut().take(marker_end) {
                        cell.hide = Some(HideKind::BlockMarker);
                    }
                    parse_inline(
                        &chars,
                        marker_end,
                        len,
                        &mut cells,
                        &mut tokens,
                        &mut escapes,
                        true,
                    );
                    return Self {
                        raw_char_len: len,
                        block: BlockKind::List {
                            ordered: true,
                            number,
                            level: list_level,
                        },
                        content_start: marker_end,
                        has_block_marker: true,
                        cells,
                        tokens,
                        escapes,
                        checkbox,
                        context_after,
                    };
                }
            }
        }

        parse_inline(&chars, 0, len, &mut cells, &mut tokens, &mut escapes, true);
        Self {
            raw_char_len: len,
            block: BlockKind::Paragraph,
            content_start: 0,
            has_block_marker: false,
            cells,
            tokens,
            escapes,
            checkbox,
            context_after,
        }
    }

    /// Derive view-only reveal flags for a cursor and selection.
    pub fn reveal_for(
        &self,
        line_start: usize,
        cursor: usize,
        selection: Option<(usize, usize)>,
    ) -> LineReveal {
        let line_end = line_start + self.raw_char_len;
        let mut tokens = vec![false; self.tokens.len()];
        for (index, token) in self.tokens.iter().enumerate() {
            if !token.complete {
                continue;
            }
            let start = line_start + token.raw_start;
            let end = line_start + token.raw_end;
            let cursor_inside = cursor > start && cursor < end;
            let selected =
                selection.is_some_and(|(sel_start, sel_end)| sel_start < end && sel_end > start);
            tokens[index] = cursor_inside || selected;
        }
        let mut escapes = vec![false; self.escapes.len()];
        for (index, (start, end)) in self.escapes.iter().enumerate() {
            let start = line_start + *start;
            let end = line_start + *end;
            let adjacent = cursor >= start && cursor <= end;
            let selected =
                selection.is_some_and(|(sel_start, sel_end)| sel_start <= end && sel_end >= start);
            escapes[index] = adjacent || selected;
        }
        let block = if self.has_block_marker {
            let marker_end = if self.block.is_fence() {
                line_end
            } else {
                line_start + self.content_start
            };
            (cursor > line_start && cursor <= marker_end)
                || selection.is_some_and(|(sel_start, sel_end)| {
                    sel_start < marker_end && sel_end > line_start
                })
        } else {
            false
        };
        LineReveal {
            block,
            tokens,
            escapes,
        }
    }

    /// Project the parsed line into displayed characters and mappings.
    pub fn project(&self, raw_line: &str, reveal: &LineReveal) -> DisplayLine {
        if self.cells.is_empty() {
            return DisplayLine {
                text: raw_line.to_string(),
                spans: Vec::new(),
                raw_to_disp: None,
                disp_to_raw: None,
                raw_char_len: self.raw_char_len,
                block: self.block,
                marker_hidden: false,
                links: Vec::new(),
                checkbox: None,
            };
        }
        let chars: Vec<char> = raw_line.chars().collect();
        let raw_len = chars.len().min(self.raw_char_len);
        let has_hidden = self.cells.iter().any(|cell| cell.hide.is_some());
        let mut raw_to_disp = has_hidden.then(|| Vec::with_capacity(raw_len + 1));
        let mut disp_to_raw = has_hidden.then(|| Vec::with_capacity(raw_len + 1));
        let mut text = String::with_capacity(raw_line.len());
        let mut spans: Vec<DisplaySpan> = Vec::new();
        let mut hidden_marker = false;
        let mut visible_count = 0usize;
        for (raw_index, &raw_char) in chars.iter().take(raw_len).enumerate() {
            if let Some(map) = raw_to_disp.as_mut() {
                map.push(visible_count);
            }
            let cell = &self.cells[raw_index];
            let visible = match cell.hide {
                None => true,
                Some(HideKind::Always) => false,
                Some(HideKind::BlockMarker) => {
                    let shown = reveal.block;
                    if !shown {
                        hidden_marker = true;
                    }
                    shown
                }
                Some(HideKind::Token(token)) => reveal.tokens.get(token).copied().unwrap_or(false),
                Some(HideKind::Escape(index)) => {
                    reveal.escapes.get(index).copied().unwrap_or(false)
                }
            };
            if visible {
                text.push(raw_char);
                if let Some(last) = spans.last_mut()
                    && last.style == cell.style
                    && last.end == visible_count
                {
                    last.end = visible_count + 1;
                } else {
                    spans.push(DisplaySpan {
                        start: visible_count,
                        end: visible_count + 1,
                        style: cell.style,
                    });
                }
                if let Some(map) = disp_to_raw.as_mut() {
                    map.push(raw_index);
                }
                visible_count += 1;
            }
        }
        if let Some(map) = raw_to_disp.as_mut() {
            map.push(visible_count);
        }
        if let Some(map) = disp_to_raw.as_mut() {
            map.push(raw_len);
        }

        let mut links = Vec::new();
        if let Some(map) = disp_to_raw.as_ref() {
            for token in &self.tokens {
                let Some(link) = &token.link else {
                    continue;
                };
                let mut start = None;
                let mut end = None;
                for (disp_index, raw_index) in map.iter().enumerate().take(visible_count) {
                    if *raw_index >= link.label_start && *raw_index < link.label_end {
                        start.get_or_insert(disp_index);
                        end = Some(disp_index + 1);
                    }
                }
                if let (Some(disp_start), Some(disp_end)) = (start, end) {
                    links.push(LinkHit {
                        disp_start,
                        disp_end,
                        destination: link.destination.clone(),
                    });
                }
            }
        }

        let checkbox = self.checkbox.and_then(|info| {
            let marker_hidden = self
                .cells
                .iter()
                .take(info.marker_end)
                .any(|cell| cell.hide == Some(HideKind::BlockMarker))
                && !reveal.block;
            marker_hidden.then_some(info)
        });

        DisplayLine {
            text,
            spans,
            raw_to_disp,
            disp_to_raw,
            raw_char_len: self.raw_char_len,
            block: self.block,
            marker_hidden: hidden_marker,
            links,
            checkbox,
        }
    }

    /// Literal display projection used when image resolution falls back.
    pub fn literal_projection(raw_line: &str) -> DisplayLine {
        let len = raw_line.chars().count();
        DisplayLine {
            text: raw_line.to_string(),
            spans: Vec::new(),
            raw_to_disp: None,
            disp_to_raw: None,
            raw_char_len: len,
            block: BlockKind::Image,
            marker_hidden: false,
            links: Vec::new(),
            checkbox: None,
        }
    }
}

/// First-line title text with leading heading markers and emphasis stripped.
pub fn display_title(text: &str) -> String {
    let line = match text.find('\n') {
        Some(index) => &text[..index],
        None => text,
    };
    let trimmed = line.trim();
    let without_heading = {
        let leading = trimmed.len() - trimmed.trim_start_matches(' ').len();
        let rest = &trimmed[leading..];
        let hashes = rest.chars().take_while(|ch| *ch == '#').count();
        if (1..=6).contains(&hashes) {
            let after = &rest[hashes..];
            if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
                after.trim_start()
            } else {
                trimmed
            }
        } else {
            trimmed
        }
    };
    let parsed = ParsedLine::parse(without_heading, BlockContext::default());
    parsed
        .project(without_heading, &LineReveal::default())
        .text
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_project(line: &str, cursor: usize) -> (ParsedLine, DisplayLine) {
        let parsed = ParsedLine::parse(line, BlockContext::default());
        let reveal = parsed.reveal_for(0, cursor, None);
        let display = parsed.project(line, &reveal);
        (parsed, display)
    }

    #[test]
    fn bold_delimiters_hide_outside_and_reveal_inside() {
        let (parsed, display) = parse_project("**foo**", 7);
        assert_eq!(display.text, "foo");
        assert_eq!(display.spans.len(), 1);
        assert!(display.spans[0].style.bold);
        assert_eq!(display.raw_to_display(0), 0);
        assert_eq!(display.raw_to_display(2), 0);
        assert_eq!(display.raw_to_display(7), 3);
        assert_eq!(display.display_to_raw(0), 2);
        assert_eq!(display.display_to_raw(3), 7);
        assert!(parsed.cells[0].hide.is_some());

        let (_, revealed) = parse_project("**foo**", 4);
        assert_eq!(revealed.text, "**foo**");
        assert!(revealed.spans.iter().any(|span| span.style.bold));
    }

    #[test]
    fn partial_emphasis_resolves_inner_pair_and_keeps_unmatched_marker() {
        let (parsed, display) = parse_project("**foo*", 0);
        assert_eq!(display.text, "*foo");
        assert_eq!(parsed.tokens.len(), 1);
        assert_eq!(display.raw_to_display(0), 0);
        assert_eq!(display.raw_to_display(1), 1);
        assert_eq!(display.raw_to_display(6), 4);
        assert_eq!(display.display_to_raw(0), 0);
        assert_eq!(display.display_to_raw(1), 2);
        assert_eq!(display.display_to_raw(4), 6);
        assert!(
            display
                .spans
                .iter()
                .any(|span| span.style.italic && span.start == 1 && span.end == 4)
        );
        assert!(!display.spans.iter().any(|span| span.style.bold));

        let (_, revealed) = parse_project("**foo*", 3);
        assert_eq!(revealed.text, "**foo*");
        assert!(revealed.spans.iter().any(|span| span.style.italic));

        let (_, no_close) = parse_project("**foo", 0);
        assert_eq!(no_close.text, "**foo");
        assert!(no_close.spans.iter().any(|span| span.style.italic));

        let (_, nested_partial) = parse_project("***foo*", 0);
        assert_eq!(nested_partial.text, "**foo");
        assert!(
            nested_partial
                .spans
                .iter()
                .any(|span| span.style.italic && span.start == 2 && span.end == 5)
        );

        let (_, partial_strike) = parse_project("~~cut~", 0);
        assert_eq!(partial_strike.text, "~~cut~");
        assert!(
            partial_strike
                .spans
                .iter()
                .any(|span| span.style.strike && span.start == 2 && span.end == 5)
        );
    }

    #[test]
    fn italic_bold_bolditalic_strike_and_code_spans_parse_and_hide() {
        let (_, display) = parse_project("*it* ***both*** ~~cut~~ `**raw**`", 0);
        assert_eq!(display.text, "it both cut **raw**");
        let styles: Vec<InlineStyle> = display
            .text
            .chars()
            .map(|_| InlineStyle::default())
            .collect();
        let _ = styles;
        let mut flags = Vec::new();
        for index in 0..display.text.chars().count() {
            flags.push(
                display
                    .spans
                    .iter()
                    .find(|span| index >= span.start && index < span.end)
                    .map(|span| span.style)
                    .unwrap_or_default(),
            );
        }
        assert!(flags[0].italic && !flags[0].bold);
        assert!(flags[3].bold && flags[3].italic);
        assert!(flags[8].strike);
        assert!(flags[12].code);
        assert!(!flags[12].bold, "code span suppresses inner parsing");
    }

    #[test]
    fn backslash_escapes_suppress_inner_parsing_and_reveal_adjacent() {
        let (_, display) = parse_project(r"\*not italic\*", 6);
        assert_eq!(display.text, "*not italic*");
        assert!(display.spans.iter().all(|span| !span.style.italic));
        let (_, adjacent) = parse_project(r"\*not italic\*", 0);
        assert_eq!(adjacent.text, "\\*not italic*");
    }

    #[test]
    fn escaped_sequences_reveal_raw_syntax_and_map_every_raw_char() {
        for raw in [r"\*", r"\_", r"\\", r"\["] {
            let parsed = ParsedLine::parse(raw, BlockContext::default());
            assert_eq!(parsed.escapes, vec![(0, 2)]);
            for cursor in 0..=2 {
                let display = parsed.project(raw, &parsed.reveal_for(0, cursor, None));
                assert_eq!(display.text, raw, "cursor {cursor} reveals {raw:?}");
                assert_eq!(display.raw_to_display(0), 0);
                assert_eq!(display.raw_to_display(1), 1);
                assert_eq!(display.raw_to_display(2), 2);
                assert_eq!(display.display_to_raw(0), 0);
                assert_eq!(display.display_to_raw(1), 1);
                assert_eq!(display.display_to_raw(2), 2);
            }
            let hidden = parsed.project(raw, &parsed.reveal_for(0, 3, None));
            let literal: String = raw.chars().skip(1).collect();
            assert_eq!(hidden.text, literal, "away renders literal {raw:?}");
            assert_eq!(hidden.raw_to_display(0), 0);
            assert_eq!(hidden.raw_to_display(1), 0);
            assert_eq!(hidden.raw_to_display(2), 1);
            assert_eq!(hidden.display_to_raw(0), 1);
            assert_eq!(hidden.display_to_raw(1), 2);
            let selected = parsed.project(raw, &parsed.reveal_for(0, 3, Some((0, 1))));
            assert_eq!(selected.text, raw);
            let adjacent = parsed.project(raw, &parsed.reveal_for(0, 3, Some((2, 2))));
            assert_eq!(adjacent.text, raw);
        }
    }

    #[test]
    fn headings_lists_quotes_fences_and_checkboxes_project_blocks() {
        let mut ctx = BlockContext::default();
        let heading = ParsedLine::parse("## Title", ctx);
        assert_eq!(heading.block, BlockKind::Heading(2));
        let display = heading.project("## Title", &heading.reveal_for(0, 8, None));
        assert_eq!(display.text, "Title");
        assert!(display.marker_hidden);
        let revealed = heading.project("## Title", &heading.reveal_for(0, 1, None));
        assert_eq!(revealed.text, "## Title");

        let item = ParsedLine::parse("- item", ctx);
        assert!(matches!(item.block, BlockKind::List { ordered: false, .. }));
        assert_eq!(
            item.project("- item", &item.reveal_for(0, 6, None)).text,
            "item"
        );
        let ordered = ParsedLine::parse("3. third", ctx);
        assert!(matches!(
            ordered.block,
            BlockKind::List {
                ordered: true,
                number: 3,
                ..
            }
        ));
        assert_eq!(
            ordered
                .project("3. third", &ordered.reveal_for(0, 8, None))
                .text,
            "third"
        );
        let quote = ParsedLine::parse("> quoted", ctx);
        assert_eq!(quote.block, BlockKind::Quote { level: 1 });
        assert_eq!(
            quote
                .project("> quoted", &quote.reveal_for(0, 8, None))
                .text,
            "quoted"
        );

        let checkbox = ParsedLine::parse("- [ ] task", ctx);
        assert!(matches!(
            checkbox.block,
            BlockKind::Checkbox { checked: false, .. }
        ));
        let box_display = checkbox.project("- [ ] task", &checkbox.reveal_for(0, 10, None));
        assert_eq!(box_display.text, "task");
        let info = box_display.checkbox.expect("checkbox hit info");
        assert!(!info.checked);
        assert_eq!(info.toggle_char, 3);

        let fence = ParsedLine::parse("```rust", ctx);
        assert!(matches!(fence.block, BlockKind::CodeFence(FenceKind::Open)));
        assert_eq!(
            fence
                .project("```rust", &fence.reveal_for(0, 99, None))
                .text,
            ""
        );
        assert_eq!(
            fence.project("```rust", &fence.reveal_for(0, 7, None)).text,
            "```rust"
        );
        ctx = fence.context_after;
        assert!(ctx.in_code);
        let inside = ParsedLine::parse("- **not bold** ![a](b.png)", ctx);
        assert_eq!(inside.block, BlockKind::CodeBlockLine);
        assert_eq!(
            inside
                .project("- **not bold** ![a](b.png)", &inside.reveal_for(0, 0, None))
                .text,
            "- **not bold** ![a](b.png)"
        );
        assert!(inside.tokens.is_empty());
        let close = ParsedLine::parse("```", ctx);
        assert!(matches!(
            close.block,
            BlockKind::CodeFence(FenceKind::Close)
        ));
        assert!(!close.context_after.in_code);
    }

    #[test]
    fn link_projects_label_and_bounds_and_safe_targets_are_allowlisted() {
        let (parsed, display) = parse_project("see [docs](https://example.com/a) now", 0);
        assert_eq!(display.text, "see docs now");
        assert_eq!(display.links.len(), 1);
        assert_eq!(display.links[0].disp_start, 4);
        assert_eq!(display.links[0].disp_end, 8);
        assert_eq!(display.links[0].destination, "https://example.com/a");
        assert!(parsed.tokens[0].link.is_some());
        assert!(safe_link_target("https://example.com").is_some());
        assert!(safe_link_target("mailto:a@b.c").is_some());
        assert!(safe_link_target("javascript:alert(1)").is_none());
        assert!(safe_link_target("data:text/html,x").is_none());
        assert!(safe_link_target("file:///etc/passwd").is_none());
    }

    #[test]
    fn selection_overlap_reveals_token_and_title_strips_markdown() {
        let parsed = ParsedLine::parse("hello **world**", BlockContext::default());
        let reveal = parsed.reveal_for(0, 0, Some((7, 9)));
        assert!(reveal.tokens[0]);
        let reveal = parsed.reveal_for(0, 0, None);
        assert!(!reveal.tokens[0]);
        assert_eq!(display_title("## **Hello** `world`"), "Hello world");
        assert_eq!(display_title("# Plain #"), "Plain #");
        assert_eq!(display_title("no heading"), "no heading");
    }

    #[test]
    fn image_syntax_is_a_block_only_outside_code() {
        let parsed = ParsedLine::parse("![pic](pic.png)", BlockContext::default());
        assert_eq!(parsed.block, BlockKind::Image);
        let code = ParsedLine::parse("![pic](pic.png)", BlockContext { in_code: true });
        assert_eq!(code.block, BlockKind::CodeBlockLine);
    }

    #[test]
    fn plain_line_fast_path_omits_cells_spans_and_mapping_vectors() {
        let line = "plain words 123 and more";
        let parsed = ParsedLine::parse(line, BlockContext::default());
        assert!(parsed.cells.is_empty());
        assert!(parsed.tokens.is_empty());
        let display = parsed.project(line, &LineReveal::default());
        assert_eq!(display.text, line);
        assert!(display.spans.is_empty());
        assert!(display.raw_to_disp.is_none());
        assert!(display.disp_to_raw.is_none());
        assert_eq!(display.raw_to_display(5), 5);
        assert_eq!(display.display_to_raw(5), 5);
        assert_eq!(display.byte_spans(), Vec::new());
    }
}
