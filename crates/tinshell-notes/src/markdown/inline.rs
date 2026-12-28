//! Inline markdown token parsing and emphasis resolution.

use super::*;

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

pub(crate) fn blank_cells(len: usize) -> Vec<Cell> {
    vec![
        Cell {
            hide: None,
            style: InlineStyle::default(),
        };
        len
    ]
}

pub(crate) fn set_range_style(cells: &mut [Cell], start: usize, end: usize, style: InlineStyle) {
    let end = end.min(cells.len());
    for cell in cells.iter_mut().take(end).skip(start) {
        cell.style = cell.style.union(style);
    }
}

pub(crate) fn hide_range(
    cells: &mut [Cell],
    start: usize,
    end: usize,
    hide: HideKind,
    style: InlineStyle,
) {
    let end = end.min(cells.len());
    for cell in cells.iter_mut().take(end).skip(start) {
        cell.hide = Some(hide);
        cell.style = cell.style.union(style);
    }
}

pub(crate) fn run_length(chars: &[char], start: usize, end: usize, target: char) -> usize {
    let mut index = start;
    while index < end && chars[index] == target {
        index += 1;
    }
    index - start
}

pub(crate) fn escaped(chars: &[char], index: usize, start: usize) -> bool {
    let mut count = 0usize;
    let mut cursor = index;
    while cursor > start && chars[cursor - 1] == '\\' {
        count += 1;
        cursor -= 1;
    }
    count % 2 == 1
}

pub(crate) fn is_escapable(ch: char) -> bool {
    matches!(
        ch,
        '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '(' | ')' | '#' | '>' | '-' | '+' | '!' | '.'
    )
}

pub(crate) fn closing_backtick_run(
    chars: &[char],
    from: usize,
    end: usize,
    count: usize,
) -> Option<usize> {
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

pub(crate) fn skip_code_span(chars: &[char], index: usize, end: usize) -> usize {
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

pub(crate) fn find_emphasis_close(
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

pub(crate) fn underscore_can_open(chars: &[char], index: usize, start: usize) -> bool {
    index == start || !chars[index - 1].is_alphanumeric()
}

pub(crate) fn find_bracket_close(chars: &[char], open: usize, end: usize) -> Option<usize> {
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

pub(crate) fn find_paren_close(chars: &[char], open: usize, end: usize) -> Option<usize> {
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

#[derive(Clone, Copy)]
pub(crate) struct SpanMarkers {
    pub(crate) opener_start: usize,
    pub(crate) opener_end: usize,
    pub(crate) content_start: usize,
    pub(crate) content_end: usize,
    pub(crate) close_start: usize,
    pub(crate) close_end: usize,
}

pub(crate) fn token_with_hidden_markers(
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    markers: SpanMarkers,
    style: InlineStyle,
    link: Option<LinkData>,
) {
    let SpanMarkers {
        opener_start,
        opener_end,
        content_start,
        content_end,
        close_start,
        close_end,
    } = markers;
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

pub(crate) fn try_escape(
    chars: &[char],
    index: usize,
    end: usize,
    start: usize,
    cells: &mut [Cell],
    escapes: &mut Vec<(usize, usize)>,
) -> Option<usize> {
    if chars[index] != '\\'
        || index + 1 >= end
        || !is_escapable(chars[index + 1])
        || escaped(chars, index, start)
    {
        return None;
    }
    let id = escapes.len();
    escapes.push((index, index + 2));
    cells[index].hide = Some(HideKind::Escape(id));
    Some(index + 2)
}

pub(crate) fn try_code_span(
    chars: &[char],
    index: usize,
    end: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
) -> Option<usize> {
    if chars[index] != '`' {
        return None;
    }
    let run = run_length(chars, index, end, '`');
    if let Some(close) = closing_backtick_run(chars, index + run, end, run) {
        let style = InlineStyle::default().with_code();
        let content_start = index + run;
        token_with_hidden_markers(
            cells,
            tokens,
            SpanMarkers {
                opener_start: index,
                opener_end: content_start,
                content_start,
                content_end: close,
                close_start: close,
                close_end: close + run,
            },
            style,
            None,
        );
        return Some(close + run);
    }
    Some(index + run)
}

pub(crate) fn try_link_token(
    chars: &[char],
    index: usize,
    start: usize,
    end: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
) -> Option<usize> {
    if chars[index] != '[' || escaped(chars, index, start) {
        return None;
    }
    let label_close = find_bracket_close(chars, index, end)?;
    if label_close + 1 >= end || chars[label_close + 1] != '(' {
        return None;
    }
    let paren_close = find_paren_close(chars, label_close + 1, end)?;
    let destination: String = chars[label_close + 2..paren_close].iter().collect();
    let destination = destination.trim().to_string();
    if destination.is_empty() {
        return None;
    }
    let style = InlineStyle::default().with_link();
    let id = tokens.len();
    let label_start = index + 1;
    let label_end = label_close;
    token_with_hidden_markers(
        cells,
        tokens,
        SpanMarkers {
            opener_start: index,
            opener_end: label_start,
            content_start: label_start,
            content_end: label_end,
            close_start: label_close,
            close_end: paren_close + 1,
        },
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
    Some(paren_close + 1)
}

pub(crate) fn try_strike_token(
    chars: &[char],
    index: usize,
    end: usize,
    cells: &mut [Cell],
    tokens: &mut Vec<Token>,
    escapes: &mut Vec<(usize, usize)>,
    allow_links: bool,
) -> Option<usize> {
    if chars[index] != '~' || index + 1 >= end || chars[index + 1] != '~' {
        return None;
    }
    if let Some(close) = find_emphasis_close(chars, index + 2, end, '~', 2) {
        let style = InlineStyle::default().with_strike();
        token_with_hidden_markers(
            cells,
            tokens,
            SpanMarkers {
                opener_start: index,
                opener_end: index + 2,
                content_start: index + 2,
                content_end: close,
                close_start: close,
                close_end: close + 2,
            },
            style,
            None,
        );
        parse_inline(chars, index + 2, close, cells, tokens, escapes, allow_links);
        return Some(close + 2);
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
    Some(end)
}

pub(crate) struct EmphasisInput<'a> {
    pub(crate) chars: &'a [char],
    pub(crate) cells: &'a mut [Cell],
    pub(crate) tokens: &'a mut Vec<Token>,
    pub(crate) escapes: &'a mut Vec<(usize, usize)>,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) allow_links: bool,
}

pub(crate) fn try_emphasis_token(
    input: EmphasisInput<'_>,
    index: usize,
    delim: char,
) -> Option<usize> {
    let EmphasisInput {
        chars,
        cells,
        tokens,
        escapes,
        start,
        end,
        allow_links,
    } = input;
    if delim == '_' && !underscore_can_open(chars, index, start) {
        return Some(index + 1);
    }
    let run = run_length(chars, index, end, delim);
    if run >= 3
        && let Some(close) = find_emphasis_close(chars, index + 3, end, delim, 3)
    {
        let style = InlineStyle::default().with_bold().with_italic();
        token_with_hidden_markers(
            cells,
            tokens,
            SpanMarkers {
                opener_start: index,
                opener_end: index + 3,
                content_start: index + 3,
                content_end: close,
                close_start: close,
                close_end: close + 3,
            },
            style,
            None,
        );
        parse_inline(chars, index + 3, close, cells, tokens, escapes, allow_links);
        return Some(close + 3);
    }
    if run >= 2 {
        if let Some(close) = find_emphasis_close(chars, index + 2, end, delim, 2)
            && close > index + 2
        {
            let style = InlineStyle::default().with_bold();
            token_with_hidden_markers(
                cells,
                tokens,
                SpanMarkers {
                    opener_start: index,
                    opener_end: index + 2,
                    content_start: index + 2,
                    content_end: close,
                    close_start: close,
                    close_end: close + 2,
                },
                style,
                None,
            );
            parse_inline(chars, index + 2, close, cells, tokens, escapes, allow_links);
            return Some(close + 2);
        }
        // Leave one unmatched opener literal so a remaining single
        // delimiter can pair with a closer or apply partial styling.
        return Some(index + 1);
    }
    if let Some(close) = find_emphasis_close(chars, index + 1, end, delim, 1)
        && close > index + 1
    {
        let style = InlineStyle::default().with_italic();
        token_with_hidden_markers(
            cells,
            tokens,
            SpanMarkers {
                opener_start: index,
                opener_end: index + 1,
                content_start: index + 1,
                content_end: close,
                close_start: close,
                close_end: close + 1,
            },
            style,
            None,
        );
        parse_inline(chars, index + 1, close, cells, tokens, escapes, allow_links);
        return Some(close + 1);
    }
    // Unmatched single marker stays visible with partial styling.
    let style = InlineStyle::default().with_italic();
    set_range_style(cells, index + 1, end, style);
    parse_inline(chars, index + 1, end, cells, tokens, escapes, allow_links);
    Some(end)
}

pub(crate) fn parse_inline(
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
        if let Some(next) = try_escape(chars, index, end, start, cells, escapes) {
            index = next;
            continue;
        }
        if let Some(next) = try_code_span(chars, index, end, cells, tokens) {
            index = next;
            continue;
        }
        if allow_links
            && let Some(next) = try_link_token(chars, index, start, end, cells, tokens, escapes)
        {
            index = next;
            continue;
        }
        if let Some(next) = try_strike_token(chars, index, end, cells, tokens, escapes, allow_links)
        {
            index = next;
            continue;
        }
        if (chars[index] == '*' || chars[index] == '_')
            && let Some(next) = try_emphasis_token(
                EmphasisInput {
                    chars,
                    cells,
                    tokens,
                    escapes,
                    start,
                    end,
                    allow_links,
                },
                index,
                chars[index],
            )
        {
            index = next;
            continue;
        }
        index += 1;
    }
}
