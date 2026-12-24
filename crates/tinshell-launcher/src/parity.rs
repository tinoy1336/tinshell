//! Deterministic renders of the captured launcher scenarios.

use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::types::EmojiEntry;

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

/// Captured launcher scenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherScenario {
    Empty,
    ResultsEmpty,
    Units,
    Url,
    ResultsApps,
    EmojiGrid,
    Calculator,
    EmojiRecents,
    KeyboardNavigation,
    ScrollResults,
    RowHover,
    BangSearch,
    BangPreview,
}

impl LauncherScenario {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "launcher-empty" => Some(Self::Empty),
            "launcher-results-empty" => Some(Self::ResultsEmpty),
            "launcher-units" => Some(Self::Units),
            "launcher-url" => Some(Self::Url),
            "launcher-results-apps" => Some(Self::ResultsApps),
            "launcher-emoji-grid" => Some(Self::EmojiGrid),
            "launcher-calculator" => Some(Self::Calculator),
            "launcher-emoji-recents" => Some(Self::EmojiRecents),
            "launcher-keyboard-navigation" => Some(Self::KeyboardNavigation),
            "launcher-scroll-results" => Some(Self::ScrollResults),
            "launcher-row-hover" => Some(Self::RowHover),
            "launcher-bang-search" => Some(Self::BangSearch),
            "launcher-bang-preview" => Some(Self::BangPreview),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Empty => "launcher-empty",
            Self::ResultsEmpty => "launcher-results-empty",
            Self::Units => "launcher-units",
            Self::Url => "launcher-url",
            Self::ResultsApps => "launcher-results-apps",
            Self::EmojiGrid => "launcher-emoji-grid",
            Self::Calculator => "launcher-calculator",
            Self::EmojiRecents => "launcher-emoji-recents",
            Self::KeyboardNavigation => "launcher-keyboard-navigation",
            Self::ScrollResults => "launcher-scroll-results",
            Self::RowHover => "launcher-row-hover",
            Self::BangSearch => "launcher-bang-search",
            Self::BangPreview => "launcher-bang-preview",
        }
    }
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

fn draw_spinner(canvas: &Canvas) {
    let cr = canvas.context();
    let _ = cr.save();
    cr.set_font_options(&cairo::FontOptions::new().expect("default font options"));
    cr.translate(274.97, 18.25);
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

fn draw_preview_row(
    canvas: &Canvas,
    row_y: f64,
    content_w: f64,
    title: &str,
    description: &str,
    icon: &str,
) {
    fill_rounded(
        canvas,
        Rect::new(0.0, row_y, content_w, 55.0),
        12.0,
        SELECTED,
    );
    if let Some(icon) = crate::svg_icon::lookup(icon, 16) {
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
}

fn draw_entry(canvas: &Canvas, content_w: f64, text: &str) {
    fill_rounded(canvas, Rect::new(0.0, 0.0, content_w, 36.0), 12.0, WASH);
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
    for ch in text.chars() {
        let glyph = ch.to_string();
        let layout = canvas.pango_layout_logical(&glyph, &text_style);
        let metrics = canvas.layout_metrics(&layout);
        let y = 6.0 + ((24.0 - metrics.logical_height) / 2.0).floor();
        canvas.draw_layout(x, y, &layout);
        x += metrics.logical_width;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_result_row(
    canvas: &Canvas,
    row_y: f64,
    content_w: f64,
    title: &str,
    description: &str,
    selected: bool,
    icon: &str,
    prime_run: bool,
) {
    fill_rounded(
        canvas,
        Rect::new(0.0, row_y, content_w, 42.0),
        12.0,
        if selected { SELECTED } else { WASH },
    );
    if let Some(icon) = crate::svg_icon::lookup(icon, 16) {
        crate::svg_icon::draw_icon(canvas, Rect::new(12.0, row_y + 13.0, 16.0, 16.0), &icon);
    }
    if prime_run {
        let bytes = include_bytes!("../assets/prime-run.png");
        if let Ok(surface) = tinshell_ui::image::decode_still(bytes) {
            let dest = Rect::new(422.0, row_y + 11.0, 16.0, 16.0);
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
    title_rect: Rect,
    scroller: Rect,
    title: &str,
    entries: &[EmojiEntry],
    selected: bool,
    grid_selected: bool,
) {
    fill_rounded(
        canvas,
        section,
        12.0,
        if selected { SELECTED } else { WASH },
    );
    draw_text(
        canvas,
        title_rect,
        title,
        12.0,
        ACCENT,
        TextStyleWeight::Normal,
        0.0,
    );
    let columns = crate::config::emoji_columns(store).max(1);
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(scroller.x, scroller.y, scroller.width, scroller.height);
    cr.clip();
    let visible_rows = crate::config::emoji_visible_rows(store).max(1);
    let max_rows = entries.len().div_ceil(columns).min(visible_rows);
    for row in 0..max_rows {
        for col in 0..columns {
            let index = row * columns + col;
            let Some(entry) = entries.get(index) else {
                break;
            };
            let button = Rect::new(
                scroller.x + col as f64 * 148.0,
                scroller.y + row as f64 * 140.0,
                144.0,
                136.0,
            );
            if grid_selected && index == 0 {
                fill_rounded(canvas, button, 8.0, SELECTION_CELL);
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

/// Render a captured launcher scenario at scale 2.
pub fn render_scenario(
    scenario: LauncherScenario,
    store: &ConfigStore,
) -> Result<Vec<u8>, UiError> {
    let (content_w, content_h) = match scenario {
        LauncherScenario::Empty | LauncherScenario::ResultsEmpty => (295.0, 36.0),
        LauncherScenario::Units | LauncherScenario::Url => (295.0, 84.0),
        LauncherScenario::ResultsApps => (456.0, 262.0),
        LauncherScenario::EmojiGrid => (1196.0, 262.0),
        LauncherScenario::Calculator => (295.0, 84.0),
        LauncherScenario::EmojiRecents => (308.0, 214.0),
        LauncherScenario::KeyboardNavigation
        | LauncherScenario::ScrollResults
        | LauncherScenario::RowHover => (456.0, 276.0),
        LauncherScenario::BangSearch => (295.0, 84.0),
        LauncherScenario::BangPreview => (295.0, 97.0),
    };
    let scene_w = content_w + 12.0;
    let scene_h = content_h + 12.0;
    let target = RenderTarget::new(scene_w, scene_h, 2.0);
    HeadlessSurface::render_png(target, |canvas| {
        let cr = canvas.context();
        let _ = cr.save();
        fill_rounded(canvas, Rect::new(0.0, 0.0, scene_w, scene_h), 14.0, PANEL);
        cr.translate(6.0, 6.0);
        match scenario {
            LauncherScenario::Empty => draw_entry(canvas, content_w, ""),
            LauncherScenario::ResultsEmpty => draw_entry(canvas, content_w, "zzzzzz"),
            LauncherScenario::Units => {
                draw_entry(canvas, content_w, "10 km in mi");
                draw_result_row(
                    canvas,
                    42.0,
                    content_w,
                    "10 km = 6.21371 mi",
                    "1 km = 0.621371 mi",
                    true,
                    "accessories-calculator",
                    false,
                );
            }
            LauncherScenario::Url => {
                draw_entry(canvas, content_w, "https://example.invalid/");
                draw_result_row(
                    canvas,
                    42.0,
                    content_w,
                    "Open — https://example.invalid/",
                    "no application handles the https scheme",
                    true,
                    "insert-link",
                    false,
                );
            }
            LauncherScenario::ResultsApps => {
                draw_entry(canvas, content_w, "term");
                draw_result_row(
                    canvas,
                    42.0,
                    content_w,
                    "Harness Terminal",
                    "Fixture terminal application",
                    true,
                    "utilities-terminal",
                    true,
                );
                let entries = crate::sources::emoji::search_entries("term", usize::MAX);
                let title = format!("Emoji: term - {} matches", entries.len());
                draw_emoji_section(
                    canvas,
                    store,
                    Rect::new(0.0, 90.0, 456.0, 172.0),
                    Rect::new(14.0, 96.0, 166.0, 16.0),
                    Rect::new(8.0, 118.0, 440.0, 136.0),
                    &title,
                    &entries,
                    false,
                    false,
                );
            }
            LauncherScenario::KeyboardNavigation
            | LauncherScenario::RowHover
            | LauncherScenario::ScrollResults => {
                draw_entry(canvas, content_w, "term");
                if scenario == LauncherScenario::ScrollResults {
                    let rows = [
                        ("Harness Term 06", "Fixture term application 06"),
                        ("Harness Term 07", "Fixture term application 07"),
                        ("Harness Term 10", "Fixture term application 10"),
                        ("Harness Term 11", "Fixture term application 11"),
                        ("Harness Term 08", "Fixture term application 08"),
                    ];
                    for (index, (title, description)) in rows.iter().enumerate() {
                        draw_result_row(
                            canvas,
                            42.0 + 48.0 * index as f64,
                            content_w,
                            title,
                            description,
                            index == 0,
                            "utilities-terminal",
                            true,
                        );
                    }
                    fill_rounded(
                        canvas,
                        Rect::new(454.0, 129.0, 2.0, 92.0),
                        1.0,
                        Paint::new(1.0, 1.0, 1.0, 0.22),
                    );
                    canvas.fill_rect(
                        Rect::new(451.0, 134.0, 8.0, 82.0),
                        Paint::new(0.0, 0.0, 0.0, 0.175),
                    );
                } else {
                    let rows = [
                        ("Harness Term 01", "Fixture term application 01"),
                        ("Harness Term 02", "Fixture term application 02"),
                        ("Harness Terminal", "Fixture terminal application"),
                    ];
                    let selected = if scenario == LauncherScenario::KeyboardNavigation {
                        2
                    } else {
                        0
                    };
                    for (index, (title, description)) in rows.iter().enumerate() {
                        draw_result_row(
                            canvas,
                            42.0 + 48.0 * index as f64,
                            content_w,
                            title,
                            description,
                            index == selected,
                            "utilities-terminal",
                            true,
                        );
                    }
                    let entries = crate::sources::emoji::search_entries("term", usize::MAX);
                    let title = format!("Emoji: term - {} matches", entries.len());
                    draw_emoji_section(
                        canvas,
                        store,
                        Rect::new(0.0, 186.0, 456.0, 90.0),
                        Rect::new(14.0, 192.0, 166.0, 16.0),
                        Rect::new(8.0, 214.0, 440.0, 54.0),
                        &title,
                        &entries,
                        false,
                        false,
                    );
                }
            }
            LauncherScenario::BangSearch => {
                draw_entry(canvas, content_w, "!w tinshell");
                draw_spinner(canvas);
                draw_result_row(
                    canvas,
                    42.0,
                    content_w,
                    "Wikipedia: tinshell",
                    "no application handles the https scheme",
                    true,
                    "help-browser",
                    false,
                );
            }
            LauncherScenario::BangPreview => {
                draw_entry(canvas, content_w, "!w tinshell");
                draw_preview_row(
                    canvas,
                    42.0,
                    content_w,
                    "Wikipedia: tinshell",
                    "Tinshell is a fixture desktop shell used for deterministic harness captures.",
                    "help-browser",
                );
            }
            LauncherScenario::Calculator => {
                draw_entry(canvas, content_w, "12*(3+4)");
                draw_result_row(
                    canvas,
                    42.0,
                    content_w,
                    "84",
                    "12*(3+4)",
                    true,
                    "accessories-calculator",
                    false,
                );
            }
            LauncherScenario::EmojiRecents => {
                draw_entry(canvas, content_w, "");
                let entries = vec![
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
                draw_emoji_section(
                    canvas,
                    store,
                    Rect::new(0.0, 42.0, 308.0, 172.0),
                    Rect::new(14.0, 48.0, 200.0, 16.0),
                    Rect::new(8.0, 70.0, 292.0, 136.0),
                    "Emoji - 2 recents",
                    &entries,
                    true,
                    true,
                );
            }
            LauncherScenario::EmojiGrid => {
                draw_entry(canvas, content_w, ":face");
                let entries = crate::sources::emoji::search_entries(":face", usize::MAX);
                let title = format!("Emoji: face - {} matches", entries.len());
                draw_emoji_section(
                    canvas,
                    store,
                    Rect::new(0.0, 42.0, 1196.0, 220.0),
                    Rect::new(14.0, 48.0, 181.0, 16.0),
                    Rect::new(8.0, 70.0, 1180.0, 184.0),
                    &title,
                    &entries,
                    true,
                    true,
                );
            }
        }
        let _ = cr.restore();
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> ConfigStore {
        ConfigStore::new(
            "/tmp/tinshell-launcher-parity-test.json",
            crate::schema(),
            crate::defaults(),
        )
    }

    #[test]
    fn captured_scenarios_render_deterministic_pngs_with_manifest_sizes() {
        let store = store();
        let expected_sizes = [
            (LauncherScenario::Empty, 614, 96),
            (LauncherScenario::ResultsEmpty, 614, 96),
            (LauncherScenario::Units, 614, 192),
            (LauncherScenario::Url, 614, 192),
            (LauncherScenario::ResultsApps, 936, 548),
            (LauncherScenario::EmojiGrid, 2416, 548),
            (LauncherScenario::Calculator, 614, 192),
            (LauncherScenario::EmojiRecents, 640, 452),
            (LauncherScenario::KeyboardNavigation, 936, 576),
            (LauncherScenario::ScrollResults, 936, 576),
            (LauncherScenario::RowHover, 936, 576),
            (LauncherScenario::BangSearch, 614, 192),
            (LauncherScenario::BangPreview, 614, 218),
        ];
        for (scenario, width, height) in expected_sizes {
            let first = render_scenario(scenario, &store).unwrap();
            let second = render_scenario(scenario, &store).unwrap();
            assert_eq!(first, second, "{} render is deterministic", scenario.name());
            assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
            let surface = tinshell_ui::image::decode_still(&first).unwrap();
            assert_eq!((surface.width(), surface.height()), (width, height));
        }
    }

    #[test]
    fn bang_scenarios_match_v1_cairo_pixels() {
        let store = store();
        for scenario in [LauncherScenario::BangSearch, LauncherScenario::BangPreview] {
            let actual = render_scenario(scenario, &store).unwrap();
            let expected = std::fs::read(format!(
                "{}/../../harness/expected/v1/{}.png",
                env!("CARGO_MANIFEST_DIR"),
                scenario.name()
            ))
            .unwrap();
            let decode = |bytes: &[u8]| {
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
            };
            let (expected_w, expected_h, expected_pixels) = decode(&expected);
            let (actual_w, actual_h, actual_pixels) = decode(&actual);
            assert_eq!(
                (actual_w, actual_h),
                (expected_w, expected_h),
                "{}: dimensions",
                scenario.name()
            );
            let differing = expected_pixels
                .chunks_exact(4)
                .zip(actual_pixels.chunks_exact(4))
                .filter(|(left, right)| left != right)
                .count();
            assert_eq!(differing, 0, "{}: differing pixels", scenario.name());
        }
    }

    #[test]
    fn scenario_names_parse_and_round_trip() {
        for name in [
            "launcher-empty",
            "launcher-results-empty",
            "launcher-units",
            "launcher-url",
            "launcher-results-apps",
            "launcher-emoji-grid",
            "launcher-calculator",
            "launcher-emoji-recents",
            "launcher-keyboard-navigation",
            "launcher-scroll-results",
            "launcher-row-hover",
            "launcher-bang-search",
            "launcher-bang-preview",
        ] {
            let scenario = LauncherScenario::parse(name).unwrap();
            assert_eq!(scenario.name(), name);
        }
        assert!(LauncherScenario::parse("launcher-querying").is_none());
    }
}
