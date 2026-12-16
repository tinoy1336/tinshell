//! Deterministic layout and Cairo/Pango rendering for promptd dialogs.

use tinshell_draw::{
    Canvas, CornerRadii, LayoutMetrics, Paint, Point, Rect, TextStyle, TextStyleWeight,
};
use tinshell_ui::{HeadlessSurface, HitMap, HitRegion, RenderTarget, UiStyle, WidgetId};

use crate::state::{DialogKind, DialogState, FocusTarget};

/// Logical dialog width.
pub const DIALOG_WIDTH: f64 = 460.0;
/// Card padding.
pub const CARD_PADDING: f64 = 12.0;
/// Card corner radius.
pub const CARD_RADIUS: f64 = 14.0;
/// Maximum height of a scrolled command or choice list.
pub const COMMANDS_MAX_HEIGHT: f64 = 320.0;
/// Square action glyph box.
pub const GLYPH_BOX: f64 = 24.0;
/// Action glyph font size.
pub const GLYPH_FONT_SIZE: f64 = 13.0;
/// Action glyph leading margin.
pub const ACTION_MARGIN: f64 = 8.0;
/// Entry row minimum width.
pub const ENTRY_MIN_WIDTH: f64 = 340.0;
/// Minimum form label width.
pub const FORM_LABEL_MIN_WIDTH: f64 = 90.0;
/// Action label font size.
pub const ACTION_LABEL_SIZE: f64 = 12.0;
/// Body text colour.
pub const BODY_COLOUR: (u8, u8, u8) = (201, 201, 201);
/// Wrong-password error colour.
pub const ERROR_COLOUR: (u8, u8, u8) = (255, 107, 107);
/// Credential expiry warning colour.
pub const WARNING_COLOUR: (u8, u8, u8) = (240, 179, 90);
/// Accent colour for the validation spinner and caret.
pub const ACCENT_COLOUR: (u8, u8, u8) = (138, 181, 247);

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

fn ink_faint_paint() -> Paint {
    Paint::from_rgb8(166, 166, 166, 0.55)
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

/// Computed dialog geometry.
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
            map.push(HitRegion::new(WidgetId(ID_ENTRY), entry).focusable());
        }
        for row in &self.form_rows {
            map.push(
                HitRegion::new(WidgetId(ID_FIELD_BASE + row.index as u64), row.field).focusable(),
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

fn wrap_style(size: f64, colour: Paint, width: f64) -> TextStyle {
    text_style(size, colour, TextStyleWeight::Normal).with_wrap_width(width)
}

fn single_height(canvas: &Canvas, text: &str, size: f64, colour: Paint) -> f64 {
    let style = text_style(size, colour, TextStyleWeight::Normal);
    let layout = canvas.pango_layout(text, &style);
    canvas.layout_metrics(&layout).logical_height
}

fn wrap_height(canvas: &Canvas, text: &str, width: f64, size: f64, colour: Paint) -> f64 {
    let style = wrap_style(size, colour, width);
    let layout = canvas.pango_layout(text, &style);
    canvas.layout_metrics(&layout).logical_height
}

fn single_metrics(canvas: &Canvas, text: &str, style: &TextStyle) -> LayoutMetrics {
    let layout = canvas.pango_layout(text, style);
    canvas.layout_metrics(&layout)
}

/// Build the layout for the current dialog state.
pub fn dialog_layout(state: &DialogState) -> DialogLayout {
    measure_canvas(|canvas| dialog_layout_with_canvas(state, canvas))
}

fn dialog_layout_with_canvas(state: &DialogState, canvas: &Canvas) -> DialogLayout {
    let content_x = CARD_PADDING;
    let content_width = DIALOG_WIDTH - CARD_PADDING * 2.0;
    let mut y = CARD_PADDING;
    let card_width = DIALOG_WIDTH;

    let title_style = text_style(15.0, ink_emphasis_paint(), TextStyleWeight::Normal);
    let title_height = single_metrics(canvas, &state.title, &title_style).logical_height;
    let title = Rect::new(content_x, y, content_width, title_height);
    y += title_height;

    let mut body = None;
    if let Some(text) = state.body.as_deref().filter(|text| !text.is_empty()) {
        y += 4.0;
        let height = wrap_height(canvas, text, content_width, 12.0, body_paint());
        body = Some(Rect::new(content_x, y, content_width, height));
        y += height;
    }

    let mut approve_error = None;
    if let Some(text) = state
        .approve_error
        .as_deref()
        .filter(|text| !text.is_empty())
    {
        y += 6.0;
        let height = wrap_height(canvas, text, content_width, 11.0, error_paint());
        approve_error = Some(Rect::new(content_x, y, content_width, height));
        y += height;
    }

    let mut note = None;
    if let Some(line) = state.note.as_ref() {
        y += 6.0;
        let colour = if line.warn {
            warning_paint()
        } else {
            ink_muted_paint()
        };
        let height = wrap_height(canvas, &line.text, content_width, 11.0, colour);
        note = Some(Rect::new(content_x, y, content_width, height));
        y += height;
    }

    let mut list = None;
    let mut list_content = 0.0;
    let mut list_scroll = 0.0;
    let mut commands = Vec::new();
    let mut choice_rows = Vec::new();
    let show_list = matches!(state.kind, Some(DialogKind::Approve | DialogKind::Choice))
        && (!state.commands.is_empty() || !state.choice_options.is_empty());
    if show_list {
        y += 8.0;
        let inner_x = content_x + 12.0;
        let inner_width = content_width - 24.0;
        let mut cursor = 6.0;
        if state.kind == Some(DialogKind::Approve) {
            for command in &state.commands {
                let height = wrap_height(canvas, &command.command, inner_width, 12.0, ink_paint());
                let command_rect = Rect::new(inner_x, cursor, inner_width, height);
                cursor += height;
                let justification = command.justification.as_ref().map(|why| {
                    let text = format!("Why: {why}");
                    let height = wrap_height(canvas, &text, inner_width, 11.0, body_paint());
                    let rect = Rect::new(inner_x, cursor, inner_width, height);
                    cursor += height;
                    rect
                });
                commands.push(CommandRowLayout {
                    command: command_rect,
                    justification,
                });
            }
            cursor += 6.0;
            list_content = cursor;
        } else {
            for option in &state.choice_options {
                cursor += 2.0;
                let height =
                    wrap_height(canvas, option, inner_width - 20.0, 12.0, ink_paint()) + 10.0;
                choice_rows.push(Rect::new(inner_x, cursor, inner_width, height));
                cursor += height;
            }
            cursor += 6.0;
            list_content = cursor;
        }
        let viewport = list_content.min(COMMANDS_MAX_HEIGHT);
        let max_scroll = (list_content - viewport).max(0.0);
        list_scroll = state.choice_scroll.clamp(0.0, max_scroll);
        let list_rect = Rect::new(content_x, y, content_width, viewport);
        for row in &mut choice_rows {
            row.y += list_rect.y - list_scroll;
        }
        list = Some(list_rect);
        y += viewport;
    }

    let mut form_rows = Vec::new();
    if state.kind == Some(DialogKind::Form) {
        for (index, field) in state.form_fields.iter().enumerate() {
            y += 6.0;
            let label_width = FORM_LABEL_MIN_WIDTH;
            let label_height = single_height(canvas, &field.label, 12.0, ink_muted_paint());
            let field_text_height = single_height(canvas, "M", 14.0, ink_paint());
            let field_height = (field_text_height + 8.0).max(24.0);
            let row_height = label_height.max(field_height);
            let row = Rect::new(content_x, y, content_width, row_height);
            let label = Rect::new(
                content_x,
                y + (row_height - label_height) / 2.0,
                label_width,
                label_height,
            );
            let field_x = content_x + label_width + 8.0;
            let field_rect = Rect::new(
                field_x,
                y + (row_height - field_height) / 2.0,
                (content_width - label_width - 8.0).max(0.0),
                field_height,
            );
            form_rows.push(FormRowLayout {
                index,
                row,
                label,
                field: field_rect,
            });
            y += row_height;
        }
    }

    let mut entry_row = None;
    let mut entry = None;
    let mut glyphs = Vec::new();
    let mut spinner = None;
    let mut actions = None;
    let mut action_labels = Vec::new();
    let mut eye_visible = false;

    if state.entry_visible {
        y += 8.0;
        let row = Rect::new(content_x, y, content_width.max(ENTRY_MIN_WIDTH), 36.0);
        let inner_x = row.x + 12.0;
        let inner_width = row.width - 24.0;
        let mut fixed = 0.0;
        if state.spinner_visible {
            fixed += GLYPH_BOX + ACTION_MARGIN;
        }
        let has_eye = state.eye_visible;
        if has_eye {
            fixed += GLYPH_BOX + ACTION_MARGIN;
        }
        fixed += (GLYPH_BOX + ACTION_MARGIN) * 2.0;
        let entry_width = (inner_width - fixed).max(40.0);
        let entry_rect = Rect::new(inner_x, row.y + 6.0, entry_width, 24.0);
        let mut cursor = entry_rect.right();
        if state.spinner_visible {
            cursor += ACTION_MARGIN;
            let rect = Rect::new(cursor, row.y + 6.0, GLYPH_BOX, GLYPH_BOX);
            spinner = Some(rect);
            glyphs.push(GlyphLayout {
                id: ID_ENTRY + 1000,
                kind: GlyphKind::Spinner,
                rect,
            });
            cursor += GLYPH_BOX;
        }
        if has_eye {
            cursor += ACTION_MARGIN;
            let rect = Rect::new(cursor, row.y + 6.0, GLYPH_BOX, GLYPH_BOX);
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
        let cancel_rect = Rect::new(cursor, row.y + 6.0, GLYPH_BOX, GLYPH_BOX);
        glyphs.push(GlyphLayout {
            id: ID_CANCEL,
            kind: GlyphKind::Cancel,
            rect: cancel_rect,
        });
        cursor += GLYPH_BOX;
        cursor += ACTION_MARGIN;
        let confirm_rect = Rect::new(cursor, row.y + 6.0, GLYPH_BOX, GLYPH_BOX);
        glyphs.push(GlyphLayout {
            id: ID_CONFIRM,
            kind: GlyphKind::Confirm,
            rect: confirm_rect,
        });
        eye_visible = has_eye;
        entry_row = Some(row);
        entry = Some(entry_rect);
        y += row.height;
    } else if matches!(
        state.kind,
        Some(DialogKind::Approve | DialogKind::Confirm | DialogKind::Choice | DialogKind::Form)
    ) {
        y += 8.0;
        let mut items: Vec<ActionItem> = Vec::new();
        if state.spinner_visible {
            items.push(ActionItem::Spinner);
        }
        if let Some(label) = state.cancel_label.clone() {
            items.push(ActionItem::Label {
                text: label,
                gap_after: 4.0,
            });
        }
        items.push(ActionItem::Glyph(GlyphKind::Cancel, ID_CANCEL));
        if let Some(label) = state.ok_label.clone() {
            items.push(ActionItem::Label {
                text: label,
                gap_after: 4.0,
            });
        }
        items.push(ActionItem::Glyph(GlyphKind::Confirm, ID_CONFIRM));
        let label_style = text_style(ACTION_LABEL_SIZE, body_paint(), TextStyleWeight::Normal);
        let mut widths = Vec::new();
        for item in &items {
            let (leading, width) = match item {
                ActionItem::Spinner | ActionItem::Glyph(_, _) => (ACTION_MARGIN, GLYPH_BOX),
                ActionItem::Label { text, .. } => {
                    let metrics = single_metrics(canvas, text, &label_style);
                    (12.0, metrics.logical_width)
                }
            };
            widths.push((leading, width));
        }
        let total: f64 = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let trailing = match item {
                    ActionItem::Label { gap_after, .. } => *gap_after,
                    _ => 0.0,
                };
                widths[index].0 + widths[index].1 - trailing
            })
            .sum();
        let mut cursor = content_x + content_width - total;
        let row_y = y;
        for (index, item) in items.iter().enumerate() {
            let (leading, width) = widths[index];
            cursor += leading;
            match item {
                ActionItem::Spinner => {
                    let rect = Rect::new(cursor, row_y, GLYPH_BOX, GLYPH_BOX);
                    spinner = Some(rect);
                    glyphs.push(GlyphLayout {
                        id: ID_ENTRY + 1000,
                        kind: GlyphKind::Spinner,
                        rect,
                    });
                    cursor += width;
                }
                ActionItem::Glyph(kind, id) => {
                    let rect = Rect::new(cursor, row_y, GLYPH_BOX, GLYPH_BOX);
                    glyphs.push(GlyphLayout {
                        id: *id,
                        kind: *kind,
                        rect,
                    });
                    cursor += width;
                }
                ActionItem::Label { text, gap_after } => {
                    let metrics = single_metrics(canvas, text, &label_style);
                    let rect = Rect::new(
                        cursor,
                        row_y + (GLYPH_BOX - metrics.logical_height) / 2.0,
                        metrics.logical_width,
                        metrics.logical_height,
                    );
                    action_labels.push((rect, text.clone()));
                    cursor += width;
                    cursor -= gap_after;
                }
            }
        }
        actions = Some(Rect::new(content_x, row_y, content_width, GLYPH_BOX));
        y += GLYPH_BOX;
    }

    y += CARD_PADDING;
    DialogLayout {
        width: card_width,
        height: y,
        card: Rect::new(0.0, 0.0, card_width, y),
        title,
        body,
        approve_error,
        note,
        list,
        list_content,
        list_scroll,
        commands,
        choice_rows,
        choice_selected: state.choice_selected,
        form_rows,
        entry_row,
        entry,
        actions,
        glyphs,
        action_labels,
        spinner,
        eye_visible,
    }
}

enum ActionItem {
    Spinner,
    Glyph(GlyphKind, u64),
    Label { text: String, gap_after: f64 },
}

fn draw_wrapped(canvas: &Canvas, rect: Rect, text: &str, style: &TextStyle) {
    let layout = canvas.pango_layout(text, style);
    canvas.draw_layout(rect.x, rect.y, &layout);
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
    let cx = rect.x + rect.width / 2.0;
    let cy = rect.y + rect.height / 2.0;
    let draw = |painter: &Canvas| {
        if hovered && !disabled {
            painter.fill_circle(
                cx,
                cy,
                rect.width / 2.0,
                Paint::from_rgb8(255, 255, 255, 0.18),
            );
        }
        let paint = if hovered && !disabled {
            Paint::from_rgb8(255, 255, 255, 1.0)
        } else {
            colour
        };
        let _ = painter.draw_glyph(
            cx,
            cy,
            kind.codepoint(),
            &family,
            GLYPH_FONT_SIZE,
            paint,
            TextStyleWeight::Normal,
            None,
        );
    };
    if disabled {
        canvas.paint_group(0.35, draw);
    } else {
        draw(canvas);
    }
}

fn draw_entry_text(canvas: &Canvas, state: &DialogState, entry: Rect, error: bool, focused: bool) {
    let size = 16.0;
    let colour = if error {
        error_paint()
    } else if state.locked {
        Paint::from_rgb8(230, 230, 230, 0.4)
    } else {
        ink_paint()
    };
    let display = state.entry_display();
    if display.is_empty() {
        if !state.placeholder.is_empty() {
            let placeholder_style = text_style(size, ink_faint_paint(), TextStyleWeight::Normal);
            let layout = canvas.pango_layout(&state.placeholder, &placeholder_style);
            let metrics = canvas.layout_metrics(&layout);
            let y = entry.y + (entry.height - metrics.logical_height) / 2.0;
            canvas.draw_layout(entry.x, y, &layout);
        }
    } else {
        let style = text_style(size, colour, TextStyleWeight::Normal);
        let layout = canvas.pango_layout(&display, &style);
        let metrics = canvas.layout_metrics(&layout);
        let y = entry.y + (entry.height - metrics.logical_height) / 2.0;
        canvas.draw_layout(entry.x, y, &layout);
    }
    if focused && !state.locked {
        let prefix: String = display.chars().take(state.entry.cursor()).collect();
        let style = text_style(size, colour, TextStyleWeight::Normal);
        let metrics = single_metrics(canvas, &prefix, &style);
        let caret_height = size + 4.0;
        canvas.fill_rect(
            Rect::new(
                entry.x + metrics.logical_width + 1.0,
                entry.y + (entry.height - caret_height) / 2.0,
                1.5,
                caret_height,
            ),
            if error { error_paint() } else { accent_paint() },
        );
    }
}

fn draw_form_field(canvas: &Canvas, state: &DialogState, row: &FormRowLayout) {
    let Some(field) = state.form_fields.get(row.index) else {
        return;
    };
    let label_style = text_style(12.0, ink_muted_paint(), TextStyleWeight::Normal);
    draw_wrapped(canvas, row.label, &field.label, &label_style);
    canvas.fill_rounded_rect(row.field, CornerRadii::uniform(10.0), wash_paint());
    let inner = Rect::new(
        row.field.x + 10.0,
        row.field.y + 4.0,
        (row.field.width - 20.0).max(0.0),
        (row.field.height - 8.0).max(0.0),
    );
    let display = state.field_display(row.index);
    let style = text_style(14.0, ink_paint(), TextStyleWeight::Normal);
    if display.is_empty() {
        return;
    }
    let layout = canvas.pango_layout(&display, &style);
    let metrics = canvas.layout_metrics(&layout);
    let y = inner.y + (inner.height - metrics.logical_height) / 2.0;
    canvas.draw_layout(inner.x, y, &layout);
    if state.focus == FocusTarget::FormField(row.index) && !state.validating && !state.locked {
        let prefix: String = display.chars().take(field.input.cursor()).collect();
        let prefix_metrics = single_metrics(canvas, &prefix, &style);
        canvas.fill_rect(
            Rect::new(
                inner.x + prefix_metrics.logical_width + 1.0,
                inner.y + 2.0,
                1.5,
                (inner.height - 4.0).max(8.0),
            ),
            accent_paint(),
        );
    }
}

/// Draw the dialog into a canvas.
pub fn draw_dialog(canvas: &Canvas, layout: &DialogLayout, state: &DialogState) {
    canvas.fill_rounded_rect(
        layout.card,
        CornerRadii::uniform(CARD_RADIUS),
        panel_paint(),
    );

    let title_style = text_style(15.0, ink_emphasis_paint(), TextStyleWeight::Normal);
    let title_layout = canvas.pango_layout(&state.title, &title_style);
    canvas.draw_layout(layout.title.x, layout.title.y, &title_layout);

    if let (Some(rect), Some(text)) = (layout.body, state.body.as_deref()) {
        let style = wrap_style(12.0, body_paint(), rect.width);
        draw_wrapped(canvas, rect, text, &style);
    }
    if let (Some(rect), Some(text)) = (layout.approve_error, state.approve_error.as_deref()) {
        let style = wrap_style(11.0, error_paint(), rect.width);
        draw_wrapped(canvas, rect, text, &style);
    }
    if let (Some(rect), Some(line)) = (layout.note, state.note.as_ref()) {
        let colour = if line.warn {
            warning_paint()
        } else {
            ink_muted_paint()
        };
        let style = wrap_style(11.0, colour, rect.width);
        draw_wrapped(canvas, rect, &line.text, &style);
    }

    if let Some(list) = layout.list {
        canvas.fill_rounded_rect(list, CornerRadii::uniform(12.0), wash_paint());
        let _ = canvas.context().save();
        canvas
            .context()
            .rectangle(list.x, list.y, list.width, list.height);
        canvas.context().clip();
        if state.kind == Some(DialogKind::Approve) {
            let inner_width = list.width - 24.0;
            for (index, row) in layout.commands.iter().enumerate() {
                let Some(command) = state.commands.get(index) else {
                    continue;
                };
                let command_y = list.y + row.command.y - layout.list_scroll;
                let command_style = wrap_style(12.0, ink_paint(), inner_width);
                let command_rect = Rect::new(
                    row.command.x,
                    command_y,
                    row.command.width,
                    row.command.height,
                );
                draw_wrapped(canvas, command_rect, &command.command, &command_style);
                if let (Some(just), Some(why)) =
                    (row.justification, command.justification.as_deref())
                {
                    let text = format!("Why: {why}");
                    let style = wrap_style(11.0, body_paint(), inner_width);
                    let rect = Rect::new(
                        just.x,
                        list.y + just.y - layout.list_scroll,
                        just.width,
                        just.height,
                    );
                    draw_wrapped(canvas, rect, &text, &style);
                }
            }
        } else {
            for (index, option) in state.choice_options.iter().enumerate() {
                let Some(row) = layout.choice_rows.get(index) else {
                    continue;
                };
                let rect = *row;
                let hovered = state.hovered_action == Some(ID_CHOICE_BASE + index as u64);
                if index == state.choice_selected {
                    canvas.fill_rounded_rect(rect, CornerRadii::uniform(8.0), selected_paint());
                } else if hovered {
                    canvas.fill_rounded_rect(rect, CornerRadii::uniform(8.0), hover_paint());
                }
                let colour = if index == state.choice_selected {
                    ink_emphasis_paint()
                } else {
                    ink_paint()
                };
                let style = wrap_style(12.0, colour, (rect.width - 20.0).max(0.0));
                draw_wrapped(
                    canvas,
                    Rect::new(
                        rect.x + 10.0,
                        rect.y + 5.0,
                        (rect.width - 20.0).max(0.0),
                        rect.height - 10.0,
                    ),
                    option,
                    &style,
                );
            }
        }
        let _ = canvas.context().restore();
    }

    for row in &layout.form_rows {
        draw_form_field(canvas, state, row);
    }

    if let Some(row) = layout.entry_row {
        canvas.fill_rounded_rect(row, CornerRadii::uniform(12.0), wash_paint());
    }
    if let Some(entry) = layout.entry {
        let focused = state.focus == FocusTarget::Entry && !state.validating && !state.locked;
        draw_entry_text(canvas, state, entry, state.entry_red_error, focused);
    }

    for glyph in &layout.glyphs {
        let hovered = state.hovered_action == Some(glyph.id);
        if glyph.kind == GlyphKind::Spinner {
            draw_glyph(canvas, glyph.rect, glyph.kind, accent_paint(), false, false);
        } else {
            draw_glyph(
                canvas,
                glyph.rect,
                glyph.kind,
                glyph_rest_paint(),
                hovered,
                state.validating || state.locked,
            );
        }
    }
    if let Some(rect) = layout.spinner {
        let _ = rect;
    }
    for (rect, text) in &layout.action_labels {
        let style = text_style(ACTION_LABEL_SIZE, body_paint(), TextStyleWeight::Normal);
        let layout = canvas.pango_layout(text, &style);
        canvas.draw_layout(rect.x, rect.y, &layout);
    }
}

/// Render the current dialog state to PNG bytes at `scale`.
pub fn render_dialog_png(state: &DialogState, scale: f64) -> Result<Vec<u8>, String> {
    let layout = dialog_layout(state);
    HeadlessSurface::render_png(
        RenderTarget::new(layout.width, layout.height, scale),
        |canvas| draw_dialog(canvas, &layout, state),
    )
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
    let surface = HeadlessSurface::render(
        RenderTarget::new(layout.width, layout.height, scale),
        |canvas| draw_dialog(canvas, &layout, state),
    )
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
    use crate::state::{DialogState, StateStep};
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
        assert!(row.width >= ENTRY_MIN_WIDTH);
        assert_eq!(row.height, 36.0);
        let entry = layout.entry.unwrap();
        assert_eq!(entry.height, 24.0);
        assert!(layout.eye_visible);
        for glyph in &layout.glyphs {
            assert_eq!(glyph.rect.width, GLYPH_BOX);
            assert_eq!(glyph.rect.height, GLYPH_BOX);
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
        assert_eq!(confirm.action_labels.len(), 2);
        assert_eq!(confirm.action_labels[0].1, "No");
        assert_eq!(confirm.action_labels[1].1, "Yes");
        assert!(confirm.entry.is_none());
        assert!(confirm.actions.is_some());

        let form = dialog_layout(&form_state());
        assert_eq!(form.form_rows.len(), 2);
        assert!(form.form_rows[0].row.height >= 24.0);
        assert!(form.form_rows[0].label.width >= FORM_LABEL_MIN_WIDTH);
        assert!(form.form_rows[0].field.x > form.form_rows[0].label.x);
    }

    #[test]
    fn scrolling_lists_cap_at_320_and_clamp_offset() {
        let mut state = choice_state(30);
        let layout = dialog_layout(&state);
        let list = layout.list.unwrap();
        assert_eq!(list.height, COMMANDS_MAX_HEIGHT);
        assert!(layout.list_content > COMMANDS_MAX_HEIGHT);
        state.choice_scroll = 100000.0;
        let layout = dialog_layout(&state);
        assert_eq!(
            layout.list_scroll,
            layout.list_content - COMMANDS_MAX_HEIGHT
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
}
