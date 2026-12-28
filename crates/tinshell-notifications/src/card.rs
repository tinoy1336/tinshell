//! Notification card layout, copy-code detection and Cairo painting.

use tinshell_ui::{HeadlessSurface, RenderTarget, TextStyleWeight, UiError};

use crate::notifd::NotificationEntry;
use crate::paint::{Rect2, measure_text_width, measure_text_width_weight, wrap_text};
use crate::style::NotificationStyle;

/// Card geometry variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardVariant {
    Popup,
    Centre,
}

/// One rendered action button.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionButton {
    pub label: String,
    pub action_id: Option<String>,
    pub copy_code: Option<String>,
}

/// Placed action button.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionLayout {
    pub button: ActionButton,
    pub rect: Rect2,
}

/// Optional decoded-image metadata used by popup thumbnail layout.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CardImageOptions {
    pub popup_image_size: Option<(u32, u32)>,
    pub sender_image_present: bool,
}

/// Complete card geometry in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct CardLayout {
    pub entry_id: u32,
    pub card: Rect2,
    pub head: Rect2,
    pub header_icon: Rect2,
    pub app_name: Option<Rect2>,
    pub summary: Rect2,
    pub time: Rect2,
    pub close: Rect2,
    pub main: Rect2,
    pub sender_image: Option<Rect2>,
    pub text_box: Rect2,
    pub body: Rect2,
    pub progress: Option<Rect2>,
    pub body_image: Option<Rect2>,
    pub actions: Vec<ActionLayout>,
    pub variant: CardVariant,
}

impl CardLayout {
    /// Move every rectangle by `(dx, dy)`.
    pub fn shifted(mut self, dx: f64, dy: f64) -> Self {
        self.card = self.card.shifted(dx, dy);
        self.head = self.head.shifted(dx, dy);
        self.header_icon = self.header_icon.shifted(dx, dy);
        self.app_name = self.app_name.map(|rect| rect.shifted(dx, dy));
        self.summary = self.summary.shifted(dx, dy);
        self.time = self.time.shifted(dx, dy);
        self.close = self.close.shifted(dx, dy);
        self.main = self.main.shifted(dx, dy);
        self.sender_image = self.sender_image.map(|rect| rect.shifted(dx, dy));
        self.text_box = self.text_box.shifted(dx, dy);
        self.body = self.body.shifted(dx, dy);
        self.progress = self.progress.map(|rect| rect.shifted(dx, dy));
        self.body_image = self.body_image.map(|rect| rect.shifted(dx, dy));
        for action in &mut self.actions {
            action.rect = action.rect.shifted(dx, dy);
        }
        self
    }
}

/// Interaction and animation state of one card frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardVisualState {
    pub hovered_action: Option<usize>,
    pub close_hovered: bool,
    pub row_hovered: bool,
    pub selected: bool,
    pub opacity: f64,
    pub translate_x: f64,
    pub translate_y: f64,
    pub swipe_fade: f64,
    pub revealed_fraction: f64,
    pub focus_ring: bool,
}

impl Default for CardVisualState {
    fn default() -> Self {
        Self {
            hovered_action: None,
            close_hovered: false,
            row_hovered: false,
            selected: false,
            opacity: 1.0,
            translate_x: 0.0,
            translate_y: 0.0,
            swipe_fade: 1.0,
            revealed_fraction: 1.0,
            focus_ring: false,
        }
    }
}

// CSS layout constants from style.css.
pub const CARD_PAD_X: f64 = 12.0;
pub const CARD_PAD_Y: f64 = 6.0;
pub const HEAD_PAD_X: f64 = 8.0;
pub const HEAD_MARGIN_BOTTOM: f64 = 2.0;
pub const HEAD_SPACING: f64 = 8.0;
pub const HEADER_ICON: f64 = 18.0;
pub const CLOSE_SIZE: f64 = 22.0;
pub const MAIN_PAD: f64 = 8.0;
pub const TEXT_PAD_X: f64 = 4.0;
pub const MAIN_SPACING: f64 = 12.0;
pub const ACTION_PAD_TOP: f64 = 4.0;
pub const ACTION_PAD_BOTTOM: f64 = 8.0;
pub const ACTION_PAD_X: f64 = 8.0;
pub const ACTION_GAP: f64 = 4.0;
pub const ACTION_BUTTON_PAD_X: f64 = 8.0;
pub const ACTION_BUTTON_PAD_Y: f64 = 4.0;
pub const ACTION_BUTTON_HEIGHT: f64 = 32.0;
pub const ACTION_BUTTON_MIN_WIDTH: f64 = 24.0;
pub const ACTION_MAX_COLUMNS: usize = 7;
pub const THUMB_MIN_HEIGHT: f64 = 16.0;
pub const GROUP_HEADER_HEIGHT: f64 = 36.0;

/// Line height used for layout.
pub fn line_height(size: f64) -> f64 {
    (size * 1.35).ceil()
}

/// Logical body text width inside one centre card.
pub(crate) const CENTRE_BODY_WIDTH: f64 = 420.0;
/// Horizontal reduction when the centre card carries sender artwork.
pub(crate) const CENTRE_IMAGE_TEXT_SHIFT: f64 = 60.0;

/// Wrapped centre body lines at the card text width.
pub(crate) fn centre_body_lines(body: &str, has_image: bool) -> Vec<String> {
    let width = CENTRE_BODY_WIDTH
        - if has_image {
            CENTRE_IMAGE_TEXT_SHIFT
        } else {
            0.0
        };
    let text = plain_body(body);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return vec![String::new()];
    }
    wrap_text(trimmed, 12.0, width.max(1.0))
}

/// Relative timestamp wording used by cards.
pub fn relative_time(now_sec: i64, time_sec: i64) -> String {
    let diff = (now_sec - time_sec).max(0) as f64;
    let mins = diff / 60.0;
    let hours = mins / 60.0;
    let days = hours / 24.0;
    if mins < 1.0 {
        return "Now".to_string();
    }
    if hours < 1.0 {
        let mins = mins.floor() as i64;
        return format!("{mins} min{} ago", if mins > 1 { "s" } else { "" });
    }
    if days < 1.0 {
        let hours = hours.floor() as i64;
        return format!("{hours} hour{} ago", if hours > 1 { "s" } else { "" });
    }
    let days = days.floor() as i64;
    format!("{days} day{} ago", if days > 1 { "s" } else { "" })
}

/// Escape untrusted markup and re-enable only `<b>`, `<u>` and `<i>`.
pub fn sanitize_markup(text: &str) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut output = escaped;
    for (from, to) in [
        ("&lt;b&gt;", "<b>"),
        ("&lt;/b&gt;", "</b>"),
        ("&lt;u&gt;", "<u>"),
        ("&lt;/u&gt;", "</u>"),
        ("&lt;i&gt;", "<i>"),
        ("&lt;/i&gt;", "</i>"),
    ] {
        output = output.replace(from, to);
    }
    output
}

/// Plain body text after removing allowed markup tags and decoding entities.
pub fn plain_body(text: &str) -> String {
    let sanitized = sanitize_markup(text);
    let mut stripped = sanitized;
    for tag in ["<b>", "</b>", "<u>", "</u>", "<i>", "</i>"] {
        stripped = stripped.replace(tag, "");
    }
    stripped
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn is_ascii_alnum(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
}

fn code_boundary(bytes: &[u8], pos: usize) -> bool {
    pos >= bytes.len() || matches!(bytes[pos], b' ' | b'.' | b',')
}

fn grouped_digit_code(text: &str, bytes: &[u8], i: usize) -> Option<String> {
    if i + 7 > bytes.len()
        || !bytes[i..i + 3].iter().all(u8::is_ascii_digit)
        || !matches!(bytes[i + 3], b'-' | b' ')
        || !bytes[i + 4..i + 7].iter().all(u8::is_ascii_digit)
        || !code_boundary(bytes, i + 7)
    {
        return None;
    }
    Some(
        text[i..i + 7]
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect(),
    )
}

fn plain_digit_code(text: &str, bytes: &[u8], i: usize) -> Option<String> {
    for len in (4..=8).rev() {
        if i + len <= bytes.len()
            && bytes[i..i + len].iter().all(u8::is_ascii_digit)
            && code_boundary(bytes, i + len)
        {
            return Some(text[i..i + len].to_string());
        }
    }
    None
}

fn mixed_alphanumeric_code(text: &str, bytes: &[u8], i: usize) -> Option<String> {
    if i + 5 > bytes.len() {
        return None;
    }
    let slice = &bytes[i..i + 5];
    if slice.iter().all(|b| b.is_ascii_alphanumeric())
        && slice.iter().any(|b| b.is_ascii_alphabetic())
        && slice.iter().any(|b| b.is_ascii_digit())
        && code_boundary(bytes, i + 5)
    {
        return Some(text[i..i + 5].to_string());
    }
    None
}

/// Detect a code-shaped token in `text`.
pub fn detect_2fa(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for i in 0..bytes.len() {
        if !is_ascii_alnum(bytes[i]) || (i > 0 && bytes[i - 1] != b' ') {
            continue;
        }
        if let Some(code) = grouped_digit_code(text, bytes, i) {
            return Some(code);
        }
        if let Some(code) = plain_digit_code(text, bytes, i) {
            return Some(code);
        }
        if let Some(code) = mixed_alphanumeric_code(text, bytes, i) {
            return Some(code);
        }
    }
    None
}

/// Normalize an app identity for the copy-code allowlist.
pub fn normalize_app_id(value: &str) -> String {
    let trimmed = value.trim().to_ascii_lowercase();
    let without_desktop = trimmed.strip_suffix(".desktop").unwrap_or(&trimmed);
    let mut out = String::new();
    let mut last_dash = false;
    for ch in without_desktop.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_end_matches('-').to_string()
}

fn is_word_char(ch: Option<char>) -> bool {
    ch.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whole-word phrase match with JavaScript-style word boundaries.
pub fn phrase_match(haystack_lower: &str, phrases: &[String]) -> bool {
    for phrase in phrases {
        let needle = phrase.trim().to_ascii_lowercase();
        if needle.is_empty() {
            continue;
        }
        let first_word = needle
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let last_word = needle
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let mut from = 0usize;
        while let Some(found) = haystack_lower[from..].find(&needle) {
            let start = from + found;
            let end = start + needle.len();
            let before = is_word_char(haystack_lower[..start].chars().next_back());
            let after = is_word_char(haystack_lower[end..].chars().next());
            if before != first_word && after != last_word {
                return true;
            }
            from = start + needle.chars().next().map(char::len_utf8).unwrap_or(1);
            if from > haystack_lower.len() {
                break;
            }
        }
    }
    false
}

/// True when the sender is in `code.apps`.
pub fn app_allowed(entry: &NotificationEntry, style: &NotificationStyle) -> bool {
    if style.code_apps.is_empty() {
        return false;
    }
    let ids = [
        normalize_app_id(&entry.app_name),
        normalize_app_id(entry.desktop_entry.as_deref().unwrap_or("")),
    ];
    ids.iter().any(|id| {
        !id.is_empty()
            && style.code_apps.iter().any(|allowed| {
                let allowed = normalize_app_id(allowed);
                !allowed.is_empty() && (*id == allowed || id.starts_with(&format!("{allowed}-")))
            })
    })
}

/// True when the summary or body carries an auth-code keyword signal.
pub fn keyword_signal(entry: &NotificationEntry, style: &NotificationStyle) -> bool {
    let haystack = format!("{}\n{}", entry.summary, entry.body).to_ascii_lowercase();
    if phrase_match(&haystack, &style.code_strong) {
        return true;
    }
    phrase_match(&haystack, &style.code_weak) && phrase_match(&haystack, &style.code_context)
}

/// True when the COPY button gate opens for this notification.
pub fn copy_code_allowed(entry: &NotificationEntry, style: &NotificationStyle) -> bool {
    app_allowed(entry, style) || keyword_signal(entry, style)
}

/// Detected copy code for a notification, scanning summary before body.
pub fn copy_code(entry: &NotificationEntry, style: &NotificationStyle) -> Option<String> {
    if !copy_code_allowed(entry, style) {
        return None;
    }
    detect_2fa(&entry.summary).or_else(|| detect_2fa(&entry.body))
}

/// Body thumbnail box from decoded image dimensions.
pub fn thumbnail_box(width: u32, height: u32, cap: f64) -> (f64, f64) {
    let width = f64::from(width.max(1));
    let height = f64::from(height.max(1));
    let scale = (cap / width).min(cap / height).min(1.0);
    let box_h = THUMB_MIN_HEIGHT.max((height * scale).round());
    let derived_w = (width * scale).round();
    let from_height = (box_h * (width / height)).round();
    let box_w = derived_w.max(from_height).max(1.0);
    (box_w, box_h)
}

/// Actions rendered for one card: COPY first, then live sender actions.
pub fn card_action_buttons(
    entry: &NotificationEntry,
    live: bool,
    style: &NotificationStyle,
) -> Vec<ActionButton> {
    let mut buttons = Vec::new();
    if let Some(code) = copy_code(entry, style) {
        buttons.push(ActionButton {
            label: format!("COPY \"{code}\""),
            action_id: None,
            copy_code: Some(code),
        });
    }
    if live {
        for action in &entry.actions {
            if action.id.eq_ignore_ascii_case("default") {
                continue;
            }
            if action.id.is_empty() {
                continue;
            }
            buttons.push(ActionButton {
                label: if action.label.is_empty() {
                    action.id.clone()
                } else {
                    action.label.clone()
                },
                action_id: Some(action.id.clone()),
                copy_code: None,
            });
        }
    }
    buttons
}

/// Action button width measured at the inherited bold button font.
pub(crate) fn action_button_width(label: &str) -> f64 {
    let text = measure_text_width_weight(
        label,
        crate::parity::DEFAULT_FONT_SIZE,
        TextStyleWeight::Bold,
    );
    (text + ACTION_BUTTON_PAD_X * 2.0)
        .ceil()
        .max(ACTION_BUTTON_MIN_WIDTH)
}

/// Lay out one card at `origin` with `width` logical pixels.
pub struct CardLayoutSpec<'a> {
    pub entry: &'a NotificationEntry,
    pub live: bool,
    pub variant: CardVariant,
    pub style: &'a NotificationStyle,
    pub now_sec: i64,
    pub width: f64,
    pub origin_x: f64,
    pub origin_y: f64,
    pub options: CardImageOptions,
}

pub fn layout_card(spec: CardLayoutSpec<'_>) -> CardLayout {
    let CardLayoutSpec {
        entry,
        live,
        variant,
        style,
        now_sec,
        width,
        origin_x,
        origin_y,
        options,
    } = spec;
    let card_width = width.max(80.0);
    let inner_x = origin_x + CARD_PAD_X;
    let inner_width = (card_width - CARD_PAD_X * 2.0).max(0.0);
    let y = origin_y + CARD_PAD_Y;

    let body_size = if variant == CardVariant::Centre {
        style.body_font_size.clamp(8.0, 12.0)
    } else {
        style.body_font_size
    };
    let summary_size = style.summary_font_size;
    let headline_h = line_height(summary_size).max(CLOSE_SIZE);

    // Popup thumbnail sits beside the whole content column.
    let thumb = if variant == CardVariant::Popup {
        options
            .popup_image_size
            .filter(|_| entry.image.is_some())
            .map(|(w, h)| thumbnail_box(w, h, style.thumbnail_size))
    } else {
        None
    };
    let thumb_width = thumb.map(|(w, _)| w + MAIN_SPACING).unwrap_or(0.0);
    let content_width = (inner_width - thumb_width).max(1.0);

    let head_layout = layout_card_head(CardHeadSpec {
        entry,
        style,
        now_sec,
        inner_x,
        y,
        content_width,
        origin_x,
        card_width,
        headline_h,
    });
    let head_x = inner_x + HEAD_PAD_X;
    let head_y = y;
    let head_width = head_layout.head.width;
    let header_icon = head_layout.header_icon;
    let close = head_layout.close;
    let app_name = head_layout.app_name;
    let summary = head_layout.summary;
    let time = head_layout.time;
    let head = head_layout.head;
    let mut cursor_y = head_layout.next_y;

    // Main row.
    let main_layout = layout_card_main(CardMainSpec {
        entry,
        variant,
        style,
        inner_x,
        cursor_y,
        content_width,
        body_size,
        sender_image_present: options.sender_image_present,
    });
    let main = main_layout.main;
    let sender_image = main_layout.sender_image;
    let text_box = main_layout.text_box;
    let body = main_layout.body;
    let progress = main_layout.progress;
    cursor_y += main.height;

    // Action row.
    let buttons = card_action_buttons(entry, live, style);
    let (actions, action_row_height) =
        layout_card_actions(buttons, inner_x, content_width, cursor_y);
    cursor_y += action_row_height;

    let body_row_height = cursor_y - y;
    let body_image = thumb.map(|(w, h)| Rect2::new(inner_x, y, w, h));
    let content_height =
        head_height_total(&head, &main, &actions, origin_y, variant) + action_row_height;
    let _ = content_height;
    let inner_height = body_row_height.max(thumb.map(|(_, h)| h).unwrap_or(0.0));
    let card_height = inner_height + CARD_PAD_Y * 2.0;
    let card = Rect2::new(origin_x, origin_y, card_width, card_height);
    let head_rect = Rect2::new(head_x, head_y, head_width, headline_h);

    CardLayout {
        entry_id: entry.id,
        card,
        head: head_rect,
        header_icon,
        app_name,
        summary,
        time,
        close,
        main,
        sender_image,
        text_box,
        body,
        progress,
        body_image,
        actions,
        variant,
    }
}

struct CardMainLayout {
    main: Rect2,
    sender_image: Option<Rect2>,
    text_box: Rect2,
    body: Rect2,
    progress: Option<Rect2>,
}

struct CardMainSpec<'a> {
    entry: &'a NotificationEntry,
    variant: CardVariant,
    style: &'a NotificationStyle,
    inner_x: f64,
    cursor_y: f64,
    content_width: f64,
    body_size: f64,
    sender_image_present: bool,
}

fn layout_card_main(spec: CardMainSpec<'_>) -> CardMainLayout {
    let CardMainSpec {
        entry,
        variant,
        style,
        inner_x,
        cursor_y,
        content_width,
        body_size,
        sender_image_present,
    } = spec;
    let main_inner_x = inner_x + MAIN_PAD;
    let main_inner_width = (content_width - MAIN_PAD * 2.0).max(1.0);
    let sender_image = (variant == CardVariant::Centre && sender_image_present)
        .then_some(())
        .and_then(|_| {
            entry.image.as_ref().map(|_| {
                Rect2::new(
                    main_inner_x,
                    cursor_y + MAIN_PAD,
                    style.icon_size,
                    style.icon_size,
                )
            })
        });
    let text_x = main_inner_x
        + if sender_image.is_some() {
            style.icon_size + MAIN_SPACING
        } else {
            0.0
        };
    let text_width = (main_inner_x + main_inner_width - text_x).max(1.0);
    let text_box = Rect2::new(text_x, cursor_y + MAIN_PAD, text_width, 0.0);
    let body_text = plain_body(&entry.body);
    let body_trimmed = body_text.trim();
    let body_lines = if body_trimmed.is_empty() {
        Vec::new()
    } else {
        wrap_text(
            body_trimmed,
            body_size,
            (text_width - TEXT_PAD_X * 2.0).max(1.0),
        )
    };
    let body_line_h = line_height(body_size);
    let body_height = body_lines.len() as f64 * body_line_h;
    let body = Rect2::new(
        text_x + TEXT_PAD_X,
        text_box.y,
        (text_width - TEXT_PAD_X * 2.0).max(1.0),
        body_height,
    );
    let mut text_cursor_y = text_box.y + body_height;
    let progress = entry.progress_fraction().map(|_| {
        let rect = Rect2::new(
            text_x + TEXT_PAD_X,
            text_cursor_y + 4.0,
            (text_width - TEXT_PAD_X * 2.0).max(1.0),
            6.0,
        );
        text_cursor_y += 10.0;
        rect
    });
    let text_content_height = text_cursor_y - (cursor_y + MAIN_PAD);
    let artwork_height = sender_image.map(|_| style.icon_size).unwrap_or(0.0);
    let main_inner_height = artwork_height.max(text_content_height);
    let main_height = main_inner_height + MAIN_PAD * 2.0;
    CardMainLayout {
        main: Rect2::new(inner_x, cursor_y, content_width, main_height),
        sender_image,
        text_box: Rect2::new(text_box.x, text_box.y, text_box.width, text_content_height),
        body,
        progress,
    }
}

struct CardHeadLayout {
    head: Rect2,
    header_icon: Rect2,
    close: Rect2,
    app_name: Option<Rect2>,
    summary: Rect2,
    time: Rect2,
    next_y: f64,
}

struct CardHeadSpec<'a> {
    entry: &'a NotificationEntry,
    style: &'a NotificationStyle,
    now_sec: i64,
    inner_x: f64,
    y: f64,
    content_width: f64,
    origin_x: f64,
    card_width: f64,
    headline_h: f64,
}

fn layout_card_head(spec: CardHeadSpec<'_>) -> CardHeadLayout {
    let CardHeadSpec {
        entry,
        style,
        now_sec,
        inner_x,
        y,
        content_width,
        origin_x,
        card_width,
        headline_h,
    } = spec;
    let time_size = style.time_font_size;
    let head_x = inner_x + HEAD_PAD_X;
    let head_y = y;
    let head_width = (content_width - HEAD_PAD_X * 2.0).max(1.0);
    let header_icon = Rect2::new(
        head_x,
        head_y + (headline_h - HEADER_ICON) / 2.0,
        HEADER_ICON,
        HEADER_ICON,
    );
    let close = Rect2::new(
        origin_x + card_width - CARD_PAD_X - (CLOSE_SIZE - (HEAD_PAD_X - 6.0)),
        head_y + (headline_h - CLOSE_SIZE) / 2.0,
        CLOSE_SIZE,
        CLOSE_SIZE,
    );
    let mut cursor_x = head_x + HEADER_ICON + HEAD_SPACING;
    let right_edge = close.x - HEAD_SPACING;
    let app_label = entry.app_name.trim();
    let app_name = if app_label.is_empty() {
        None
    } else {
        let natural = measure_text_width(app_label, 12.0);
        let width = natural.min((head_width * 0.36).max(24.0)).max(0.0);
        let rect = Rect2::new(cursor_x, head_y, width, headline_h);
        cursor_x += width + HEAD_SPACING;
        Some(rect)
    };
    let time_text = relative_time(now_sec, entry.time);
    let time_width = measure_text_width(&time_text, time_size).ceil().max(20.0) + 2.0;
    let time = Rect2::new(
        (right_edge - time_width).max(cursor_x),
        head_y,
        time_width,
        headline_h,
    );
    let summary_right = (time.x - HEAD_SPACING).max(cursor_x);
    let summary = Rect2::new(
        cursor_x,
        head_y,
        (summary_right - cursor_x).max(1.0),
        headline_h,
    );
    CardHeadLayout {
        head: Rect2::new(head_x, head_y, head_width, headline_h),
        header_icon,
        close,
        app_name,
        summary,
        time,
        next_y: head_y + headline_h + HEAD_MARGIN_BOTTOM,
    }
}

fn layout_card_actions(
    buttons: Vec<ActionButton>,
    inner_x: f64,
    content_width: f64,
    cursor_y: f64,
) -> (Vec<ActionLayout>, f64) {
    let mut actions = Vec::new();
    let mut action_row_height = 0.0;
    if !buttons.is_empty() {
        let row_inner_width = (content_width - ACTION_PAD_X * 2.0).max(1.0);
        let button_size = 11.0;
        let button_height = line_height(button_size) + ACTION_BUTTON_PAD_Y * 2.0;
        let max_per_line = buttons.len().clamp(1, 7);
        let mut x = inner_x + ACTION_PAD_X;
        let mut line_y = cursor_y + ACTION_PAD_TOP;
        let mut placed_on_line = 0usize;
        let start_x = x;
        for button in buttons {
            let natural =
                measure_text_width(&button.label, button_size) + ACTION_BUTTON_PAD_X * 2.0;
            let button_width = natural.ceil().max(24.0).min(row_inner_width);
            if placed_on_line >= max_per_line
                || (placed_on_line > 0 && x + button_width > start_x + row_inner_width + 0.01)
            {
                line_y += button_height + ACTION_GAP;
                x = start_x;
                placed_on_line = 0;
            }
            actions.push(ActionLayout {
                button,
                rect: Rect2::new(x, line_y, button_width, button_height),
            });
            x += button_width + ACTION_GAP;
            placed_on_line += 1;
        }
        let lines = if actions.is_empty() {
            0
        } else {
            let last_y = actions.last().map(|action| action.rect.y).unwrap_or(line_y);
            ((last_y - (cursor_y + ACTION_PAD_TOP)) / (button_height + ACTION_GAP)).round() as usize
                + 1
        };
        action_row_height = ACTION_PAD_TOP
            + lines as f64 * button_height
            + (lines.saturating_sub(1)) as f64 * ACTION_GAP
            + ACTION_PAD_BOTTOM;
    }
    (actions, action_row_height)
}

fn head_height_total(
    head: &Rect2,
    main: &Rect2,
    _actions: &[ActionLayout],
    origin_y: f64,
    _variant: CardVariant,
) -> f64 {
    (main.bottom() - origin_y) - (main.y - head.bottom() - HEAD_MARGIN_BOTTOM).max(0.0)
}

/// Render one card to PNG at `scale`.
pub struct CardRenderSpec<'a> {
    pub entry: &'a NotificationEntry,
    pub live: bool,
    pub variant: CardVariant,
    pub style: &'a NotificationStyle,
    pub now_sec: i64,
    pub width: f64,
    pub options: CardImageOptions,
    pub state: CardVisualState,
    pub scale: f64,
}

pub fn render_card_png(spec: CardRenderSpec<'_>) -> Result<Vec<u8>, UiError> {
    let CardRenderSpec {
        entry,
        live,
        variant,
        style,
        now_sec,
        width,
        options,
        state,
        scale,
    } = spec;
    let layout = layout_card(CardLayoutSpec {
        entry,
        live,
        variant,
        style,
        now_sec,
        width,
        origin_x: 0.0,
        origin_y: 0.0,
        options,
    });
    let height = layout.card.height.max(1.0);
    let target = RenderTarget::new(width.max(1.0), height, scale);
    HeadlessSurface::render_png(target, |canvas| {
        let cr = canvas.context();
        paint_card!(
            cr,
            &layout,
            entry,
            style,
            now_sec,
            &CardVisualState {
                selected: variant == CardVariant::Centre && state.selected,
                ..state
            }
        );
    })
}

macro_rules! paint_card {
    ($cr:expr, $layout:expr, $entry:expr, $style:expr, $now_sec:expr, $state:expr) => {{
        let cr = $cr;
        let layout = $layout;
        let entry = $entry;
        let style = $style;
        let state = $state;
        let alpha = state.opacity.clamp(0.0, 1.0) * state.swipe_fade.clamp(0.3, 1.0);
        let _ = cr.save();
        cr.translate(state.translate_x, state.translate_y);
        if alpha < 0.999 {
            cr.push_group();
        }
        if layout.variant == $crate::card::CardVariant::Centre && state.row_hovered {
            paint_rounded!(cr, layout.card, style.radius, style.hover_bg);
        }
        if layout.variant == $crate::card::CardVariant::Centre && state.selected {
            paint_rounded!(cr, layout.card, style.radius, style.focus_bg);
        }
        let critical = entry.is_critical();
        if critical {
            paint_rounded!(
                cr,
                crate::paint::Rect2::new(
                    layout.card.x - 2.0,
                    layout.card.y - 2.0,
                    layout.card.width + 4.0,
                    layout.card.height + 4.0
                ),
                style.radius + 2.0,
                $crate::style::Rgba::new(0.0, 0.0, 0.0, 0.16)
            );
            paint_rounded!(
                cr,
                crate::paint::Rect2::new(
                    layout.card.x - 1.0,
                    layout.card.y - 1.0,
                    layout.card.width + 2.0,
                    layout.card.height + 2.0
                ),
                style.radius + 1.0,
                style.accent.with_alpha(crate::style::CRITICAL_GLOW_ALPHA)
            );
        }
        paint_rounded!(cr, layout.card, style.radius, style.card_fill(critical));
        if state.focus_ring && layout.variant == $crate::card::CardVariant::Centre {
            paint_rounded_stroke!(
                cr,
                layout.card,
                style.radius,
                style.accent,
                style.focus_ring_width()
            );
        }
        // Header identity icon.
        let header_path = {
            let mut found = None;
            let candidates = [
                entry.app_icon.as_str(),
                entry.desktop_entry.as_deref().unwrap_or(""),
            ];
            for candidate in candidates {
                if candidate.is_empty() || Some(candidate) == entry.image.as_deref() {
                    continue;
                }
                if std::path::Path::new(candidate).is_file() {
                    found = Some(candidate.to_string());
                    break;
                }
                if let Some(path) = tinshell_ui::find_icon(candidate, 18) {
                    found = Some(path.to_string_lossy().to_string());
                    break;
                }
            }
            found
        };
        let header_painted = header_path.as_deref().is_some_and(|path| {
            paint_artwork!(
                cr,
                layout.header_icon,
                path,
                layout.header_icon.height / 2.0,
                true
            )
        });
        if !header_painted {
            paint_circle!(
                cr,
                layout.header_icon.x + layout.header_icon.width / 2.0,
                layout.header_icon.y + layout.header_icon.height / 2.0,
                layout.header_icon.width / 2.0,
                style.action_bg
            );
            let initial = entry.app_label().chars().next().unwrap_or('?').to_string();
            paint_text!(
                cr,
                layout.header_icon,
                initial,
                10.0,
                style.muted,
                $crate::paint::PaintAlign::Centre
            );
        }
        if let Some(app_rect) = layout.app_name {
            paint_text!(
                cr,
                app_rect,
                entry.app_name.trim(),
                12.0,
                style.ink.with_alpha(0.75),
                $crate::paint::PaintAlign::Left
            );
        }
        paint_text!(
            cr,
            layout.summary,
            &entry.summary,
            style.summary_font_size,
            style.ink,
            $crate::paint::PaintAlign::Left
        );
        paint_text!(
            cr,
            layout.time,
            &$crate::card::relative_time($now_sec, entry.time),
            style.time_font_size,
            style.muted,
            $crate::paint::PaintAlign::Right
        );
        // Close glyph.
        paint_circle!(
            cr,
            layout.close.x + layout.close.width / 2.0,
            layout.close.y + layout.close.height / 2.0,
            layout.close.width / 2.0,
            if state.close_hovered {
                style.close_bg_hover
            } else {
                style.close_bg
            }
        );
        paint_text!(
            cr,
            layout.close,
            "✕",
            12.0,
            if state.close_hovered {
                style.ink
            } else {
                style.muted
            },
            $crate::paint::PaintAlign::Centre
        );
        if let Some(rect) = layout.sender_image {
            let painted = entry
                .image
                .as_deref()
                .is_some_and(|path| paint_artwork!(cr, rect, path, rect.height / 2.0, true));
            if !painted {
                paint_circle!(
                    cr,
                    rect.x + rect.width / 2.0,
                    rect.y + rect.height / 2.0,
                    rect.width / 2.0,
                    style.action_bg
                );
                paint_text!(
                    cr,
                    rect,
                    "IMG",
                    10.0,
                    style.muted,
                    $crate::paint::PaintAlign::Centre
                );
            }
        }
        if let Some(rect) = layout.body_image {
            let painted = entry
                .image
                .as_deref()
                .is_some_and(|path| paint_artwork!(cr, rect, path, style.body_image_radius, false));
            if !painted {
                paint_rounded!(
                    cr,
                    rect,
                    style.body_image_radius,
                    $crate::style::Rgba::new(1.0, 1.0, 1.0, 0.18)
                );
                paint_text!(
                    cr,
                    rect,
                    "IMG",
                    10.0,
                    style.muted,
                    $crate::paint::PaintAlign::Centre
                );
            }
        }
        if !entry.body.trim().is_empty() {
            let body_size = if layout.variant == CardVariant::Centre {
                style.body_font_size.clamp(8.0, 12.0)
            } else {
                style.body_font_size
            };
            let lines = crate::paint::wrap_text(
                &crate::card::plain_body(&entry.body),
                body_size,
                layout.body.width,
            );
            let line_h = crate::card::line_height(body_size);
            paint_text_lines!(
                cr,
                layout.body,
                lines.iter(),
                body_size,
                line_h,
                style.ink.with_alpha(0.92),
                $crate::paint::PaintAlign::Left
            );
        }
        if let Some(rect) = layout.progress {
            paint_rounded!(cr, rect, rect.height / 2.0, style.action_bg);
            if let Some(fraction) = entry.progress_fraction() {
                let filled =
                    crate::paint::Rect2::new(rect.x, rect.y, rect.width * fraction, rect.height);
                paint_rounded!(cr, filled, rect.height / 2.0, style.accent);
            }
        }
        for (index, action) in layout.actions.iter().enumerate() {
            let hovered = state.hovered_action == Some(index);
            paint_rounded!(
                cr,
                action.rect,
                12.0,
                if hovered {
                    style.hover_bg
                } else {
                    style.action_bg
                }
            );
            paint_text!(
                cr,
                action.rect,
                &action.button.label,
                11.0,
                style.ink,
                $crate::paint::PaintAlign::Centre
            );
        }
        if alpha < 0.999 {
            let _ = cr.pop_group_to_source();
            let _ = cr.paint_with_alpha(alpha);
        }
        let _ = cr.restore();
    }};
}

impl NotificationStyle {
    pub fn focus_ring_width(&self) -> f64 {
        1.5
    }
}

pub(crate) use paint_card;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifd::HintValue;
    use crate::test_support::style;
    use tinshell_services::Urgency;

    fn entry() -> NotificationEntry {
        NotificationEntry {
            id: 1,
            app_name: "Firefox".into(),
            app_icon: "firefox".into(),
            desktop_entry: None,
            summary: "Build finished".into(),
            body: "line one\nline two".into(),
            urgency: Urgency::Normal,
            live: true,
            time: 1_000,
            actions: vec![],
            hints: Default::default(),
            image: None,
            resident: false,
            transient: false,
            expire_timeout: -1,
            sender: None,
            category: None,
            sound_name: None,
            sound_file: None,
            suppress_sound: false,
            x: 0,
            y: 0,
        }
    }

    #[test]
    fn relative_time_formats_minutes_hours_and_days() {
        assert_eq!(relative_time(1_000, 1_000), "Now");
        assert_eq!(relative_time(1_060, 1_000), "1 min ago");
        assert_eq!(relative_time(1_120, 1_000), "2 mins ago");
        assert_eq!(relative_time(4_600, 1_000), "1 hour ago");
        assert_eq!(relative_time(8_200, 1_000), "2 hours ago");
        assert_eq!(relative_time(200_000, 1_000), "2 days ago");
    }

    #[test]
    fn markup_sanitizes_untrusted_tags_and_keeps_b_u_i() {
        assert_eq!(
            sanitize_markup("<b>bold</b> <script>x</script> & more"),
            "<b>bold</b> &lt;script&gt;x&lt;/script&gt; &amp; more"
        );
        assert_eq!(plain_body("<i>one</i> <two>"), "one <two>");
    }

    #[test]
    fn two_factor_detection_matches_documented_shapes() {
        assert_eq!(detect_2fa("Your code is 123456"), Some("123456".into()));
        assert_eq!(detect_2fa("code: 123-456."), Some("123456".into()));
        assert_eq!(detect_2fa("code 123 456 now"), Some("123456".into()));
        assert_eq!(detect_2fa("Steam ABC12 guard"), Some("ABC12".into()));
        assert_eq!(detect_2fa("pin 1234"), Some("1234".into()));
        assert_eq!(detect_2fa("no code here"), None);
        assert_eq!(detect_2fa("discount 20% off"), None);
        assert_eq!(detect_2fa("order 123456789"), None);
        assert_eq!(detect_2fa("word 12345"), Some("12345".into()));
        assert_eq!(detect_2fa("plainword"), None);
        assert_eq!(detect_2fa("123456. next"), Some("123456".into()));
    }

    #[test]
    fn copy_code_gate_checks_apps_and_keywords() {
        let style = style();
        let mut firefox = entry();
        firefox.app_name = "Firefox Developer Edition".into();
        firefox.summary = "Your verification code is 123456".into();
        assert!(app_allowed(&firefox, &style));
        assert!(keyword_signal(&firefox, &style));
        assert_eq!(copy_code(&firefox, &style), Some("123456".into()));

        let mut other = entry();
        other.app_name = "Random".into();
        other.summary = "Hello".into();
        other.body = "Discount code 1234".into();
        assert!(!copy_code_allowed(&other, &style));
        assert_eq!(copy_code(&other, &style), None);

        let mut weak = entry();
        weak.app_name = "Random".into();
        weak.summary = "Verification needed".into();
        weak.body = "Do not share this with anyone".into();
        assert!(copy_code_allowed(&weak, &style));
        weak.body = "Nothing else".into();
        assert!(!copy_code_allowed(&weak, &style));

        let mut desktop = entry();
        desktop.app_name = "Webmail".into();
        desktop.desktop_entry = Some("firefox.desktop".into());
        assert!(app_allowed(&desktop, &style));
    }

    #[test]
    fn thumbnail_box_caps_long_edge_and_floors_height() {
        assert_eq!(thumbnail_box(160, 90, 80.0), (80.0, 45.0));
        assert_eq!(thumbnail_box(40, 20, 80.0), (40.0, 20.0));
        let (w, h) = thumbnail_box(400, 20, 80.0);
        assert_eq!(h, 16.0);
        assert_eq!(w, 320.0);
    }

    #[test]
    fn popup_card_layout_accounts_for_actions_and_image() {
        let style = style();
        let mut noti = entry();
        noti.image = Some("/tmp/finn-card-image.png".into());
        noti.actions.push(tinshell_services::NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        noti.actions.push(tinshell_services::NotificationAction {
            id: "default".into(),
            label: "Default".into(),
        });
        let layout = layout_card(CardLayoutSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Popup,
            style: &style,
            now_sec: 1_060,
            width: 360.0,
            origin_x: 0.0,
            origin_y: 0.0,
            options: CardImageOptions::default(),
        });
        assert_eq!(layout.card.width, 360.0);
        assert!(layout.card.height > 60.0);
        assert_eq!(layout.actions.len(), 1);
        assert_eq!(layout.actions[0].button.label, "Open");
        assert!(layout.actions[0].rect.bottom() <= layout.card.bottom());
        assert!(layout.close.right() <= layout.card.right());
        let with_image = layout_card(CardLayoutSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Popup,
            style: &style,
            now_sec: 1_060,
            width: 360.0,
            origin_x: 0.0,
            origin_y: 0.0,
            options: CardImageOptions {
                popup_image_size: Some((160, 90)),
                sender_image_present: false,
            },
        });
        assert!(with_image.body_image.is_some());
        assert!(with_image.body_image.unwrap().width <= style.thumbnail_size);
    }

    #[test]
    fn centre_card_renders_png_deterministically_with_states() {
        let style = style();
        let mut noti = entry();
        noti.actions.push(tinshell_services::NotificationAction {
            id: "open".into(),
            label: "Open".into(),
        });
        let normal = render_card_png(CardRenderSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Centre,
            style: &style,
            now_sec: 1_060,
            width: 468.0,
            options: CardImageOptions::default(),
            state: CardVisualState::default(),
            scale: 1.0,
        })
        .unwrap();
        let again = render_card_png(CardRenderSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Centre,
            style: &style,
            now_sec: 1_060,
            width: 468.0,
            options: CardImageOptions::default(),
            state: CardVisualState::default(),
            scale: 1.0,
        })
        .unwrap();
        assert_eq!(normal, again);
        assert!(normal.starts_with(&[0x89, b'P', b'N', b'G']));
        let hover = render_card_png(CardRenderSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Centre,
            style: &style,
            now_sec: 1_060,
            width: 468.0,
            options: CardImageOptions::default(),
            state: CardVisualState {
                hovered_action: Some(0),
                close_hovered: true,
                selected: true,
                ..CardVisualState::default()
            },
            scale: 1.0,
        })
        .unwrap();
        assert_ne!(normal, hover);
        let half = render_card_png(CardRenderSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Centre,
            style: &style,
            now_sec: 1_060,
            width: 468.0,
            options: CardImageOptions::default(),
            state: CardVisualState {
                opacity: 0.5,
                ..CardVisualState::default()
            },
            scale: 1.0,
        })
        .unwrap();
        assert_ne!(normal, half);
        let focused = render_card_png(CardRenderSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Centre,
            style: &style,
            now_sec: 1_060,
            width: 468.0,
            options: CardImageOptions::default(),
            state: CardVisualState {
                focus_ring: true,
                ..CardVisualState::default()
            },
            scale: 1.0,
        })
        .unwrap();
        assert_ne!(normal, focused);
    }

    #[test]
    fn copy_code_button_leads_the_action_row_and_renders() {
        let style = style();
        let mut noti = entry();
        noti.summary = "Your verification code is 123456".into();
        noti.actions.push(tinshell_services::NotificationAction {
            id: "default".into(),
            label: "Default".into(),
        });
        noti.actions.push(tinshell_services::NotificationAction {
            id: "copy".into(),
            label: "Copy".into(),
        });
        let buttons = card_action_buttons(&noti, true, &style);
        assert_eq!(buttons.len(), 2);
        assert_eq!(buttons[0].label, "COPY \"123456\"");
        assert_eq!(buttons[1].label, "Copy");
        let layout = layout_card(CardLayoutSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Popup,
            style: &style,
            now_sec: 1_060,
            width: 360.0,
            origin_x: 0.0,
            origin_y: 0.0,
            options: CardImageOptions::default(),
        });
        assert_eq!(layout.actions.len(), 2);
        assert!(
            layout.actions[0].rect.x < layout.actions[1].rect.x
                || layout.actions[1].rect.y > layout.actions[0].rect.y
        );
        let png = render_card_png(CardRenderSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Popup,
            style: &style,
            now_sec: 1_060,
            width: 360.0,
            options: CardImageOptions::default(),
            state: CardVisualState {
                hovered_action: Some(0),
                ..CardVisualState::default()
            },
            scale: 1.0,
        })
        .unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn decoded_artwork_replaces_the_image_placeholder() {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notifications-artwork-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fixture = dir.join("artwork.png");
        let bytes = HeadlessSurface::render_png(RenderTarget::new(40.0, 20.0, 1.0), |canvas| {
            canvas.fill_rect(
                tinshell_ui::Rect::new(0.0, 0.0, 40.0, 20.0),
                tinshell_ui::Paint::new(0.2, 0.7, 0.3, 1.0),
            );
        })
        .unwrap();
        std::fs::write(&fixture, bytes).unwrap();

        let style = style();
        let mut with_image = entry();
        with_image.image = Some(fixture.to_string_lossy().to_string());
        let mut missing = entry();
        missing.image = Some(dir.join("missing.png").to_string_lossy().to_string());
        let options = CardImageOptions {
            popup_image_size: Some((40, 20)),
            sender_image_present: false,
        };
        let painted = render_card_png(CardRenderSpec {
            entry: &with_image,
            live: true,
            variant: CardVariant::Popup,
            style: &style,
            now_sec: 1_060,
            width: 360.0,
            options,
            state: CardVisualState::default(),
            scale: 1.0,
        })
        .unwrap();
        let placeholder = render_card_png(CardRenderSpec {
            entry: &missing,
            live: true,
            variant: CardVariant::Popup,
            style: &style,
            now_sec: 1_060,
            width: 360.0,
            options,
            state: CardVisualState::default(),
            scale: 1.0,
        })
        .unwrap();
        assert_ne!(painted, placeholder);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn critical_and_popup_image_states_render() {
        let style = style();
        let mut noti = entry();
        noti.urgency = Urgency::Critical;
        noti.image = Some("/tmp/finn-missing-image.png".into());
        noti.hints.insert("value".into(), HintValue::Int(60));
        let png = render_card_png(CardRenderSpec {
            entry: &noti,
            live: true,
            variant: CardVariant::Popup,
            style: &style,
            now_sec: 1_060,
            width: 360.0,
            options: CardImageOptions {
                popup_image_size: Some((160, 90)),
                sender_image_present: true,
            },
            state: CardVisualState {
                hovered_action: Some(0),
                ..CardVisualState::default()
            },
            scale: 2.0,
        })
        .unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
