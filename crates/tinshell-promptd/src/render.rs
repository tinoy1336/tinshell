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
/// Default dialog width.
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
    let width = compute_content_width(canvas, state);

    let mut y = 0.0;
    let title_h = single_height(canvas, &state.title, TITLE_SIZE);
    let title = Rect::new(0.0, y, width, title_h);
    y += title_h;

    let body = layout_text_block(canvas, state.body.as_deref(), BODY_SIZE, width, &mut y, 4.0);
    let approve_error = layout_text_block(
        canvas,
        state.approve_error.as_deref(),
        NOTE_SIZE,
        width,
        &mut y,
        6.0,
    );
    let note_text = state.note.as_ref().map(|line| line.text.as_str());
    let note = layout_text_block(canvas, note_text, NOTE_SIZE, width, &mut y, 6.0);

    let list_section = compute_list_layout(canvas, state, width, y);
    let list = list_section.list;
    let list_content = list_section.list_content;
    let commands = list_section.commands;
    let choice_rows = list_section.choice_rows;
    y = list_section.next_y;
    let (form_rows, next_y) = compute_form_rows(canvas, state, width, y);
    y = next_y;

    let (entry_row, entry, glyphs, spinner, actions) = if state.entry_visible {
        let (entry_row, entry, glyphs, spinner) = layout_entry_field(state, width, &mut y);
        (entry_row, entry, glyphs, spinner, None)
    } else if matches!(
        state.kind,
        Some(DialogKind::Approve | DialogKind::Confirm | DialogKind::Choice | DialogKind::Form)
    ) {
        let (actions, glyphs, spinner) = layout_actions_row(canvas, state, width, &mut y);
        (None, None, glyphs, spinner, Some(actions))
    } else {
        (None, None, Vec::new(), None, None)
    };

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
        action_labels: Vec::new(),
        spinner,
    }
}

fn layout_text_block(
    canvas: &Canvas,
    text: Option<&str>,
    size: f64,
    width: f64,
    y: &mut f64,
    gap: f64,
) -> Option<Rect> {
    let text = text.filter(|text| !text.is_empty())?;
    *y += gap;
    let h = wrapped_height(canvas, text, size, width);
    let rect = Rect::new(0.0, *y, width, h);
    *y += h;
    Some(rect)
}

fn layout_entry_field(
    state: &DialogState,
    width: f64,
    y: &mut f64,
) -> (Option<Rect>, Option<Rect>, Vec<GlyphLayout>, Option<Rect>) {
    *y += 8.0;
    let row = Rect::new(0.0, *y, width, ENTRY_ROW_HEIGHT);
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
    let entry_rect = Rect::new(12.0, *y + 6.0, entry_w, ENTRY_HEIGHT);
    let mut cursor = 12.0 + entry_w;
    let mut glyphs = Vec::new();
    let mut spinner = None;
    if state.spinner_visible {
        cursor += ACTION_MARGIN;
        let rect = Rect::new(cursor, *y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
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
        let rect = Rect::new(cursor, *y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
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
    let cancel_rect = Rect::new(cursor, *y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
    glyphs.push(GlyphLayout {
        id: ID_CANCEL,
        kind: GlyphKind::Cancel,
        rect: cancel_rect,
    });
    cursor += GLYPH_BOX;
    cursor += ACTION_MARGIN;
    let confirm_rect = Rect::new(cursor, *y + 6.0, GLYPH_BOX, ENTRY_HEIGHT);
    glyphs.push(GlyphLayout {
        id: ID_CONFIRM,
        kind: GlyphKind::Confirm,
        rect: confirm_rect,
    });
    *y += ENTRY_ROW_HEIGHT;
    (Some(row), Some(entry_rect), glyphs, spinner)
}

fn layout_actions_row(
    canvas: &Canvas,
    state: &DialogState,
    width: f64,
    y: &mut f64,
) -> (Rect, Vec<GlyphLayout>, Option<Rect>) {
    *y += 8.0;
    let items = compute_actions_items(state);
    let total = actions_natural_width(canvas, state);
    let mut cursor = width - total;
    let row_y = *y;
    let mut glyphs = Vec::new();
    let mut spinner = None;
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
    let actions = Rect::new(width - total, row_y, total, ACTION_HEIGHT);
    *y += ACTION_HEIGHT;
    (actions, glyphs, spinner)
}

fn compute_content_width(canvas: &Canvas, state: &DialogState) -> f64 {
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
    width.max(1.0)
}

struct ListSection {
    list: Option<Rect>,
    list_content: f64,
    commands: Vec<CommandRowLayout>,
    choice_rows: Vec<Rect>,
    next_y: f64,
}

fn compute_list_layout(canvas: &Canvas, state: &DialogState, width: f64, y: f64) -> ListSection {
    let mut y = y;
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
    ListSection {
        list,
        list_content,
        commands,
        choice_rows,
        next_y: y,
    }
}

fn compute_form_rows(
    canvas: &Canvas,
    state: &DialogState,
    width: f64,
    y: f64,
) -> (Vec<FormRowLayout>, f64) {
    let mut y = y;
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
    (form_rows, y)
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

mod draw;
pub use draw::draw_dialog;
#[cfg(test)]
use draw::*;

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
#[path = "render_tests.rs"]
mod tests;
