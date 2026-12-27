//! Deterministic Cairo/Pango rendering for annotate editor windows.

use cairo::ImageSurface;
use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::card::{CARD_BTN_RADIUS, parse_colour};
use tinshell_ui::{HeadlessSurface, RenderTarget, TextAlign, UiError, draw_text};

use crate::canvas::{paint_inset_ring, paint_swatch, render_canvas};
use crate::editor::EditorWindow;
use crate::layout::{
    CHIP_BOX, CHIP_GAP, CHIP_SWATCH, CUSTOM_BUTTON_HEIGHT, ControlKind, ControlPlacement,
    DENSE_PAD_X, DENSE_PAD_Y, EditorLayout, GLYPH_SIZE, POPOVER_ARROW, POPOVER_BORDER, POPOVER_PAD,
    POPOVER_RADIUS, POPOVER_WIDTH, PRIMARY_GLYPH_SIZE, PRIMARY_PAD_X, PRIMARY_PAD_Y, PopoverBox,
    PopoverLayout, STATUS_FONT_SIZE, STATUS_HEIGHT, STATUS_PAD_SIDE, TRAILING_PAD_X,
    TRAILING_PAD_Y, WELL_SWATCH, ids, slider_x_for_width,
};
use crate::style::AnnotateStyle;

const LOADING_DOTS_SIZE: f64 = 18.0;

struct Palette {
    card: Paint,
    ink: Paint,
    ink_muted: Paint,
    ink_dim: Paint,
    accent: Paint,
    accent_hover: Paint,
    selection: Paint,
    hover: Paint,
    hairline: Paint,
    primary_ink: Paint,
}

impl Palette {
    fn from_store(config: &ConfigStore) -> Self {
        let style = AnnotateStyle::from_store(config);
        let ink = style.text;
        let accent = style.accent;
        let hairline = parse_colour("rgba(255, 255, 255, 0.06)", 1.0)
            .unwrap_or(Paint::from_rgb8(255, 255, 255, 0.06));
        Self {
            card: style.card,
            ink,
            ink_muted: ink.with_alpha(0.5),
            ink_dim: ink.with_alpha(0.4),
            accent,
            accent_hover: accent.with_alpha(0.85),
            selection: style.selection,
            hover: style.hover,
            hairline,
            primary_ink: Paint::from_rgb8(26, 26, 26, 1.0),
        }
    }
}

impl EditorWindow {
    /// Render the editor at logical size and scale.
    pub fn render(
        &mut self,
        width: f64,
        height: f64,
        scale: f64,
        config: &ConfigStore,
    ) -> Result<ImageSurface, UiError> {
        if self.image.is_some() {
            self.last_scale = self.fit_scale_for(width, height);
        }
        let layout = self.layout(width, height);
        let popovers = self.popover_layout(width, height);
        let palette = Palette::from_store(config);
        let font_family = tinshell_ui::UiStyle::builtin().font_family;
        HeadlessSurface::render(RenderTarget::new(width, height, scale), |canvas| {
            draw_editor(canvas, self, &layout, &popovers, &palette, &font_family);
        })
    }

    /// Render the editor as deterministic PNG bytes.
    pub fn render_png(
        &mut self,
        width: f64,
        height: f64,
        scale: f64,
        config: &ConfigStore,
    ) -> Result<Vec<u8>, UiError> {
        if self.image.is_some() {
            self.last_scale = self.fit_scale_for(width, height);
        }
        let layout = self.layout(width, height);
        let popovers = self.popover_layout(width, height);
        let palette = Palette::from_store(config);
        let font_family = tinshell_ui::UiStyle::builtin().font_family;
        HeadlessSurface::render_png(RenderTarget::new(width, height, scale), |canvas| {
            draw_editor(canvas, self, &layout, &popovers, &palette, &font_family);
        })
    }
}

fn draw_editor(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    popovers: &PopoverLayout,
    palette: &Palette,
    font_family: &str,
) {
    canvas.fill_rect(layout.surface, palette.card);
    draw_header(canvas, editor, layout, palette, font_family);
    if editor.loading {
        let dots = tinshell_ui::loading::layout(
            font_family,
            LOADING_DOTS_SIZE,
            layout.body,
            editor.loading_frame,
        );
        dots.paint(
            canvas,
            font_family,
            LOADING_DOTS_SIZE,
            palette.ink.with_alpha(0.45),
            palette.ink,
        );
    } else {
        render_canvas(canvas, layout.body, editor.image.as_ref(), &editor.strokes);
    }
    draw_status(canvas, editor, layout, palette, font_family);
    draw_popovers(canvas, editor, layout, popovers, palette, font_family);
}

fn draw_header(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    palette: &Palette,
    font_family: &str,
) {
    let header = &layout.header;
    canvas.fill_rect(
        Rect::new(header.rect.x, header.hairline_y, header.rect.width, 1.0),
        palette.hairline,
    );
    let viewport = header.leading_viewport;
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
    cr.clip();
    for placement in &header.leading {
        draw_control(canvas, editor, placement, palette, font_family, true);
    }
    let _ = cr.restore();
    if header.scroll_max > 0.0 {
        let thumb_width =
            (viewport.width * viewport.width / header.tools_width).clamp(2.0, viewport.width);
        let travel = (viewport.width - thumb_width).max(0.0);
        let fraction = if header.scroll_max > 0.0 {
            header.scroll / header.scroll_max
        } else {
            0.0
        };
        let thumb_x = viewport.x + fraction * travel;
        canvas.fill_rounded_rect(
            Rect::new(thumb_x, viewport.bottom() - 2.0, thumb_width, 2.0),
            CornerRadii::uniform(1.0),
            Paint::from_rgb8(255, 255, 255, 0.22),
        );
    }
    for placement in &header.trailing {
        draw_control(canvas, editor, placement, palette, font_family, false);
    }
}

fn draw_control(
    canvas: &Canvas,
    editor: &EditorWindow,
    placement: &ControlPlacement,
    palette: &Palette,
    font_family: &str,
    dense: bool,
) {
    let enabled = match placement.kind {
        ControlKind::Undo => editor.can_undo(),
        ControlKind::Redo => editor.can_redo(),
        _ => true,
    };
    let active = match placement.kind {
        ControlKind::Tool(mode) => mode == editor.mode,
        _ => false,
    };
    let hovered = editor.hovered == Some(placement.id) && enabled;
    let pressed = editor.pressed == Some(placement.id) && enabled;
    match placement.kind {
        ControlKind::Save => {
            let fill = if hovered {
                palette.accent_hover
            } else {
                palette.accent
            };
            canvas.fill_rounded_rect(placement.rect, CornerRadii::uniform(CARD_BTN_RADIUS), fill);
            draw_glyph(
                canvas,
                placement.rect,
                placement.glyph,
                PRIMARY_GLYPH_SIZE,
                palette.primary_ink,
                TextStyleWeight::SemiBold,
                PRIMARY_PAD_X,
                PRIMARY_PAD_Y,
                font_family,
            );
        }
        ControlKind::ColourWell => {
            if pressed || active {
                canvas.fill_rounded_rect(
                    placement.rect,
                    CornerRadii::uniform(CARD_BTN_RADIUS),
                    palette.selection,
                );
            } else if hovered {
                canvas.fill_rounded_rect(
                    placement.rect,
                    CornerRadii::uniform(CARD_BTN_RADIUS),
                    palette.hover,
                );
            }
            let content = Rect::new(
                placement.rect.x + DENSE_PAD_X,
                placement.rect.y + DENSE_PAD_Y,
                (placement.rect.width - 2.0 * DENSE_PAD_X).max(0.0),
                (placement.rect.height - 2.0 * DENSE_PAD_Y).max(0.0),
            );
            let swatch = Rect::new(
                content.x + ((content.width - WELL_SWATCH) / 2.0).floor(),
                content.y + ((content.height - WELL_SWATCH) / 2.0).floor(),
                WELL_SWATCH,
                WELL_SWATCH,
            );
            paint_swatch(canvas, swatch, &editor.colour);
        }
        _ => {
            if active || pressed {
                canvas.fill_rounded_rect(
                    placement.rect,
                    CornerRadii::uniform(CARD_BTN_RADIUS),
                    palette.selection,
                );
            } else if hovered {
                canvas.fill_rounded_rect(
                    placement.rect,
                    CornerRadii::uniform(CARD_BTN_RADIUS),
                    palette.hover,
                );
            }
            let (pad_x, pad_y) = if dense {
                (DENSE_PAD_X, DENSE_PAD_Y)
            } else {
                (TRAILING_PAD_X, TRAILING_PAD_Y)
            };
            if enabled {
                draw_glyph(
                    canvas,
                    placement.rect,
                    placement.glyph,
                    GLYPH_SIZE,
                    palette.ink,
                    TextStyleWeight::Normal,
                    pad_x,
                    pad_y,
                    font_family,
                );
            } else {
                // The GTK theme fades disabled buttons to half opacity on top
                // of the dimmed ink.
                let cr = canvas.context();
                cr.push_group();
                draw_glyph(
                    canvas,
                    placement.rect,
                    placement.glyph,
                    GLYPH_SIZE,
                    palette.ink_dim,
                    TextStyleWeight::Normal,
                    pad_x,
                    pad_y,
                    font_family,
                );
                let _ = cr.pop_group_to_source();
                let _ = cr.paint_with_alpha(0.5);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_glyph(
    canvas: &Canvas,
    rect: Rect,
    glyph: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    pad_x: f64,
    pad_y: f64,
    font_family: &str,
) {
    let mut style = TextStyle::new(size, colour);
    style.family = font_family.to_string();
    style.weight = weight;
    let layout = canvas.pango_layout_logical(glyph, &style);
    let metrics = canvas.layout_metrics(&layout);
    let dx = ((metrics.ink_x + metrics.ink_width / 2.0)
        - (metrics.logical_x + metrics.logical_width / 2.0))
        .round();
    let margin_end = if dx > 0.0 { dx * 2.0 } else { 0.0 };
    let content = Rect::new(
        rect.x + pad_x,
        rect.y + pad_y,
        (rect.width - 2.0 * pad_x).max(0.0),
        (rect.height - 2.0 * pad_y).max(0.0),
    );
    let label = Rect::new(
        content.x,
        content.y,
        (content.width - margin_end).max(0.0),
        content.height,
    );
    let x = label.x + ((label.width - metrics.logical_width) / 2.0).floor();
    let y = label.y + ((label.height - metrics.logical_height) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_status(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    palette: &Palette,
    font_family: &str,
) {
    let text = editor.status_text();
    if text.is_empty() {
        return;
    }
    let rect = layout.status;
    let inner = Rect::new(
        rect.x + STATUS_PAD_SIDE,
        rect.y + crate::layout::STATUS_PAD_TOP,
        (rect.width - 2.0 * STATUS_PAD_SIDE).max(0.0),
        (STATUS_HEIGHT - crate::layout::STATUS_PAD_TOP - crate::layout::STATUS_PAD_BOTTOM).max(0.0),
    );
    let mut style = TextStyle::new(STATUS_FONT_SIZE, palette.ink_muted);
    style.family = font_family.to_string();
    let layout = canvas.pango_layout_logical(&text, &style);
    let metrics = canvas.layout_metrics(&layout);
    let x = inner.x;
    let y = inner.y + ((inner.height - metrics.logical_height) / 2.0).floor();
    canvas.draw_layout(x, y, &layout);
}

fn draw_popovers(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    popovers: &PopoverLayout,
    palette: &Palette,
    font_family: &str,
) {
    let width = layout.width;
    let height = layout.height;
    if let Some(colour) = popovers.colour {
        draw_popover_box(canvas, colour, palette);
        let inner_x = colour.rect.x + POPOVER_BORDER + POPOVER_PAD;
        let inner_y = colour.rect.y + POPOVER_BORDER + POPOVER_PAD;
        let count = editor
            .recent_chips
            .len()
            .min(crate::layout::RECENT_COLOURS_MAX);
        for (index, hex) in editor.recent_chips.iter().take(count).enumerate() {
            let chip = Rect::new(
                inner_x + index as f64 * (CHIP_BOX + CHIP_GAP),
                inner_y,
                CHIP_BOX,
                CHIP_BOX,
            );
            let id = ids::chip(index);
            let selected = hex.eq_ignore_ascii_case(&editor.colour);
            let hovered = (editor.hovered == Some(id) || editor.pressed == Some(id)) && !selected;
            let ring = if selected {
                Some(palette.ink)
            } else if hovered {
                Some(Paint::from_rgb8(255, 255, 255, 0.85))
            } else {
                None
            };
            if let Some(ring) = ring {
                paint_inset_ring(canvas, chip, 6.0, 2.0, ring);
            }
            paint_swatch(
                canvas,
                Rect::new(chip.x + 2.0, chip.y + 2.0, CHIP_SWATCH, CHIP_SWATCH),
                hex,
            );
        }
        let custom_y = inner_y
            + if count > 0 {
                CHIP_BOX + POPOVER_PAD
            } else {
                0.0
            };
        let custom = Rect::new(inner_x, custom_y, POPOVER_WIDTH, CUSTOM_BUTTON_HEIGHT);
        if editor.hovered == Some(ids::CUSTOM_COLOUR) || editor.pressed == Some(ids::CUSTOM_COLOUR)
        {
            canvas.fill_rounded_rect(custom, CornerRadii::uniform(CARD_BTN_RADIUS), palette.hover);
        }
        let mut style = TextStyle::new(GLYPH_SIZE, palette.ink);
        style.family = font_family.to_string();
        let _ = draw_text(canvas, custom, "Custom…", &style, TextAlign::Center);
    }
    if let Some(width_box) = popovers.width {
        draw_popover_box(canvas, width_box, palette);
        let inner_x = width_box.rect.x + POPOVER_BORDER + POPOVER_PAD;
        let inner_y = width_box.rect.y + POPOVER_BORDER + POPOVER_PAD;
        let scale_width = POPOVER_WIDTH - 30.0;
        let centre_y = inner_y + 8.0;
        canvas.fill_rounded_rect(
            Rect::new(inner_x, centre_y - 2.0, scale_width, 4.0),
            CornerRadii::uniform(2.0),
            Paint::from_rgb8(255, 255, 255, 0.14),
        );
        let slider_x = slider_x_for_width(inner_x, scale_width, editor.width_live);
        let highlight_width = (slider_x - inner_x).max(0.0);
        if highlight_width > 0.0 {
            canvas.fill_rounded_rect(
                Rect::new(inner_x, centre_y - 2.0, highlight_width, 4.0),
                CornerRadii::uniform(2.0),
                palette.accent,
            );
        }
        canvas.fill_circle(slider_x, centre_y, 5.0, palette.ink);
        let label = Rect::new(inner_x + scale_width + POPOVER_PAD, inner_y, 24.0, 16.0);
        let mut style = TextStyle::new(STATUS_FONT_SIZE, palette.ink_muted);
        style.family = font_family.to_string();
        let _ = draw_text(
            canvas,
            label,
            &editor.width_live.to_string(),
            &style,
            TextAlign::Right,
        );
    }
    if let Some(text_box) = popovers.text {
        draw_popover_box(canvas, text_box, palette);
        let inner = Rect::new(
            text_box.rect.x + POPOVER_BORDER + POPOVER_PAD,
            text_box.rect.y + POPOVER_BORDER + POPOVER_PAD,
            180.0,
            24.0,
        );
        draw_text_popover(canvas, editor, inner, palette, font_family);
    }
    let _ = width;
    let _ = height;
}

fn draw_text_popover(
    canvas: &Canvas,
    editor: &EditorWindow,
    inner: Rect,
    palette: &Palette,
    font_family: &str,
) {
    let Some(popover) = &editor.text_popover else {
        return;
    };
    let raw = popover.input.text();
    let placeholder = raw.is_empty();
    let display = if placeholder {
        "annotation text".to_string()
    } else {
        raw.to_string()
    };
    let mut style = TextStyle::new(
        13.0,
        if placeholder {
            palette.ink_muted
        } else {
            palette.ink
        },
    );
    style.family = font_family.to_string();
    let layout = canvas.pango_layout_logical(&display, &style);
    let metrics = canvas.layout_metrics(&layout);
    let line_height = metrics.logical_height.ceil().max(13.0);
    let y = inner.y + ((inner.height - line_height) / 2.0).floor();
    let text_width = metrics.logical_width;
    let cursor = popover.input.cursor().min(display.chars().count());
    let measure_prefix = |count: usize| -> f64 {
        if count == 0 {
            0.0
        } else {
            let prefix: String = display.chars().take(count).collect();
            let prefix_layout = canvas.pango_layout_logical(&prefix, &style);
            canvas.layout_metrics(&prefix_layout).logical_width
        }
    };
    let caret_offset = measure_prefix(cursor);
    let max_scroll = (text_width + 2.0 - inner.width).max(0.0);
    let scroll = if placeholder {
        0.0
    } else {
        (caret_offset + 2.0 - inner.width).clamp(0.0, max_scroll)
    };
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(inner.x, inner.y, inner.width, inner.height);
    cr.clip();
    if placeholder {
        canvas.paint_group(0.7, |group| {
            group.draw_layout(inner.x, y, &layout);
        });
    } else {
        canvas.draw_layout(inner.x - scroll, y, &layout);
    }
    let _ = (line_height, caret_offset, measure_prefix);
    tinshell_ui::draw_text_caret_and_selection(
        canvas,
        &tinshell_ui::TextCaretSpec {
            text: if placeholder { "" } else { raw },
            style: &style,
            inner,
            cursor: if placeholder { 0 } else { cursor },
            selection: if placeholder {
                None
            } else {
                popover.input.selection()
            },
            scroll,
            focused: true,
            caret_visible: true,
            caret_colour: palette.accent,
            selection_colour: palette.selection,
        },
    );
    let _ = cr.restore();
}

fn draw_popover_box(canvas: &Canvas, box_: PopoverBox, palette: &Palette) {
    let rect = box_.rect;
    let cr = canvas.context();
    let _ = cr.save();
    cr.set_source_rgba(
        palette.card.r,
        palette.card.g,
        palette.card.b,
        palette.card.a,
    );
    cr.new_path();
    if box_.arrow_below {
        cr.move_to(box_.arrow_x - 5.0, rect.bottom());
        cr.line_to(box_.arrow_x + 5.0, rect.bottom());
        cr.line_to(box_.arrow_x, rect.bottom() + POPOVER_ARROW);
    } else {
        cr.move_to(box_.arrow_x - 5.0, rect.y);
        cr.line_to(box_.arrow_x + 5.0, rect.y);
        cr.line_to(box_.arrow_x, rect.y - POPOVER_ARROW);
    }
    cr.close_path();
    let _ = cr.fill();
    let _ = cr.restore();
    canvas.fill_rounded_rect(rect, CornerRadii::uniform(POPOVER_RADIUS), palette.card);
    canvas.stroke_rounded_rect(
        Rect::new(
            rect.x + 0.5,
            rect.y + 0.5,
            rect.width - 1.0,
            rect.height - 1.0,
        ),
        CornerRadii::uniform(POPOVER_RADIUS - 0.5),
        palette.hairline,
        POPOVER_BORDER,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{Stroke, ToolMode};
    use std::path::Path;
    use tinshell_ui::RenderTarget;
    use tinshell_ui::{Key, Modifiers};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-annotate-render-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn env_paths(dir: &Path) -> tinshell_paths::Paths {
        let env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
        tinshell_paths::Paths::resolve(&env).unwrap()
    }

    fn write_fixture(dir: &Path) -> std::path::PathBuf {
        let bytes = HeadlessSurface::render_png(RenderTarget::new(60.0, 30.0, 1.0), |canvas| {
            canvas.fill_rect(
                Rect::new(0.0, 0.0, 60.0, 30.0),
                Paint::from_rgb8(20, 40, 60, 1.0),
            );
        })
        .unwrap();
        let path = dir.join("fixture.png");
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn pixel(surface: &ImageSurface, x: i32, y: i32) -> (u8, u8, u8, u8) {
        let stride = surface.stride();
        let mut out = (0, 0, 0, 0);
        let _ = surface.with_data(|data| {
            let offset = (y * stride + x * 4) as usize;
            out = (
                data[offset + 2],
                data[offset + 1],
                data[offset],
                data[offset + 3],
            );
        });
        out
    }

    #[test]
    fn render_is_deterministic_and_draws_card_header_and_status() {
        let dir = scratch("deterministic");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let first = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        let second = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));
        let surface = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!((surface.width(), surface.height()), (630, 450));
        // Save button fill sits on the primary accent at the trailing edge.
        assert_eq!(pixel(&surface, 600, 8), (138, 181, 247, 255));
        // The header hairline is visible across the window.
        assert!(pixel(&surface, 300, 51).3 > pixel(&surface, 300, 52).3);
        // Active freehand tool carries the selection tint over the card fill.
        assert_ne!(pixel(&surface, 10, 10), pixel(&surface, 300, 46));
        let scaled = editor.render(630.0, 450.0, 2.0, &config).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (1260, 900));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loading_placeholder_is_centred_in_body_and_animates_glow() {
        let dir = scratch("loading-placeholder");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.begin_loading(Path::new("/tmp/shot.png"));
        assert_eq!(editor.status_text(), "loading");
        let body = editor.layout(630.0, 450.0).body;
        let font_family = tinshell_ui::UiStyle::builtin().font_family;
        let dot_score = |surface: &ImageSurface, rect: Rect| -> u32 {
            let mut best = 0u32;
            for y in rect.y.floor() as i32..=rect.bottom().ceil() as i32 {
                for x in rect.x.floor() as i32..=rect.right().ceil() as i32 {
                    let (r, g, b, a) = pixel(surface, x, y);
                    best = best.max(u32::from(r) + u32::from(g) + u32::from(b) + u32::from(a));
                }
            }
            best
        };
        for frame in [0u8, 2] {
            editor.loading_frame = frame;
            let dots = tinshell_ui::loading::layout(&font_family, 18.0, body, frame);
            let min_x = dots
                .rects
                .iter()
                .map(|rect| rect.x)
                .fold(f64::INFINITY, f64::min);
            let max_x = dots
                .rects
                .iter()
                .map(|rect| rect.right())
                .fold(f64::NEG_INFINITY, f64::max);
            let min_y = dots
                .rects
                .iter()
                .map(|rect| rect.y)
                .fold(f64::INFINITY, f64::min);
            let max_y = dots
                .rects
                .iter()
                .map(|rect| rect.bottom())
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(((min_x + max_x) / 2.0 - (body.x + body.width / 2.0)).abs() <= 1.01);
            assert!(
                ((min_y + max_y) / 2.0 - (body.y + body.height / 2.0)).abs() <= 1.01,
                "loading dots centred in the body viewport"
            );
            let surface = editor.render(630.0, 450.0, 1.0, &config).unwrap();
            let scores: Vec<u32> = dots
                .rects
                .iter()
                .map(|rect| dot_score(&surface, *rect))
                .collect();
            let (brightest, best) = scores
                .iter()
                .enumerate()
                .max_by_key(|(_, score)| **score)
                .map(|(index, score)| (index, *score))
                .unwrap();
            let background = pixel(&surface, body.x as i32 + 2, body.y as i32 + 2);
            let background_score = u32::from(background.0)
                + u32::from(background.1)
                + u32::from(background.2)
                + u32::from(background.3);
            assert!(
                best > background_score + 30,
                "placeholder draws bright dots"
            );
            assert_eq!(brightest, dots.glow_dot, "frame glow dot is brightest");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rendered_image_and_strokes_appear_in_the_canvas() {
        let dir = scratch("canvas");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let fixture = write_fixture(&dir);
        editor.load(Some(&fixture));
        editor.strokes.push(Stroke::Rect {
            colour: "#ff0000".into(),
            width: 4.0,
            from: [0.0, 0.0],
            to: [59.0, 29.0],
            ellipse: false,
        });
        let surface = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        let status_has_text = editor.status_text();
        assert!(status_has_text.contains("fixture.png"));
        // Centred fit of 60x30 inside 630x379 is 630x315 at y=45+32=77.
        assert_eq!(pixel(&surface, 315, 200), (20, 40, 60, 255));
        assert_eq!(pixel(&surface, 315, 78), (255, 0, 0, 255));
        assert_eq!(editor.last_scale, 10.5);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn popovers_and_hover_change_the_frame() {
        let dir = scratch("popovers");
        let paths = env_paths(&dir);
        let mut config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let base = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        editor.pointer_move(600.0, 20.0, 630.0, 450.0);
        let hovered = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(base, hovered);
        editor.pointer_leave();
        editor.click_control(ids::COLOUR_WELL, &mut config, &mut state);
        let colour_open = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(base, colour_open);
        editor.click_control(ids::WIDTH, &mut config, &mut state);
        let width_open = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(colour_open, width_open);
        editor.set_mode(ToolMode::Text);
        let fixture = write_fixture(&dir);
        editor.load(Some(&fixture));
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        editor.text_push_char('x');
        let text_open = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(width_open, text_open);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_popover_scrolls_long_input_and_paints_caret_and_selection() {
        let dir = scratch("text-popover");
        let paths = env_paths(&dir);
        let mut config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let fixture = write_fixture(&dir);
        editor.load(Some(&fixture));
        editor.set_mode(ToolMode::Text);
        editor.click_pressed();
        editor.click_released(300.0, 200.0, 630.0, 450.0, &mut config);
        editor.text_push_str("short");
        let short = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        editor.text_popover.as_mut().unwrap().input.clear();
        editor.text_push_str("this is a much longer annotation text that scrolls horizontally");
        let long = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(short, long);
        let popovers = editor.popover_layout(630.0, 450.0);
        let text_box = popovers.text.unwrap();
        let inner_y = text_box.rect.y + POPOVER_BORDER + POPOVER_PAD;
        let right_x = (text_box.rect.x + POPOVER_BORDER + POPOVER_PAD + 180.0 - 2.0) as i32;
        let surface = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        let mut caret_pixels = 0;
        for y in inner_y as i32 + 2..inner_y as i32 + 20 {
            let (r, _g, b, a) = pixel(&surface, right_x, y);
            if a > 200 && b > 200 && r < 170 {
                caret_pixels += 1;
            }
        }
        assert!(
            caret_pixels > 0,
            "caret should sit at the right edge when scrolled"
        );

        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        editor.key_down(Key::Character('a'), ctrl, &mut config);
        assert_eq!(
            editor.text_popover.as_ref().unwrap().input.selection(),
            Some((0, 63))
        );
        let selected = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(long, selected);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn long_status_error_is_not_ellipsized() {
        let dir = scratch("status-no-ellipsis");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let prefix = "a".repeat(25);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.error = Some(format!("{prefix}bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
        let first = editor.render_png(300.0, 360.0, 1.0, &config).unwrap();
        editor.error = Some(format!("{prefix}cccccccccccccccccccccccccccccccccccc"));
        let second = editor.render_png(300.0, 360.0, 1.0, &config).unwrap();
        assert_ne!(first, second);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colour_popover_uses_card_button_custom_height() {
        let dir = scratch("popover-height");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.colour_popover_open = true;
        editor.recent_chips = vec!["#8ab5f7".into(); 6];
        let with_chips = editor.popover_layout(630.0, 450.0).colour.unwrap();
        assert_eq!(with_chips.rect.height, 74.0);
        editor.recent_chips.clear();
        let empty = editor.popover_layout(630.0, 450.0).colour.unwrap();
        assert_eq!(empty.rect.height, 48.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn undo_redo_states_render_their_control_ink() {
        let dir = scratch("controls");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let empty = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        editor.strokes.push(Stroke::Arrow {
            colour: "#ffffff".into(),
            width: 2.0,
            from: [0.0, 0.0],
            to: [5.0, 5.0],
        });
        let active = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        let mut changed = false;
        for y in 6..40 {
            for x in 270..302 {
                if pixel(&empty, x, y) != pixel(&active, x, y) {
                    changed = true;
                }
            }
        }
        assert!(changed, "undo control should change ink when enabled");
        let _ = std::fs::remove_dir_all(dir);
    }
}
