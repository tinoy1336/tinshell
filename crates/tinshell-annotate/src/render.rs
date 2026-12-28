//! Deterministic Cairo/Pango rendering for annotate editor windows.

use cairo::ImageSurface;
use tinshell_config::ConfigStore;
use tinshell_draw::{Canvas, CornerRadii, Paint, Rect, TextStyle, hash_paint};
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
use tinshell_ui::style::CardStyle;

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
        let style = CardStyle::from_store(config);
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
            draw_editor(EditorDrawSpec {
                canvas,
                editor: self,
                layout: &layout,
                popovers: &popovers,
                palette: &palette,
                font_family: &font_family,
                frame_surface: frame_surface.as_ref(),
                frost: &mut frost,
            });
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
                draw_editor(EditorDrawSpec {
                    canvas,
                    editor: self,
                    layout: &layout,
                    popovers: &popovers,
                    palette: &palette,
                    font_family: &font_family,
                    frame_surface: frame_surface.as_ref(),
                    frost: &mut frost,
                });
            });
        self.colour_popover_frost = frost;
        result
    }
}

struct EditorDrawSpec<'a, 'b> {
    canvas: &'a Canvas<'b>,
    editor: &'a EditorWindow,
    layout: &'a EditorLayout,
    popovers: &'a PopoverLayout,
    palette: &'a Palette,
    font_family: &'a str,
    frame_surface: Option<&'a ImageSurface>,
    frost: &'a mut Option<FrostedPopup>,
}

fn draw_editor(spec: EditorDrawSpec<'_, '_>) {
    let EditorDrawSpec {
        canvas,
        editor,
        layout,
        popovers,
        palette,
        font_family,
        frame_surface,
        frost,
    } = spec;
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
        _ => shared_header::draw_header_button_flat(&shared_header::HeaderButtonSpec {
            canvas,
            font_family,
            rect: placement.rect,
            glyph: placement.glyph,
            ink: palette.ink,
            dim: palette.ink_dim,
            selection: palette.selection,
            state,
        }),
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

struct PopoverGround<'a, 'b> {
    canvas: &'a Canvas<'b>,
    frost: &'a mut Option<FrostedPopup>,
    rect: Rect,
    surface: Rect,
    palette: &'a Palette,
    opacity: f64,
    fingerprint: u64,
}

fn paint_frosted_popover(ground: PopoverGround<'_, '_>, content: impl FnOnce(&Canvas)) {
    let PopoverGround {
        canvas,
        frost,
        rect,
        surface,
        palette,
        opacity,
        fingerprint,
    } = ground;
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
            PopoverGround {
                canvas,
                frost,
                rect: colour.rect,
                surface,
                palette,
                opacity,
                fingerprint,
            },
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
            PopoverGround {
                canvas,
                frost,
                rect: width_box.rect,
                surface,
                palette,
                opacity: 1.0,
                fingerprint,
            },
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
            PopoverGround {
                canvas,
                frost,
                rect: text_box.rect,
                surface,
                palette,
                opacity: 1.0,
                fingerprint,
            },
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
#[path = "render_tests.rs"]
mod tests;
