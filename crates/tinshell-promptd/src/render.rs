//! Deterministic layout and Cairo/Pango rendering for promptd dialogs.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use tinshell_draw::{
    Canvas, CornerRadii, GskShadow, Paint, Point, Rect, TextStyle, TextStyleWeight,
};
use tinshell_ui::{
    HeadlessSurface, HitMap, HitRegion, RenderTarget, UiStyle, WidgetId, entry_scroll_offset,
};

use crate::state::{DialogKind, DialogState};

/// Card inner padding in CSS pixels.
pub const CARD_PADDING: f64 = 12.0;
/// Card corner radius.
pub const CARD_RADIUS: f64 = 14.0;
/// Maximum height of a scrolled command or choice list.
pub const COMMANDS_MAX_HEIGHT: f64 = 320.0;
/// Action glyph allocation width.
pub const GLYPH_BOX: f64 = 16.0;
/// Action glyph slot width including its leading margin.
pub const GLYPH_SLOT: f64 = 24.0;
/// Action glyph font size.
pub const GLYPH_FONT_SIZE: f64 = 13.0;
/// Action glyph leading margin.
pub const ACTION_MARGIN: f64 = 8.0;
/// Entry row minimum content width.
pub const ENTRY_MIN_WIDTH: f64 = 340.0;
/// Minimum form label width.
pub const FORM_LABEL_MIN_WIDTH: f64 = 90.0;
/// Action label font size.
pub const ACTION_LABEL_SIZE: f64 = 12.0;
/// Default dialog width used by older layout tests.
pub const DIALOG_WIDTH: f64 = 364.0;
/// Body text colour.
pub const BODY_COLOUR: (u8, u8, u8) = (201, 201, 201);
/// Wrong-password error colour.
pub const ERROR_COLOUR: (u8, u8, u8) = (255, 107, 107);
/// Credential expiry warning colour.
pub const WARNING_COLOUR: (u8, u8, u8) = (240, 179, 90);
/// Accent colour for the validation spinner and caret.
pub const ACCENT_COLOUR: (u8, u8, u8) = (138, 181, 247);

const ENTRY_HEIGHT: f64 = 34.0;
const ENTRY_ROW_HEIGHT: f64 = 46.0;
const ENTRY_ROW_RADIUS: f64 = 12.0;
const COMMANDS_RADIUS: f64 = 12.0;
const CHOICE_RADIUS: f64 = 8.0;
const FIELD_RADIUS: f64 = 10.0;
const ACTION_HEIGHT: f64 = 24.0;
const FORM_FIELD_PAD_X: f64 = 10.0;
const FORM_FIELD_PAD_Y: f64 = 4.0;
const FORM_ENTRY_NAT_WIDTH: f64 = 150.0;
const TITLE_SIZE: f64 = 15.0;
const BODY_SIZE: f64 = 12.0;
const NOTE_SIZE: f64 = 11.0;
const COMMAND_SIZE: f64 = 12.0;
const JUSTIFICATION_SIZE: f64 = 11.0;
const CHOICE_SIZE: f64 = 12.0;
const FORM_LABEL_SIZE: f64 = 12.0;
const FORM_ENTRY_SIZE: f64 = 14.0;
const ENTRY_SIZE: f64 = 16.0;
// GtkEntry keeps its text viewport slightly inside the allocated entry box.
const ENTRY_TEXT_VIEWPORT_INSET: f64 = 0.8;

/// Widget ids used in the dialog hit map.
pub const ID_ENTRY: u64 = 1;
pub const ID_EYE: u64 = 2;
pub const ID_CANCEL: u64 = 3;
pub const ID_CONFIRM: u64 = 4;
pub const ID_LIST: u64 = 5;
pub const ID_CHOICE_BASE: u64 = 100;
pub const ID_FIELD_BASE: u64 = 200;

fn panel_paint() -> Paint {
    Paint::from_rgb8(10, 12, 17, 0.5)
}

fn wash_paint() -> Paint {
    Paint::from_rgb8(255, 255, 255, 0.1)
}

fn ink_paint() -> Paint {
    Paint::from_rgb8(230, 230, 230, 1.0)
}

fn ink_emphasis_paint() -> Paint {
    Paint::from_rgb8(255, 255, 255, 1.0)
}

fn ink_muted_paint() -> Paint {
    Paint::from_rgb8(166, 166, 166, 1.0)
}

fn body_paint() -> Paint {
    Paint::from_rgb8(BODY_COLOUR.0, BODY_COLOUR.1, BODY_COLOUR.2, 1.0)
}

fn error_paint() -> Paint {
    Paint::from_rgb8(ERROR_COLOUR.0, ERROR_COLOUR.1, ERROR_COLOUR.2, 1.0)
}

fn warning_paint() -> Paint {
    Paint::from_rgb8(WARNING_COLOUR.0, WARNING_COLOUR.1, WARNING_COLOUR.2, 1.0)
}

fn accent_paint() -> Paint {
    Paint::from_rgb8(ACCENT_COLOUR.0, ACCENT_COLOUR.1, ACCENT_COLOUR.2, 1.0)
}

fn glyph_rest_paint() -> Paint {
    Paint::from_rgb8(166, 166, 166, 1.0)
}

fn selected_paint() -> Paint {
    Paint::from_rgb8(10, 12, 17, 0.72)
}

fn hover_paint() -> Paint {
    Paint::from_rgb8(255, 255, 255, 0.06)
}

/// Glyph shown in an action button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphKind {
    EyeOpen,
    EyeClosed,
    Cancel,
    Confirm,
    Spinner,
}

impl GlyphKind {
    pub fn codepoint(self) -> &'static str {
        match self {
            GlyphKind::EyeClosed => "\u{f070}",
            GlyphKind::EyeOpen => "\u{f06e}",
            GlyphKind::Cancel => "\u{f00d}",
            GlyphKind::Confirm => "\u{f00c}",
            GlyphKind::Spinner => "\u{f0450}",
        }
    }
}

/// One action glyph rectangle.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphLayout {
    pub id: u64,
    pub kind: GlyphKind,
    pub rect: Rect,
}

/// One form row layout.
#[derive(Debug, Clone, PartialEq)]
pub struct FormRowLayout {
    pub index: usize,
    pub row: Rect,
    pub label: Rect,
    pub field: Rect,
}

/// Command list row layout.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandRowLayout {
    pub command: Rect,
    pub justification: Option<Rect>,
}

/// Computed dialog geometry in output logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct DialogLayout {
    pub width: f64,
    pub height: f64,
    pub card: Rect,
    pub title: Rect,
    pub body: Option<Rect>,
    pub approve_error: Option<Rect>,
    pub note: Option<Rect>,
    pub list: Option<Rect>,
    pub list_content: f64,
    pub list_scroll: f64,
    pub commands: Vec<CommandRowLayout>,
    pub choice_rows: Vec<Rect>,
    pub choice_selected: usize,
    pub form_rows: Vec<FormRowLayout>,
    pub entry_row: Option<Rect>,
    pub entry: Option<Rect>,
    pub actions: Option<Rect>,
    pub glyphs: Vec<GlyphLayout>,
    pub action_labels: Vec<(Rect, String)>,
    pub spinner: Option<Rect>,
    pub eye_visible: bool,
}

impl DialogLayout {
    /// Build interaction regions for this frame.
    pub fn hit_map(&self) -> HitMap {
        let mut map = HitMap::new();
        if let Some(list) = self.list {
            map.push(HitRegion::new(WidgetId(ID_LIST), list).scrollable());
        }
        if let Some(entry) = self.entry {
            map.push(
                HitRegion::new(WidgetId(ID_ENTRY), entry)
                    .focusable()
                    .cursor(tinshell_ui::text_input_cursor()),
            );
        }
        for row in &self.form_rows {
            map.push(
                HitRegion::new(WidgetId(ID_FIELD_BASE + row.index as u64), row.field)
                    .focusable()
                    .cursor(tinshell_ui::text_input_cursor()),
            );
        }
        for (index, rect) in self.choice_rows.iter().enumerate() {
            map.push(HitRegion::new(
                WidgetId(ID_CHOICE_BASE + index as u64),
                *rect,
            ));
        }
        for glyph in &self.glyphs {
            if glyph.kind != GlyphKind::Spinner {
                map.push(HitRegion::new(WidgetId(glyph.id), glyph.rect));
            }
        }
        map
    }
}

fn measure_canvas<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("measurement canvas");
    drop(surface);
    let canvas = Canvas::new(&cr);
    draw(&canvas)
}

fn text_style(size: f64, colour: Paint, weight: TextStyleWeight) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.weight = weight;
    style
}

fn logical_style(size: f64, wrap: Option<f64>) -> TextStyle {
    let mut style = text_style(size, ink_paint(), TextStyleWeight::Normal);
    if let Some(width) = wrap {
        style = style.with_wrap_width(width);
    }
    style
}

fn logical_width(canvas: &Canvas, text: &str, size: f64) -> f64 {
    let style = logical_style(size, None);
    let layout = canvas.pango_layout_logical(text, &style);
    canvas.layout_metrics(&layout).logical_width
}

fn label_natural_width(canvas: &Canvas, text: &str, size: f64) -> f64 {
    logical_width(canvas, text, size).ceil()
}

fn wrapped_natural_width(canvas: &Canvas, text: &str, size: f64, max_chars: usize) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    let char_width = logical_width(canvas, "0", size);
    let max_width = char_width * max_chars as f64;
    let style = logical_style(size, Some(max_width));
    let layout = canvas.pango_layout_logical(text, &style);
    let mut widest = 0.0f64;
    for width in canvas.layout_line_widths(&layout) {
        if width > widest {
            widest = width;
        }
    }
    widest.ceil()
}

fn wrapped_height(canvas: &Canvas, text: &str, size: f64, width: f64) -> f64 {
    let style = logical_style(size, Some(width));
    let layout = canvas.pango_layout_logical(text, &style);
    canvas.layout_metrics(&layout).logical_height.ceil()
}

fn single_height(canvas: &Canvas, text: &str, size: f64) -> f64 {
    let style = logical_style(size, None);
    let layout = canvas.pango_layout_logical(text, &style);
    canvas.layout_metrics(&layout).logical_height.ceil()
}

enum ActionItem {
    Spinner,
    Glyph(GlyphKind, u64),
}

fn compute_actions_items(state: &DialogState) -> Vec<ActionItem> {
    let mut items: Vec<ActionItem> = Vec::new();
    if state.spinner_visible {
        items.push(ActionItem::Spinner);
    }
    let _ = (&state.cancel_label, &state.ok_label);
    items.push(ActionItem::Glyph(GlyphKind::Cancel, ID_CANCEL));
    items.push(ActionItem::Glyph(GlyphKind::Confirm, ID_CONFIRM));
    items
}

fn actions_natural_width(_canvas: &Canvas, state: &DialogState) -> f64 {
    let mut width = 0.0;
    for item in compute_actions_items(state) {
        match item {
            ActionItem::Spinner | ActionItem::Glyph(_, _) => width += ACTION_MARGIN + GLYPH_BOX,
        }
    }
    width
}

fn show_list(state: &DialogState) -> bool {
    matches!(state.kind, Some(DialogKind::Approve | DialogKind::Choice))
}

fn form_natural_width(canvas: &Canvas, state: &DialogState) -> f64 {
    let mut widest = 0.0f64;
    for field in &state.form_fields {
        let label =
            label_natural_width(canvas, &field.label, FORM_LABEL_SIZE).max(FORM_LABEL_MIN_WIDTH);
        let row = label + 8.0 + FORM_ENTRY_NAT_WIDTH + FORM_FIELD_PAD_X * 2.0;
        widest = widest.max(row);
    }
    widest
}

struct ContentLayout {
    width: f64,
    height: f64,
    title: Rect,
    body: Option<Rect>,
    approve_error: Option<Rect>,
    note: Option<Rect>,
    list: Option<Rect>,
    list_content: f64,
    commands: Vec<CommandRowLayout>,
    choice_rows: Vec<Rect>,
    form_rows: Vec<FormRowLayout>,
    entry_row: Option<Rect>,
    entry: Option<Rect>,
    actions: Option<Rect>,
    glyphs: Vec<GlyphLayout>,
    action_labels: Vec<(Rect, String)>,
    spinner: Option<Rect>,
}

fn compute_content_layout(canvas: &Canvas, state: &DialogState) -> ContentLayout {
    let mut width = label_natural_width(canvas, &state.title, TITLE_SIZE);
    if let Some(text) = state.body.as_deref().filter(|text| !text.is_empty()) {
        width = width.max(wrapped_natural_width(canvas, text, BODY_SIZE, 64));
    }
    if let Some(text) = state
        .approve_error
        .as_deref()
        .filter(|text| !text.is_empty())
    {
        width = width.max(wrapped_natural_width(canvas, text, NOTE_SIZE, 64));
    }
    if let Some(line) = state.note.as_ref() {
        width = width.max(wrapped_natural_width(canvas, &line.text, NOTE_SIZE, 64));
    }
    if state.kind == Some(DialogKind::Form) {
        width = width.max(form_natural_width(canvas, state));
    }
    if state.entry_visible {
        width = width.max(ENTRY_MIN_WIDTH);
    } else if matches!(
        state.kind,
        Some(DialogKind::Approve | DialogKind::Confirm | DialogKind::Choice | DialogKind::Form)
    ) {
        width = width.max(actions_natural_width(canvas, state));
    }
    let width = width.max(1.0);

    let mut y = 0.0;
    let title_h = single_height(canvas, &state.title, TITLE_SIZE);
    let title = Rect::new(0.0, y, width, title_h);
    y += title_h;

    let mut body = None;
    if let Some(text) = state.body.as_deref().filter(|text| !text.is_empty()) {
        y += 4.0;
        let h = wrapped_height(canvas, text, BODY_SIZE, width);
        body = Some(Rect::new(0.0, y, width, h));
        y += h;
    }

    let mut approve_error = None;
    if let Some(text) = state
        .approve_error
        .as_deref()
        .filter(|text| !text.is_empty())
    {
        y += 6.0;
        let h = wrapped_height(canvas, text, NOTE_SIZE, width);
        approve_error = Some(Rect::new(0.0, y, width, h));
        y += h;
    }

    let mut note = None;
    if let Some(line) = state.note.as_ref() {
        y += 6.0;
        let h = wrapped_height(canvas, &line.text, NOTE_SIZE, width);
        note = Some(Rect::new(0.0, y, width, h));
        y += h;
    }

    let mut list = None;
    let mut list_content = 0.0;
    let mut commands = Vec::new();
    let mut choice_rows = Vec::new();
    if show_list(state) {
        y += 8.0;
        let box_top = y;
        let content_width = width - 24.0;
        let mut cursor = 6.0;
        if state.kind == Some(DialogKind::Approve) {
            for command in &state.commands {
                let h = wrapped_height(canvas, &command.command, COMMAND_SIZE, content_width);
                let rect = Rect::new(12.0, box_top + cursor, content_width, h);
                commands.push(CommandRowLayout {
                    command: rect,
                    justification: None,
                });
                cursor += h;
                if let Some(why) = command.justification.as_ref() {
                    let text = format!("Why: {why}");
                    let h = wrapped_height(canvas, &text, JUSTIFICATION_SIZE, content_width);
                    let rect = Rect::new(12.0, box_top + cursor, content_width, h);
                    if let Some(last) = commands.last_mut() {
                        last.justification = Some(rect);
                    }
                    cursor += h;
                }
            }
            cursor += 6.0;
            list_content = cursor;
            let box_h = cursor.min(COMMANDS_MAX_HEIGHT);
            list = Some(Rect::new(0.0, box_top, width, box_h));
            y = box_top + box_h;
        } else {
            for option in &state.choice_options {
                cursor += 2.0;
                let text_width = (content_width - 20.0).max(0.0);
                let text_h = wrapped_height(canvas, option, CHOICE_SIZE, text_width);
                let row_h = text_h + 10.0;
                let border = Rect::new(12.0, box_top + cursor, content_width, row_h);
                choice_rows.push(border);
                cursor += row_h;
            }
            cursor += 6.0;
            list_content = cursor;
            let box_h = cursor.min(COMMANDS_MAX_HEIGHT);
            list = Some(Rect::new(0.0, box_top, width, box_h));
            y = box_top + box_h;
        }
    }

    let mut form_rows = Vec::new();
    if state.kind == Some(DialogKind::Form) {
        for (index, field) in state.form_fields.iter().enumerate() {
            y += 6.0;
            let label_w = label_natural_width(canvas, &field.label, FORM_LABEL_SIZE)
                .max(FORM_LABEL_MIN_WIDTH);
            let field_w = (width - label_w - 8.0).max(0.0);
            let row_h = ENTRY_HEIGHT + FORM_FIELD_PAD_Y * 2.0;
            let row = Rect::new(0.0, y, width, row_h);
            let label = Rect::new(0.0, y, label_w, row_h);
            let field = Rect::new(label_w + 8.0, y, field_w, row_h);
            form_rows.push(FormRowLayout {
                index,
                row,
                label,
                field,
            });
            y += row_h;
        }
    }

    let mut entry_row = None;
    let mut entry = None;
    let mut glyphs = Vec::new();
    let mut spinner = None;
    let mut actions = None;
    let action_labels = Vec::new();

    if state.entry_visible {
        y += 8.0;
        let row = Rect::new(0.0, y, width, ENTRY_ROW_HEIGHT);
        let content_w = width - 24.0;
        let mut action_count = 2usize;
        if state.eye_visible {
            action_count += 1;
        }
        if state.spinner_visible {
            action_count += 1;
        }
        let fixed = GLYPH_SLOT * action_count as f64;
        let entry_w = (content_w - fixed).max(40.0);
        let entry_rect = Rect::new(12.0, y + 6.0, entry_w, ENTRY_HEIGHT);
        let mut cursor = 12.0 + entry_w;
        if state.spinner_visible {
            cursor += ACTION_MARGIN;
            let rect = Rect::new(cursor, y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
            spinner = Some(rect);
            glyphs.push(GlyphLayout {
                id: ID_ENTRY + 1000,
                kind: GlyphKind::Spinner,
                rect,
            });
            cursor += GLYPH_BOX;
        }
        if state.eye_visible {
            cursor += ACTION_MARGIN;
            let rect = Rect::new(cursor, y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
            let kind = if state.entry_masked {
                GlyphKind::EyeClosed
            } else {
                GlyphKind::EyeOpen
            };
            glyphs.push(GlyphLayout {
                id: ID_EYE,
                kind,
                rect,
            });
            cursor += GLYPH_BOX;
        }
        cursor += ACTION_MARGIN;
        let cancel_rect = Rect::new(cursor, y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
        glyphs.push(GlyphLayout {
            id: ID_CANCEL,
            kind: GlyphKind::Cancel,
            rect: cancel_rect,
        });
        cursor += GLYPH_BOX;
        cursor += ACTION_MARGIN;
        let confirm_rect = Rect::new(cursor, y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
        glyphs.push(GlyphLayout {
            id: ID_CONFIRM,
            kind: GlyphKind::Confirm,
            rect: confirm_rect,
        });
        entry_row = Some(row);
        entry = Some(entry_rect);
        y += ENTRY_ROW_HEIGHT;
    } else if matches!(
        state.kind,
        Some(DialogKind::Approve | DialogKind::Confirm | DialogKind::Choice | DialogKind::Form)
    ) {
        y += 8.0;
        let items = compute_actions_items(state);
        let total = actions_natural_width(canvas, state);
        let mut cursor = width - total;
        let row_y = y;
        for item in items {
            match item {
                ActionItem::Spinner => {
                    cursor += ACTION_MARGIN;
                    let rect = Rect::new(cursor, row_y, GLYPH_BOX, ACTION_HEIGHT);
                    spinner = Some(rect);
                    glyphs.push(GlyphLayout {
                        id: ID_ENTRY + 1000,
                        kind: GlyphKind::Spinner,
                        rect,
                    });
                    cursor += GLYPH_BOX;
                }
                ActionItem::Glyph(kind, id) => {
                    cursor += ACTION_MARGIN;
                    let rect = Rect::new(cursor, row_y, GLYPH_BOX, ACTION_HEIGHT);
                    glyphs.push(GlyphLayout { id, kind, rect });
                    cursor += GLYPH_BOX;
                }
            }
        }
        actions = Some(Rect::new(width - total, row_y, total, ACTION_HEIGHT));
        y += ACTION_HEIGHT;
    }

    ContentLayout {
        width,
        height: y,
        title,
        body,
        approve_error,
        note,
        list,
        list_content,
        commands,
        choice_rows,
        form_rows,
        entry_row,
        entry,
        actions,
        glyphs,
        action_labels,
        spinner,
    }
}

fn to_output_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.x + CARD_PADDING,
        rect.y + CARD_PADDING,
        rect.width,
        rect.height,
    )
}

fn to_content_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.x - CARD_PADDING,
        rect.y - CARD_PADDING,
        rect.width,
        rect.height,
    )
}

fn map_layout(content: &ContentLayout, state: &DialogState) -> DialogLayout {
    let w = content.width;
    let h = content.height;
    let map = to_output_rect;
    let full_width = w + CARD_PADDING * 2.0;
    let full_height = h + CARD_PADDING * 2.0;
    let list = content.list.map(map);
    let commands = content
        .commands
        .iter()
        .map(|row| CommandRowLayout {
            command: map(row.command),
            justification: row.justification.map(map),
        })
        .collect();
    let choice_rows = content.choice_rows.iter().map(|r| map(*r)).collect();
    let form_rows = content
        .form_rows
        .iter()
        .map(|row| FormRowLayout {
            index: row.index,
            row: map(row.row),
            label: map(row.label),
            field: map(row.field),
        })
        .collect();
    let glyphs = content
        .glyphs
        .iter()
        .map(|glyph| GlyphLayout {
            id: glyph.id,
            kind: glyph.kind,
            rect: map(glyph.rect),
        })
        .collect();
    let action_labels = content
        .action_labels
        .iter()
        .map(|(rect, text)| (map(*rect), text.clone()))
        .collect();
    let view_height = list.map(|rect| rect.height).unwrap_or(0.0);
    let max_scroll = (content.list_content - view_height).max(0.0);
    DialogLayout {
        width: full_width,
        height: full_height,
        card: Rect::new(0.0, 0.0, full_width, full_height),
        title: map(content.title),
        body: content.body.map(map),
        approve_error: content.approve_error.map(map),
        note: content.note.map(map),
        list,
        list_content: content.list_content,
        list_scroll: state.choice_scroll.clamp(0.0, max_scroll),
        commands,
        choice_rows,
        choice_selected: state.choice_selected,
        form_rows,
        entry_row: content.entry_row.map(map),
        entry: content.entry.map(map),
        actions: content.actions.map(map),
        glyphs,
        action_labels,
        spinner: content.spinner.map(map),
        eye_visible: state.eye_visible,
    }
}

fn dialog_kind_code(state: &DialogState) -> u8 {
    match state.kind {
        None => 0,
        Some(DialogKind::Ask) => 1,
        Some(DialogKind::Approve) => 2,
        Some(DialogKind::Confirm) => 3,
        Some(DialogKind::Choice) => 4,
        Some(DialogKind::Form) => 5,
    }
}

fn layout_fingerprint(state: &DialogState) -> u64 {
    let mut hasher = DefaultHasher::new();
    dialog_kind_code(state).hash(&mut hasher);
    state.title.hash(&mut hasher);
    state.body.hash(&mut hasher);
    state.approve_error.hash(&mut hasher);
    state
        .note
        .as_ref()
        .map(|line| line.text.as_str())
        .hash(&mut hasher);
    state.commands.len().hash(&mut hasher);
    for command in &state.commands {
        command.command.hash(&mut hasher);
        command.justification.hash(&mut hasher);
    }
    state.choice_options.hash(&mut hasher);
    state.choice_selected.hash(&mut hasher);
    state.choice_scroll.to_bits().hash(&mut hasher);
    state.form_fields.len().hash(&mut hasher);
    for field in &state.form_fields {
        field.label.hash(&mut hasher);
    }
    state.entry_visible.hash(&mut hasher);
    state.entry_masked.hash(&mut hasher);
    state.eye_visible.hash(&mut hasher);
    state.spinner_visible.hash(&mut hasher);
    state.ok_label.hash(&mut hasher);
    state.cancel_label.hash(&mut hasher);
    hasher.finish()
}

/// Fingerprint of every dialog field that affects painted pixels.
pub(crate) fn visual_fingerprint(state: &DialogState) -> u64 {
    let mut hasher = DefaultHasher::new();
    layout_fingerprint(state).hash(&mut hasher);
    state.visible.hash(&mut hasher);
    state.note.as_ref().map(|line| line.warn).hash(&mut hasher);
    state.entry.text().hash(&mut hasher);
    state.entry.cursor().hash(&mut hasher);
    state.entry_red_error.hash(&mut hasher);
    state.placeholder.hash(&mut hasher);
    state.validating.hash(&mut hasher);
    if state.spinner_visible {
        state.spinner_angle().to_bits().hash(&mut hasher);
    }
    state.locked.hash(&mut hasher);
    state.hovered_action.hash(&mut hasher);
    state.selection.hash(&mut hasher);
    state.entry.selection().hash(&mut hasher);
    state
        .context_menu
        .as_ref()
        .map(|menu| {
            (
                menu.anchor.x.to_bits(),
                menu.anchor.y.to_bits(),
                menu.hovered,
                menu.pressed,
                menu.capabilities,
            )
        })
        .hash(&mut hasher);
    state.form_fields.len().hash(&mut hasher);
    for field in &state.form_fields {
        field.masked.hash(&mut hasher);
        field.input.text().hash(&mut hasher);
        field.input.cursor().hash(&mut hasher);
        field.input.selection().hash(&mut hasher);
        field.selection.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
std::thread_local! {
    static LAYOUT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn layout_build_count() -> usize {
    LAYOUT_BUILDS.with(std::cell::Cell::get)
}

fn calculate_dialog_layout(state: &DialogState) -> DialogLayout {
    #[cfg(test)]
    LAYOUT_BUILDS.with(|count| count.set(count.get() + 1));
    measure_canvas(|canvas| {
        let content = compute_content_layout(canvas, state);
        map_layout(&content, state)
    })
}

/// Build the layout for the current dialog state, reusing the last layout
/// when no geometry-affecting field changed.
pub fn dialog_layout(state: &DialogState) -> DialogLayout {
    let fingerprint = layout_fingerprint(state);
    if let Some((cached_fingerprint, cached)) = state.layout_cache.borrow().as_ref()
        && *cached_fingerprint == fingerprint
    {
        return cached.clone();
    }
    let layout = calculate_dialog_layout(state);
    *state.layout_cache.borrow_mut() = Some((fingerprint, layout.clone()));
    layout
}

fn content_pointer_x(x: f64) -> f64 {
    x - CARD_PADDING
}

fn dialog_content_rect(rect: Rect) -> Rect {
    to_content_rect(rect)
}

fn entry_viewport_rect(entry_rect: Rect) -> Rect {
    Rect::new(
        entry_rect.x,
        entry_rect.y,
        (entry_rect.width - ENTRY_TEXT_VIEWPORT_INSET).max(0.0),
        entry_rect.height,
    )
}

fn entry_level_style(size: f64) -> TextStyle {
    text_style(size, ink_paint(), TextStyleWeight::Normal)
}

fn entry_content_inner(layout: &DialogLayout) -> Option<Rect> {
    let rect = dialog_content_rect(layout.entry?);
    Some(entry_viewport_rect(rect))
}

fn form_field_content_inner(layout: &DialogLayout, index: usize) -> Option<Rect> {
    let row = layout.form_rows.get(index)?;
    let field = dialog_content_rect(row.field);
    let entry = Rect::new(
        field.x + FORM_FIELD_PAD_X,
        field.y + FORM_FIELD_PAD_Y,
        (field.width - FORM_FIELD_PAD_X * 2.0).max(0.0),
        ENTRY_HEIGHT,
    );
    Some(entry_viewport_rect(entry))
}

/// Character boundary under pointer x in the prompt entry.
pub fn entry_index_at_x(state: &DialogState, layout: &DialogLayout, x: f64) -> Option<usize> {
    let inner = entry_content_inner(layout)?;
    let style = entry_level_style(ENTRY_SIZE);
    let px = content_pointer_x(x);
    measure_canvas(|canvas| Some(state.entry.index_at_x(canvas, inner, &style, px)))
}

/// Place the prompt entry caret at pointer x and anchor the drag there.
pub fn entry_press_at_x(state: &mut DialogState, layout: &DialogLayout, x: f64) -> Option<usize> {
    let inner = entry_content_inner(layout)?;
    let style = entry_level_style(ENTRY_SIZE);
    let px = content_pointer_x(x);
    measure_canvas(|canvas| Some(state.entry.pointer_press_x(canvas, inner, &style, px)))
}

/// Extend the active prompt entry drag selection to pointer x.
pub fn entry_drag_to_x(state: &mut DialogState, layout: &DialogLayout, x: f64) -> Option<usize> {
    let inner = entry_content_inner(layout)?;
    let style = entry_level_style(ENTRY_SIZE);
    let px = content_pointer_x(x);
    measure_canvas(|canvas| Some(state.entry.pointer_drag_x(canvas, inner, &style, px)))
}

/// Surface x of one character boundary in the prompt entry.
pub fn entry_caret_x(state: &DialogState, layout: &DialogLayout, index: usize) -> Option<f64> {
    let inner = entry_content_inner(layout)?;
    let style = entry_level_style(ENTRY_SIZE);
    let content_x = measure_canvas(|canvas| state.entry.char_x(canvas, inner, &style, index));
    Some(content_x + CARD_PADDING)
}

/// Character boundary under pointer x in one form field.
pub fn form_field_index_at_x(
    state: &DialogState,
    layout: &DialogLayout,
    index: usize,
    x: f64,
) -> Option<usize> {
    let field = state.form_fields.get(index)?;
    let inner = form_field_content_inner(layout, index)?;
    let style = entry_level_style(FORM_ENTRY_SIZE);
    let px = content_pointer_x(x);
    measure_canvas(|canvas| Some(field.input.index_at_x(canvas, inner, &style, px)))
}

/// Place a form field caret at pointer x and anchor the drag there.
pub fn form_field_press_at_x(
    state: &mut DialogState,
    layout: &DialogLayout,
    index: usize,
    x: f64,
) -> Option<usize> {
    let inner = form_field_content_inner(layout, index)?;
    let style = entry_level_style(FORM_ENTRY_SIZE);
    let px = content_pointer_x(x);
    let field = state.form_fields.get_mut(index)?;
    measure_canvas(|canvas| Some(field.input.pointer_press_x(canvas, inner, &style, px)))
}

/// Extend an active form field drag selection to pointer x.
pub fn form_field_drag_to_x(
    state: &mut DialogState,
    layout: &DialogLayout,
    index: usize,
    x: f64,
) -> Option<usize> {
    let inner = form_field_content_inner(layout, index)?;
    let style = entry_level_style(FORM_ENTRY_SIZE);
    let px = content_pointer_x(x);
    let field = state.form_fields.get_mut(index)?;
    measure_canvas(|canvas| Some(field.input.pointer_drag_x(canvas, inner, &style, px)))
}

/// Surface x of one character boundary in one form field.
pub fn form_field_caret_x(
    state: &DialogState,
    layout: &DialogLayout,
    index: usize,
    caret: usize,
) -> Option<f64> {
    let field = state.form_fields.get(index)?;
    let inner = form_field_content_inner(layout, index)?;
    let style = entry_level_style(FORM_ENTRY_SIZE);
    let content_x = measure_canvas(|canvas| field.input.char_x(canvas, inner, &style, caret));
    Some(content_x + CARD_PADDING)
}

pub(crate) fn surface_from_frame(frame: &RenderedFrame) -> Result<cairo::ImageSurface, String> {
    cairo::ImageSurface::create_for_data(
        frame.data.clone(),
        cairo::Format::ARgb32,
        frame.width,
        frame.height,
        frame.stride,
    )
    .map_err(|error| error.to_string())
}

fn draw_label(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    wrap: Option<f64>,
    vcenter: bool,
) {
    if text.is_empty() {
        return;
    }
    let mut style = text_style(size, colour, TextStyleWeight::Normal);
    if let Some(width) = wrap {
        style = style.with_wrap_width(width);
    }
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let offset = if vcenter {
        ((rect.height - metrics.logical_height.ceil()).max(0.0)) / 2.0
    } else {
        0.0
    };
    canvas.draw_layout(rect.x, rect.y + offset, &layout);
}

fn text_prefix_width(canvas: &Canvas, chars: &[char], end: usize, style: &TextStyle) -> f64 {
    if end == 0 {
        return 0.0;
    }
    let prefix: String = chars[..end.min(chars.len())].iter().collect();
    let layout = canvas.pango_layout_logical(&prefix, style);
    canvas.layout_metrics(&layout).logical_width
}

#[allow(clippy::too_many_arguments)]
fn draw_entry_text(
    canvas: &Canvas,
    rect: Rect,
    display: &str,
    placeholder: &str,
    size: f64,
    colour: Paint,
    selection: Option<(usize, usize)>,
    cursor: usize,
    focused: bool,
) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(rect.x, rect.y, rect.width, rect.height);
    cr.clip();
    let is_placeholder = display.is_empty();
    let text = if is_placeholder { placeholder } else { display };
    let paint = if is_placeholder { ink_paint() } else { colour };
    let style = text_style(size, paint, TextStyleWeight::Normal);
    let layout = canvas.pango_layout_logical(text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let chars: Vec<char> = text.chars().collect();
    let offset = if is_placeholder || !focused {
        0.0
    } else {
        let cursor_x = text_prefix_width(canvas, &chars, cursor.min(chars.len()), &style);
        let viewport = (rect.width - ENTRY_TEXT_VIEWPORT_INSET).max(0.0);
        entry_scroll_offset(metrics.logical_width, viewport, cursor_x)
    };
    if !text.is_empty() {
        let line_h = metrics.logical_height.ceil();
        let y = rect.y + (((rect.height - line_h).max(0.0)) / 2.0).floor();
        if is_placeholder {
            let matrix = cr.matrix();
            let clip_y = (matrix.y0() + matrix.yy() * (y + metrics.ink_y)).round();
            let clip_y = (clip_y - matrix.y0()) / matrix.yy() + 0.5 / matrix.yy();
            canvas.paint_group(0.55, |group| {
                group.draw_layout_clipped(
                    rect.x,
                    y,
                    rect.x,
                    clip_y,
                    rect.width,
                    rect.height * 2.0,
                    &layout,
                );
            });
        } else {
            canvas.draw_layout(rect.x - offset, y, &layout);
        }
    }
    tinshell_ui::draw_text_caret_and_selection(
        canvas,
        &tinshell_ui::TextCaretSpec {
            text: if is_placeholder { "" } else { display },
            style: &style,
            inner: Rect::new(
                rect.x,
                rect.y,
                (rect.width - ENTRY_TEXT_VIEWPORT_INSET).max(0.0),
                rect.height,
            ),
            cursor: if is_placeholder { 0 } else { cursor },
            selection: if is_placeholder {
                None
            } else {
                display_selection(selection, display.chars().count())
            },
            scroll: offset,
            focused,
            caret_visible: true,
            caret_colour: accent_paint(),
            selection_colour: Paint::new(51.0 / 255.0, 131.0 / 255.0, 228.0 / 255.0, 76.0 / 255.0),
        },
    );
    let _ = cr.restore();
}

fn display_selection(selection: Option<(usize, usize)>, len: usize) -> Option<(usize, usize)> {
    let (start, end) = selection?;
    let start = start.min(len);
    let end = end.min(len);
    if start >= end {
        None
    } else {
        Some((start, end))
    }
}

fn draw_glyph(
    canvas: &Canvas,
    rect: Rect,
    kind: GlyphKind,
    colour: Paint,
    hovered: bool,
    disabled: bool,
) {
    let family = UiStyle::builtin().font_family;
    let draw = |painter: &Canvas| {
        if hovered && !disabled {
            let paint = Paint::from_rgb8(255, 255, 255, 1.0);
            let _ = draw_hover_glyph(painter, rect, kind.codepoint(), &family, paint);
        } else {
            let _ = painter.draw_glyph_boxed(
                rect,
                kind.codepoint(),
                &family,
                GLYPH_FONT_SIZE,
                colour,
                TextStyleWeight::Normal,
            );
        }
    };
    if disabled {
        canvas.paint_group(0.35, draw);
    } else {
        draw(canvas);
    }
}

fn draw_hover_glyph(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    family: &str,
    colour: Paint,
) -> Result<(), cairo::Error> {
    let (probe_surface, probe_cr) = Canvas::new_surface(1, 1)?;
    let probe = Canvas::new(&probe_cr);
    probe
        .context()
        .select_font_face(family, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    probe.context().set_font_size(GLYPH_FONT_SIZE);
    let extents = probe.context().text_extents(glyph)?;
    drop(probe_surface);
    let box_size = rect.width;
    let half = box_size / 2.0;
    let tx = half - extents.width() / 2.0 - extents.x_bearing();
    let ty = half - extents.height() / 2.0 - extents.y_bearing();
    let box_y = rect.y + rect.height / 2.0 - half;
    let recording = cairo::RecordingSurface::create(
        cairo::Content::ColorAlpha,
        Some(cairo::Rectangle::new(0.0, 0.0, box_size, box_size)),
    )?;
    {
        let cr = cairo::Context::new(&recording)?;
        let glow = cairo::RadialGradient::new(half, half, 0.5, half, half, half);
        glow.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.18);
        glow.add_color_stop_rgba(0.6, 1.0, 1.0, 1.0, 0.18 * 0.36);
        glow.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        cr.set_source(&glow)?;
        cr.arc(half, half, half, 0.0, std::f64::consts::TAU);
        cr.fill()?;
        cr.select_font_face(family, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(GLYPH_FONT_SIZE);
        cr.set_source_rgba(colour.r, colour.g, colour.b, colour.a);
        cr.move_to(tx, ty);
        cr.show_text(glyph)?;
    }
    let cr = canvas.context();
    cr.set_source_surface(&recording, rect.x, box_y)?;
    cr.paint()?;
    Ok(())
}

/// Draw the dialog into a canvas.
pub fn draw_dialog(canvas: &Canvas, layout: &DialogLayout, state: &DialogState) {
    let content = to_content_rect;
    let cr = canvas.context();
    canvas.mark_backdrop_filter();
    let _ = cr.save();

    let card_rect = layout.card;
    for shadow in [
        GskShadow {
            offset_x: 0.0,
            offset_y: 0.0,
            spread: 1.0,
            blur_radius: 0.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.03),
        },
        GskShadow {
            offset_x: 0.0,
            offset_y: 1.0,
            spread: 1.0,
            blur_radius: 3.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.07),
        },
        GskShadow {
            offset_x: 0.0,
            offset_y: 2.0,
            spread: 2.0,
            blur_radius: 6.0,
            colour: Paint::new(0.0, 0.0, 0.0, 0.03),
        },
    ] {
        canvas.fill_gsk_outset_shadow(card_rect, CornerRadii::uniform(CARD_RADIUS), &shadow);
    }
    canvas.fill_rounded_rect_masked(card_rect, CornerRadii::uniform(CARD_RADIUS), panel_paint());
    cr.translate(CARD_PADDING, CARD_PADDING);

    let title_rect = content(layout.title);
    draw_label(
        canvas,
        title_rect,
        &state.title,
        TITLE_SIZE,
        ink_emphasis_paint(),
        None,
        false,
    );
    if let (Some(rect), Some(text)) = (layout.body, state.body.as_deref()) {
        let rect = content(rect);
        draw_label(
            canvas,
            rect,
            text,
            BODY_SIZE,
            body_paint(),
            Some(rect.width),
            false,
        );
    }
    if let (Some(rect), Some(text)) = (layout.approve_error, state.approve_error.as_deref()) {
        let rect = content(rect);
        draw_label(
            canvas,
            rect,
            text,
            NOTE_SIZE,
            error_paint(),
            Some(rect.width),
            false,
        );
    }
    if let (Some(rect), Some(line)) = (layout.note, state.note.as_ref()) {
        let rect = content(rect);
        let colour = if line.warn {
            warning_paint()
        } else {
            ink_muted_paint()
        };
        draw_label(
            canvas,
            rect,
            &line.text,
            NOTE_SIZE,
            colour,
            Some(rect.width),
            false,
        );
    }

    if let Some(list) = layout.list {
        let list_rect = content(list);
        canvas.fill_rounded_rect_masked(
            list_rect,
            CornerRadii::uniform(COMMANDS_RADIUS),
            wash_paint(),
        );
        let _ = cr.save();
        cr.rectangle(list_rect.x, list_rect.y, list_rect.width, list_rect.height);
        cr.clip();
        cr.translate(0.0, -layout.list_scroll);
        if state.kind == Some(DialogKind::Approve) {
            for (index, row) in layout.commands.iter().enumerate() {
                let Some(command) = state.commands.get(index) else {
                    continue;
                };
                let rect = content(row.command);
                draw_label(
                    canvas,
                    rect,
                    &command.command,
                    COMMAND_SIZE,
                    ink_paint(),
                    Some(rect.width),
                    false,
                );
                if let (Some(just), Some(why)) =
                    (row.justification, command.justification.as_deref())
                {
                    let text = format!("Why: {why}");
                    let rect = content(just);
                    draw_label(
                        canvas,
                        rect,
                        &text,
                        JUSTIFICATION_SIZE,
                        body_paint(),
                        Some(rect.width),
                        false,
                    );
                }
            }
        } else {
            for (index, option) in state.choice_options.iter().enumerate() {
                let Some(row) = layout.choice_rows.get(index) else {
                    continue;
                };
                let rect = content(*row);
                let hovered = state.hovered_action == Some(ID_CHOICE_BASE + index as u64);
                if index == state.choice_selected {
                    canvas.fill_rounded_rect_masked(
                        rect,
                        CornerRadii::uniform(CHOICE_RADIUS),
                        selected_paint(),
                    );
                } else if hovered {
                    canvas.fill_rounded_rect_masked(
                        rect,
                        CornerRadii::uniform(CHOICE_RADIUS),
                        hover_paint(),
                    );
                }
                let colour = if index == state.choice_selected {
                    ink_emphasis_paint()
                } else {
                    ink_paint()
                };
                let text_rect = Rect::new(
                    rect.x + 10.0,
                    rect.y + 5.0,
                    (rect.width - 20.0).max(0.0),
                    (rect.height - 10.0).max(0.0),
                );
                draw_label(
                    canvas,
                    text_rect,
                    option,
                    CHOICE_SIZE,
                    colour,
                    Some(text_rect.width),
                    false,
                );
            }
        }
        let _ = cr.restore();
    }

    for row in &layout.form_rows {
        let field = content(row.field);
        canvas.fill_rounded_rect_masked(field, CornerRadii::uniform(FIELD_RADIUS), wash_paint());
        let label = content(row.label);
        draw_label(
            canvas,
            label,
            &state.form_fields[row.index].label,
            FORM_LABEL_SIZE,
            ink_muted_paint(),
            None,
            true,
        );
        let entry_rect = Rect::new(
            field.x + FORM_FIELD_PAD_X,
            field.y + FORM_FIELD_PAD_Y,
            (field.width - FORM_FIELD_PAD_X * 2.0).max(0.0),
            ENTRY_HEIGHT,
        );
        let display = state.field_display(row.index);
        draw_entry_text(
            canvas,
            entry_rect,
            &display,
            "",
            FORM_ENTRY_SIZE,
            ink_paint(),
            state.field_visual_selection(row.index),
            state.form_fields[row.index].input.cursor(),
            state.focus == crate::state::FocusTarget::FormField(row.index),
        );
    }

    if let Some(row) = layout.entry_row {
        let rect = content(row);
        canvas.fill_rounded_rect_masked(rect, CornerRadii::uniform(ENTRY_ROW_RADIUS), wash_paint());
    }
    if let Some(entry) = layout.entry {
        let rect = content(entry);
        let display = state.entry_display();
        let colour = if state.entry_red_error {
            error_paint()
        } else if state.locked {
            Paint::from_rgb8(230, 230, 230, 0.4)
        } else {
            ink_paint()
        };
        // Masked ask dialogs match the captured v1 prompt: the password field
        // paints no placeholder hint. Masked approvals still show theirs.
        let placeholder = if state.entry_masked && state.kind == Some(DialogKind::Ask) {
            ""
        } else {
            &state.placeholder
        };
        draw_entry_text(
            canvas,
            rect,
            &display,
            placeholder,
            ENTRY_SIZE,
            colour,
            state.entry_selection(),
            state.entry.cursor(),
            state.focus == crate::state::FocusTarget::Entry,
        );
    }

    for glyph in &layout.glyphs {
        let rect = content(glyph.rect);
        let hovered = state.hovered_action == Some(glyph.id);
        if glyph.kind == GlyphKind::Spinner {
            let angle = state.spinner_angle();
            let cr = canvas.context();
            let rotated = angle.abs() > 0.005;
            if rotated {
                let cx = rect.x + rect.width / 2.0;
                let cy = rect.y + rect.height / 2.0;
                let _ = cr.save();
                cr.translate(cx, cy);
                cr.rotate(angle);
                cr.translate(-cx, -cy);
            }
            draw_glyph(canvas, rect, glyph.kind, accent_paint(), false, false);
            if rotated {
                let _ = cr.restore();
            }
        } else {
            draw_glyph(
                canvas,
                rect,
                glyph.kind,
                glyph_rest_paint(),
                hovered,
                state.validating || state.locked,
            );
        }
    }
    if let Some(spinner) = layout.spinner {
        let _ = content(spinner);
    }
    for (rect, text) in &layout.action_labels {
        let rect = content(*rect);
        draw_label(
            canvas,
            rect,
            text,
            ACTION_LABEL_SIZE,
            body_paint(),
            None,
            true,
        );
    }
    let _ = cr.restore();
    if let Some(menu) = crate::ui::dialog_context_menu(state, layout) {
        menu.draw(canvas);
    }
}

/// Render the current dialog state to an ARGB32 surface at `scale`.
pub fn render_dialog_surface(
    state: &DialogState,
    scale: f64,
) -> Result<cairo::ImageSurface, String> {
    let layout = dialog_layout(state);
    let (width, height) = crate::ui::dialog_surface_size(state);
    HeadlessSurface::render(RenderTarget::new(width, height, scale), |canvas| {
        draw_dialog(canvas, &layout, state)
    })
    .map_err(|error| error.to_string())
}

/// Render the current dialog state to PNG bytes at `scale`.
pub fn render_dialog_png(state: &DialogState, scale: f64) -> Result<Vec<u8>, String> {
    let layout = dialog_layout(state);
    let (width, height) = crate::ui::dialog_surface_size(state);
    HeadlessSurface::render_png(RenderTarget::new(width, height, scale), |canvas| {
        draw_dialog(canvas, &layout, state)
    })
    .map_err(|error| error.to_string())
}

/// Rendered frame pixels in premultiplied ARGB32 order.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderedFrame {
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub data: Vec<u8>,
    pub layout: DialogLayout,
}

/// Render the dialog to raw ARGB32 pixels at `scale`.
pub fn render_dialog_frame(state: &DialogState, scale: f64) -> Result<RenderedFrame, String> {
    let layout = dialog_layout(state);
    let (width, height) = crate::ui::dialog_surface_size(state);
    let surface = HeadlessSurface::render(RenderTarget::new(width, height, scale), |canvas| {
        draw_dialog(canvas, &layout, state)
    })
    .map_err(|error| error.to_string())?;
    let width = surface.width();
    let height = surface.height();
    let stride = surface.stride();
    let mut data = Vec::new();
    surface
        .with_data(|bytes| data.extend_from_slice(bytes))
        .map_err(|error| error.to_string())?;
    Ok(RenderedFrame {
        width,
        height,
        stride,
        data,
        layout,
    })
}

/// Return a point inside the first glyph rectangle matching `id`.
pub fn glyph_centre(state: &DialogState, id: u64) -> Option<Point> {
    let layout = dialog_layout(state);
    layout
        .glyphs
        .iter()
        .find(|glyph| glyph.id == id)
        .map(|glyph| {
            Point::new(
                glyph.rect.x + glyph.rect.width / 2.0,
                glyph.rect.y + glyph.rect.height / 2.0,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialog::{
        ApproveCommand, ApprovePayload, ChoicePayload, ConfirmPayload, FormField, FormPayload,
        InputMode, PromptRequest,
    };
    use crate::state::{DialogState, FocusTarget, StateStep};
    use crate::system::{CACHE_NOTE, ValidationResult};
    use std::path::PathBuf;

    fn state() -> DialogState {
        DialogState::with_home(PathBuf::from("/tmp"))
    }

    fn ask_state(mode: InputMode, placeholder: Option<&str>) -> DialogState {
        let mut state = state();
        state
            .open_ask(
                PromptRequest {
                    mode,
                    title: "Input".into(),
                    body: Some("Enter a value".into()),
                    placeholder: placeholder.map(ToString::to_string),
                },
                0,
            )
            .unwrap();
        state
    }

    fn approve_state(cache_valid: Option<bool>) -> DialogState {
        let mut state = state();
        state
            .open_approve(
                ApprovePayload {
                    title: Some("Run commands?".into()),
                    commands: vec![
                        ApproveCommand {
                            command: "pacman -Syu".into(),
                            justification: Some("update packages".into()),
                        },
                        ApproveCommand {
                            command: "systemctl --user restart tinshell-shell".into(),
                            justification: None,
                        },
                    ],
                    justification: Some("Apply the update".into()),
                    error: None,
                    cache_valid,
                },
                0,
            )
            .unwrap();
        state
    }

    fn approve_error_state(message: &str) -> DialogState {
        let mut state = state();
        state
            .open_approve(
                ApprovePayload {
                    title: Some("Run commands?".into()),
                    commands: vec![ApproveCommand {
                        command: "echo ok".into(),
                        justification: None,
                    }],
                    justification: Some("Apply the update".into()),
                    error: Some(message.to_string()),
                    cache_valid: Some(false),
                },
                0,
            )
            .unwrap();
        state
    }

    fn confirm_state() -> DialogState {
        let mut state = state();
        state
            .open_confirm(
                ConfirmPayload {
                    title: "Continue?".into(),
                    body: Some("This action changes the session".into()),
                    ok_label: Some("Yes".into()),
                    cancel_label: Some("No".into()),
                },
                0,
            )
            .unwrap();
        state
    }

    fn choice_state(count: usize) -> DialogState {
        let mut state = state();
        let options: Vec<String> = (0..count).map(|index| format!("option {index}")).collect();
        state
            .open_choice(
                ChoicePayload {
                    title: "Pick one".into(),
                    body: Some("Select an option".into()),
                    options,
                },
                0,
            )
            .unwrap();
        state
    }

    fn form_state() -> DialogState {
        let mut state = state();
        state
            .open_form(
                FormPayload {
                    title: "Details".into(),
                    body: Some("Fill the fields".into()),
                    fields: vec![
                        FormField {
                            key: "name".into(),
                            label: "Name".into(),
                            masked: false,
                        },
                        FormField {
                            key: "secret".into(),
                            label: "Secret".into(),
                            masked: true,
                        },
                    ],
                },
                0,
            )
            .unwrap();
        state.type_text("Ada");
        state
    }

    fn error_state() -> DialogState {
        let mut state = state();
        state
            .open_approve(
                ApprovePayload {
                    title: Some("Approve as root?".into()),
                    commands: vec![ApproveCommand {
                        command: "echo ok".into(),
                        justification: None,
                    }],
                    justification: None,
                    error: None,
                    cache_valid: Some(false),
                },
                0,
            )
            .unwrap();
        state.type_text("fixture-pass");
        let step = state.submit(0);
        let StateStep::ValidatePassword { id, .. } = step else {
            panic!("expected validation step");
        };
        state.finish_validation(id, ValidationResult::failure("Authentication failure"), 0);
        state
    }

    fn validating_state() -> DialogState {
        let mut state = state();
        state
            .open_approve(
                ApprovePayload {
                    title: Some("Approve as root?".into()),
                    commands: vec![ApproveCommand {
                        command: "echo ok".into(),
                        justification: None,
                    }],
                    justification: None,
                    error: None,
                    cache_valid: Some(false),
                },
                0,
            )
            .unwrap();
        state.type_text("fixture-pass");
        state.submit(0);
        state
    }

    fn expired_cache_state() -> DialogState {
        let mut state = state();
        let step = state
            .open_approve(
                ApprovePayload {
                    title: Some("Approve as root?".into()),
                    commands: vec![ApproveCommand {
                        command: "echo ok".into(),
                        justification: None,
                    }],
                    justification: None,
                    error: None,
                    cache_valid: None,
                },
                0,
            )
            .unwrap();
        let StateStep::ProbeCache { id, purpose } = step else {
            panic!("expected initial cache probe");
        };
        state.finish_cache_probe(id, purpose, true, 0);
        let StateStep::ProbeCache { id, purpose } = state.submit(30000) else {
            panic!("expected submit cache probe");
        };
        state.finish_cache_probe(id, purpose, false, 30000);
        state
    }

    fn expect_png(name: &str, state: &DialogState) -> Vec<u8> {
        let first = render_dialog_png(state, 2.0).unwrap();
        let second = render_dialog_png(state, 2.0).unwrap();
        assert_eq!(first, second, "{name} render is not deterministic");
        assert!(
            first.starts_with(&[0x89, b'P', b'N', b'G']),
            "{name} is not PNG"
        );
        if let Ok(dir) = std::env::var("TINSHELL_PROMPTD_RENDER_DIR") {
            let dir = PathBuf::from(dir);
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join(format!("{name}.png"));
            let _ = std::fs::write(path, &first);
        }
        first
    }

    #[test]
    fn every_dialog_kind_and_error_state_renders_deterministically() {
        let mut text_state = ask_state(InputMode::Text, Some("/tmp/example"));
        text_state.type_text("/tmp/example.txt");
        let states: Vec<(&str, DialogState)> = vec![
            ("promptd-ask-masked", ask_state(InputMode::Masked, None)),
            (
                "promptd-ask-text",
                ask_state(InputMode::Text, Some("/tmp/example")),
            ),
            ("promptd-ask-number", ask_state(InputMode::Number, None)),
            ("promptd-approve-password", approve_state(Some(false))),
            ("promptd-approve-cache", approve_state(Some(true))),
            ("promptd-approve-validating", validating_state()),
            ("promptd-approve-expired", expired_cache_state()),
            ("promptd-approve-error", error_state()),
            (
                "promptd-approve-payload-error",
                approve_error_state("Previous approval failed"),
            ),
            ("promptd-confirm", confirm_state()),
            ("promptd-choice", choice_state(4)),
            ("promptd-choice-scroll", choice_state(30)),
            ("promptd-form", form_state()),
            ("promptd-long-text", text_state),
        ];
        for (name, state) in &states {
            let _ = expect_png(name, state);
        }
        let error = render_dialog_png(&error_state(), 2.0).unwrap();
        let password = render_dialog_png(&approve_state(Some(false)), 2.0).unwrap();
        assert_ne!(error, password, "error state must paint the red entry");
        let validating = render_dialog_png(&validating_state(), 2.0).unwrap();
        assert_ne!(validating, password, "validation spinner must paint");
        let cache = render_dialog_png(&approve_state(Some(true)), 2.0).unwrap();
        assert_ne!(cache, password, "cache note must paint");
        let expired = expired_cache_state();
        assert_eq!(
            expired.note.as_ref().unwrap().text,
            crate::system::CACHE_EXPIRED_NOTE
        );
        assert!(expired.note.as_ref().unwrap().warn);
        let expired_png = render_dialog_png(&expired, 2.0).unwrap();
        assert_ne!(expired_png, password, "expired note must paint");
    }

    #[test]
    fn layout_uses_documented_tokens_and_geometry() {
        let mut masked = ask_state(InputMode::Masked, None);
        let layout = dialog_layout(&masked);
        assert_eq!(layout.width, DIALOG_WIDTH);
        assert_eq!(layout.card.x, 0.0);
        assert_eq!(layout.card.y, 0.0);
        assert_eq!(layout.card.width, DIALOG_WIDTH);
        assert_eq!(layout.title.x, CARD_PADDING);
        assert_eq!(layout.title.y, CARD_PADDING);
        assert_eq!(layout.title.width, DIALOG_WIDTH - CARD_PADDING * 2.0);
        let row = layout.entry_row.unwrap();
        assert!(row.width >= ENTRY_MIN_WIDTH * 0.9);
        assert!(row.height > 34.0);
        let entry = layout.entry.unwrap();
        assert!(entry.height > 26.0);
        assert!(layout.eye_visible);
        for glyph in &layout.glyphs {
            assert!(glyph.rect.width > 10.0);
            assert!(glyph.rect.height > 26.0);
        }
        assert!(layout.actions.is_none());
        assert_eq!(layout.card.bottom(), layout.height);

        masked.toggle_eye();
        let layout = dialog_layout(&masked);
        let eye = layout
            .glyphs
            .iter()
            .find(|glyph| glyph.id == ID_EYE)
            .unwrap();
        assert_eq!(eye.kind, GlyphKind::EyeOpen);

        let confirm = dialog_layout(&confirm_state());
        assert!(confirm.action_labels.is_empty());
        assert!(confirm.entry.is_none());
        assert!(confirm.actions.is_some());

        let form = dialog_layout(&form_state());
        assert_eq!(form.form_rows.len(), 2);
        assert!(form.form_rows[0].row.height >= 24.0);
        assert!(form.form_rows[0].label.width >= FORM_LABEL_MIN_WIDTH * 0.9);
        assert!(form.form_rows[0].field.x > form.form_rows[0].label.x);
    }

    #[test]
    fn scrolling_lists_cap_at_320_and_clamp_offset() {
        let mut state = choice_state(30);
        let layout = dialog_layout(&state);
        let list = layout.list.unwrap();
        assert!(list.height <= COMMANDS_MAX_HEIGHT);
        assert!(layout.list_content > list.height);
        state.choice_scroll = 100000.0;
        let layout = dialog_layout(&state);
        assert_eq!(
            layout.list_scroll,
            layout.list_content - layout.list.unwrap().height
        );
        let short = dialog_layout(&choice_state(2));
        assert!(short.list.unwrap().height < COMMANDS_MAX_HEIGHT);
    }

    #[test]
    fn palette_tokens_match_promptd_stylesheet_values() {
        assert_eq!(BODY_COLOUR, (201, 201, 201));
        assert_eq!(ERROR_COLOUR, (255, 107, 107));
        assert_eq!(WARNING_COLOUR, (240, 179, 90));
        assert_eq!(ACCENT_COLOUR, (138, 181, 247));
        let warning = warning_paint();
        assert!((warning.a - 1.0).abs() < f64::EPSILON);
        let frame = render_dialog_frame(&approve_state(Some(false)), 2.0).unwrap();
        assert_eq!(frame.width, (DIALOG_WIDTH * 2.0) as i32);
        let centre_x = frame.width / 2;
        let bottom_y = frame.height - 8;
        let offset = (bottom_y * frame.stride + centre_x * 4) as usize;
        let alpha = frame.data[offset + 3];
        assert!((120..=136).contains(&alpha), "card panel alpha was {alpha}");
    }

    #[test]
    fn approve_payload_error_renders_as_visible_text() {
        let with_error = approve_error_state("Previous approval failed");
        let layout = dialog_layout(&with_error);
        let rect = layout.approve_error.expect("error line has a layout rect");
        assert_eq!(rect.x, CARD_PADDING);
        assert_eq!(rect.width, DIALOG_WIDTH - CARD_PADDING * 2.0);
        assert!(rect.height > 0.0);
        let mut without_error = approve_error_state("Previous approval failed");
        without_error.approve_error = None;
        assert!(layout.height > dialog_layout(&without_error).height);
        let with_png = render_dialog_png(&with_error, 2.0).unwrap();
        let without_png = render_dialog_png(&without_error, 2.0).unwrap();
        assert_ne!(with_png, without_png);
        let _ = expect_png("promptd-approve-payload-error", &with_error);
    }

    #[test]
    fn layout_cache_reuses_geometry_and_invalidates_on_content_changes() {
        let mut state = approve_state(Some(false));
        let before = layout_build_count();
        let first = dialog_layout(&state);
        assert_eq!(layout_build_count(), before + 1);
        let fingerprint = layout_fingerprint(&state);
        state.pointer_move(Point::new(5.0, 5.0));
        state.insert_char('x');
        assert_eq!(layout_fingerprint(&state), fingerprint);
        assert_eq!(dialog_layout(&state), first);
        assert_eq!(dialog_layout(&state), first);
        assert_eq!(layout_build_count(), before + 1);
        state.title = "A much longer approval title that changes the card width".into();
        assert_ne!(layout_fingerprint(&state), fingerprint);
        let changed = dialog_layout(&state);
        assert_ne!(changed.width, first.width);
        assert_eq!(layout_build_count(), before + 2);
        let expected = calculate_dialog_layout(&state);
        assert_eq!(changed, expected);
    }

    #[test]
    fn cached_frame_surface_matches_direct_render_pixels() {
        let state = approve_state(Some(false));
        let frame = render_dialog_frame(&state, 2.0).unwrap();
        let cached = surface_from_frame(&frame).unwrap();
        let direct = render_dialog_surface(&state, 2.0).unwrap();
        let mut cached_data = Vec::new();
        cached
            .with_data(|data| cached_data.extend_from_slice(data))
            .unwrap();
        let mut direct_data = Vec::new();
        direct
            .with_data(|data| direct_data.extend_from_slice(data))
            .unwrap();
        assert_eq!(cached_data, direct_data);
        assert_eq!(cached_data, frame.data);
    }

    #[test]
    fn validation_spinner_renders_at_distinct_phases() {
        let mut state = validating_state();
        let base = render_dialog_png(&state, 2.0).unwrap();
        let base_fingerprint = visual_fingerprint(&state);
        state.tick(16);
        assert!(state.spinner_angle() > 0.0);
        assert_ne!(visual_fingerprint(&state), base_fingerprint);
        let rotated = render_dialog_png(&state, 2.0).unwrap();
        assert_ne!(base, rotated, "rotating spinner must change the frame");
        let same = render_dialog_png(&state, 2.0).unwrap();
        assert_eq!(rotated, same, "a fixed phase renders deterministically");
    }

    #[test]
    fn visual_fingerprint_tracks_hover_and_entry_text() {
        let mut state = approve_state(Some(false));
        let base = visual_fingerprint(&state);
        state.pointer_move(Point::new(5.0, 5.0));
        assert_eq!(visual_fingerprint(&state), base);
        state.insert_char('x');
        assert_ne!(visual_fingerprint(&state), base);
        let after_text = visual_fingerprint(&state);
        let confirm = glyph_centre(&state, ID_CONFIRM).unwrap();
        state.pointer_move(confirm);
        assert_ne!(visual_fingerprint(&state), after_text);
        let hovered = visual_fingerprint(&state);
        state.pointer_move(confirm);
        assert_eq!(visual_fingerprint(&state), hovered);
    }

    #[test]
    fn cache_note_renders_and_resets_before_other_kinds() {
        let mut state = approve_state(Some(true));
        let layout = dialog_layout(&state);
        assert!(layout.note.is_some());
        assert_eq!(state.note.as_ref().unwrap().text, CACHE_NOTE);
        assert!(layout.entry.is_none());
        state.cancel(0);
        state
            .open_confirm(
                ConfirmPayload {
                    title: "Next".into(),
                    body: None,
                    ok_label: None,
                    cancel_label: None,
                },
                10,
            )
            .unwrap();
        let layout = dialog_layout(&state);
        assert!(layout.note.is_none());
    }

    fn frame_pixel(frame: &RenderedFrame, x: i32, y: i32) -> [u8; 4] {
        let offset = (y * frame.stride + x * 4) as usize;
        let raw = u32::from_ne_bytes([
            frame.data[offset],
            frame.data[offset + 1],
            frame.data[offset + 2],
            frame.data[offset + 3],
        ]);
        [
            ((raw >> 16) & 0xff) as u8,
            ((raw >> 8) & 0xff) as u8,
            (raw & 0xff) as u8,
            ((raw >> 24) & 0xff) as u8,
        ]
    }

    fn bright_accent_pixels(frame: &RenderedFrame, rect: Rect) -> usize {
        let mut count = 0usize;
        let x0 = rect.x.ceil() as i32;
        let x1 = rect.right().floor() as i32;
        let y0 = rect.y.ceil() as i32;
        let y1 = rect.bottom().floor() as i32;
        for y in y0..y1 {
            for x in x0..x1 {
                let [r, g, b, a] = frame_pixel(frame, x, y);
                if a > 150
                    && b > 110
                    && i32::from(b) > i32::from(r) + 30
                    && i32::from(g) > i32::from(r) + 10
                {
                    count += 1;
                }
            }
        }
        count
    }

    #[test]
    fn focused_entry_draws_visible_caret_and_hides_it_unfocused() {
        let mut state = ask_state(InputMode::Text, None);
        state.entry.set_text("alpha");
        state.focus = FocusTarget::Entry;
        let focused = render_dialog_frame(&state, 1.0).unwrap();
        let entry = focused.layout.entry.unwrap();
        assert!(bright_accent_pixels(&focused, entry) > 0);
        state.focus = FocusTarget::None;
        let unfocused = render_dialog_frame(&state, 1.0).unwrap();
        assert_eq!(bright_accent_pixels(&unfocused, entry), 0);
        state.focus = FocusTarget::Entry;
        state.entry.select_all();
        let selected = render_dialog_frame(&state, 1.0).unwrap();
        assert_ne!(selected.data, unfocused.data);
        assert_ne!(selected.data, focused.data);

        let mut masked = ask_state(InputMode::Masked, None);
        masked.entry.set_text("secret");
        masked.focus = FocusTarget::Entry;
        let masked_frame = render_dialog_frame(&masked, 1.0).unwrap();
        let entry = masked_frame.layout.entry.unwrap();
        assert!(bright_accent_pixels(&masked_frame, entry) > 0);
        assert_eq!(masked.entry_display(), "******");

        let mut long = ask_state(InputMode::Masked, None);
        long.entry
            .set_text("fixture-password-0123456789-abcdefghijklmnopqrstuvwxyz");
        long.focus = FocusTarget::Entry;
        let long_frame = render_dialog_frame(&long, 1.0).unwrap();
        let entry = long_frame.layout.entry.unwrap();
        assert!(bright_accent_pixels(&long_frame, entry) > 0);
    }

    #[test]
    fn long_entry_follows_cursor_and_keeps_tail_and_selection_visible() {
        let long = "/tmp/fixture/Projects/2026-annual-report-export/very-long-exported-filename-for-layout-checks.png";
        let mut state = ask_state(InputMode::Text, None);
        state.entry.set_text(long);
        state.focus = FocusTarget::Entry;
        let end_png = render_dialog_png(&state, 2.0).unwrap();
        let end_fp = visual_fingerprint(&state);
        state.entry.set_cursor(0);
        assert_ne!(visual_fingerprint(&state), end_fp);
        let start_png = render_dialog_png(&state, 2.0).unwrap();
        assert_ne!(end_png, start_png, "cursor move must scroll a long entry");

        let mut masked = ask_state(InputMode::Masked, None);
        masked
            .entry
            .set_text("fixture-password-0123456789-abcdefghijklmnopqrstuvwxyz");
        masked.focus = FocusTarget::Entry;
        let masked_end = render_dialog_png(&masked, 2.0).unwrap();
        masked.entry.set_cursor(0);
        assert_ne!(masked_end, render_dialog_png(&masked, 2.0).unwrap());

        let len = long.chars().count();
        state.entry.set_selection(0, len);
        let selected = render_dialog_frame(&state, 1.0).unwrap();
        state.entry.clear_selection();
        let plain = render_dialog_frame(&state, 1.0).unwrap();
        let entry = plain.layout.entry.unwrap();
        let x_start = (entry.x + entry.width * 0.7).round() as i32;
        let x_end = (entry.x + entry.width).round() as i32;
        let y_start = (entry.y + 2.0).round() as i32;
        let y_end = (entry.y + entry.height - 2.0).round() as i32;
        let mut tail_diff = 0usize;
        for y in y_start..y_end {
            for x in x_start..x_end {
                let offset = (y * selected.stride + x * 4) as usize;
                if selected.data[offset..offset + 4] != plain.data[offset..offset + 4] {
                    tail_diff += 1;
                }
            }
        }
        assert!(
            tail_diff > 0,
            "selection must be visible at the scrolled tail"
        );
    }

    #[test]
    fn long_approve_matches_live_card_width_wrapping_and_height() {
        let mut state = state();
        state
            .open_approve(
                ApprovePayload {
                    title: Some("Approve as root?".into()),
                    commands: vec![
                        ApproveCommand {
                            command: "sudo /usr/local/bin/very-long-command-path-with-arguments --option=value --another-option=another-value /var/lib/some/deeply/nested/path".into(),
                            justification: Some("A long justification sentence explaining why this command needs to run with elevated privileges on the machine.".into()),
                        },
                        ApproveCommand {
                            command: "systemctl restart very-long-service-name.service".into(),
                            justification: Some("Restart the service to apply the updated configuration.".into()),
                        },
                        ApproveCommand {
                            command: "pacman -Syu --noconfirm".into(),
                            justification: Some("Update installed packages".into()),
                        },
                        ApproveCommand {
                            command: "rm -rf /tmp/long-approved-operation".into(),
                            justification: Some("Remove temporary files".into()),
                        },
                        ApproveCommand {
                            command: "echo done".into(),
                            justification: Some("Confirm completion".into()),
                        },
                    ],
                    justification: Some("Allow this request to run as root?".into()),
                    error: None,
                    cache_valid: Some(false),
                },
                0,
            )
            .unwrap();
        state.entry.set_text("fixture-password");
        let layout = dialog_layout(&state);
        assert_eq!(layout.width, DIALOG_WIDTH);
        assert_eq!(layout.height, 401.0);
        let (width, height) = crate::ui::dialog_surface_size(&state);
        assert_eq!((width, height), (364.0, 401.0));
        let png = render_dialog_png(&state, 2.0).unwrap();
        assert_eq!(png, render_dialog_png(&state, 2.0).unwrap());
    }

    #[test]
    fn entry_context_menu_expands_the_surface_and_renders_tracked_hover() {
        use tinshell_ui::{TextEditCapabilities, TextEditCommand, TextEditMenuState};
        let mut state = ask_state(InputMode::Text, None);
        state.type_text("alpha");
        state.entry.select_all();
        let layout = dialog_layout(&state);
        let base = render_dialog_png(&state, 2.0).unwrap();
        assert_eq!(
            crate::ui::dialog_surface_size(&state),
            (layout.width, layout.height)
        );
        let mut menu = TextEditMenuState::new(
            Point::new(80.0, 60.0),
            TextEditCapabilities::from_text(true, true, true, true),
        );
        menu.hovered = Some(TextEditCommand::Copy);
        state.context_menu = Some(menu);
        let (width, height) = crate::ui::dialog_surface_size(&state);
        assert_eq!(width, layout.width);
        assert!(height > layout.height, "menu extends below the dialog card");
        let png = render_dialog_png(&state, 2.0).unwrap();
        assert_ne!(base, png);
        assert_eq!(png, render_dialog_png(&state, 2.0).unwrap());
        let surface = render_dialog_surface(&state, 1.0).unwrap();
        assert_eq!(surface.height() as f64, height.ceil());
        let mut hovered = state.context_menu.clone().unwrap();
        hovered.hovered = Some(TextEditCommand::Cut);
        state.context_menu = Some(hovered);
        assert_ne!(png, render_dialog_png(&state, 2.0).unwrap());
    }

    fn bright_ink_bbox(
        data: &[u8],
        stride: i32,
        region: (i32, i32, i32, i32),
    ) -> Option<(i32, i32, i32, i32)> {
        let mut bounds: Option<(i32, i32, i32, i32)> = None;
        for y in region.1.max(0)..region.3 {
            for x in region.0.max(0)..region.2 {
                let offset = (y * stride + x * 4) as usize;
                let b = data[offset];
                let g = data[offset + 1];
                let r = data[offset + 2];
                let a = data[offset + 3];
                if a > 200 && r > 230 && g > 230 && b > 230 {
                    bounds = Some(match bounds {
                        None => (x, y, x, y),
                        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                    });
                }
            }
        }
        bounds
    }

    #[test]
    fn dialog_text_and_surface_scale_uniformly_at_1x_and_2x() {
        let state = approve_state(Some(false));
        let layout = dialog_layout(&state);
        assert_eq!(layout.title.x, CARD_PADDING);
        assert_eq!(layout.title.y, CARD_PADDING);
        for scale in [1.0_f64, 2.0] {
            let frame = render_dialog_frame(&state, scale).unwrap();
            assert_eq!(frame.width, (layout.width * scale).round() as i32);
            assert_eq!(frame.height, (layout.height * scale).round() as i32);
            let region = (
                (layout.title.x * scale).floor() as i32,
                (layout.title.y * scale).floor() as i32,
                (layout.title.right() * scale).ceil() as i32,
                (layout.title.bottom() * scale).ceil() as i32,
            );
            let (x0, y0, x1, y1) =
                bright_ink_bbox(&frame.data, frame.stride, region).expect("title ink");
            let dialog_bbox = (x1 - x0 + 1, y1 - y0 + 1);

            let reference =
                HeadlessSurface::render(RenderTarget::new(200.0, 60.0, scale), |canvas| {
                    draw_label(
                        canvas,
                        Rect::new(0.0, 0.0, 200.0, 60.0),
                        &state.title,
                        TITLE_SIZE,
                        ink_emphasis_paint(),
                        None,
                        false,
                    );
                })
                .unwrap();
            let mut reference_data = Vec::new();
            reference
                .with_data(|bytes| reference_data.extend_from_slice(bytes))
                .unwrap();
            let (rx0, ry0, rx1, ry1) = bright_ink_bbox(
                &reference_data,
                reference.stride(),
                (0, 0, reference.width(), reference.height()),
            )
            .expect("reference title ink");
            let reference_bbox = (rx1 - rx0 + 1, ry1 - ry0 + 1);
            assert!(
                (dialog_bbox.0 - reference_bbox.0).abs() <= 1,
                "scale {scale}: title ink width {} differs from reference {}",
                dialog_bbox.0,
                reference_bbox.0
            );
            assert!(
                (dialog_bbox.1 - reference_bbox.1).abs() <= 1,
                "scale {scale}: title ink height {} differs from reference {}",
                dialog_bbox.1,
                reference_bbox.1
            );
        }
    }

    #[test]
    fn editable_prompt_entries_report_text_cursor_and_buttons_default() {
        let state = ask_state(InputMode::Text, None);
        let layout = dialog_layout(&state);
        let entry = layout.entry.unwrap();
        let hits = layout.hit_map();
        assert_eq!(
            hits.cursor_at(Point::new(
                entry.x + entry.width / 2.0,
                entry.y + entry.height / 2.0
            )),
            tinshell_ui::CursorRole::Text
        );
        let cancel = glyph_centre(&state, ID_CANCEL).unwrap();
        assert_eq!(hits.cursor_at(cancel), tinshell_ui::CursorRole::Default);
        assert_eq!(
            hits.cursor_at(Point::new(2.0, 2.0)),
            tinshell_ui::CursorRole::Default
        );

        let mut form = DialogState::with_home(PathBuf::from("/tmp"));
        form.open_form(
            crate::dialog::FormPayload {
                title: "Edit".into(),
                body: None,
                fields: vec![crate::dialog::FormField {
                    key: "name".into(),
                    label: "Name".into(),
                    masked: false,
                }],
            },
            0,
        )
        .unwrap();
        let layout = dialog_layout(&form);
        let field = layout.form_rows[0].field;
        let hits = layout.hit_map();
        assert_eq!(
            hits.cursor_at(Point::new(
                field.x + field.width / 2.0,
                field.y + field.height / 2.0
            )),
            tinshell_ui::CursorRole::Text
        );
        assert_eq!(
            hits.cursor_at(Point::new(2.0, 2.0)),
            tinshell_ui::CursorRole::Default
        );
    }
}
