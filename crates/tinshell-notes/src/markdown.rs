//! Pure per-line Markdown parsing and view projection for the note editor.
//! Turns one raw line and fenced-code context into block metadata, styled
//! cells, hidden delimiter ranges and raw/display mappings over raw text.

/// Inline style flags applied to parsed characters.
mod inline;

pub use self::inline::safe_link_target;
pub(crate) use self::inline::*;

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

fn parse_quote_line(
    chars: &[char],
    leading_spaces: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
) -> Option<(BlockKind, usize)> {
    let len = chars.len();
    let mut quote_index = leading_spaces;
    let mut quote_level = 0usize;
    while quote_index < len && chars[quote_index] == '>' {
        quote_level += 1;
        quote_index += 1;
        if quote_index < len && chars[quote_index] == ' ' {
            quote_index += 1;
        }
    }
    if quote_level == 0 {
        return None;
    }
    let marker_end = quote_index;
    for cell in cells.iter_mut().take(marker_end) {
        cell.hide = Some(HideKind::BlockMarker);
    }
    parse_inline(chars, marker_end, len, cells, tokens, escapes, true);
    Some((BlockKind::Quote { level: quote_level }, marker_end))
}

fn parse_heading_line(
    chars: &[char],
    leading_spaces: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
) -> Option<(BlockKind, usize)> {
    let len = chars.len();
    if leading_spaces > 3 || leading_spaces >= len || chars[leading_spaces] != '#' {
        return None;
    }
    let hashes = run_length(chars, leading_spaces, len, '#');
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let after = leading_spaces + hashes;
    if after != len && chars[after] != ' ' && chars[after] != '\t' {
        return None;
    }
    let mut marker_end = after;
    if marker_end < len && chars[marker_end] == ' ' {
        marker_end += 1;
    }
    for cell in cells.iter_mut().take(marker_end) {
        cell.hide = Some(HideKind::BlockMarker);
    }
    parse_inline(chars, marker_end, len, cells, tokens, escapes, true);
    Some((BlockKind::Heading(hashes as u8), marker_end))
}

fn parse_list_line(
    chars: &[char],
    leading_spaces: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
) -> Option<(BlockKind, usize, Option<CheckboxInfo>)> {
    let len = chars.len();
    if leading_spaces >= len {
        return None;
    }
    let list_level = (leading_spaces / 2).min(5);
    let marker = chars[leading_spaces];
    let unordered = matches!(marker, '-' | '*' | '+');
    if unordered
        && leading_spaces + 1 < len
        && (chars[leading_spaces + 1] == ' ' || chars[leading_spaces + 1] == '\t')
    {
        return parse_unordered_item(chars, leading_spaces, list_level, cells, tokens, escapes);
    }
    if marker.is_ascii_digit() {
        return parse_ordered_item(chars, leading_spaces, list_level, cells, tokens, escapes);
    }
    None
}

fn parse_unordered_item(
    chars: &[char],
    leading_spaces: usize,
    list_level: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
) -> Option<(BlockKind, usize, Option<CheckboxInfo>)> {
    let len = chars.len();
    let checkbox_at = leading_spaces + 2;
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
        hide_block_marker(cells, marker_end);
        let checkbox = Some(CheckboxInfo {
            checked,
            toggle_char: checkbox_at + 1,
            marker_start: 0,
            marker_end,
        });
        parse_inline(chars, marker_end, len, cells, tokens, escapes, true);
        return Some((
            BlockKind::Checkbox {
                checked,
                level: list_level,
            },
            marker_end,
            checkbox,
        ));
    }
    let marker_end = (leading_spaces + 2).min(len);
    hide_block_marker(cells, marker_end);
    parse_inline(chars, marker_end, len, cells, tokens, escapes, true);
    Some((
        BlockKind::List {
            ordered: false,
            number: 0,
            level: list_level,
        },
        marker_end,
        None,
    ))
}

fn parse_ordered_item(
    chars: &[char],
    leading_spaces: usize,
    list_level: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
) -> Option<(BlockKind, usize, Option<CheckboxInfo>)> {
    let len = chars.len();
    let mut digits_end = leading_spaces;
    while digits_end < len && chars[digits_end].is_ascii_digit() {
        digits_end += 1;
    }
    if digits_end >= len
        || !matches!(chars[digits_end], '.' | ')')
        || digits_end + 1 >= len
        || !(chars[digits_end + 1] == ' ' || chars[digits_end + 1] == '\t')
    {
        return None;
    }
    let number: u32 = chars[leading_spaces..digits_end]
        .iter()
        .collect::<String>()
        .parse()
        .unwrap_or(1);
    let marker_end = digits_end + 2;
    hide_block_marker(cells, marker_end);
    parse_inline(chars, marker_end, len, cells, tokens, escapes, true);
    Some((
        BlockKind::List {
            ordered: true,
            number,
            level: list_level,
        },
        marker_end,
        None,
    ))
}

fn hide_block_marker(cells: &mut [Cell], marker_end: usize) {
    for cell in cells.iter_mut().take(marker_end) {
        cell.hide = Some(HideKind::BlockMarker);
    }
}

fn parse_block_prefix(
    raw_line: &str,
    trimmed_start: &str,
    len: usize,
    ctx: BlockContext,
) -> Option<ParsedLine> {
    let tokens = Vec::new();
    let escapes = Vec::new();
    let checkbox = None;
    let mut context_after = ctx;

    if ctx.in_code {
        if trimmed_start.starts_with("```") {
            let mut cells = blank_cells(len);
            for cell in &mut cells {
                cell.hide = Some(HideKind::BlockMarker);
            }
            context_after.in_code = false;
            return Some(ParsedLine {
                raw_char_len: len,
                block: BlockKind::CodeFence(FenceKind::Close),
                content_start: len,
                has_block_marker: true,
                cells,
                tokens,
                escapes,
                checkbox,
                context_after,
            });
        }
        return Some(ParsedLine {
            raw_char_len: len,
            block: BlockKind::CodeBlockLine,
            content_start: 0,
            has_block_marker: false,
            cells: Vec::new(),
            tokens,
            escapes,
            checkbox,
            context_after: BlockContext { in_code: true },
        });
    }

    if trimmed_start.starts_with("```") {
        let mut cells = blank_cells(len);
        for cell in &mut cells {
            cell.hide = Some(HideKind::BlockMarker);
        }
        context_after.in_code = true;
        return Some(ParsedLine {
            raw_char_len: len,
            block: BlockKind::CodeFence(FenceKind::Open),
            content_start: len,
            has_block_marker: true,
            cells,
            tokens,
            escapes,
            checkbox,
            context_after,
        });
    }

    if crate::images::parse_image_line(raw_line).is_some() {
        return Some(ParsedLine {
            raw_char_len: len,
            block: BlockKind::Image,
            content_start: 0,
            has_block_marker: false,
            cells: Vec::new(),
            tokens,
            escapes,
            checkbox,
            context_after,
        });
    }

    if simple_plain_line(raw_line) {
        return Some(ParsedLine {
            raw_char_len: len,
            block: BlockKind::Paragraph,
            content_start: 0,
            has_block_marker: false,
            cells: Vec::new(),
            tokens,
            escapes,
            checkbox,
            context_after,
        });
    }

    None
}

fn parse_structured_line(raw_line: &str, len: usize, context_after: BlockContext) -> ParsedLine {
    let mut tokens = Vec::new();
    let mut escapes = Vec::new();
    let mut checkbox = None;
    let chars: Vec<char> = raw_line.chars().collect();
    let mut cells = blank_cells(len);
    let leading_spaces = chars.iter().take_while(|ch| **ch == ' ').count();
    if let Some((block, content_start)) = parse_quote_line(
        &chars,
        leading_spaces,
        &mut cells,
        &mut tokens,
        &mut escapes,
    ) {
        return ParsedLine {
            raw_char_len: len,
            block,
            content_start,
            has_block_marker: true,
            cells,
            tokens,
            escapes,
            checkbox,
            context_after,
        };
    }
    if let Some((block, content_start)) = parse_heading_line(
        &chars,
        leading_spaces,
        &mut cells,
        &mut tokens,
        &mut escapes,
    ) {
        return ParsedLine {
            raw_char_len: len,
            block,
            content_start,
            has_block_marker: true,
            cells,
            tokens,
            escapes,
            checkbox,
            context_after,
        };
    }
    if let Some((block, content_start, list_checkbox)) = parse_list_line(
        &chars,
        leading_spaces,
        &mut cells,
        &mut tokens,
        &mut escapes,
    ) {
        checkbox = list_checkbox;
        return ParsedLine {
            raw_char_len: len,
            block,
            content_start,
            has_block_marker: true,
            cells,
            tokens,
            escapes,
            checkbox,
            context_after,
        };
    }

    parse_inline(&chars, 0, len, &mut cells, &mut tokens, &mut escapes, true);
    ParsedLine {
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

impl ParsedLine {
    /// Parse one raw logical line with its incoming fenced-code context.
    pub fn parse(raw_line: &str, ctx: BlockContext) -> Self {
        let trimmed_start = raw_line.trim_start();
        let len = raw_line.chars().count();
        if let Some(block) = parse_block_prefix(raw_line, trimmed_start, len, ctx) {
            return block;
        }
        parse_structured_line(raw_line, len, ctx)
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
            let visible = cell_visible(cell.hide, reveal);
            if matches!(cell.hide, Some(HideKind::BlockMarker)) && !reveal.block {
                hidden_marker = true;
            }
            if visible {
                append_visible_char(
                    &mut text,
                    &mut spans,
                    disp_to_raw.as_mut(),
                    raw_index,
                    raw_char,
                    cell.style,
                    visible_count,
                );
                visible_count += 1;
            }
        }
        if let Some(map) = raw_to_disp.as_mut() {
            map.push(visible_count);
        }
        if let Some(map) = disp_to_raw.as_mut() {
            map.push(raw_len);
        }

        let links = self.projected_links(disp_to_raw.as_ref(), visible_count);
        let checkbox = self.projected_checkbox(reveal);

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

    fn projected_links(
        &self,
        disp_to_raw: Option<&Vec<usize>>,
        visible_count: usize,
    ) -> Vec<LinkHit> {
        let Some(map) = disp_to_raw else {
            return Vec::new();
        };
        let mut links = Vec::new();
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
        links
    }

    fn projected_checkbox(&self, reveal: &LineReveal) -> Option<CheckboxInfo> {
        let info = self.checkbox?;
        let marker_hidden = self
            .cells
            .iter()
            .take(info.marker_end)
            .any(|cell| cell.hide == Some(HideKind::BlockMarker))
            && !reveal.block;
        marker_hidden.then_some(info)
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

fn cell_visible(hide: Option<HideKind>, reveal: &LineReveal) -> bool {
    match hide {
        None => true,
        Some(HideKind::Always) => false,
        Some(HideKind::BlockMarker) => reveal.block,
        Some(HideKind::Token(token)) => reveal.tokens.get(token).copied().unwrap_or(false),
        Some(HideKind::Escape(index)) => reveal.escapes.get(index).copied().unwrap_or(false),
    }
}

fn append_visible_char(
    text: &mut String,
    spans: &mut Vec<DisplaySpan>,
    disp_to_raw: Option<&mut Vec<usize>>,
    raw_index: usize,
    raw_char: char,
    style: InlineStyle,
    visible_count: usize,
) {
    text.push(raw_char);
    if let Some(last) = spans.last_mut()
        && last.style == style
        && last.end == visible_count
    {
        last.end = visible_count + 1;
    } else {
        spans.push(DisplaySpan {
            start: visible_count,
            end: visible_count + 1,
            style,
        });
    }
    if let Some(map) = disp_to_raw {
        map.push(raw_index);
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
#[path = "markdown_tests.rs"]
mod tests;
