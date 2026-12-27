//! Deterministic Cairo/Pango rendering for annotate editor windows.

use cairo::ImageSurface;
use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle};
use tinshell_ui::card::parse_colour;
use tinshell_ui::chrome::{
    self as shared_header, CONTROL_CONTENT_HEIGHT, CONTROL_CONTENT_WIDTH, CONTROL_GLYPH_SIZE,
    CONTROL_PAD_X, CONTROL_PAD_Y, HeaderButtonState,
};
use tinshell_ui::file_picker_footer::draw_file_picker_footer;
use tinshell_ui::glow::{HOVER_GLOW_BLUR, HOVER_GLOW_COLOUR, draw_text_glow};
use tinshell_ui::{
    FrostedPopup, HeadlessSurface, POPUP_MENU_BLUR_RADIUS, RenderTarget, TextAlign, UiError,
    UiStyle, draw_text, frosted_popup_cache_key,
};

use crate::canvas::{paint_circle_ring, paint_round_glow, paint_swatch, render_canvas_with_frame};
use crate::editor::EditorWindow;
use crate::layout::{
    CHIP_BOX, CHIP_GAP, CHIP_SWATCH, CUSTOM_BUTTON_HEIGHT, ControlKind, ControlPlacement,
    EditorLayout, POPOVER_BORDER, POPOVER_PAD, POPOVER_RADIUS, POPOVER_WIDTH, PopoverBox,
    PopoverLayout, WELL_SWATCH, ids, slider_x_for_width,
};
use crate::style::AnnotateStyle;

/// Recorded header or status bar chrome keyed by its painted inputs.
pub(crate) struct ChromeCache {
    key: u64,
    recording: cairo::RecordingSurface,
}

impl ChromeCache {
    pub(crate) fn recording(&self) -> &cairo::RecordingSurface {
        &self.recording
    }
}

fn hash_paint(hasher: &mut impl std::hash::Hasher, paint: Paint) {
    use std::hash::Hash;
    paint.r.to_bits().hash(hasher);
    paint.g.to_bits().hash(hasher);
    paint.b.to_bits().hash(hasher);
    paint.a.to_bits().hash(hasher);
}

struct Palette {
    card: Paint,
    ink: Paint,
    ink_muted: Paint,
    ink_dim: Paint,
    accent: Paint,
    selection: Paint,
    hover: Paint,
    hairline: Paint,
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
            selection: style.selection,
            hover: style.hover,
            hairline,
        }
    }
}

impl EditorWindow {
    fn prepare_chrome_cache(
        &mut self,
        width: f64,
        height: f64,
        layout: &EditorLayout,
        palette: &Palette,
        font_family: &str,
    ) {
        use std::hash::{Hash, Hasher};
        let header_key = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            width.to_bits().hash(&mut hasher);
            height.to_bits().hash(&mut hasher);
            self.tools_scroll.to_bits().hash(&mut hasher);
            font_family.hash(&mut hasher);
            self.colour.hash(&mut hasher);
            (self.mode as u8).hash(&mut hasher);
            self.hovered.map(|id| id.0).hash(&mut hasher);
            self.pressed.map(|id| id.0).hash(&mut hasher);
            self.can_undo().hash(&mut hasher);
            self.can_redo().hash(&mut hasher);
            hash_paint(&mut hasher, palette.ink);
            hash_paint(&mut hasher, palette.ink_dim);
            hash_paint(&mut hasher, palette.selection);
            hash_paint(&mut hasher, palette.hover);
            hash_paint(&mut hasher, palette.hairline);
            hasher.finish()
        };
        if self
            .header_cache
            .as_ref()
            .is_none_or(|cache| cache.key != header_key)
        {
            let recording = cairo::RecordingSurface::create(cairo::Content::ColorAlpha, None)
                .expect("header recording surface");
            {
                let cr = cairo::Context::new(&recording).expect("header recording context");
                let canvas = Canvas::new(&cr);
                draw_header(&canvas, self, layout, palette, font_family);
            }
            self.header_cache = Some(ChromeCache {
                key: header_key,
                recording,
            });
            #[cfg(test)]
            {
                self.header_cache_builds += 1;
            }
        }
        let status_key = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            width.to_bits().hash(&mut hasher);
            height.to_bits().hash(&mut hasher);
            font_family.hash(&mut hasher);
            (self.hovered == Some(ids::STATUS_NAME)).hash(&mut hasher);
            hash_paint(&mut hasher, palette.ink);
            hash_paint(&mut hasher, palette.ink_muted);
            self.status_segments().hash(&mut hasher);
            hasher.finish()
        };
        if self
            .status_cache
            .as_ref()
            .is_none_or(|cache| cache.key != status_key)
        {
            let recording = cairo::RecordingSurface::create(cairo::Content::ColorAlpha, None)
                .expect("status recording surface");
            {
                let cr = cairo::Context::new(&recording).expect("status recording context");
                let canvas = Canvas::new(&cr);
                draw_status(&canvas, self, layout, palette, font_family);
            }
            self.status_cache = Some(ChromeCache {
                key: status_key,
                recording,
            });
            #[cfg(test)]
            {
                self.status_cache_builds += 1;
            }
        }
    }

    /// Render the editor at logical size and scale.
    pub fn render(
        &mut self,
        width: f64,
        height: f64,
        scale: f64,
        config: &ConfigStore,
    ) -> Result<ImageSurface, UiError> {
        let layout = self.layout(width, height);
        if self.image.is_some() {
            self.last_scale = self.fit_scale_in(layout.body);
        }
        self.prepare_canvas_overlay(layout.body);
        let popovers = self.popover_layout(width, height);
        let palette = Palette::from_store(config);
        let font_family = tinshell_ui::UiStyle::builtin().font_family;
        self.prepare_chrome_cache(width, height, &layout, &palette, &font_family);
        let frame_surface = self.animation_preview_surface();
        let mut frost = self.colour_popover_frost.take();
        let result = HeadlessSurface::render(RenderTarget::new(width, height, scale), |canvas| {
            draw_editor(
                canvas,
                self,
                &layout,
                &popovers,
                &palette,
                &font_family,
                frame_surface.as_ref(),
                &mut frost,
            );
        });
        self.colour_popover_frost = frost;
        result
    }

    /// Render the editor as deterministic PNG bytes.
    pub fn render_png(
        &mut self,
        width: f64,
        height: f64,
        scale: f64,
        config: &ConfigStore,
    ) -> Result<Vec<u8>, UiError> {
        let layout = self.layout(width, height);
        if self.image.is_some() {
            self.last_scale = self.fit_scale_in(layout.body);
        }
        self.prepare_canvas_overlay(layout.body);
        let popovers = self.popover_layout(width, height);
        let palette = Palette::from_store(config);
        let font_family = tinshell_ui::UiStyle::builtin().font_family;
        self.prepare_chrome_cache(width, height, &layout, &palette, &font_family);
        let frame_surface = self.animation_preview_surface();
        let mut frost = self.colour_popover_frost.take();
        let result =
            HeadlessSurface::render_png(RenderTarget::new(width, height, scale), |canvas| {
                draw_editor(
                    canvas,
                    self,
                    &layout,
                    &popovers,
                    &palette,
                    &font_family,
                    frame_surface.as_ref(),
                    &mut frost,
                );
            });
        self.colour_popover_frost = frost;
        result
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_editor(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    popovers: &PopoverLayout,
    palette: &Palette,
    font_family: &str,
    frame_surface: Option<&ImageSurface>,
    frost: &mut Option<FrostedPopup>,
) {
    canvas.fill_rect(layout.surface, palette.card);
    match &editor.header_cache {
        Some(cache) => paint_recording(canvas, cache.recording()),
        None => draw_header(canvas, editor, layout, palette, font_family),
    }
    if editor.loading {
        let size = tinshell_ui::loading::call_site_size(layout.body);
        let dots =
            tinshell_ui::loading::layout(font_family, size, layout.body, editor.loading_frame);
        dots.paint(
            canvas,
            font_family,
            size,
            palette.ink.with_alpha(0.45),
            palette.ink,
        );
    } else {
        render_canvas_with_frame(
            canvas,
            layout.body,
            editor.image.as_ref(),
            frame_surface,
            &editor.strokes,
            editor
                .canvas_overlay
                .as_ref()
                .map(|cache| cache.recording()),
        );
    }
    match &editor.status_cache {
        Some(cache) => paint_recording(canvas, cache.recording()),
        None => draw_status(canvas, editor, layout, palette, font_family),
    }
    draw_popovers(
        canvas,
        editor,
        layout,
        popovers,
        palette,
        font_family,
        frost,
    );
    draw_tooltip(canvas, editor, layout, palette, font_family);
}

fn tooltip_anchor_text(
    editor: &EditorWindow,
    layout: &EditorLayout,
) -> Option<(Rect, &'static str)> {
    let id = editor.tooltip?;
    let placement = layout
        .header
        .leading
        .iter()
        .chain(layout.header.trailing.iter())
        .find(|placement| placement.id == id)?;
    Some((placement.rect, placement.tip))
}

/// Bounds of the visible header tooltip, if any.
pub fn header_tooltip_bounds(editor: &EditorWindow, layout: &EditorLayout) -> Option<Rect> {
    let (anchor, text) = tooltip_anchor_text(editor, layout)?;
    let font_family = tinshell_ui::UiStyle::builtin().font_family;
    Some(tinshell_ui::tooltip::tooltip_rect(
        &font_family,
        anchor,
        layout.surface,
        text,
        Paint::new(1.0, 1.0, 1.0, 1.0),
    ))
}

fn draw_tooltip(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    palette: &Palette,
    font_family: &str,
) {
    let Some((anchor, text)) = tooltip_anchor_text(editor, layout) else {
        return;
    };
    let _ = tinshell_ui::tooltip::draw_tooltip(
        canvas,
        font_family,
        anchor,
        layout.surface,
        text,
        palette.ink,
    );
}

fn paint_recording(canvas: &Canvas, recording: &cairo::RecordingSurface) {
    let cr = canvas.context();
    let _ = cr.save();
    let _ = cr.set_source_surface(recording, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn draw_header(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    palette: &Palette,
    font_family: &str,
) {
    let header = &layout.header;
    shared_header::draw_header_hairline(canvas, header.rect.width, palette.hairline);
    for placement in &header.leading {
        draw_control(canvas, editor, placement, palette, font_family);
    }
    for placement in &header.trailing {
        draw_control(canvas, editor, placement, palette, font_family);
    }
}

fn draw_control(
    canvas: &Canvas,
    editor: &EditorWindow,
    placement: &ControlPlacement,
    palette: &Palette,
    font_family: &str,
) {
    let enabled = match placement.kind {
        ControlKind::Undo => editor.can_undo(),
        ControlKind::Redo => editor.can_redo(),
        _ => true,
    };
    let active = match placement.kind {
        ControlKind::Tool(mode) => mode == editor.mode,
        ControlKind::Width => editor.width_popover_open,
        _ => false,
    };
    let hovered = editor.hovered == Some(placement.id) && enabled;
    let pressed = editor.pressed == Some(placement.id) && enabled;
    let state = HeaderButtonState {
        enabled,
        hovered: hovered || pressed,
        pressed,
        active,
        focused: false,
    };
    match placement.kind {
        ControlKind::ColourWell => {
            let content = Rect::new(
                placement.rect.x + CONTROL_PAD_X,
                placement.rect.y + CONTROL_PAD_Y,
                CONTROL_CONTENT_WIDTH,
                CONTROL_CONTENT_HEIGHT,
            );
            let swatch = Rect::new(
                content.x + ((content.width - WELL_SWATCH) / 2.0).floor(),
                content.y + ((content.height - WELL_SWATCH) / 2.0).floor(),
                WELL_SWATCH,
                WELL_SWATCH,
            );
            let focused = editor.colour_popover_open || pressed;
            if focused {
                paint_round_glow(canvas, swatch, palette.selection.with_alpha(0.85));
            } else if hovered {
                paint_round_glow(canvas, swatch, Paint::from_rgb8(255, 255, 255, 0.7));
            }
            paint_swatch(canvas, swatch, &editor.colour);
        }
        _ => shared_header::draw_header_button_flat(
            canvas,
            font_family,
            placement.rect,
            placement.glyph,
            palette.ink,
            palette.ink_dim,
            palette.selection,
            state,
        ),
    }
}

fn draw_status(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    palette: &Palette,
    font_family: &str,
) {
    let bar = editor.status_bar_layout(layout.width, layout.height);
    draw_file_picker_footer(
        canvas,
        font_family,
        &bar,
        palette.ink_muted,
        palette.ink,
        editor.hovered == Some(crate::layout::ids::STATUS_NAME),
    );
}

fn colour_popover_visual(editor: &EditorWindow) -> Option<(f64, Vec<String>, bool)> {
    if editor.colour_popover_open {
        let opacity = editor.colour_popover_fade.opacity(editor.clock_ms);
        let chips = editor
            .recent_chips
            .iter()
            .take(crate::layout::RECENT_COLOURS_MAX)
            .cloned()
            .collect();
        return (opacity > 0.0).then_some((opacity, chips, true));
    }
    let closing = editor.closing_colour_popover.as_ref()?;
    let opacity = closing.fade.opacity(editor.clock_ms);
    if opacity <= 0.0 {
        return None;
    }
    let chips = closing
        .chips
        .iter()
        .take(crate::layout::RECENT_COLOURS_MAX)
        .cloned()
        .collect();
    Some((opacity, chips, false))
}

fn colour_popover_cache_fingerprint(editor: &EditorWindow, width: f64, height: f64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    width.to_bits().hash(&mut hasher);
    height.to_bits().hash(&mut hasher);
    editor.id.hash(&mut hasher);
    editor.colour.hash(&mut hasher);
    editor.strokes.len().hash(&mut hasher);
    editor
        .image
        .as_ref()
        .map(|image| {
            (
                image.path.clone(),
                image.width() as u32,
                image.height() as u32,
            )
        })
        .hash(&mut hasher);
    hasher.finish()
}

fn draw_colour_popover_contents(
    canvas: &Canvas,
    editor: &EditorWindow,
    palette: &Palette,
    font_family: &str,
    colour: PopoverBox,
    chips: &[String],
    interactive: bool,
) {
    let inner_x = colour.rect.x + POPOVER_BORDER + POPOVER_PAD;
    let inner_y = colour.rect.y + POPOVER_BORDER + POPOVER_PAD;
    for (index, hex) in chips.iter().enumerate() {
        let chip = Rect::new(
            inner_x + index as f64 * (CHIP_BOX + CHIP_GAP),
            inner_y,
            CHIP_BOX,
            CHIP_BOX,
        );
        let id = ids::chip(index);
        let selected = hex.eq_ignore_ascii_case(&editor.colour);
        let hovered =
            interactive && (editor.hovered == Some(id) || editor.pressed == Some(id)) && !selected;
        if selected {
            paint_round_glow(canvas, chip, palette.selection.with_alpha(0.85));
            paint_circle_ring(canvas, chip, 2.0, palette.ink);
        } else if hovered {
            paint_round_glow(canvas, chip, Paint::from_rgb8(255, 255, 255, 0.7));
            paint_circle_ring(canvas, chip, 2.0, Paint::from_rgb8(255, 255, 255, 0.85));
        }
        paint_swatch(
            canvas,
            Rect::new(chip.x + 2.0, chip.y + 2.0, CHIP_SWATCH, CHIP_SWATCH),
            hex,
        );
    }
    let custom_y = inner_y
        + if !chips.is_empty() {
            CHIP_BOX + POPOVER_PAD
        } else {
            0.0
        };
    let custom = Rect::new(inner_x, custom_y, POPOVER_WIDTH, CUSTOM_BUTTON_HEIGHT);
    let custom_hovered = interactive
        && (editor.hovered == Some(ids::CUSTOM_COLOUR)
            || editor.pressed == Some(ids::CUSTOM_COLOUR));
    let mut style = TextStyle::new(CONTROL_GLYPH_SIZE, palette.ink);
    style.family = font_family.to_string();
    let layout = canvas.pango_layout_logical("Custom…", &style);
    let metrics = canvas.layout_metrics(&layout);
    let x = custom.x + ((custom.width - metrics.logical_width.ceil()) * 0.5).floor();
    let y = custom.y + ((custom.height - metrics.logical_height.ceil()) * 0.5).floor();
    if custom_hovered {
        let mut glow_style = style.clone();
        glow_style.colour = HOVER_GLOW_COLOUR;
        let glow_layout = canvas.pango_layout_logical("Custom…", &glow_style);
        let glow_metrics = canvas.layout_metrics(&glow_layout);
        let _ = draw_text_glow(
            canvas,
            &glow_layout,
            x,
            y,
            &glow_metrics,
            HOVER_GLOW_COLOUR,
            HOVER_GLOW_BLUR,
        );
    }
    canvas.draw_layout(x, y, &layout);
}

fn popup_canvas_scale(canvas: &Canvas) -> (f64, f64) {
    let scale_x = canvas
        .context()
        .user_to_device_distance(1.0, 0.0)
        .map(|(sx, _)| sx.abs())
        .unwrap_or(1.0);
    let scale_y = canvas
        .context()
        .user_to_device_distance(0.0, 1.0)
        .map(|(_, sy)| sy.abs())
        .unwrap_or(1.0);
    (scale_x, scale_y)
}

#[allow(clippy::too_many_arguments)]
fn paint_frosted_popover(
    canvas: &Canvas,
    frost: &mut Option<FrostedPopup>,
    rect: Rect,
    surface: Rect,
    palette: &Palette,
    opacity: f64,
    fingerprint: u64,
    content: impl FnOnce(&Canvas),
) {
    let ui_style = UiStyle::builtin();
    let mut popup = frost.take().unwrap_or_else(|| {
        FrostedPopup::new(
            &ui_style,
            palette.card,
            POPOVER_RADIUS,
            POPUP_MENU_BLUR_RADIUS,
        )
    });
    popup.spec.underlay = palette.card;
    let (scale_x, scale_y) = popup_canvas_scale(canvas);
    popup.key = frosted_popup_cache_key(rect, surface, scale_x, scale_y, fingerprint);
    popup.paint(canvas, rect, opacity, content);
    *frost = Some(popup);
}

fn draw_popovers(
    canvas: &Canvas,
    editor: &EditorWindow,
    layout: &EditorLayout,
    popovers: &PopoverLayout,
    palette: &Palette,
    font_family: &str,
    frost: &mut Option<FrostedPopup>,
) {
    let surface = layout.surface;
    let fingerprint = colour_popover_cache_fingerprint(editor, layout.width, layout.height);
    if let Some(colour) = popovers.colour
        && let Some((opacity, chips, interactive)) = colour_popover_visual(editor)
    {
        paint_frosted_popover(
            canvas,
            frost,
            colour.rect,
            surface,
            palette,
            opacity,
            fingerprint,
            |group| {
                draw_colour_popover_contents(
                    group,
                    editor,
                    palette,
                    font_family,
                    colour,
                    &chips,
                    interactive,
                );
            },
        );
    }
    if let Some(width_box) = popovers.width {
        paint_frosted_popover(
            canvas,
            frost,
            width_box.rect,
            surface,
            palette,
            1.0,
            fingerprint,
            |group| {
                let inner_x = width_box.rect.x + POPOVER_BORDER + POPOVER_PAD;
                let inner_y = width_box.rect.y + POPOVER_BORDER + POPOVER_PAD;
                let scale_width = POPOVER_WIDTH - 30.0;
                let centre_y = inner_y + 8.0;
                group.fill_rounded_rect(
                    Rect::new(inner_x, centre_y - 2.0, scale_width, 4.0),
                    CornerRadii::uniform(2.0),
                    Paint::from_rgb8(255, 255, 255, 0.14),
                );
                let slider_x = slider_x_for_width(inner_x, scale_width, editor.width_live);
                let highlight_width = (slider_x - inner_x).max(0.0);
                if highlight_width > 0.0 {
                    group.fill_rounded_rect(
                        Rect::new(inner_x, centre_y - 2.0, highlight_width, 4.0),
                        CornerRadii::uniform(2.0),
                        palette.accent,
                    );
                }
                group.fill_circle(slider_x, centre_y, 5.0, palette.ink);
                let label = Rect::new(inner_x + scale_width + POPOVER_PAD, inner_y, 24.0, 16.0);
                let mut style = TextStyle::new(shared_header::STATUS_FONT_SIZE, palette.ink_muted);
                style.family = font_family.to_string();
                let _ = draw_text(
                    group,
                    label,
                    &editor.width_live.to_string(),
                    &style,
                    TextAlign::Right,
                );
            },
        );
    }
    if let Some(text_box) = popovers.text {
        paint_frosted_popover(
            canvas,
            frost,
            text_box.rect,
            surface,
            palette,
            1.0,
            fingerprint,
            |group| {
                let inner = Rect::new(
                    text_box.rect.x + POPOVER_BORDER + POPOVER_PAD,
                    text_box.rect.y + POPOVER_BORDER + POPOVER_PAD,
                    180.0,
                    24.0,
                );
                draw_text_popover(group, editor, inner, palette, font_family);
            },
        );
    }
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

    fn surfaces_differ(left: &ImageSurface, right: &ImageSurface) -> bool {
        if left.width() != right.width() || left.height() != right.height() {
            return true;
        }
        let len = (left.stride() as usize) * (left.height() as usize);
        let mut differs = false;
        let _ = left.with_data(|left_data| {
            let _ = right.with_data(|right_data| {
                differs = left_data[..len] != right_data[..len];
            });
        });
        differs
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
        // Header buttons use the shared Files look: no accent fill on Save.
        assert_eq!(pixel(&surface, 596, 8), pixel(&surface, 400, 8));
        // The shared header hairline sits at HEADER_HEIGHT - 1 and separates
        // the header from the body.
        assert!(pixel(&surface, 300, 44).3 > pixel(&surface, 300, 45).3);
        // The active freehand tool paints a blue glyph and glow with no
        // rectangular highlight fill over the card.
        assert_eq!(pixel(&surface, 10, 10), pixel(&surface, 300, 46));
        let mut blue_pixels = 0;
        for y in 6..40 {
            for x in 6..38 {
                let (r, g, b, a) = pixel(&surface, x, y);
                if a > 0 && b > r.saturating_add(20) && b > g {
                    blue_pixels += 1;
                }
            }
        }
        assert!(
            blue_pixels > 20,
            "selected tool should paint a blue glyph and glow: {blue_pixels}"
        );
        let scaled = editor.render(630.0, 450.0, 2.0, &config).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (1260, 900));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tool_controls_never_paint_rectangular_fill_in_any_state() {
        use crate::tools::ToolMode;

        let dir = scratch("tool-no-fill");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let layout = editor.layout(630.0, 450.0);
        let arrow = layout
            .header
            .leading
            .iter()
            .find(|placement| placement.id == ids::ARROW)
            .unwrap()
            .rect;
        let freehand = layout
            .header
            .leading
            .iter()
            .find(|placement| placement.id == ids::FREEHAND)
            .unwrap()
            .rect;
        let base_hits = editor.hit_map(630.0, 450.0);
        let corner = |surface: &ImageSurface, rect: Rect| {
            pixel(surface, (rect.x + 3.0) as i32, (rect.y + 3.0) as i32)
        };
        let region_alpha = |surface: &ImageSurface, rect: Rect| -> u64 {
            let mut total = 0u64;
            for y in rect.y as i32..rect.bottom() as i32 {
                for x in rect.x as i32..rect.right() as i32 {
                    total += u64::from(pixel(surface, x, y).3);
                }
            }
            total
        };
        let blue_pixels = |surface: &ImageSurface, rect: Rect| -> usize {
            let mut count = 0;
            for y in rect.y as i32..rect.bottom() as i32 {
                for x in rect.x as i32..rect.right() as i32 {
                    let (r, g, b, a) = pixel(surface, x, y);
                    if a > 0 && b > r.saturating_add(20) && b > g {
                        count += 1;
                    }
                }
            }
            count
        };
        let render = |editor: &mut EditorWindow| editor.render(630.0, 450.0, 1.0, &config).unwrap();
        editor.mode = ToolMode::Freehand;
        editor.hovered = None;
        editor.pressed = None;
        let rest = render(&mut editor);
        let rest_alpha = region_alpha(&rest, arrow);
        let card = pixel(&rest, 300, 200);
        let states = [
            (ToolMode::Freehand, None, None, "rest"),
            (ToolMode::Freehand, Some(ids::ARROW), None, "hover"),
            (
                ToolMode::Freehand,
                Some(ids::ARROW),
                Some(ids::ARROW),
                "pressed while unselected",
            ),
            (
                ToolMode::Arrow,
                Some(ids::ARROW),
                Some(ids::ARROW),
                "pressed while selected",
            ),
            (ToolMode::Arrow, None, None, "selected"),
        ];
        for (mode, hovered, pressed, label) in states {
            editor.mode = mode;
            editor.hovered = hovered;
            editor.pressed = pressed;
            let surface = render(&mut editor);
            assert_eq!(
                corner(&surface, arrow),
                card,
                "no rectangular fill on tool in state: {label}"
            );
            assert_eq!(corner(&surface, freehand), card);
            assert_eq!(editor.hit_map(630.0, 450.0), base_hits);
            if mode == ToolMode::Arrow {
                assert!(
                    blue_pixels(&surface, arrow) > 20,
                    "selected tool keeps blue glyph/glow in state: {label}"
                );
            } else {
                assert_eq!(
                    blue_pixels(&surface, arrow),
                    0,
                    "unselected tool does not paint selection blue in state: {label}"
                );
            }
            if matches!(label, "hover" | "pressed while unselected") {
                assert!(
                    region_alpha(&surface, arrow) > rest_alpha,
                    "hover/press keeps the white glyph glow in state: {label}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn all_header_controls_paint_no_rectangular_fill_and_use_glow_only() {
        use crate::tools::ToolMode;

        let dir = scratch("header-flat-all");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let fixture = write_fixture(&dir);
        editor.load(Some(&fixture));
        editor.push_stroke(Stroke::Rect {
            colour: "#ff0000".into(),
            width: 2.0,
            from: [0.0, 0.0],
            to: [5.0, 5.0],
            ellipse: false,
        });
        let layout = editor.layout(630.0, 450.0);
        let controls: Vec<ControlPlacement> = layout
            .header
            .leading
            .iter()
            .chain(layout.header.trailing.iter())
            .cloned()
            .collect();
        let render = |editor: &mut EditorWindow| editor.render(630.0, 450.0, 1.0, &config).unwrap();
        editor.mode = ToolMode::Cursor;
        editor.hovered = None;
        editor.pressed = None;
        let rest = render(&mut editor);
        let card = pixel(&rest, 300, 20);
        let corner = |surface: &ImageSurface, rect: Rect| {
            pixel(surface, (rect.x + 3.0) as i32, (rect.y + 3.0) as i32)
        };
        let corner_is_card = |surface: &ImageSurface, placement: &ControlPlacement| {
            let sample = corner(surface, placement.rect);
            sample.0.abs_diff(card.0) <= 12
                && sample.1.abs_diff(card.1) <= 12
                && sample.2.abs_diff(card.2) <= 12
                && sample.3.abs_diff(card.3) <= 12
        };
        let blue_pixels = |surface: &ImageSurface, rect: Rect| -> usize {
            let mut count = 0;
            for y in rect.y as i32..rect.bottom() as i32 {
                for x in rect.x as i32..rect.right() as i32 {
                    let (r, g, b, a) = pixel(surface, x, y);
                    if a > 0 && b > r.saturating_add(20) && b > g {
                        count += 1;
                    }
                }
            }
            count
        };

        for placement in &controls {
            let enabled = match placement.kind {
                ControlKind::Undo => editor.can_undo(),
                ControlKind::Redo => editor.can_redo(),
                _ => true,
            };
            editor.hovered = Some(placement.id);
            editor.pressed = None;
            let hovered = render(&mut editor);
            assert!(
                corner_is_card(&hovered, placement),
                "hover paints no rectangular fill on {:?}",
                placement.id
            );
            if enabled {
                assert!(
                    surfaces_differ(&rest, &hovered),
                    "hover paints glyph glow on {:?}",
                    placement.id
                );
            }
            editor.hovered = None;
            editor.pressed = Some(placement.id);
            let pressed = render(&mut editor);
            assert!(
                corner_is_card(&pressed, placement),
                "press paints no rectangular fill on {:?}",
                placement.id
            );
            if enabled {
                assert!(
                    surfaces_differ(&rest, &pressed),
                    "press paints glyph glow on {:?}",
                    placement.id
                );
            }
            editor.hovered = None;
            editor.pressed = None;
        }

        for placement in &controls {
            match placement.kind {
                ControlKind::Tool(mode) => {
                    editor.mode = mode;
                    let active = render(&mut editor);
                    assert!(
                        corner_is_card(&active, placement),
                        "selected tool paints no rectangular fill on {:?}",
                        placement.id
                    );
                    assert!(
                        blue_pixels(&active, placement.rect) > 20,
                        "selected tool paints blue glyph glow on {:?}",
                        placement.id
                    );
                }
                ControlKind::Width => {
                    editor.width_popover_open = true;
                    let active = render(&mut editor);
                    assert!(corner_is_card(&active, placement));
                    assert!(blue_pixels(&active, placement.rect) > 20);
                    editor.width_popover_open = false;
                }
                ControlKind::ColourWell => {
                    editor.pressed = Some(placement.id);
                    let active = render(&mut editor);
                    assert!(corner_is_card(&active, placement));
                    assert!(blue_pixels(&active, placement.rect) > 20);
                    editor.pressed = None;
                }
                _ => {}
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colour_blob_and_picker_swatches_are_compact_circles() {
        let dir = scratch("compact-colour");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let surface = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        let layout = editor.layout(630.0, 450.0);
        let well = layout
            .header
            .leading
            .iter()
            .find(|placement| placement.id == ids::COLOUR_WELL)
            .unwrap()
            .rect;
        let content = Rect::new(
            well.x + CONTROL_PAD_X,
            well.y + CONTROL_PAD_Y,
            CONTROL_CONTENT_WIDTH,
            CONTROL_CONTENT_HEIGHT,
        );
        let swatch = Rect::new(
            content.x + ((content.width - WELL_SWATCH) / 2.0).floor(),
            content.y + ((content.height - WELL_SWATCH) / 2.0).floor(),
            WELL_SWATCH,
            WELL_SWATCH,
        );
        let [r, g, b] = crate::tools::hex_to_rgb(&editor.colour);
        let expected = (
            (r * 255.0).round() as u8,
            (g * 255.0).round() as u8,
            (b * 255.0).round() as u8,
            255,
        );
        assert_eq!(
            pixel(
                &surface,
                (swatch.x + swatch.width / 2.0) as i32,
                (swatch.y + swatch.height / 2.0) as i32
            ),
            expected
        );
        assert!(
            pixel(&surface, swatch.x as i32, swatch.y as i32).3 < 220,
            "compact swatch keeps circular corners"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn canvas_and_chrome_caches_reuse_until_their_inputs_change() {
        let dir = scratch("render-caches");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let fixture = write_fixture(&dir);
        editor.load(Some(&fixture));
        editor.push_stroke(Stroke::Rect {
            colour: "#ff0000".into(),
            width: 2.0,
            from: [2.0, 2.0],
            to: [20.0, 20.0],
            ellipse: false,
        });
        let first = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!(editor.canvas_overlay_builds, 1);
        assert_eq!(editor.header_cache_builds, 1);
        assert_eq!(editor.status_cache_builds, 1);
        let second = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!(first, second, "cached recording replays identical pixels");
        assert_eq!(editor.canvas_overlay_builds, 1);
        assert_eq!(editor.header_cache_builds, 1);
        assert_eq!(editor.status_cache_builds, 1);

        editor.pointer_move(10.0, 10.0, 630.0, 450.0);
        let _ = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!(editor.canvas_overlay_builds, 1, "hover keeps the overlay");
        assert!(
            editor.header_cache_builds > 1,
            "header hover repaints header"
        );
        let header_builds = editor.header_cache_builds;

        editor.push_stroke(Stroke::Arrow {
            colour: "#00ff00".into(),
            width: 2.0,
            from: [4.0, 4.0],
            to: [40.0, 20.0],
        });
        let _ = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!(
            editor.canvas_overlay_builds, 2,
            "new stroke rebuilds overlay"
        );
        assert_eq!(editor.header_cache_builds, header_builds);

        let status_builds = editor.status_cache_builds;
        editor.set_flash("saved");
        let _ = editor.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!(editor.canvas_overlay_builds, 2);
        assert_eq!(editor.header_cache_builds, header_builds);
        assert_eq!(
            editor.status_cache_builds,
            status_builds + 1,
            "flash rebuilds status only"
        );

        let resized = editor.render_png(720.0, 450.0, 1.0, &config).unwrap();
        let _ = resized;
        assert_eq!(
            editor.canvas_overlay_builds, 3,
            "new viewport rebuilds overlay"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn header_tooltips_render_inside_the_window_without_changing_hits() {
        let dir = scratch("tooltip-render");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        let layout = editor.layout(630.0, 450.0);
        let base_hits = editor.hit_map(630.0, 450.0);
        let plain = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        editor.tooltip = Some(crate::layout::ids::FREEHAND);
        assert_eq!(editor.hit_map(630.0, 450.0), base_hits);
        let bounds = header_tooltip_bounds(&editor, &layout).unwrap();
        let anchor = layout.header.leading[0].rect;
        assert!(bounds.x >= 0.0 && bounds.y >= 0.0);
        assert!(bounds.right() <= layout.surface.right() + 0.001);
        assert!(bounds.bottom() <= layout.surface.bottom() + 0.001);
        assert!(bounds.y >= anchor.bottom());
        let tooltip = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(
            pixel(&plain, (bounds.x + 3.0) as i32, (bounds.y + 3.0) as i32),
            pixel(&tooltip, (bounds.x + 3.0) as i32, (bounds.y + 3.0) as i32)
        );
        for placement in layout
            .header
            .leading
            .iter()
            .chain(layout.header.trailing.iter())
        {
            editor.tooltip = Some(placement.id);
            let rect = header_tooltip_bounds(&editor, &layout).unwrap();
            assert!(rect.x >= 0.0 && rect.y >= 0.0);
            assert!(rect.right() <= layout.surface.right() + 0.001);
            assert!(rect.bottom() <= layout.surface.bottom() + 0.001);
        }
        assert_eq!(editor.hit_map(630.0, 450.0), base_hits);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn status_bar_shows_filename_then_zoom_and_glows_the_name_on_hover() {
        let dir = scratch("status-shared");
        let paths = env_paths(&dir);
        let config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let path = write_fixture(&dir);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.load(Some(&path));
        let bar = editor.status_bar_layout(630.0, 450.0);
        let name = bar.name;
        assert_eq!(bar.label, "fixture.png");
        assert_eq!(name.x, 10.0);
        assert_eq!(name.y, 428.0);
        assert_eq!(name.height, 16.0);
        assert_eq!(bar.separators.len(), 1);
        assert_eq!(bar.details.len(), 1);
        assert_eq!(bar.details[0].text, "100%");
        assert_eq!(bar.separators[0].x, name.right());
        assert_eq!(bar.details[0].rect.x, bar.separators[0].right());
        let mut plain = EditorWindow::new(2, &config, &mut state);
        plain.load(Some(&path));
        let before = plain.render_png(630.0, 450.0, 1.0, &config).unwrap();
        plain.hovered = Some(crate::layout::ids::STATUS_NAME);
        let hovered = plain.render_png(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(before, hovered, "hovering the status name paints its glow");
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
            let size = tinshell_ui::loading::call_site_size(body);
            assert!((24.0..=44.0).contains(&size));
            let dots = tinshell_ui::loading::layout(&font_family, size, body, frame);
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
        editor.push_stroke(Stroke::Rect {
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
    fn colour_popover_fades_in_and_out_with_a_frosted_backdrop() {
        let dir = scratch("popover-fade");
        let paths = env_paths(&dir);
        let mut config = crate::config::open(&paths);
        let mut state = crate::state::AnnotateState::for_paths(&paths);
        let mut editor = EditorWindow::new(1, &config, &mut state);
        editor.clock_ms = 1_000;
        editor.click_control(ids::COLOUR_WELL, &mut config, &mut state);
        assert!(editor.colour_popover_open);
        let colour_box = editor
            .popover_layout(630.0, 450.0)
            .colour
            .expect("colour popover box");
        let rect = colour_box.rect;
        let sample = |surface: &ImageSurface| {
            pixel(
                surface,
                (rect.x + rect.width / 2.0) as i32,
                (rect.y + rect.height / 2.0) as i32,
            )
        };
        let base = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        let base_px = sample(&base);
        editor.advance_popups(1_000 + tinshell_ui::POPUP_FADE_MS / 2);
        let mid = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        let mid_px = sample(&mid);
        editor.advance_popups(1_000 + tinshell_ui::POPUP_FADE_MS + 10);
        let full = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        let full_px = sample(&full);
        assert_eq!(base_px, sample(&base), "opening starts fully transparent");
        assert_ne!(mid_px, base_px, "mid fade paints the popover");
        assert_ne!(full_px, mid_px, "full fade settles at final opacity");
        let notch_x = colour_box.arrow_x as i32;
        let notch_y = (rect.y - 2.0) as i32;
        assert_eq!(
            pixel(&full, notch_x, notch_y),
            pixel(&base, notch_x, notch_y),
            "colour popover has no protruding arrow notch"
        );
        assert!(
            editor
                .colour_popover_frost
                .as_ref()
                .is_some_and(|popup| popup.cache.is_some()),
            "colour popover uses the shared frosted popup blur cache"
        );

        editor.click_control(ids::COLOUR_WELL, &mut config, &mut state);
        assert!(!editor.colour_popover_open);
        assert!(editor.closing_colour_popover.is_some());
        let closing = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        assert_ne!(sample(&closing), base_px, "closing keeps a fading copy");
        let deadline = editor.popup_deadline_ms(editor.clock_ms).unwrap();
        editor.advance_popups(deadline);
        assert!(editor.closing_colour_popover.is_none());
        let closed = editor.render(630.0, 450.0, 1.0, &config).unwrap();
        assert_eq!(sample(&closed), base_px);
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
        assert_eq!(with_chips.rect.height, 72.0);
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
        editor.push_stroke(Stroke::Arrow {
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
