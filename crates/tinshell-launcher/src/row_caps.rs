//! Card width budget and per-kind description line counts.

/// Horizontal padding of the card's main box, both sides.
pub const MAIN_PAD: f64 = 12.0;

/// Row chrome: match padding, icon, spacing and prime-run button.
pub const ROW_CHROME: f64 = 100.0;

/// Approximate character width of the title label at 12px.
pub const CAP_PX_TITLE: f64 = 7.23;

/// Approximate character width of the description label at 10px.
pub const CAP_PX_DESC: f64 = 6.01;

/// Smallest character cap a label gets.
pub const MIN_CAP_CHARS: usize = 4;

/// Description lines available to an ordinary row.
pub const DESC_LINES_ROW: usize = 1;

/// Description lines available to a preview row.
pub const DESC_LINES_PREVIEW: usize = 4;

/// Pixels a row's text may occupy inside a card this wide.
pub fn text_budget(card_width: f64, chrome: f64) -> f64 {
    card_width - MAIN_PAD - chrome
}

/// Character cap for a label at this width and per-character width.
pub fn cap_chars(budget: f64, px_per_char: f64) -> usize {
    ((budget / px_per_char).floor().max(0.0) as usize).max(MIN_CAP_CHARS)
}

/// Description lines a row of this kind may use.
pub fn description_lines(preview: bool) -> usize {
    if preview {
        DESC_LINES_PREVIEW
    } else {
        DESC_LINES_ROW
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_follow_the_card_budget() {
        assert_eq!(text_budget(384.0, ROW_CHROME), 272.0);
        assert_eq!(cap_chars(272.0, CAP_PX_TITLE), 37);
        assert_eq!(cap_chars(272.0, CAP_PX_DESC), 45);
        assert_eq!(cap_chars(1.0, CAP_PX_DESC), MIN_CAP_CHARS);
        assert_eq!(description_lines(false), 1);
        assert_eq!(description_lines(true), 4);
    }
}
