//! Production launcher layout and painting matching the captured v1 geometry.

use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::geometry::Size;

use crate::config;
use crate::row_caps::{CAP_PX_DESC, CAP_PX_TITLE, ROW_CHROME, cap_chars, text_budget};
use crate::types::{EmojiEntry, LauncherRow};
use crate::window::{LauncherLayout, LauncherWindow, RowSlot};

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

fn parse_paint(text: &str, fallback: Paint) -> Paint {
    let trimmed = text.trim();
    if let Some(hex) = trimmed.strip_prefix('#')
        && let Some(info) = crate::text_tools::parse_colour(hex)
    {
        return Paint::from_rgb8(info.r, info.g, info.b, info.a);
    }
    if let Some(info) = crate::text_tools::parse_colour(trimmed) {
        return Paint::from_rgb8(info.r, info.g, info.b, info.a);
    }
    fallback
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
    if selection.is_none() && window.cursor_blink_visible() {
        let prefix = window.input.cursor().min(chars.len());
        let width_before: f64 = advances[..prefix].iter().sum();
        canvas.fill_rect(
            Rect::new(text_x + width_before, ENTRY_CARET_Y, 1.0, ENTRY_CARET_H),
            accent(store),
        );
    }
    if scroll > 0.0 {
        let _ = canvas.context().restore();
    }
    if window.busy {
        draw_spinner(canvas, width, window.spinner_angle());
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_row(
    canvas: &Canvas,
    row_y: f64,
    content_w: f64,
    row_h: f64,
    title: &str,
    description: &str,
    icon: Option<&str>,
    store: &ConfigStore,
) {
    fill_rounded(
        canvas,
        Rect::new(0.0, row_y, content_w, row_h),
        12.0,
        SELECTED,
    );
    if let Some(icon) = icon.and_then(|name| crate::svg_icon::lookup(name, 16)) {
        let icon_y = row_y + ((row_h - 16.0) / 2.0).max(0.0).floor();
        crate::svg_icon::draw_icon(canvas, Rect::new(12.0, icon_y, 16.0, 16.0), &icon);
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

#[allow(clippy::too_many_arguments)]
fn draw_result_row(
    canvas: &Canvas,
    row_y: f64,
    content_w: f64,
    title: &str,
    description: &str,
    selected: bool,
    icon: Option<&str>,
    prime_run: bool,
    prime_green: bool,
    store: &ConfigStore,
) {
    fill_rounded(
        canvas,
        Rect::new(0.0, row_y, content_w, ROW_H),
        12.0,
        if selected { SELECTED } else { wash(store) },
    );
    if let Some(icon) = icon.and_then(|name| crate::svg_icon::lookup(name, 16)) {
        crate::svg_icon::draw_icon(canvas, Rect::new(12.0, row_y + 13.0, 16.0, 16.0), &icon);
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

#[allow(clippy::too_many_arguments)]
fn draw_emoji_section(
    canvas: &Canvas,
    store: &ConfigStore,
    section: Rect,
    title: &str,
    entries: &[EmojiEntry],
    selected: bool,
    grid_selected: bool,
    selected_index: usize,
    scroll_row: usize,
    hovered_emoji: Option<usize>,
    pending_glyphs: &[String],
    legacy_reference: bool,
) {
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
            draw_emoji_section(
                canvas,
                store,
                Rect::new(slot.rect.x, row_y, slot.rect.width, slot.rect.height),
                &title,
                &row.emoji_entries,
                selected,
                selected && window.emoji_grid_active(),
                window.emoji_selected,
                window.emoji_scroll_row,
                window.hovered_emoji,
                &window.pending_glyphs,
                window.v1_reference_glyphs,
            );
        } else if row.preview {
            draw_preview_row(
                canvas,
                row_y,
                slot.rect.width,
                slot.rect.height,
                &row.title,
                row.description.as_deref().unwrap_or(""),
                row.icon.as_deref(),
                store,
            );
        } else {
            let prime_green =
                (selected && window.ctrl_held) || window.hovered_prime == Some(slot.index);
            draw_result_row(
                canvas,
                row_y,
                slot.rect.width,
                &row.title,
                row.description.as_deref().unwrap_or(""),
                selected,
                row.icon.as_deref(),
                row.run_prime.is_some(),
                prime_green,
                store,
            );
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
mod tests {
    use super::*;
    use crate::fixture::{scenarios, store};
    use crate::sources::emoji::search_entries;
    use crate::types::{RowAction, RowCategory};
    use crate::window::SpinnerState;
    use tinshell_ui::RenderTarget;

    fn test_window(input: &str) -> LauncherWindow {
        let mut window = LauncherWindow::new();
        window.visible = true;
        window.focused = false;
        window.show_cursor = false;
        window.input.set_text(input);
        window
    }

    fn test_row(title: &str, description: &str, prime: bool) -> LauncherRow {
        let mut row = LauncherRow::new(title, title, RowCategory::App)
            .description(description)
            .icon("utilities-terminal")
            .action(RowAction::Refuse);
        if prime {
            row.run_prime = Some(Box::new(RowAction::Refuse));
        }
        row
    }

    fn emoji_row(query: &str) -> LauncherRow {
        let entries = search_entries(query, usize::MAX);
        let mut row = LauncherRow::new(query, query, RowCategory::Emoji);
        row.emoji_entries = entries;
        row
    }

    #[test]
    fn target_size_matches_the_captured_v1_sizes() {
        let config = store();
        let scenarios = scenarios();
        let find = |name: &str| {
            scenarios
                .iter()
                .find(|scenario| scenario.name == name)
                .unwrap()
        };
        assert_eq!(
            target_size(&find("launcher-empty").window, &config, 1024.0),
            (307, 48)
        );
        assert_eq!(
            target_size(&find("launcher-units").window, &config, 1024.0),
            (307, 96)
        );
        assert_eq!(
            target_size(&find("launcher-calculator").window, &config, 1024.0),
            (307, 96)
        );
        assert_eq!(
            target_size(&find("launcher-bang-preview").window, &config, 1024.0),
            (307, 109)
        );
        assert_eq!(
            target_size(&find("launcher-results-apps").window, &config, 1560.0),
            (468, 274)
        );
        assert_eq!(
            target_size(&find("launcher-emoji-recents").window, &config, 1067.0),
            (320, 226)
        );
        assert_eq!(
            target_size(&find("launcher-emoji-grid").window, &config, 1440.0),
            (432, 274)
        );
        assert_eq!(
            target_size(&find("launcher-emoji-grid").window, &config, 2880.0),
            (800, 274)
        );
        assert_eq!(
            target_size(&find("launcher-results-apps").window, &config, 1440.0),
            (432, 263)
        );
        assert_eq!(
            target_size(
                &find("launcher-keyboard-navigation").window,
                &config,
                1560.0
            ),
            (468, 288)
        );
        assert_eq!(
            target_size(&find("launcher-scroll-results").window, &config, 1560.0),
            (468, 288)
        );
    }

    #[test]
    fn emoji_grid_fits_clamped_card_width_without_expanding_target() {
        let config = store();
        let window = scenarios()
            .into_iter()
            .find(|scenario| scenario.name == "launcher-emoji-grid")
            .unwrap()
            .window;
        let (width, height) = target_size(&window, &config, 1440.0);
        assert_eq!((width, height), (432, 274));
        let layout = window.layout(f64::from(width), f64::from(height), &config);
        let first_row: Vec<_> = layout.rows[0]
            .emoji_cells
            .iter()
            .take(config::emoji_columns(&config))
            .collect();
        assert_eq!(first_row.len(), config::emoji_columns(&config));
        for (_, rect) in &first_row {
            assert!(rect.x >= 0.0 && rect.right() <= 426.0, "cell {rect:?}");
            assert!(rect.width < EMOJI_CELL_W && rect.width > 1.0);
        }
        let png = window
            .render_png(
                RenderTarget::new(f64::from(width), f64::from(height), 1.0),
                &config,
            )
            .unwrap();
        let (rendered_width, rendered_height, _) = decode(&png);
        assert_eq!((rendered_width, rendered_height), (432, 274));
    }

    #[test]
    fn live_entry_selection_band_is_translucent_over_the_entry_wash() {
        let config = store();
        let scenario = scenarios()
            .into_iter()
            .find(|scenario| scenario.name == "launcher-results-apps")
            .unwrap();
        let mut window = scenario.window;
        window.input.select_all();
        assert_eq!(window.entry_selection(), Some((0, 4)));
        let png = window
            .render_png(RenderTarget::new(468.0, 274.0, 2.0), &config)
            .unwrap();
        let (width, height, rgba) = decode(&png);
        assert_eq!((width, height), (936, 548));
        let pixel = |x: usize, y: usize| {
            let index = (y * width as usize + x) * 4;
            [
                rgba[index],
                rgba[index + 1],
                rgba[index + 2],
                rgba[index + 3],
            ]
        };
        assert_eq!(pixel(100, 50), [90, 60, 36, 174]);
        assert_eq!(pixel(120, 40), [90, 60, 36, 174]);
        assert_eq!(pixel(100, 70)[3], 140, "entry wash outside the selection");
    }

    fn decode(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
        let surface =
            cairo::ImageSurface::create_from_png(&mut std::io::Cursor::new(bytes)).unwrap();
        let (width, height) = (surface.width(), surface.height());
        let stride = surface.stride();
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        surface
            .with_data(|data| {
                for y in 0..height {
                    let row = (y * stride) as usize;
                    rgba.extend_from_slice(&data[row..row + (width * 4) as usize]);
                }
            })
            .unwrap();
        (width, height, rgba)
    }

    #[test]
    fn live_empty_card_renders_outer_geometry_without_anisotropic_scale() {
        let config = store();
        let window = test_window("");
        let target = RenderTarget::new(432.0, 48.0, 2.0);
        let bytes = window.render_png(target, &config).unwrap();
        let (width, height, rgba) = decode(&bytes);
        assert_eq!((width, height), (864, 96));
        let pixel = |x: usize, y: usize| {
            let index = (y * width as usize + x) * 4;
            [
                rgba[index],
                rgba[index + 1],
                rgba[index + 2],
                rgba[index + 3],
            ]
        };
        assert_eq!(pixel(0, 0)[3], 0, "panel corners stay rounded transparent");
        assert_eq!(pixel(432, 11)[3], 128, "panel padding above the entry");
        assert_eq!(pixel(432, 12)[3], 140, "entry wash starts 6 logical px in");
        assert_eq!(pixel(432, 83)[3], 140, "entry row is 36 logical px tall");
        assert_eq!(pixel(432, 84)[3], 128, "panel padding below the entry");
        let mut icon = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for y in 0..height as usize {
            for x in 0..width as usize {
                let pixel = pixel(x, y);
                let brightness = u32::from(pixel[0]) + u32::from(pixel[1]) + u32::from(pixel[2]);
                if pixel[3] > 150 && brightness > 330 {
                    icon.0 = icon.0.min(x as i32);
                    icon.1 = icon.1.min(y as i32);
                    icon.2 = icon.2.max(x as i32);
                    icon.3 = icon.3.max(y as i32);
                }
            }
        }
        let icon_w = icon.2 - icon.0 + 1;
        let icon_h = icon.3 - icon.1 + 1;
        assert!(
            icon_h >= 26 && (icon_w - icon_h).abs() <= 2,
            "search icon stays square at 16 px: {icon_w}x{icon_h}"
        );
        let layout = layout(&window, 432.0, 48.0, &config);
        assert_eq!(layout.card, Rect::new(0.0, 0.0, 432.0, 48.0));
        assert_eq!(layout.entry_row, Rect::new(6.0, 6.0, 420.0, 36.0));
        assert_eq!(
            target_size(&window, &config, 1440.0),
            (432, 48),
            "live 1440 monitor card is 432x48 logical"
        );
    }

    #[test]
    fn live_emoji_glyphs_cap_at_full_row_size_for_fewer_cells_and_selection() {
        if std::env::var_os("TINSHELL_EMOJI_CAP_PINNED").is_none() {
            let exe = std::env::current_exe().unwrap();
            let cache = std::env::temp_dir().join(format!(
                "tinshell-launcher-emoji-cap-cache-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&cache);
            let fonts = format!(
                "{}/../../harness/fixtures/fonts/fonts.conf",
                env!("CARGO_MANIFEST_DIR")
            );
            let output = std::process::Command::new(exe)
                .arg("--exact")
                .arg("v1_render::tests::live_emoji_glyphs_cap_at_full_row_size_for_fewer_cells_and_selection")
                .arg("--nocapture")
                .env("TINSHELL_EMOJI_CAP_PINNED", "1")
                .env("FONTCONFIG_FILE", fonts)
                .env("XDG_CACHE_HOME", &cache)
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&cache);
            assert!(
                output.status.success(),
                "pinned-font emoji cap check failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let config = store();
        let mut live = LauncherWindow::new();
        live.results = vec![emoji_row(":face")];
        live.selected = 0;
        let full_row = live
            .render_png(RenderTarget::new(320.0, 226.0, 1.0), &config)
            .unwrap();
        let (full_w, full_h, full_rgba) = decode(&full_row);
        let full_layout = layout(&live, 320.0, 226.0, &config);
        let full_cell = full_layout.rows[0].emoji_cells[0].1;
        let ink_bbox = |width: i32, height: i32, rgba: &[u8], rect: Rect| -> (i32, i32) {
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;
            let x0 = rect.x.max(1.0) as i32;
            let y0 = rect.y.max(1.0) as i32;
            let x1 = (rect.right() - 1.0).min(f64::from(width)).max(0.0) as i32;
            let y1 = (rect.bottom() - 1.0).min(f64::from(height)).max(0.0) as i32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let index = ((y * width + x) * 4) as usize;
                    let r = rgba[index];
                    let g = rgba[index + 1];
                    let b = rgba[index + 2];
                    let spread = r.max(g).max(b) - r.min(g).min(b);
                    if spread > 60 || (r > 190 && g > 190 && b > 190) {
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                        max_x = max_x.max(x);
                        max_y = max_y.max(y);
                    }
                }
            }
            if min_x == i32::MAX {
                (0, 0)
            } else {
                (max_x - min_x + 1, max_y - min_y + 1)
            }
        };
        let (regular_w, regular_h) = ink_bbox(full_w, full_h, &full_rgba, full_cell);
        assert!((10..=45).contains(&regular_w), "regular glyph {regular_w}");
        assert!((10..=45).contains(&regular_h), "regular glyph {regular_h}");

        let recents_window = || {
            let mut window = LauncherWindow::new();
            let mut row =
                LauncherRow::new("Emoji - 2 recents", "Emoji - 2 recents", RowCategory::Emoji);
            row.emoji_entries = vec![
                EmojiEntry {
                    glyph: "🐱".into(),
                    name: "cat".into(),
                    keywords: Vec::new(),
                },
                EmojiEntry {
                    glyph: "🚀".into(),
                    name: "rocket".into(),
                    keywords: Vec::new(),
                },
            ];
            window.results = vec![row];
            window.selected = 0;
            window
        };
        let live_recents = recents_window();
        let live_png = live_recents
            .render_png(RenderTarget::new(320.0, 226.0, 1.0), &config)
            .unwrap();
        let (lw, lh, lrgba) = decode(&live_png);
        let cells = layout(&live_recents, 320.0, 226.0, &config).rows[0]
            .emoji_cells
            .clone();
        let cap = emoji_cell_metrics(308.0, config::emoji_columns(&config));
        let cap_w = (cap.width * EMOJI_INK_W_RATIO).min(cap.width).ceil() as i32 + 4;
        let cap_h = (cap.height * EMOJI_INK_H_RATIO).min(cap.height).ceil() as i32 + 4;
        for (_, cell) in &cells {
            let (w, h) = ink_bbox(lw, lh, &lrgba, *cell);
            assert!(
                w <= cap_w && h <= cap_h,
                "emoji glyph exceeds full-row cap {cap_w}x{cap_h}: {w}x{h} in {cell:?}"
            );
        }

        let mut legacy = recents_window();
        legacy.v1_reference_glyphs = true;
        let legacy_png = legacy
            .render_png(RenderTarget::new(320.0, 226.0, 1.0), &config)
            .unwrap();
        let (lw2, lh2, lrgba2) = decode(&legacy_png);
        let rocket = cells[1].1;
        let (live_w, _) = ink_bbox(lw, lh, &lrgba, rocket);
        let (legacy_w, _) = ink_bbox(lw2, lh2, &lrgba2, rocket);
        assert!(
            legacy_w > cap_w * 2,
            "legacy fixture keeps the uncapped strike: {legacy_w} vs cap {cap_w}"
        );
        assert!(
            live_w <= cap_w,
            "live rocket glyph capped: {live_w} vs cap {cap_w}"
        );
    }

    #[test]
    fn production_renderer_matches_every_captured_launcher_reference() {
        if std::env::var_os("TINSHELL_PINNED_FONTS").is_none() {
            let exe = std::env::current_exe().unwrap();
            let cache = std::env::temp_dir().join(format!(
                "tinshell-launcher-reference-cache-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&cache);
            let fonts = format!(
                "{}/../../harness/fixtures/fonts/fonts.conf",
                env!("CARGO_MANIFEST_DIR")
            );
            let output = std::process::Command::new(exe)
                .arg("--exact")
                .arg("v1_render::tests::production_renderer_matches_every_captured_launcher_reference")
                .arg("--nocapture")
                .env("TINSHELL_PINNED_FONTS", "1")
                .env("FONTCONFIG_FILE", fonts)
                .env("XDG_CACHE_HOME", &cache)
                .output()
                .unwrap();
            let _ = std::fs::remove_dir_all(&cache);
            assert!(
                output.status.success(),
                "production launcher reference check failed: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let config = store();
        let mut failures = Vec::new();
        for scenario in scenarios() {
            let rendered = scenario.render_png(&config).unwrap();
            let expected = std::fs::read(format!(
                "{}/../../harness/expected/v1/{}.png",
                env!("CARGO_MANIFEST_DIR"),
                scenario.name
            ))
            .unwrap();
            let (ew, eh, ep) = decode(&expected);
            let (aw, ah, ap) = decode(&rendered);
            if (ew, eh) != (aw, ah) {
                failures.push(format!(
                    "{}: dimensions expected {ew}x{eh}, actual {aw}x{ah}",
                    scenario.name
                ));
                continue;
            }
            let mut differing = 0usize;
            let mut bbox = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            let mut sample = String::new();
            for (index, (left, right)) in ep.chunks_exact(4).zip(ap.chunks_exact(4)).enumerate() {
                if left != right {
                    differing += 1;
                    let x = (index as i32) % ew;
                    let y = (index as i32) / ew;
                    bbox.0 = bbox.0.min(x);
                    bbox.1 = bbox.1.min(y);
                    bbox.2 = bbox.2.max(x);
                    bbox.3 = bbox.3.max(y);
                    if sample.is_empty() {
                        sample = format!(" first at {x},{y} expected {left:?} actual {right:?}");
                    }
                }
            }
            if differing != 0 {
                failures.push(format!(
                    "{}: differing pixels {differing} bbox {},{}-{},{} {sample}",
                    scenario.name, bbox.0, bbox.1, bbox.2, bbox.3
                ));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn entry_caret_blinks_and_selection_renders() {
        let config = store();
        let mut window = test_window("term");
        window.focused = true;
        window.show_cursor = true;
        window.anim_clock_ms = 0;
        window.reset_cursor_blink(0);
        let target = RenderTarget::new(307.0, 48.0, 2.0);
        let caret_on = window.render_png(target, &config).unwrap();
        window.tick(600);
        assert!(!window.cursor_blink_visible());
        let caret_off = window.render_png(target, &config).unwrap();
        assert_ne!(caret_on, caret_off);
        window.tick(1200);
        assert!(window.cursor_blink_visible());
        let caret_again = window.render_png(target, &config).unwrap();
        assert_eq!(caret_on, caret_again);

        window.input.set_selection(0, 4);
        assert_eq!(window.entry_selection(), Some((0, 4)));
        let selected = window.render_png(target, &config).unwrap();
        assert_ne!(selected, caret_off);
        let (_, _, rgba) = decode(&selected);
        let band = rgba
            .chunks_exact(4)
            .filter(|pixel| pixel[3] > 0 && pixel[0] > pixel[2] + 20)
            .count();
        assert!(band > 100, "selection band pixels: {band}");
    }

    #[test]
    fn emoji_hover_draws_hover_cell_fill() {
        let config = store();
        let mut window = test_window(":face");
        window.results = vec![emoji_row(":face")];
        window.selected = 0;
        let target = RenderTarget::new(1208.0, 274.0, 2.0);
        let base = window.render_png(target, &config).unwrap();
        window.hovered_emoji = Some(1);
        let hover = window.render_png(target, &config).unwrap();
        assert_ne!(base, hover);
        let (ew, eh, ep) = decode(&base);
        let (aw, ah, ap) = decode(&hover);
        assert_eq!((ew, eh), (aw, ah));
        let diff = ep
            .chunks_exact(4)
            .zip(ap.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        assert!(diff > 1000, "hover fill covers the emoji cell: {diff}");
    }

    #[test]
    fn pending_buffer_grows_card_and_renders_label() {
        let config = store();
        let mut window = test_window(":face");
        window.results = vec![emoji_row(":face")];
        window.selected = 0;
        let base_height = target_height_for_width(&window, &config, 1208.0);
        window.pending_glyphs = vec!["a".into(), "b".into()];
        let pending_height = target_height_for_width(&window, &config, 1208.0);
        assert_eq!(pending_height, base_height + 22.0);
        let target = RenderTarget::new(1208.0, pending_height, 2.0);
        let base_target = RenderTarget::new(1208.0, base_height, 2.0);
        let plain = window.render_png(base_target, &config).unwrap();
        let pending = window.render_png(target, &config).unwrap();
        assert_ne!(plain, pending);
        assert_eq!(decode(&pending).1, (pending_height * 2.0) as i32);
        window.pending_glyphs = vec!["\u{1f92e}".into(), "\u{1f61b}".into()];
        let _ = target_height_for_width(&window, &config, 1208.0);
    }

    #[test]
    fn long_result_rows_ellipsize_at_the_card_width() {
        assert_eq!(label_cap_width(295.0, CAP_PX_TITLE, 92.0), 188.0);
        assert_eq!(label_cap_width(295.0, CAP_PX_DESC, 92.0), 192.0);
        assert!(label_cap_width(456.0, CAP_PX_TITLE, 92.0) > 300.0);
        assert!(label_cap_width(456.0, CAP_PX_DESC, 92.0) > 300.0);
        let config = store();
        let title =
            "A very long application title that should fill the whole row width before ellipsis";
        let description = "A very long description string that continues across most of the launcher row width and should only ellipsize at the card edge";
        let mut narrow = test_window("fixturelong");
        narrow.results = vec![test_row(title, description, true)];
        narrow.selected = 0;
        let mut wide = test_window("fixturelong");
        wide.results = vec![test_row(title, description, true)];
        wide.selected = 0;
        let narrow_png = narrow
            .render_png(RenderTarget::new(307.0, 96.0, 2.0), &config)
            .unwrap();
        let wide_png = wide
            .render_png(RenderTarget::new(468.0, 96.0, 2.0), &config)
            .unwrap();
        assert_ne!(narrow_png, wide_png);
        assert_eq!(decode(&narrow_png).0, 614);
        assert_eq!(decode(&wide_png).0, 936);
        let (ew, _, ep) = decode(&narrow_png);
        let (aw, _, ap) = decode(&wide_png);
        let rightmost_ink = |width: i32, pixels: &[u8]| {
            let mut right = 0;
            for y in 20..130 {
                for x in 60..width - 40 {
                    let index = ((y * width + x) * 4) as usize;
                    if pixels[index] > 120 && pixels[index + 1] > 120 {
                        right = right.max(x);
                    }
                }
            }
            right
        };
        assert!(rightmost_ink(aw, &ap) > rightmost_ink(ew, &ep) + 80);
    }

    #[test]
    fn preview_row_measures_wrapped_lines_and_caps_at_four() {
        let short = "Tinshell is a fixture desktop shell used for deterministic harness captures.";
        let long = "First line of a long preview description that should use the full card width and wrap across several lines until it fills the available height in the preview block rather than stopping at a narrow column half way across the card. Tinshell is a fixture desktop shell used for deterministic harness captures.";
        let huge = format!("{long} {long} {long}");
        assert_eq!(preview_row_height(Some(short), 295.0), 55.0);
        assert_eq!(preview_row_height(Some(long), 295.0), 81.0);
        assert_eq!(preview_row_height(Some(&huge), 295.0), 81.0);
        let config = store();
        let mut window = test_window("!w tinshell");
        window.results = vec![test_row("Wikipedia: tinshell", long, false).preview()];
        window.selected = 0;
        assert_eq!(target_height_for_width(&window, &config, 307.0), 135.0);
        let png = window
            .render_png(RenderTarget::new(307.0, 135.0, 2.0), &config)
            .unwrap();
        let (width, height, _) = decode(&png);
        assert_eq!((width, height), (614, 270));
    }

    #[test]
    fn prime_glyph_switches_green_on_hover_or_ctrl() {
        let config = store();
        let mut window = test_window("term");
        window.results = vec![test_row(
            "Harness Terminal",
            "Fixture terminal application",
            true,
        )];
        window.selected = 0;
        let target = RenderTarget::new(468.0, 96.0, 2.0);
        let rest = window.render_png(target, &config).unwrap();
        window.hovered_prime = Some(0);
        let hovered = window.render_png(target, &config).unwrap();
        assert_ne!(rest, hovered);
        window.hovered_prime = None;
        window.ctrl_held = true;
        let ctrl = window.render_png(target, &config).unwrap();
        assert_eq!(hovered, ctrl);
    }

    #[test]
    fn emoji_glyph_fills_scaled_cell_at_clamped_widths() {
        let config = store();
        let mut window = test_window(":face");
        window.results = vec![emoji_row(":face")];
        window.selected = 0;
        for monitor in [1440.0, 2880.0] {
            let (w, h) = target_size(&window, &config, monitor);
            let layout = window.layout(f64::from(w), f64::from(h), &config);
            let cell = layout.rows[0].emoji_cells[0].1;
            let png = window
                .render_png(RenderTarget::new(f64::from(w), f64::from(h), 2.0), &config)
                .unwrap();
            let (width, _, rgba) = decode(&png);
            let x0 = (cell.x * 2.0).floor() as i32;
            let y0 = (cell.y * 2.0).floor() as i32;
            let x1 = (cell.right() * 2.0).ceil() as i32;
            let y1 = (cell.bottom() * 2.0).ceil() as i32;
            let mut ink = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
            for y in y0..y1 {
                for x in x0..x1 {
                    let index = ((y * width + x) * 4) as usize;
                    let (r, g, b) = (rgba[index], rgba[index + 1], rgba[index + 2]);
                    let max = r.max(g).max(b);
                    let min = r.min(g).min(b);
                    if max > 140 && max - min > 40 {
                        ink.0 = ink.0.min(x);
                        ink.1 = ink.1.min(y);
                        ink.2 = ink.2.max(x);
                        ink.3 = ink.3.max(y);
                    }
                }
            }
            assert!(ink.0 < ink.2 && ink.1 < ink.3, "emoji ink at {monitor}");
            let ink_w = f64::from(ink.2 - ink.0 + 1);
            let ink_h = f64::from(ink.3 - ink.1 + 1);
            let cell_w = cell.width * 2.0;
            let cell_h = cell.height * 2.0;
            let ratio_w = ink_w / cell_w;
            let ratio_h = ink_h / cell_h;
            assert!(
                (0.70..=0.92).contains(&ratio_w),
                "glyph width ratio {ratio_w} at {monitor}"
            );
            assert!(
                (0.70..=0.96).contains(&ratio_h),
                "glyph height ratio {ratio_h} at {monitor}"
            );
            assert!(ink.0 >= x0 && ink.2 < x1 && ink.1 >= y0 && ink.3 < y1);
        }
    }

    #[test]
    fn layout_content_height_ignores_allocated_height_and_reflows_on_change() {
        let config = store();
        let mut window = test_window("content-size");
        assert_eq!(target_height_for_width(&window, &config, 468.0), 48.0);
        let empty = layout(&window, 468.0, 500.0, &config);
        assert_eq!(empty.card.height, 48.0);
        assert_eq!(empty.list.height, 0.0);

        window.results = vec![
            test_row("one", "First", false),
            test_row("two", "Second", false),
            test_row("three", "Third", false),
        ];
        let grown = layout(&window, 468.0, 500.0, &config);
        let tight = layout(&window, 468.0, 192.0, &config);
        assert_eq!(target_height_for_width(&window, &config, 468.0), 192.0);
        assert_eq!(grown.card.height, 192.0);
        assert_eq!(grown.card, tight.card);
        assert_eq!(grown.list, tight.list);
        assert_eq!(grown.rows.len(), 3);
        for (left, right) in grown.rows.iter().zip(tight.rows.iter()) {
            assert_eq!(left.rect, right.rect);
        }
        assert_eq!(grown.rows[0].rect.y, 48.0);

        window.results.truncate(1);
        let shrunk = layout(&window, 468.0, 500.0, &config);
        assert_eq!(target_height_for_width(&window, &config, 468.0), 96.0);
        assert_eq!(shrunk.card.height, 96.0);
        assert_eq!(shrunk.list.height, 42.0);
        assert_eq!(shrunk.rows.len(), 1);
        assert_eq!(shrunk.rows[0].rect.y, 48.0);
    }

    #[test]
    fn preview_and_emoji_content_heights_do_not_follow_allocated_height() {
        let config = store();
        let long = "First line of a long preview description that should use the full card width and wrap across several lines until it fills the available height in the preview block rather than stopping at a narrow column half way across the card.";
        let mut preview = test_window("!w tinshell");
        preview.results = vec![test_row("Wikipedia: tinshell", long, false).preview()];
        assert_eq!(target_height_for_width(&preview, &config, 468.0), 135.0);
        let tall = layout(&preview, 468.0, 600.0, &config);
        let tight = layout(&preview, 468.0, 135.0, &config);
        assert_eq!(tall.card.height, 135.0);
        assert_eq!(tall.rows[0].rect, tight.rows[0].rect);
        assert_eq!(tall.rows[0].rect.height, 81.0);

        let mut emoji = test_window(":face");
        emoji.results = vec![emoji_row(":face")];
        let natural = target_height_for_width(&emoji, &config, 1208.0);
        let tall = layout(&emoji, 1208.0, 1000.0, &config);
        let tight = layout(&emoji, 1208.0, natural, &config);
        assert_eq!(tall.card.height, natural);
        assert_eq!(tall.card, tight.card);
        assert_eq!(tall.list, tight.list);
        assert_eq!(tall.rows[0].rect, tight.rows[0].rect);
        assert_eq!(tall.rows[0].grid_rect, tight.rows[0].grid_rect);
        assert_eq!(tall.rows[0].emoji_cells, tight.rows[0].emoji_cells);
        assert_eq!(
            tall.rows[0].rect.height,
            natural - 2.0 * CARD_PAD - ENTRY_H - GAP
        );
    }

    #[test]
    fn shrinking_content_reflows_and_leaves_no_stale_panel_space() {
        let config = store();
        let mut window = test_window("shrink");
        window.results = vec![
            test_row("one", "First", false),
            test_row("two", "Second", false),
            test_row("three", "Third", false),
        ];
        let grown = window
            .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
            .unwrap();
        let (_, _, grown_pixels) = decode(&grown);
        let alpha_at = |pixels: &[u8], x: usize, y: usize| pixels[(y * 468 + x) * 4 + 3];
        assert!(alpha_at(&grown_pixels, 200, 150) > 0);

        window.results.truncate(1);
        let stale_allocation = window
            .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
            .unwrap();
        let (_, _, shrunk_pixels) = decode(&stale_allocation);
        assert_eq!(alpha_at(&shrunk_pixels, 200, 150), 0);
        assert!(alpha_at(&shrunk_pixels, 200, 60) > 0);
        let (_, _, shrunk_again) = decode(
            &window
                .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
                .unwrap(),
        );
        assert_eq!(shrunk_pixels, shrunk_again);

        let tight = window
            .render_png(RenderTarget::new(468.0, 96.0, 1.0), &config)
            .unwrap();
        let (_, tight_height, tight_pixels) = decode(&tight);
        assert_eq!(tight_height, 96);
        for y in 0..96usize {
            for x in 0..468usize {
                assert_eq!(
                    alpha_at(&shrunk_pixels, x, y),
                    alpha_at(&tight_pixels, x, y),
                    "stale allocation must paint the same card at {x},{y}"
                );
            }
        }

        window.results = vec![
            test_row("one", "First", true),
            test_row("two", "Second", true),
            test_row("three", "Third", true),
        ];
        let regrown = window
            .render_png(RenderTarget::new(468.0, 192.0, 1.0), &config)
            .unwrap();
        assert_ne!(grown, regrown, "result actions change the recomputed frame");
    }

    #[test]
    fn content_change_invalidates_layout_and_rendered_frame() {
        let config = store();
        let mut window = test_window("cache");
        window.results = vec![test_row("one", "First", false)];
        let before_layout = layout(&window, 468.0, 96.0, &config);
        let before_png = window
            .render_png(RenderTarget::new(468.0, 96.0, 1.0), &config)
            .unwrap();
        window.results = vec![
            test_row("one", "First", false),
            test_row("two", "Second", false),
        ];
        let after_layout = layout(&window, 468.0, 144.0, &config);
        assert_ne!(before_layout.card.height, after_layout.card.height);
        assert_eq!(before_layout.rows.len(), 1);
        assert_eq!(after_layout.rows.len(), 2);
        assert_ne!(after_layout.rows[1].rect, before_layout.rows[0].rect);
        let after_png = window
            .render_png(RenderTarget::new(468.0, 144.0, 1.0), &config)
            .unwrap();
        assert_ne!(before_png, after_png);
        assert_eq!(
            after_png,
            window
                .render_png(RenderTarget::new(468.0, 144.0, 1.0), &config)
                .unwrap()
        );
    }

    #[test]
    fn spinner_stops_dead_upright_without_an_ease_deadline() {
        let mut spinner = SpinnerState::new();
        spinner.advance(true, 0);
        spinner.advance(true, 1000);
        assert!(spinner.angle() > 0.0);
        assert_eq!(spinner.next_deadline_ms(1000, true), Some(1016));
        spinner.advance(false, 1000);
        assert_eq!(spinner.angle(), 0.0);
        assert_eq!(spinner.next_deadline_ms(1000, false), None);
    }
}
