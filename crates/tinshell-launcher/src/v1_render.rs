//! Production launcher layout and painting.

use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::geometry::Size;
use tinshell_ui::text::measure_canvas;

use crate::config;
use crate::row_caps::{CAP_PX_DESC, CAP_PX_TITLE, ROW_CHROME, cap_chars, text_budget};
use crate::types::{EmojiEntry, LauncherRow};
use crate::window::{LauncherLayout, LauncherWindow, RowSlot, parse_paint};

const PANEL: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.5);
const WASH: Paint = Paint::new(1.0, 1.0, 1.0, 0.1);
const SELECTED: Paint = Paint::new(10.0 / 255.0, 12.0 / 255.0, 17.0 / 255.0, 0.72);
const SELECTION_CELL: Paint = Paint::new(138.0 / 255.0, 181.0 / 255.0, 247.0 / 255.0, 0.22);
const INK: Paint = Paint::new(230.0 / 255.0, 230.0 / 255.0, 230.0 / 255.0, 1.0);
const INK_MUTED: Paint = Paint::new(166.0 / 255.0, 166.0 / 255.0, 166.0 / 255.0, 1.0);
const INK_FAINT: Paint = Paint::new(166.0 / 255.0, 166.0 / 255.0, 166.0 / 255.0, 0.55);
const INK_EMPHASIS: Paint = Paint::new(1.0, 1.0, 1.0, 1.0);
const DESC_SELECTED: Paint = Paint::new(1.0, 1.0, 1.0, 0.8);
const ACCENT: Paint = Paint::new(138.0 / 255.0, 181.0 / 255.0, 247.0 / 255.0, 1.0);
const FAMILY: &str = "JetBrainsMono Nerd Font";
const CARD_PAD: f64 = 6.0;
const GAP: f64 = 6.0;
const ENTRY_H: f64 = 36.0;
const ROW_H: f64 = 42.0;
const PREVIEW_BASE_H: f64 = 29.0;
const PREVIEW_LINE_H: f64 = 13.0;
const PREVIEW_MAX_LINES: usize = 4;
const PREVIEW_TEXT_INSET: f64 = 50.0;
const PENDING_ROW_MARGIN: f64 = 6.0;
const EMOJI_CELL_W: f64 = 144.0;
const EMOJI_CELL_H: f64 = 136.0;
const EMOJI_PITCH_X: f64 = 148.0;
const EMOJI_PITCH_Y: f64 = 140.0;
const EMOJI_SECTION_CHROME: f64 = 36.0;
const EMOJI_GRID_GAP_X: f64 = EMOJI_PITCH_X - EMOJI_CELL_W;
const EMOJI_GRID_GAP_Y: f64 = EMOJI_PITCH_Y - EMOJI_CELL_H;
const EMOJI_ROW_UNIT: f64 = 46.0;

struct EmojiCellMetrics {
    width: f64,
    height: f64,
    pitch_x: f64,
    pitch_y: f64,
}

/// Cell geometry fits the row's cells inside the section width, capped at the
/// captured 144x136 cell so wider windows do not grow the emoji glyphs.
fn emoji_cell_metrics(section_width: f64, cells: usize) -> EmojiCellMetrics {
    let cells = cells.max(1) as f64;
    let scroller_width = (section_width - 16.0).max(0.0);
    let width =
        ((scroller_width - EMOJI_GRID_GAP_X * (cells - 1.0)) / cells).clamp(1.0, EMOJI_CELL_W);
    let height = width * EMOJI_CELL_H / EMOJI_CELL_W;
    EmojiCellMetrics {
        width,
        height,
        pitch_x: width + EMOJI_GRID_GAP_X,
        pitch_y: height + EMOJI_GRID_GAP_Y,
    }
}

/// Emoji ink proportions inside the captured 144x136 cell.
const EMOJI_INK_W_RATIO: f64 = 116.0 / EMOJI_CELL_W;
const EMOJI_INK_H_RATIO: f64 = 119.0 / EMOJI_CELL_H;
const EMOJI_SOURCE_SIDE: i32 = 192;
const EMOJI_SOURCE_PAD: f64 = 8.0;
const ENTRY_TEXT_X: f64 = 36.0;
const ENTRY_CARET_Y: f64 = 7.0;
const ENTRY_CARET_H: f64 = 21.0;
const ENTRY_SELECTION_BG: Paint =
    Paint::new(53.0 / 255.0, 88.0 / 255.0, 132.0 / 255.0, 174.0 / 255.0);
const ENTRY_SELECTION_FG: Paint = Paint::new(176.0 / 255.0, 200.0 / 255.0, 229.0 / 255.0, 1.0);
const PRIME_REST_ALPHA: f64 = 0.6;

fn wrapped_line_count(text: &str, size: f64, width: f64) -> usize {
    let Ok((_surface, cr)) = Canvas::new_surface(1, 1) else {
        return 1;
    };
    let canvas = Canvas::new(&cr);
    let mut style = style(size, INK_FAINT, TextStyleWeight::Normal);
    style.wrap_width = Some(width.max(1.0));
    let layout = canvas.pango_layout_logical(text, &style);
    canvas.layout_line_widths(&layout).len().max(1)
}

fn preview_row_height(description: Option<&str>, row_width: f64) -> f64 {
    let width = (row_width - PREVIEW_TEXT_INSET).max(1.0);
    let lines = description
        .filter(|text| !text.is_empty())
        .map(|text| wrapped_line_count(text, 10.0, width).clamp(1, PREVIEW_MAX_LINES))
        .unwrap_or(1);
    PREVIEW_BASE_H + PREVIEW_LINE_H * lines as f64
}

fn capped_wrapped_text(canvas: &Canvas, text: &str, style: &TextStyle, max_lines: usize) -> String {
    let full = canvas.pango_layout_logical(text, style);
    if canvas.layout_line_widths(&full).len() <= max_lines {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let layout = canvas.pango_layout_logical(&candidate, style);
        if canvas.layout_line_widths(&layout).len() <= max_lines {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push('…');
    out
}

fn label_cap_width(content_w: f64, px_per_char: f64, available_inset: f64) -> f64 {
    let budget = text_budget(content_w + 12.0, ROW_CHROME);
    let chars = cap_chars(budget, px_per_char) as f64;
    let available = (content_w - available_inset).max(1.0);
    (chars * px_per_char).round().min(available)
}

fn pending_label_height(glyphs: &[String], content_width: f64) -> f64 {
    if glyphs.is_empty() {
        return 0.0;
    }
    let Ok((_surface, cr)) = Canvas::new_surface(1, 1) else {
        return 16.0;
    };
    let canvas = Canvas::new(&cr);
    let text_w = (content_width - 28.0).max(1.0);
    let cap = label_cap_width(content_width, CAP_PX_TITLE, 92.0).min(text_w);
    let joined = glyphs.join("");
    let label = format!("Pending ({}): {joined}", glyphs.len());
    let mut style = style(
        12.0,
        Paint::new(1.0, 1.0, 1.0, 0.85),
        TextStyleWeight::Normal,
    );
    style.ellipsize = true;
    style.wrap_width = Some(cap);
    let layout = canvas.pango_layout_logical(&label, &style);
    canvas
        .layout_metrics(&layout)
        .logical_height
        .ceil()
        .max(16.0)
}

fn pending_row_height(glyphs: &[String], content_width: f64) -> f64 {
    if glyphs.is_empty() {
        return 0.0;
    }
    pending_label_height(glyphs, content_width) + PENDING_ROW_MARGIN
}

/// Natural height of one result row in the v1 card.
fn row_natural_height(
    row: &LauncherRow,
    store: &ConfigStore,
    width: f64,
    pending: &[String],
) -> f64 {
    if !row.emoji_entries.is_empty() {
        let columns = config::emoji_columns(store).max(1);
        let cells = row.emoji_entries.len().min(columns);
        let metrics = emoji_cell_metrics(width, cells);
        let rows = row.emoji_entries.len().div_ceil(columns);
        let visible = config::emoji_visible_rows(store).max(1);
        let grid = (rows as f64 * metrics.height).min(visible as f64 * EMOJI_ROW_UNIT);
        EMOJI_SECTION_CHROME + pending_row_height(pending, width) + grid
    } else if row.preview {
        preview_row_height(row.description.as_deref(), width)
    } else {
        ROW_H
    }
}

/// Natural outer card height for the current results at a known outer width.
pub fn target_height_for_width(window: &LauncherWindow, store: &ConfigStore, width: f64) -> f64 {
    let content_width = (width - 2.0 * CARD_PAD).max(0.0);
    if window.results.is_empty() {
        return ENTRY_H + 2.0 * CARD_PAD;
    }
    let pending = window.pending_glyphs.as_slice();
    let first = GAP + row_natural_height(&window.results[0], store, content_width, pending);
    let natural: f64 = window
        .results
        .iter()
        .map(|row| GAP + row_natural_height(row, store, content_width, pending))
        .sum();
    let cap = config::list_height(store) as f64 * first;
    ((ENTRY_H + natural.min(cap)).round() + 2.0 * CARD_PAD).max(1.0)
}

/// Natural outer card height for the current results.
pub fn target_height(window: &LauncherWindow, store: &ConfigStore) -> f64 {
    let width = window
        .card_width_hint()
        .unwrap_or_else(|| config::card_width(store, 1280.0));
    target_height_for_width(window, store, width)
}

/// Target layer surface for the launcher card: configured fraction capped by
/// maxWidth, with content fitted inside it.
pub fn target_size(window: &LauncherWindow, store: &ConfigStore, monitor_width: f64) -> (u32, u32) {
    let width = config::card_width(store, monitor_width).round().max(1.0);
    let height = target_height_for_width(window, store, width);
    (width as u32, height as u32)
}

struct Natural {
    width: f64,
    entry: Rect,
    rows: Vec<NaturalRow>,
}

struct NaturalRow {
    index: usize,
    rect: Rect,
    emoji: bool,
    grid: Option<Rect>,
    cells: Vec<(usize, Rect)>,
}

fn natural_layout(
    window: &LauncherWindow,
    width: f64,
    content_height: f64,
    store: &ConfigStore,
) -> Natural {
    let entry = Rect::new(0.0, 0.0, width, ENTRY_H);
    let mut rows = Vec::new();
    let mut cursor = ENTRY_H;
    let columns = config::emoji_columns(store).max(1);
    let visible_rows = config::emoji_visible_rows(store).max(1);
    let glyph_rows = window.emoji_scroll_row;
    let pending_h = pending_row_height(&window.pending_glyphs, width);
    for (index, row) in window.results.iter().enumerate() {
        cursor += GAP;
        if !row.emoji_entries.is_empty() {
            let available = (content_height - cursor).max(0.0);
            let section_h =
                row_natural_height(row, store, width, &window.pending_glyphs).min(available);
            let rect = Rect::new(0.0, cursor, width, section_h);
            let metrics = emoji_cell_metrics(width, row.emoji_entries.len().min(columns));
            let scroller = Rect::new(
                8.0,
                cursor + 28.0 + pending_h,
                (width - 16.0).max(0.0),
                (section_h - 36.0 - pending_h).max(0.0),
            );
            let total_rows = row.emoji_entries.len().div_ceil(columns);
            let mut cells = Vec::new();
            for row_index in glyph_rows..(glyph_rows + visible_rows).min(total_rows) {
                for col in 0..columns {
                    let entry_index = row_index * columns + col;
                    if entry_index >= row.emoji_entries.len() {
                        break;
                    }
                    let x = scroller.x + col as f64 * metrics.pitch_x;
                    let y = scroller.y + (row_index - glyph_rows) as f64 * metrics.pitch_y;
                    cells.push((entry_index, Rect::new(x, y, metrics.width, metrics.height)));
                }
            }
            rows.push(NaturalRow {
                index,
                rect,
                emoji: true,
                grid: Some(scroller),
                cells,
            });
            cursor += section_h;
        } else {
            let row_h = row_natural_height(row, store, width, &[]);
            let rect = Rect::new(0.0, cursor, width, row_h);
            rows.push(NaturalRow {
                index,
                rect,
                emoji: false,
                grid: None,
                cells: Vec::new(),
            });
            cursor += row_h;
        }
    }
    Natural { width, entry, rows }
}

pub fn layout(
    window: &LauncherWindow,
    width: f64,
    height: f64,
    store: &ConfigStore,
) -> LauncherLayout {
    let content_width = (width - 2.0 * CARD_PAD).max(0.0);
    let card_height = target_height_for_width(window, store, width);
    let content_height = (card_height - 2.0 * CARD_PAD).max(0.0);
    let natural = natural_layout(window, content_width, content_height, store);
    let point = |rect: Rect| {
        Rect::new(
            rect.x + CARD_PAD,
            rect.y + CARD_PAD,
            rect.width,
            rect.height,
        )
    };
    let entry_row = point(natural.entry);
    let entry_icon = point(Rect::new(12.0, 8.0, 10.0, 22.0));
    let entry_text = point(Rect::new(36.0, 6.0, (content_width - 48.0).max(0.0), 24.0));
    let entry_cursor = point(Rect::new(36.0, 8.0, 1.5, 20.0));
    let spinner = point(Rect::new(content_width - 28.0, 10.0, 16.0, 16.0));
    let list_natural = Rect::new(
        0.0,
        42.0,
        content_width,
        if window.results.is_empty() {
            0.0
        } else {
            (content_height - 42.0).max(0.0)
        },
    );
    let list = point(list_natural);
    let mut rows = Vec::new();
    let mut first_pitch = 0.0;
    for (slot_index, row) in natural.rows.iter().enumerate() {
        let rect = point(row.rect);
        let block_height = row.rect.height + GAP;
        if slot_index == 0 {
            first_pitch = block_height;
        }
        let source = &window.results[row.index];
        let prime_rect = (!row.emoji && source.run_prime.is_some()).then(|| {
            point(Rect::new(
                (content_width - 34.0).max(0.0),
                row.rect.y + 11.0,
                16.0,
                16.0,
            ))
        });
        let cells = row
            .cells
            .iter()
            .map(|(index, rect)| (*index, point(*rect)))
            .collect();
        rows.push(RowSlot {
            index: row.index,
            rect,
            block_top: rect.y,
            block_height,
            prime_rect,
            emoji_cells: cells,
            grid_rect: row.grid.map(point),
            grid_viewport: row.grid.map(point),
        });
    }
    let content_height: f64 = natural.rows.iter().map(|row| row.rect.height + GAP).sum();
    LauncherLayout {
        surface: Size::new(width, height),
        card: Rect::new(0.0, 0.0, width, card_height),
        entry_row,
        entry_icon,
        entry_text,
        entry_cursor,
        spinner,
        list,
        list_content_height: content_height,
        list_viewport_height: list.height,
        row_pitch: first_pitch,
        rows,
    }
}

fn wash(store: &ConfigStore) -> Paint {
    parse_paint(&config::hover_colour(store), WASH)
}

fn selection_cell(store: &ConfigStore) -> Paint {
    parse_paint(&config::selection_colour(store), SELECTION_CELL)
}

fn accent(store: &ConfigStore) -> Paint {
    parse_paint(&config::accent_colour(store), ACCENT)
}

fn style(size: f64, colour: Paint, weight: TextStyleWeight) -> TextStyle {
    let mut style = TextStyle::new(size, colour);
    style.family = FAMILY.to_string();
    style.weight = weight;
    style
}

fn entry_text_style() -> TextStyle {
    style(16.0, INK, TextStyleWeight::Normal)
}

/// Character boundary under pointer x in the launcher entry.
pub fn entry_index_at_x(window: &LauncherWindow, layout: &LauncherLayout, x: f64) -> usize {
    let style = entry_text_style();
    measure_canvas(|canvas| {
        window
            .input
            .index_at_x(canvas, layout.entry_text, &style, x)
    })
}

/// Place the launcher entry caret at pointer x and anchor a drag there.
pub fn entry_press_at_x(window: &mut LauncherWindow, layout: &LauncherLayout, x: f64) -> usize {
    let style = entry_text_style();
    measure_canvas(|canvas| {
        window
            .input
            .pointer_press_x(canvas, layout.entry_text, &style, x)
    })
}

/// Extend the active launcher entry drag selection to pointer x.
pub fn entry_drag_to_x(window: &mut LauncherWindow, layout: &LauncherLayout, x: f64) -> usize {
    let style = entry_text_style();
    measure_canvas(|canvas| {
        window
            .input
            .pointer_drag_x(canvas, layout.entry_text, &style, x)
    })
}

/// Surface x of one character boundary in the launcher entry, after scrolling.
pub fn entry_caret_x(window: &LauncherWindow, layout: &LauncherLayout, index: usize) -> f64 {
    let style = entry_text_style();
    measure_canvas(|canvas| {
        window
            .input
            .char_x(canvas, layout.entry_text, &style, index)
    })
}

fn draw_text(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    xalign: f64,
) {
    let text_style = style(size, colour, weight);
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let x = if xalign <= 0.0 {
        rect.x
    } else if xalign >= 1.0 {
        rect.x + rect.width - metrics.logical_width
    } else {
        rect.x + ((rect.width - metrics.logical_width) / 2.0).floor()
    };
    let y = rect.y + ((rect.height - metrics.logical_height) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_text_clipped(
    canvas: &Canvas,
    rect: Rect,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    max_width: f64,
) {
    let mut text_style = style(size, colour, weight);
    text_style.ellipsize = true;
    text_style.wrap_width = Some(max_width);
    let layout = canvas.pango_layout_logical(text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let y = rect.y + ((rect.height - metrics.logical_height) / 2.0).floor();
    canvas.draw_layout(rect.x, y, &layout);
}

fn fill_rounded(canvas: &Canvas, rect: Rect, radius: f64, colour: Paint) {
    canvas.fill_rounded_rect_masked(rect, CornerRadii::uniform(radius), colour);
}

fn draw_spinner(canvas: &Canvas, width: f64, angle: f64) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.set_font_options(&cairo::FontOptions::new().expect("default font options"));
    // Glyph anchor matches the v1 window capture's 16 px spinner area.
    cr.translate(width - 20.03, 18.25);
    if angle.abs() > 0.005 {
        cr.rotate(angle);
    }
    cr.select_font_face(FAMILY, cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(16.0);
    let glyph = "\u{f0450}";
    if let Ok(ext) = cr.text_extents(glyph) {
        cr.move_to(
            -ext.width() / 2.0 - ext.x_bearing(),
            -ext.height() / 2.0 - ext.y_bearing(),
        );
    }
    cr.set_source_rgba(0.54, 0.71, 0.97, 1.0);
    let _ = cr.show_text(glyph);
    let _ = cr.restore();
}

fn draw_entry(canvas: &Canvas, natural: &Natural, window: &LauncherWindow, store: &ConfigStore) {
    let width = natural.width;
    fill_rounded(canvas, natural.entry, 12.0, wash(store));
    draw_text(
        canvas,
        Rect::new(12.0, 8.0, 10.0, 22.0),
        "\u{f002}",
        16.0,
        INK_MUTED,
        TextStyleWeight::Normal,
        0.5,
    );
    let text_style = style(16.0, INK, TextStyleWeight::Normal);
    let chars: Vec<char> = window.input.text().chars().collect();
    let mut advances = Vec::with_capacity(chars.len());
    for ch in &chars {
        let glyph = ch.to_string();
        let layout = canvas.pango_layout_logical(&glyph, &text_style);
        advances.push(canvas.layout_metrics(&layout).logical_width);
    }
    let selection = window.entry_selection();
    let total_width: f64 = advances.iter().sum();
    let viewport_width = (width - ENTRY_TEXT_X - 12.0).max(1.0);
    let cursor_width: f64 = advances[..window.input.cursor().min(chars.len())]
        .iter()
        .sum();
    let scroll = tinshell_ui::entry_scroll_offset(total_width, viewport_width, cursor_width);
    let text_x = ENTRY_TEXT_X - scroll;
    if scroll > 0.0 {
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(ENTRY_TEXT_X, 4.0, viewport_width, 28.0);
        cr.clip();
    }
    if let Some((start, end)) = selection {
        let start = start.min(chars.len());
        let end = end.min(chars.len()).max(start);
        let x0: f64 = advances[..start].iter().sum();
        let x1: f64 = advances[..end].iter().sum();
        if x1 > x0 {
            // v1 paints the selection band as a straight translucent fill over
            // the entry wash, not an opaque or alpha-composited rectangle, and
            // snaps the band to whole logical pixels.
            let left = x0.floor();
            let right = x1.floor();
            if right > left {
                let cr = canvas.context();
                let _ = cr.save();
                cr.set_operator(cairo::Operator::Source);
                cr.set_source_rgba(
                    ENTRY_SELECTION_BG.r,
                    ENTRY_SELECTION_BG.g,
                    ENTRY_SELECTION_BG.b,
                    ENTRY_SELECTION_BG.a,
                );
                cr.rectangle(text_x + left, ENTRY_CARET_Y, right - left, ENTRY_CARET_H);
                let _ = cr.fill();
                let _ = cr.restore();
            }
        }
    }
    let mut x = text_x;
    for (index, ch) in chars.iter().enumerate() {
        let glyph = ch.to_string();
        let selected = selection.is_some_and(|(start, end)| {
            let start = start.min(chars.len());
            let end = end.min(chars.len());
            index >= start && index < end
        });
        let mut char_style = text_style.clone();
        if selected {
            char_style.colour = ENTRY_SELECTION_FG;
        }
        let layout = canvas.pango_layout_logical(&glyph, &char_style);
        let metrics = canvas.layout_metrics(&layout);
        let y = 6.0 + ((24.0 - metrics.logical_height) / 2.0).floor();
        canvas.draw_layout(x, y, &layout);
        x += metrics.logical_width;
    }
    let caret_opacity = window.cursor_blink_opacity();
    if selection.is_none() && caret_opacity > 0.0 {
        let inner = Rect::new(ENTRY_TEXT_X, 4.0, viewport_width, 28.0);
        let layout = canvas.pango_layout_logical(window.input.text(), &text_style);
        let metrics = canvas.layout_metrics(&layout);
        let line_height = if window.input.text().is_empty() || metrics.logical_height.ceil() <= 0.0
        {
            let probe = canvas.pango_layout_logical("Ag", &text_style);
            canvas
                .layout_metrics(&probe)
                .logical_height
                .ceil()
                .max(text_style.size_px + 2.0)
        } else {
            metrics.logical_height.ceil().max(1.0)
        };
        let y = inner.y + ((inner.height - line_height) * 0.5).floor();
        let boundary = tinshell_ui::layout_caret_x(
            &layout,
            window.input.text(),
            window.input.cursor().min(chars.len()),
        );
        let max_x = (inner.right() - tinshell_ui::ENTRY_CARET_WIDTH).max(inner.x);
        let x = (inner.x - scroll + boundary).clamp(inner.x, max_x);
        tinshell_draw::caret::draw(
            canvas,
            Rect::new(x, y, tinshell_ui::ENTRY_CARET_WIDTH, line_height),
            accent(store),
            caret_opacity,
        );
    }
    if scroll > 0.0 {
        let _ = canvas.context().restore();
    }
    if window.busy {
        draw_spinner(canvas, width, window.spinner_angle());
    }
}

struct PreviewRowSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    row_y: f64,
    content_w: f64,
    row_h: f64,
    title: &'a str,
    description: &'a str,
    icon: Option<&'a str>,
    store: &'a ConfigStore,
}

fn draw_preview_row(spec: PreviewRowSpec<'_, '_>) {
    let PreviewRowSpec {
        canvas,
        row_y,
        content_w,
        row_h,
        title,
        description,
        icon,
        store,
    } = spec;
    fill_rounded(
        canvas,
        Rect::new(0.0, row_y, content_w, row_h),
        12.0,
        SELECTED,
    );
    if let Some(icon) = icon.and_then(|name| tinshell_ui::icon::lookup_svg_icon(name, 16)) {
        let icon_y = row_y + ((row_h - 16.0) / 2.0).max(0.0).floor();
        tinshell_ui::icon::draw_svg_icon(canvas, Rect::new(12.0, icon_y, 16.0, 16.0), &icon);
    }
    let text_w = (content_w - PREVIEW_TEXT_INSET).max(1.0);
    let title_cap = label_cap_width(content_w, CAP_PX_TITLE, 50.0).min(text_w);
    draw_text_clipped(
        canvas,
        Rect::new(38.0, row_y + 6.0, text_w, 16.0),
        title,
        12.0,
        INK_EMPHASIS,
        TextStyleWeight::Normal,
        title_cap,
    );
    let mut desc_style = style(10.0, DESC_SELECTED, TextStyleWeight::Normal);
    desc_style.wrap_width = Some(text_w);
    let capped = capped_wrapped_text(canvas, description, &desc_style, PREVIEW_MAX_LINES);
    let layout = canvas.pango_layout_logical(&capped, &desc_style);
    let desc_h = (row_h - 22.0).max(1.0);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(38.0, row_y + 22.0, text_w, desc_h);
    cr.clip();
    canvas.draw_layout(38.0, row_y + 22.0, &layout);
    let _ = cr.restore();
    let _ = store;
}

struct ResultRowSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    row_y: f64,
    content_w: f64,
    title: &'a str,
    description: &'a str,
    selected: bool,
    icon: Option<&'a str>,
    prime_run: bool,
    prime_green: bool,
    store: &'a ConfigStore,
}

fn draw_result_row(spec: ResultRowSpec<'_, '_>) {
    let ResultRowSpec {
        canvas,
        row_y,
        content_w,
        title,
        description,
        selected,
        icon,
        prime_run,
        prime_green,
        store,
    } = spec;
    fill_rounded(
        canvas,
        Rect::new(0.0, row_y, content_w, ROW_H),
        12.0,
        if selected { SELECTED } else { wash(store) },
    );
    if let Some(icon) = icon.and_then(|name| tinshell_ui::icon::lookup_svg_icon(name, 16)) {
        tinshell_ui::icon::draw_svg_icon(canvas, Rect::new(12.0, row_y + 13.0, 16.0, 16.0), &icon);
    }
    if prime_run {
        let bytes: &[u8] = if prime_green {
            include_bytes!("../assets/prime-run-green.png")
        } else {
            include_bytes!("../assets/prime-run.png")
        };
        if let Ok(surface) = tinshell_ui::image::decode_still(bytes) {
            let dest = Rect::new((content_w - 34.0).max(0.0), row_y + 11.0, 16.0, 16.0);
            let mt = canvas.context().matrix();
            let (x0, y0) = mt.transform_point(dest.x, dest.y);
            let (x1, y1) = mt.transform_point(dest.x + dest.width, dest.y + dest.height);
            let xmin = x0.min(x1).floor();
            let ymin = y0.min(y1).floor();
            let xmax = x0.max(x1).ceil();
            let ymax = y0.max(y1).ceil();
            let cr = canvas.context();
            let _ = cr.save();
            cr.identity_matrix();
            cr.rectangle(xmin, ymin, xmax - xmin, ymax - ymin);
            cr.set_matrix(mt);
            cr.clip();
            let opacity = if prime_green { 1.0 } else { PRIME_REST_ALPHA };
            canvas.paint_group(opacity, |group| {
                tinshell_ui::image::paint_image(group, &surface, dest, 1.0);
            });
            let _ = cr.restore();
        }
    }
    let title_colour = if selected { INK_EMPHASIS } else { INK_MUTED };
    let desc_colour = if selected { DESC_SELECTED } else { INK_FAINT };
    let title_cap = label_cap_width(content_w, CAP_PX_TITLE, 92.0);
    let desc_cap = label_cap_width(content_w, CAP_PX_DESC, 92.0);
    draw_text_clipped(
        canvas,
        Rect::new(38.0, row_y + 6.0, content_w - 50.0, 16.0),
        title,
        12.0,
        title_colour,
        TextStyleWeight::Normal,
        title_cap,
    );
    draw_text_clipped(
        canvas,
        Rect::new(38.0, row_y + 22.0, content_w - 50.0, 14.0),
        description,
        10.0,
        desc_colour,
        TextStyleWeight::Normal,
        desc_cap,
    );
}

fn draw_emoji_glyph(
    canvas: &Canvas,
    button: Rect,
    metrics: &EmojiCellMetrics,
    cap: &EmojiCellMetrics,
    legacy_reference: bool,
    glyph: &str,
    glyph_size: f64,
) {
    if legacy_reference && metrics.width >= EMOJI_CELL_W - 0.01 {
        let label = Rect::new(button.x + 4.0, button.y + 4.0, 136.0, 128.0);
        draw_text(
            canvas,
            label,
            glyph,
            glyph_size,
            INK_EMPHASIS,
            TextStyleWeight::Bold,
            0.5,
        );
        return;
    }
    // Fit the rasterised ink inside the capped cell: Pango layout metrics for
    // bitmap emoji fonts do not match the drawn strike, so measure pixels.
    let source_size = (glyph_size * 2.0).max(44.0);
    let text_style = style(source_size, INK_EMPHASIS, TextStyleWeight::Bold);
    let Ok((surface, source_cr)) = Canvas::new_surface(EMOJI_SOURCE_SIDE, EMOJI_SOURCE_SIDE) else {
        return;
    };
    let source_canvas = Canvas::new(&source_cr);
    let layout = source_canvas.pango_layout_logical(glyph, &text_style);
    source_canvas.draw_layout(EMOJI_SOURCE_PAD, EMOJI_SOURCE_PAD, &layout);
    surface.flush();
    let stride = surface.stride() as usize;
    let side = EMOJI_SOURCE_SIDE as usize;
    let mut min_x = side;
    let mut min_y = side;
    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut found = false;
    let _ = surface.with_data(|data| {
        for y in 0..side {
            for x in 0..side {
                if data[y * stride + x * 4 + 3] > 0 {
                    found = true;
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
    });
    if !found {
        return;
    }
    let ink_w = (max_x - min_x + 1) as f64;
    let ink_h = (max_y - min_y + 1) as f64;
    let size_scale = (glyph_size / 22.0).max(0.1);
    let fit = if legacy_reference { metrics } else { cap };
    let max_w = (fit.width * EMOJI_INK_W_RATIO * size_scale).min(button.width * 0.98);
    let max_h = (fit.height * EMOJI_INK_H_RATIO * size_scale).min(button.height * 0.98);
    let scale = (max_w / ink_w).min(max_h / ink_h);
    let draw_w = ink_w * scale;
    let draw_h = ink_h * scale;
    let source = Rect::new(min_x as f64, min_y as f64, ink_w, ink_h);
    let dest = Rect::new(
        button.x + (button.width - draw_w) / 2.0,
        button.y + (button.height - draw_h) / 2.0,
        draw_w,
        draw_h,
    );
    tinshell_ui::image::paint_image_region(canvas, &surface, source, dest, 1.0);
}

struct EmojiSectionSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    store: &'a ConfigStore,
    section: Rect,
    title: &'a str,
    entries: &'a [EmojiEntry],
    selected: bool,
    grid_selected: bool,
    selected_index: usize,
    scroll_row: usize,
    hovered_emoji: Option<usize>,
    pending_glyphs: &'a [String],
    legacy_reference: bool,
}

fn draw_emoji_section(spec: EmojiSectionSpec<'_, '_>) {
    let EmojiSectionSpec {
        canvas,
        store,
        section,
        title,
        entries,
        selected,
        grid_selected,
        selected_index,
        scroll_row,
        hovered_emoji,
        pending_glyphs,
        legacy_reference,
    } = spec;
    fill_rounded(
        canvas,
        section,
        12.0,
        if selected { SELECTED } else { wash(store) },
    );
    draw_text(
        canvas,
        Rect::new(section.x + 14.0, section.y + 6.0, 166.0, 16.0),
        title,
        12.0,
        accent(store),
        TextStyleWeight::Normal,
        0.0,
    );
    let pending_label_h = pending_label_height(pending_glyphs, section.width);
    let pending_h = if pending_glyphs.is_empty() {
        0.0
    } else {
        pending_label_h + PENDING_ROW_MARGIN
    };
    if !pending_glyphs.is_empty() {
        let text_w = (section.width - 28.0).max(1.0);
        let cap = label_cap_width(section.width, CAP_PX_TITLE, 92.0).min(text_w);
        let glyphs = pending_glyphs.join("");
        let label = format!("Pending ({}): {glyphs}", pending_glyphs.len());
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(section.x + 14.0, section.y + 28.0, text_w, pending_label_h);
        cr.clip();
        draw_text_clipped(
            canvas,
            Rect::new(section.x + 14.0, section.y + 28.0, text_w, pending_label_h),
            &label,
            12.0,
            Paint::new(1.0, 1.0, 1.0, 0.85),
            TextStyleWeight::Normal,
            cap,
        );
        let _ = cr.restore();
    }
    let scroller = Rect::new(
        section.x + 8.0,
        section.y + 28.0 + pending_h,
        (section.width - 16.0).max(0.0),
        (section.height - 36.0 - pending_h).max(0.0),
    );
    let columns = config::emoji_columns(store).max(1);
    let visible_rows = config::emoji_visible_rows(store).max(1);
    let glyph_size = config::emoji_glyph_size(store);
    let metrics = emoji_cell_metrics(section.width, entries.len().min(columns));
    let glyph_cap = emoji_cell_metrics(section.width, columns);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(scroller.x, scroller.y, scroller.width, scroller.height);
    cr.clip();
    let total_rows = entries.len().div_ceil(columns);
    for row in scroll_row..(scroll_row + visible_rows).min(total_rows) {
        for col in 0..columns {
            let index = row * columns + col;
            let Some(entry) = entries.get(index) else {
                break;
            };
            let button = Rect::new(
                scroller.x + col as f64 * metrics.pitch_x,
                scroller.y + (row - scroll_row) as f64 * metrics.pitch_y,
                metrics.width,
                metrics.height,
            );
            if grid_selected && index == selected_index {
                fill_rounded(canvas, button, 8.0, selection_cell(store));
            } else if hovered_emoji == Some(index) {
                fill_rounded(canvas, button, 8.0, wash(store));
            }
            draw_emoji_glyph(
                canvas,
                button,
                &metrics,
                &glyph_cap,
                legacy_reference,
                &entry.glyph,
                glyph_size,
            );
        }
    }
    let _ = cr.restore();
}

pub fn paint(
    window: &LauncherWindow,
    canvas: &Canvas,
    width: f64,
    height: f64,
    store: &ConfigStore,
) {
    let content_width = (width - 2.0 * CARD_PAD).max(0.0);
    let card_height = target_height_for_width(window, store, width);
    let content_height = (card_height - 2.0 * CARD_PAD).max(0.0);
    let natural = natural_layout(window, content_width, content_height, store);
    let panel_height = height.min(card_height);
    let cr = canvas.context();
    let _ = cr.save();
    fill_rounded(
        canvas,
        Rect::new(0.0, 0.0, width, panel_height),
        14.0,
        PANEL,
    );
    cr.translate(CARD_PAD, CARD_PAD);
    draw_entry(canvas, &natural, window, store);
    let list_top = ENTRY_H + GAP;
    let viewport = config::list_height(store)
        .max(1)
        .min(window.results.len().max(1));
    let max_offset = window.results.len().saturating_sub(viewport) as f64;
    let offset = window.scroll_offset.clamp(0.0, max_offset);
    let pending = window.pending_glyphs.as_slice();
    let pitch = window
        .results
        .first()
        .map(|row| GAP + row_natural_height(row, store, content_width, pending))
        .unwrap_or(ROW_H + GAP);
    let shift = offset * pitch;
    let _ = cr.save();
    cr.rectangle(
        0.0,
        list_top,
        content_width,
        (content_height - list_top).max(0.0),
    );
    cr.clip();
    for slot in &natural.rows {
        let row_y = slot.rect.y - shift;
        if row_y >= content_height || row_y + slot.rect.height <= list_top {
            continue;
        }
        let row = &window.results[slot.index];
        let selected = slot.index == window.selected;
        if slot.emoji {
            let title = row.title.clone();
            draw_emoji_section(EmojiSectionSpec {
                canvas,
                store,
                section: Rect::new(slot.rect.x, row_y, slot.rect.width, slot.rect.height),
                title: &title,
                entries: &row.emoji_entries,
                selected,
                grid_selected: selected && window.emoji_grid_active(),
                selected_index: window.emoji_selected,
                scroll_row: window.emoji_scroll_row,
                hovered_emoji: window.hovered_emoji,
                pending_glyphs: &window.pending_glyphs,
                legacy_reference: window.v1_reference_glyphs,
            });
        } else if row.preview {
            draw_preview_row(PreviewRowSpec {
                canvas,
                row_y,
                content_w: slot.rect.width,
                row_h: slot.rect.height,
                title: &row.title,
                description: row.description.as_deref().unwrap_or(""),
                icon: row.icon.as_deref(),
                store,
            });
        } else {
            let prime_green =
                (selected && window.ctrl_held) || window.hovered_prime == Some(slot.index);
            draw_result_row(ResultRowSpec {
                canvas,
                row_y,
                content_w: slot.rect.width,
                title: &row.title,
                description: row.description.as_deref().unwrap_or(""),
                selected,
                icon: row.icon.as_deref(),
                prime_run: row.run_prime.is_some(),
                prime_green,
                store,
            });
        }
    }
    let _ = cr.restore();
    if window.scroll_offset > 0.0 {
        let thumb_h = (content_height / 3.0).round();
        let thumb_y = (content_height * 0.467).round();
        fill_rounded(
            canvas,
            Rect::new(content_width - 2.0, thumb_y, 2.0, thumb_h),
            1.0,
            Paint::new(1.0, 1.0, 1.0, 0.22),
        );
        canvas.fill_rect(
            Rect::new(
                content_width - 5.0,
                thumb_y + 5.0,
                8.0,
                (thumb_h - 10.0).max(0.0),
            ),
            Paint::new(0.0, 0.0, 0.0, 0.175),
        );
    }
    let _ = cr.restore();
}

#[cfg(test)]
mod tests;
