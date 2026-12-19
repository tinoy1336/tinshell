//! Production launcher layout and painting matching the captured v1 geometry.

use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::geometry::Size;

use crate::config;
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
const GAP: f64 = 6.0;
const ENTRY_H: f64 = 36.0;
const ROW_H: f64 = 42.0;
const PREVIEW_H: f64 = 55.0;
const EMOJI_CELL_W: f64 = 144.0;
const EMOJI_CELL_H: f64 = 136.0;
const EMOJI_PITCH_X: f64 = 148.0;
const EMOJI_PITCH_Y: f64 = 140.0;
const EMOJI_SECTION_CHROME: f64 = 36.0;
const EMOJI_ROW_UNIT: f64 = 46.0;

/// Natural height of one result row in the v1 card.
fn row_natural_height(row: &LauncherRow, store: &ConfigStore) -> f64 {
    if !row.emoji_entries.is_empty() {
        let columns = config::emoji_columns(store).max(1);
        let rows = row.emoji_entries.len().div_ceil(columns);
        let visible = config::emoji_visible_rows(store).max(1);
        let grid = (rows as f64 * EMOJI_CELL_H).min(visible as f64 * EMOJI_ROW_UNIT);
        EMOJI_SECTION_CHROME + grid
    } else if row.preview {
        PREVIEW_H
    } else {
        ROW_H
    }
}

/// Target layer surface for the launcher card: configured width and content height.
/// The production renderer treats the configured surface as the full card.
pub fn target_size(window: &LauncherWindow, store: &ConfigStore, monitor_width: f64) -> (u32, u32) {
    let width = config::card_width(store, monitor_width).round().max(1.0);
    let height = if window.results.is_empty() {
        ENTRY_H
    } else {
        let first = GAP + row_natural_height(&window.results[0], store);
        let natural: f64 = window
            .results
            .iter()
            .map(|row| GAP + row_natural_height(row, store))
            .sum();
        let cap = config::list_height(store) as f64 * first;
        ENTRY_H + natural.min(cap)
    };
    (width as u32, height.round().max(1.0) as u32)
}

struct Scene {
    sx: f64,
    sy: f64,
}

impl Scene {
    fn new(width: f64, height: f64) -> Self {
        Self {
            sx: width / (width + 12.0),
            sy: height / (height + 12.0),
        }
    }

    fn point(&self, rect: Rect) -> Rect {
        Rect::new(
            (rect.x + 6.0) * self.sx,
            (rect.y + 6.0) * self.sy,
            rect.width * self.sx,
            rect.height * self.sy,
        )
    }
}

struct Natural {
    width: f64,
    scene: Scene,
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
    height: f64,
    store: &ConfigStore,
) -> Natural {
    let scene = Scene::new(width, height);
    let entry = Rect::new(0.0, 0.0, width, ENTRY_H);
    let mut rows = Vec::new();
    let mut cursor = ENTRY_H;
    let columns = config::emoji_columns(store).max(1);
    let glyph_rows = window.emoji_scroll_row;
    for (index, row) in window.results.iter().enumerate() {
        cursor += GAP;
        if !row.emoji_entries.is_empty() {
            let section_h = (height - cursor).max(0.0);
            let rect = Rect::new(0.0, cursor, width, section_h);
            let scroller = Rect::new(
                8.0,
                cursor + 28.0,
                (width - 16.0).max(0.0),
                (section_h - 36.0).max(0.0),
            );
            let total_rows = row.emoji_entries.len().div_ceil(columns);
            let max_rows = total_rows.min(5);
            let mut cells = Vec::new();
            for row_index in glyph_rows..(glyph_rows + 5).min(max_rows) {
                for col in 0..columns {
                    let entry_index = row_index * columns + col;
                    if entry_index >= row.emoji_entries.len() {
                        break;
                    }
                    let x = scroller.x + col as f64 * EMOJI_PITCH_X;
                    let y = scroller.y + (row_index - glyph_rows) as f64 * EMOJI_PITCH_Y;
                    cells.push((entry_index, Rect::new(x, y, EMOJI_CELL_W, EMOJI_CELL_H)));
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
            let row_h = if row.preview { PREVIEW_H } else { ROW_H };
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
    Natural {
        width,
        scene,
        entry,
        rows,
    }
}

pub fn layout(
    window: &LauncherWindow,
    width: f64,
    height: f64,
    store: &ConfigStore,
) -> LauncherLayout {
    let natural = natural_layout(window, width, height, store);
    let scene = &natural.scene;
    let entry_row = scene.point(natural.entry);
    let entry_icon = scene.point(Rect::new(12.0, 8.0, 10.0, 22.0));
    let entry_text = scene.point(Rect::new(36.0, 6.0, (width - 48.0).max(0.0), 24.0));
    let entry_cursor = scene.point(Rect::new(36.0, 8.0, 1.5, 20.0));
    let spinner = scene.point(Rect::new(width - 28.0, 10.0, 16.0, 16.0));
    let list_natural = Rect::new(
        0.0,
        42.0,
        width,
        if window.results.is_empty() {
            0.0
        } else {
            (height - 42.0).max(0.0)
        },
    );
    let list = scene.point(list_natural);
    let mut rows = Vec::new();
    let mut first_pitch = 0.0;
    for (slot_index, row) in natural.rows.iter().enumerate() {
        let rect = scene.point(row.rect);
        let block_height = row.rect.height + GAP;
        if slot_index == 0 {
            first_pitch = block_height;
        }
        let source = &window.results[row.index];
        let prime_rect = (!row.emoji && source.run_prime.is_some()).then(|| {
            scene.point(Rect::new(
                (width - 34.0).max(0.0),
                row.rect.y + 11.0,
                16.0,
                16.0,
            ))
        });
        let cells = row
            .cells
            .iter()
            .map(|(index, rect)| (*index, scene.point(*rect)))
            .collect();
        rows.push(RowSlot {
            index: row.index,
            rect,
            block_top: rect.y,
            block_height,
            prime_rect,
            emoji_cells: cells,
            grid_rect: row.grid.map(|rect| scene.point(rect)),
            grid_viewport: row.grid.map(|rect| scene.point(rect)),
        });
    }
    let content_height: f64 = natural.rows.iter().map(|row| row.rect.height + GAP).sum();
    LauncherLayout {
        surface: Size::new(width, height),
        card: Rect::new(0.0, 0.0, width, height),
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

fn draw_spinner(canvas: &Canvas, width: f64) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.set_font_options(&cairo::FontOptions::new().expect("default font options"));
    cr.translate(width - 20.03, 18.34);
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
    let mut x = 36.0;
    for ch in window.input.text().chars() {
        let glyph = ch.to_string();
        let layout = canvas.pango_layout_logical(&glyph, &text_style);
        let metrics = canvas.layout_metrics(&layout);
        let y = 6.0 + ((24.0 - metrics.logical_height) / 2.0).floor();
        canvas.draw_layout(x, y, &layout);
        x += metrics.logical_width;
    }
    if window.busy {
        draw_spinner(canvas, width);
    }
}

fn draw_preview_row(
    canvas: &Canvas,
    row_y: f64,
    content_w: f64,
    title: &str,
    description: &str,
    icon: Option<&str>,
    store: &ConfigStore,
) {
    fill_rounded(
        canvas,
        Rect::new(0.0, row_y, content_w, PREVIEW_H),
        12.0,
        SELECTED,
    );
    if let Some(icon) = icon.and_then(|name| crate::svg_icon::lookup(name, 16)) {
        crate::svg_icon::draw_icon(canvas, Rect::new(12.0, row_y + 19.0, 16.0, 16.0), &icon);
    }
    draw_text_clipped(
        canvas,
        Rect::new(38.0, row_y + 6.0, content_w - 50.0, 16.0),
        title,
        12.0,
        INK_EMPHASIS,
        TextStyleWeight::Normal,
        245.0,
    );
    let mut desc_style = style(10.0, DESC_SELECTED, TextStyleWeight::Normal);
    desc_style.wrap_width = Some(245.0);
    let layout = canvas.pango_layout_logical(description, &desc_style);
    canvas.draw_layout(38.0, row_y + 22.0, &layout);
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
        let bytes = include_bytes!("../assets/prime-run.png");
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
            canvas.paint_group(0.6, |group| {
                tinshell_ui::image::paint_image(group, &surface, dest, 1.0);
            });
            let _ = cr.restore();
        }
    }
    let title_colour = if selected { INK_EMPHASIS } else { INK_MUTED };
    let desc_colour = if selected { DESC_SELECTED } else { INK_FAINT };
    draw_text_clipped(
        canvas,
        Rect::new(38.0, row_y + 6.0, content_w - 50.0, 16.0),
        title,
        12.0,
        title_colour,
        TextStyleWeight::Normal,
        188.0,
    );
    draw_text_clipped(
        canvas,
        Rect::new(38.0, row_y + 22.0, content_w - 50.0, 14.0),
        description,
        10.0,
        desc_colour,
        TextStyleWeight::Normal,
        192.0,
    );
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
    let scroller = Rect::new(
        section.x + 8.0,
        section.y + 28.0,
        (section.width - 16.0).max(0.0),
        (section.height - 36.0).max(0.0),
    );
    let columns = config::emoji_columns(store).max(1);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(scroller.x, scroller.y, scroller.width, scroller.height);
    cr.clip();
    let max_rows = entries.len().div_ceil(columns).min(5);
    for row in scroll_row..(scroll_row + 5).min(max_rows) {
        for col in 0..columns {
            let index = row * columns + col;
            let Some(entry) = entries.get(index) else {
                break;
            };
            let button = Rect::new(
                scroller.x + col as f64 * EMOJI_PITCH_X,
                scroller.y + (row - scroll_row) as f64 * EMOJI_PITCH_Y,
                EMOJI_CELL_W,
                EMOJI_CELL_H,
            );
            if grid_selected && index == selected_index {
                fill_rounded(canvas, button, 8.0, selection_cell(store));
            }
            let label = Rect::new(button.x + 4.0, button.y + 4.0, 136.0, 128.0);
            draw_text(
                canvas,
                label,
                &entry.glyph,
                22.0,
                INK_EMPHASIS,
                TextStyleWeight::Bold,
                0.5,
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
    let natural = natural_layout(window, width, height, store);
    let scene = &natural.scene;
    let cr = canvas.context();
    let _ = cr.save();
    cr.scale(scene.sx, scene.sy);
    cr.translate(6.0, 6.0);
    fill_rounded(
        canvas,
        Rect::new(-6.0, -6.0, width + 12.0, height + 12.0),
        14.0,
        PANEL,
    );
    draw_entry(canvas, &natural, window, store);
    for slot in &natural.rows {
        let row = &window.results[slot.index];
        let selected = slot.index == window.selected;
        if slot.emoji {
            let title = row.title.clone();
            draw_emoji_section(
                canvas,
                store,
                slot.rect,
                &title,
                &row.emoji_entries,
                selected,
                selected && window.emoji_grid_active(),
                window.emoji_selected,
                window.emoji_scroll_row,
            );
        } else if row.preview {
            draw_preview_row(
                canvas,
                slot.rect.y,
                slot.rect.width,
                &row.title,
                row.description.as_deref().unwrap_or(""),
                row.icon.as_deref(),
                store,
            );
        } else {
            draw_result_row(
                canvas,
                slot.rect.y,
                slot.rect.width,
                &row.title,
                row.description.as_deref().unwrap_or(""),
                selected,
                row.icon.as_deref(),
                row.run_prime.is_some(),
                store,
            );
        }
    }
    if window.scroll_offset > 0.0 {
        let thumb_h = (height / 3.0).round();
        let thumb_y = (height * 0.467).round();
        fill_rounded(
            canvas,
            Rect::new(width - 2.0, thumb_y, 2.0, thumb_h),
            1.0,
            Paint::new(1.0, 1.0, 1.0, 0.22),
        );
        canvas.fill_rect(
            Rect::new(width - 5.0, thumb_y + 5.0, 8.0, (thumb_h - 10.0).max(0.0)),
            Paint::new(0.0, 0.0, 0.0, 0.175),
        );
    }
    let _ = cr.restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::emoji::search_entries;
    use crate::types::{LauncherRow, RowAction, RowCategory};
    use crate::window::LauncherWindow;
    use tinshell_config::ConfigStore;
    use tinshell_ui::RenderTarget;

    fn store() -> ConfigStore {
        ConfigStore::new(
            "/tmp/tinshell-launcher-v1-render-test.json",
            crate::schema(),
            crate::defaults(),
        )
    }

    fn row(title: &str, description: &str, icon: &str) -> LauncherRow {
        LauncherRow::new(title, title, RowCategory::App)
            .description(description)
            .icon(icon)
            .action(RowAction::Refuse)
    }

    fn app_row(title: &str, description: &str) -> LauncherRow {
        let mut row = row(title, description, "utilities-terminal");
        row.run_prime = Some(Box::new(RowAction::Refuse));
        row
    }

    fn emoji_row(title: &str, query: &str) -> LauncherRow {
        let entries = search_entries(query, usize::MAX);
        let mut row = LauncherRow::new(title, title, RowCategory::Emoji);
        row.emoji_entries = entries;
        row
    }

    struct Scenario {
        name: &'static str,
        width: f64,
        height: f64,
        window: LauncherWindow,
    }

    fn window(input: &str) -> LauncherWindow {
        let mut window = LauncherWindow::new();
        window.visible = true;
        window.focused = false;
        window.show_cursor = false;
        window.input.set_text(input);
        window
    }

    fn scenarios() -> Vec<Scenario> {
        let mut out = Vec::new();
        let mut add = |name: &'static str, width: f64, height: f64, window: LauncherWindow| {
            out.push(Scenario {
                name,
                width,
                height,
                window,
            });
        };
        add("launcher-empty", 295.0, 36.0, window(""));
        add("launcher-results-empty", 295.0, 36.0, window("zzzzzz"));
        {
            let mut w = window("10 km in mi");
            w.results = vec![row(
                "10 km = 6.21371 mi",
                "1 km = 0.621371 mi",
                "accessories-calculator",
            )];
            w.selected = 0;
            add("launcher-units", 295.0, 84.0, w);
        }
        {
            let mut w = window("https://example.invalid/");
            w.results = vec![row(
                "Open — https://example.invalid/",
                "no application handles the https scheme",
                "insert-link",
            )];
            w.selected = 0;
            add("launcher-url", 295.0, 84.0, w);
        }
        {
            let mut w = window("12*(3+4)");
            w.results = vec![row("84", "12*(3+4)", "accessories-calculator")];
            w.selected = 0;
            add("launcher-calculator", 295.0, 84.0, w);
        }
        {
            let mut w = window("!w tinshell");
            w.busy = true;
            w.results = vec![row(
                "Wikipedia: tinshell",
                "no application handles the https scheme",
                "help-browser",
            )];
            w.selected = 0;
            add("launcher-bang-search", 295.0, 84.0, w);
        }
        {
            let mut w = window("!w tinshell");
            w.results =
                vec![row(
                "Wikipedia: tinshell",
                "Tinshell is a fixture desktop shell used for deterministic harness captures.",
                "help-browser",
            )
            .preview()];
            w.selected = 0;
            add("launcher-bang-preview", 295.0, 97.0, w);
        }
        {
            let mut w = window("term");
            let title = format!(
                "Emoji: term - {} matches",
                search_entries("term", usize::MAX).len()
            );
            w.results = vec![
                app_row("Harness Terminal", "Fixture terminal application"),
                emoji_row(&title, "term"),
            ];
            w.selected = 0;
            add("launcher-results-apps", 456.0, 262.0, w);
        }
        {
            let mut w = window(":face");
            let title = format!(
                "Emoji: face - {} matches",
                search_entries(":face", usize::MAX).len()
            );
            w.results = vec![emoji_row(&title, ":face")];
            w.selected = 0;
            add("launcher-emoji-grid", 1196.0, 262.0, w);
        }
        {
            let mut w = window("");
            let mut recent =
                LauncherRow::new("Emoji - 2 recents", "Emoji - 2 recents", RowCategory::Emoji);
            recent.emoji_entries = vec![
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
            w.results = vec![recent];
            w.selected = 0;
            add("launcher-emoji-recents", 308.0, 214.0, w);
        }
        let nav_rows = |selected: usize| {
            let mut w = window("term");
            let title = format!(
                "Emoji: term - {} matches",
                search_entries("term", usize::MAX).len()
            );
            w.results = vec![
                app_row("Harness Term 01", "Fixture term application 01"),
                app_row("Harness Term 02", "Fixture term application 02"),
                app_row("Harness Terminal", "Fixture terminal application"),
                emoji_row(&title, "term"),
            ];
            w.selected = selected;
            w
        };
        add("launcher-keyboard-navigation", 456.0, 276.0, nav_rows(2));
        add("launcher-row-hover", 456.0, 276.0, nav_rows(0));
        {
            let mut w = window("term");
            w.results = vec![
                app_row("Harness Term 06", "Fixture term application 06"),
                app_row("Harness Term 07", "Fixture term application 07"),
                app_row("Harness Term 10", "Fixture term application 10"),
                app_row("Harness Term 11", "Fixture term application 11"),
                app_row("Harness Term 08", "Fixture term application 08"),
            ];
            w.selected = 0;
            w.scroll_offset = 1.0;
            add("launcher-scroll-results", 456.0, 276.0, w);
        }
        out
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
            target_size(&find("launcher-empty").window, &config, 984.0),
            (295, 36)
        );
        assert_eq!(
            target_size(&find("launcher-units").window, &config, 984.0),
            (295, 84)
        );
        assert_eq!(
            target_size(&find("launcher-calculator").window, &config, 984.0),
            (295, 84)
        );
        assert_eq!(
            target_size(&find("launcher-bang-preview").window, &config, 984.0),
            (295, 97)
        );
        assert_eq!(
            target_size(&find("launcher-results-apps").window, &config, 1520.0),
            (456, 262)
        );
        assert_eq!(
            target_size(&find("launcher-emoji-recents").window, &config, 1027.0),
            (308, 214)
        );
        assert_eq!(
            target_size(&find("launcher-emoji-grid").window, &config, 3987.0),
            (800, 262)
        );
        assert_eq!(
            target_size(
                &find("launcher-keyboard-navigation").window,
                &config,
                1520.0
            ),
            (456, 276)
        );
        assert_eq!(
            target_size(&find("launcher-scroll-results").window, &config, 1520.0),
            (456, 276)
        );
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
            let rendered = scenario
                .window
                .render_png(
                    RenderTarget::new(scenario.width, scenario.height, 2.0),
                    &config,
                )
                .unwrap();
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
}
