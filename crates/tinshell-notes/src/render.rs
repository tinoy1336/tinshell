//! Deterministic layout and Cairo/Pango rendering for note windows.

use cairo::ImageSurface;
use tinshell_draw::{Canvas, CornerRadii, Frost, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::{HeadlessSurface, RenderTarget, UiError};

use crate::editor::NoteEditor;
use crate::style::NotesStyle;

/// Scrollbar track width in logical pixels.
pub const SCROLLBAR_WIDTH: f64 = 2.0;
/// Scrollbar corner radius in logical pixels.
pub const SCROLLBAR_RADIUS: f64 = 1.0;
/// Caret width in logical pixels.
pub const CARET_WIDTH: f64 = 1.0;

/// Text and interaction inputs for one rendered note frame.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteRenderInput {
    pub text: String,
    pub cursor: usize,
    pub selection: Option<(usize, usize)>,
    pub focused: bool,
    pub restoring: bool,
    pub pad_opacity: f64,
    pub scroll_offset: f64,
    pub now_ms: u64,
}

impl NoteRenderInput {
    pub fn from_editor(editor: &NoteEditor, now_ms: u64) -> Self {
        Self {
            text: editor.text().to_string(),
            cursor: editor.buffer().cursor(),
            selection: editor.buffer().selection(),
            focused: editor.is_focused(),
            restoring: editor.is_restoring(),
            pad_opacity: editor.pad_opacity(now_ms),
            scroll_offset: editor.scroll_offset(),
            now_ms,
        }
    }
}

/// Computed note window geometry in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteRenderGeometry {
    pub card: Rect,
    pub pad: Rect,
    pub viewport: Rect,
    pub scrollbar_track: Rect,
    pub content_height: f64,
    pub max_scroll: f64,
    pub scroll: f64,
    pub caret: Option<Rect>,
    pub selection: Vec<Rect>,
    pub line_count: usize,
    pub line_height: f64,
    pub frost: Option<Frost>,
    pub pad_opacity: f64,
}

struct TextMetrics {
    content_height: f64,
    line_height: f64,
    line_count: usize,
    caret: Option<Rect>,
    selection: Vec<Rect>,
}

fn text_style(style: &NotesStyle, wrap_width: f64) -> TextStyle {
    let mut text_style = TextStyle::new(style.font_size, style.text);
    text_style.family = style.font_family.clone();
    text_style.weight = TextStyleWeight::Normal;
    text_style.wrap_width = Some(wrap_width.max(1.0));
    text_style
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(index, _)| index)
        .unwrap_or(text.len())
}

fn measure_canvas<R>(draw: impl FnOnce(&Canvas) -> R) -> R {
    let (surface, cr) = Canvas::new_surface(1, 1).expect("measurement surface");
    let canvas = Canvas::new(&cr);
    let out = draw(&canvas);
    drop(cr);
    drop(surface);
    out
}

fn line_height_for(canvas: &Canvas, style: &NotesStyle) -> f64 {
    let layout = canvas.pango_layout_logical("M", &text_style(style, 0.0));
    canvas
        .layout_metrics(&layout)
        .logical_height
        .max(style.font_size)
}

fn selection_rects(
    layout: &tinshell_ui::pango::Layout,
    text: &str,
    selection: Option<(usize, usize)>,
) -> Vec<Rect> {
    let Some((start_char, end_char)) = selection else {
        return Vec::new();
    };
    if start_char >= end_char {
        return Vec::new();
    }
    let start_byte = char_to_byte(text, start_char) as i32;
    let end_byte = char_to_byte(text, end_char) as i32;
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let lines = layout.lines();
    let mut rects = Vec::new();
    for line in &lines {
        let line_start = line.start_index();
        let line_length = line.length();
        let line_end = line_start + line_length;
        if line_end <= start_byte || line_start >= end_byte {
            continue;
        }
        let seg_start = start_byte.max(line_start);
        let seg_end = end_byte.min(line_end);
        if seg_end <= seg_start {
            continue;
        }
        let start_pos = layout.index_to_pos(seg_start);
        let last_pos = layout.index_to_pos(seg_end - 1);
        let x_start = f64::from(start_pos.x()) / scale;
        let x_end = f64::from(last_pos.x() + last_pos.width()) / scale;
        let y = f64::from(start_pos.y()) / scale;
        let height = f64::from(start_pos.height()) / scale;
        let width = (x_end - x_start).max(0.0);
        if width > 0.0 && height > 0.0 {
            rects.push(Rect::new(x_start, y, width, height));
        }
    }
    rects
}

fn caret_rect(
    layout: &tinshell_ui::pango::Layout,
    text: &str,
    cursor_char: usize,
    line_height: f64,
) -> Rect {
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let byte = char_to_byte(text, cursor_char) as i32;
    let pos = layout.index_to_pos(byte);
    let x = f64::from(pos.x()) / scale;
    let y = f64::from(pos.y()) / scale;
    let height = f64::from(pos.height()) / scale;
    Rect::new(
        x,
        y,
        CARET_WIDTH,
        if height > 0.0 { height } else { line_height },
    )
}

fn metrics_with_canvas(
    canvas: &Canvas,
    style: &NotesStyle,
    input: &NoteRenderInput,
    wrap_width: f64,
) -> TextMetrics {
    let line_height = line_height_for(canvas, style);
    let text_style = text_style(style, wrap_width);
    let layout = canvas.pango_layout(&input.text, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let content_height = if input.text.is_empty() {
        line_height
    } else {
        metrics.logical_height.max(line_height)
    };
    let selection = selection_rects(&layout, &input.text, input.selection);
    let caret = input
        .focused
        .then(|| caret_rect(&layout, &input.text, input.cursor, line_height));
    TextMetrics {
        content_height,
        line_height,
        line_count: layout.lines().len().max(1),
        caret,
        selection,
    }
}

fn viewport_rects(width: f64, height: f64, padding: f64) -> (Rect, Rect) {
    let pad = padding.max(0.0);
    let content_width = (width - 2.0 * pad).max(0.0);
    let content_height = (height - 2.0 * pad).max(0.0);
    let pad_rect = Rect::new(pad, pad, content_width, content_height);
    let viewport = Rect::new(pad, pad, content_width, content_height);
    (pad_rect, viewport)
}

/// Compute geometry and text metrics without drawing.
pub fn note_geometry(
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let (pad_rect, viewport) = viewport_rects(width, height, style.padding);
    let metrics =
        measure_canvas(|canvas| metrics_with_canvas(canvas, style, input, viewport.width));
    let max_scroll = (metrics.content_height - viewport.height).max(0.0);
    let scroll = input.scroll_offset.clamp(0.0, max_scroll);
    let card = Rect::new(0.0, 0.0, width, height);
    let scrollbar_track = Rect::new(
        (viewport.right() - SCROLLBAR_WIDTH).max(viewport.x),
        viewport.y,
        SCROLLBAR_WIDTH,
        viewport.height,
    );
    let transform = |rect: Rect| {
        Rect::new(
            viewport.x + rect.x,
            viewport.y - scroll + rect.y,
            rect.width,
            rect.height,
        )
    };
    let caret = (!input.restoring && input.focused).then(|| {
        transform(
            metrics
                .caret
                .unwrap_or(Rect::new(0.0, 0.0, CARET_WIDTH, metrics.line_height)),
        )
    });
    let selection = if input.restoring {
        Vec::new()
    } else {
        metrics.selection.into_iter().map(transform).collect()
    };
    let frost = (!input.restoring).then_some(Frost {
        colour: style.card,
        radius: style.blur,
        ignore_alpha: 0.2,
    });
    let pad_opacity = if input.restoring {
        0.0
    } else {
        input.pad_opacity.clamp(0.0, 1.0)
    };
    NoteRenderGeometry {
        card,
        pad: pad_rect,
        viewport,
        scrollbar_track,
        content_height: metrics.content_height,
        max_scroll,
        scroll,
        caret,
        selection,
        line_count: metrics.line_count,
        line_height: metrics.line_height,
        frost,
        pad_opacity,
    }
}

fn draw_selection(canvas: &Canvas, rect: Rect, colour: Paint) {
    canvas.fill_rect(rect, colour);
}

fn draw_caret(canvas: &Canvas, rect: Rect, style: &NotesStyle) {
    canvas.fill_rect(rect, style.caret);
}

fn draw_scrollbar(canvas: &Canvas, geometry: &NoteRenderGeometry, style: &NotesStyle) {
    if geometry.content_height <= geometry.viewport.height
        || geometry.viewport.height <= 0.0
        || geometry.scrollbar_track.width <= 0.0
    {
        return;
    }
    let ratio = (geometry.viewport.height / geometry.content_height).clamp(0.0, 1.0);
    let height = (geometry.scrollbar_track.height * ratio)
        .max(12.0)
        .min(geometry.scrollbar_track.height);
    let travel = (geometry.scrollbar_track.height - height).max(0.0);
    let y = if geometry.max_scroll > 0.0 {
        geometry.scrollbar_track.y
            + travel * (geometry.scroll / geometry.max_scroll).clamp(0.0, 1.0)
    } else {
        geometry.scrollbar_track.y
    };
    let thumb = Rect::new(
        geometry.scrollbar_track.x,
        y,
        geometry.scrollbar_track.width,
        height,
    );
    canvas.fill_rounded_rect(
        thumb,
        CornerRadii::uniform(SCROLLBAR_RADIUS),
        style.scrollbar_thumb,
    );
}

/// Paint one note frame into `canvas` and return its geometry.
pub fn render_note(
    canvas: &Canvas,
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let geometry = note_geometry(style, input, width, height);
    if !input.restoring {
        canvas.fill_rounded_rect(
            geometry.card,
            CornerRadii::uniform(style.panel_radius),
            style.card,
        );
    }
    if geometry.pad_opacity <= 0.0
        || geometry.viewport.width <= 0.0
        || geometry.viewport.height <= 0.0
    {
        return geometry;
    }
    let viewport = geometry.viewport;
    let scroll = geometry.scroll;
    canvas.paint_group(geometry.pad_opacity, |group| {
        let context = group.context();
        let _ = context.save();
        context.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
        context.clip();
        for rect in &geometry.selection {
            draw_selection(group, *rect, style.selection);
        }
        let text_style = text_style(style, viewport.width);
        let layout = group.pango_layout(&input.text, &text_style);
        group.draw_layout(viewport.x, viewport.y - scroll, &layout);
        if let Some(caret) = geometry.caret {
            draw_caret(group, caret, style);
        }
        let _ = context.restore();
        draw_scrollbar(group, &geometry, style);
    });
    geometry
}

/// Render one note frame into a Cairo surface.
pub fn render_note_surface(
    style: &NotesStyle,
    input: &NoteRenderInput,
    target: RenderTarget,
) -> Result<ImageSurface, UiError> {
    HeadlessSurface::render(target, |canvas| {
        render_note(canvas, style, input, target.width, target.height);
    })
}

/// Render the current state of a note editor into a Cairo surface.
pub fn render_editor_surface(
    editor: &NoteEditor,
    style: &NotesStyle,
    target: RenderTarget,
    now_ms: u64,
) -> Result<ImageSurface, UiError> {
    let input = NoteRenderInput::from_editor(editor, now_ms);
    render_note_surface(style, &input, target)
}

/// Render one note frame and encode it as deterministic PNG bytes.
pub fn render_note_png(
    style: &NotesStyle,
    input: &NoteRenderInput,
    target: RenderTarget,
) -> Result<Vec<u8>, UiError> {
    HeadlessSurface::render_png(target, |canvas| {
        render_note(canvas, style, input, target.width, target.height);
    })
}

/// Render the current state of a note editor.
pub fn render_editor_png(
    editor: &NoteEditor,
    style: &NotesStyle,
    target: RenderTarget,
    now_ms: u64,
) -> Result<Vec<u8>, UiError> {
    let input = NoteRenderInput::from_editor(editor, now_ms);
    render_note_png(style, &input, target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> NotesStyle {
        NotesStyle::default()
    }

    fn input(text: &str) -> NoteRenderInput {
        NoteRenderInput {
            text: text.to_string(),
            cursor: 0,
            selection: None,
            focused: true,
            restoring: false,
            pad_opacity: 1.0,
            scroll_offset: 0.0,
            now_ms: 0,
        }
    }

    #[test]
    fn default_geometry_uses_padding_panel_radius_and_blur_tokens() {
        let style = style();
        let geometry = note_geometry(&style, &input("hello"), 250.0, 250.0);
        assert_eq!(geometry.card, Rect::new(0.0, 0.0, 250.0, 250.0));
        assert_eq!(geometry.pad, Rect::new(8.0, 8.0, 234.0, 234.0));
        assert_eq!(geometry.viewport, Rect::new(8.0, 8.0, 234.0, 234.0));
        assert_eq!(geometry.scrollbar_track.x, 240.0);
        assert_eq!(geometry.scrollbar_track.width, 2.0);
        assert_eq!(geometry.scrollbar_track.y, 8.0);
        assert_eq!(geometry.scrollbar_track.height, 234.0);
        let frost = geometry.frost.unwrap();
        assert_eq!(frost.radius, 20.0);
        assert_eq!(frost.colour, style.card);
        assert!(geometry.line_count >= 1);
        assert!(geometry.line_height > 0.0);
        assert_eq!(geometry.caret.unwrap().x, 8.0);
        assert_eq!(geometry.pad_opacity, 1.0);
    }

    #[test]
    fn wrapped_text_grows_content_height_and_scroll_geometry_clamps() {
        let style = style();
        let mut short = input("short");
        let plain = note_geometry(&style, &short, 250.0, 250.0);
        short.text = "line\n".repeat(30);
        let tall = note_geometry(&style, &short, 250.0, 250.0);
        assert!(tall.content_height > plain.content_height);
        assert!(tall.content_height > tall.viewport.height);
        assert!(tall.max_scroll > 0.0);
        short.scroll_offset = 40.0;
        let scrolled = note_geometry(&style, &short, 250.0, 250.0);
        assert_eq!(scrolled.scroll, 40.0);
        assert!(scrolled.caret.unwrap().y < tall.caret.unwrap().y);
        short.scroll_offset = 100_000.0;
        let clamped = note_geometry(&style, &short, 250.0, 250.0);
        assert_eq!(clamped.scroll, tall.max_scroll);
        let long_word = "a".repeat(300);
        let mut narrow = input(&long_word);
        narrow.text = long_word.repeat(3);
        let wrapped = note_geometry(&style, &narrow, 250.0, 250.0);
        assert!(wrapped.line_count > 1);
    }

    #[test]
    fn selection_and_caret_rects_follow_text_positions() {
        let style = style();
        let mut frame = input("alpha beta\nsecond line");
        frame.selection = Some((0, 5));
        frame.cursor = 6;
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(geometry.selection.len(), 1);
        let selection = geometry.selection[0];
        assert!(selection.x >= 8.0);
        assert!(selection.width > 0.0);
        assert!(selection.height > 0.0);
        let caret = geometry.caret.unwrap();
        assert!(caret.x > selection.x);
        assert_eq!(caret.width, CARET_WIDTH);
        frame.selection = Some((2, 16));
        let multiline = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(multiline.selection.len(), 2);
        frame.focused = false;
        let unfocused = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(unfocused.caret.is_none());
    }

    #[test]
    fn restoring_gate_hides_background_text_and_caret() {
        let style = style();
        let mut frame = input("hello");
        frame.restoring = true;
        frame.pad_opacity = 0.0;
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(geometry.frost.is_none());
        assert_eq!(geometry.pad_opacity, 0.0);
        assert!(geometry.caret.is_none());
        assert!(geometry.selection.is_empty());
    }

    #[test]
    fn render_png_is_deterministic_and_restoring_draws_nothing() {
        let style = style();
        let target = RenderTarget::new(250.0, 250.0, 2.0);
        let frame = input("hello");
        let first = render_note_png(&style, &frame, target).unwrap();
        let second = render_note_png(&style, &frame, target).unwrap();
        assert_eq!(first, second);
        assert!(first.starts_with(&[0x89, b'P', b'N', b'G']));

        let surface = HeadlessSurface::render(target, |canvas| {
            render_note(canvas, &style, &frame, 250.0, 250.0);
        })
        .unwrap();
        // Centre of the card carries the translucent card fill.
        let stride = surface.stride();
        let mut centre = (0, 0, 0, 0);
        let mut corner_alpha = 255;
        surface
            .with_data(|data| {
                let offset = (250 * stride + 250 * 4) as usize;
                centre = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
                corner_alpha = data[3];
            })
            .unwrap();
        assert!(centre.3 > 0);
        assert!((i32::from(centre.3) - 128).abs() <= 2);
        // Rounded corner remains transparent.
        assert_eq!(corner_alpha, 0);
        // Text ink differs from the plain card inside the viewport.
        let mut has_text = false;
        surface
            .with_data(|data| {
                for y in 16..100 {
                    for x in 16..200 {
                        let offset = (y * stride + x * 4) as usize;
                        if data[offset + 3] > 140 {
                            has_text = true;
                        }
                    }
                }
            })
            .unwrap();
        assert!(has_text);

        let mut restoring = frame.clone();
        restoring.restoring = true;
        restoring.pad_opacity = 0.0;
        let restoring_surface = HeadlessSurface::render(target, |canvas| {
            render_note(canvas, &style, &restoring, 250.0, 250.0);
        })
        .unwrap();
        let mut restoring_alpha = 255;
        let restoring_stride = restoring_surface.stride();
        restoring_surface
            .with_data(|data| {
                restoring_alpha = data[(250 * restoring_stride + 250 * 4) as usize + 3];
            })
            .unwrap();
        assert_eq!(restoring_alpha, 0);
    }

    #[test]
    fn empty_note_has_caret_line_height_and_card_tokens_land_in_pixels() {
        let mut style = style();
        style.card = Paint::from_rgb8(255, 0, 0, 0.25);
        let frame = input("");
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(geometry.content_height, geometry.line_height);
        let caret = geometry.caret.unwrap();
        assert_eq!(caret.x, 8.0);
        assert_eq!(caret.y, 8.0);
        assert!(caret.height > 0.0);
        assert_eq!(geometry.line_count, 1);

        let target = RenderTarget::new(250.0, 250.0, 2.0);
        let surface = HeadlessSurface::render(target, |canvas| {
            render_note(canvas, &style, &frame, 250.0, 250.0);
        })
        .unwrap();
        let stride = surface.stride();
        let mut centre = (0, 0, 0, 0);
        surface
            .with_data(|data| {
                let offset = (250 * stride + 250 * 4) as usize;
                centre = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
            })
            .unwrap();
        assert!((i32::from(centre.3) - 64).abs() <= 2);
        assert!((i32::from(centre.0) - 64).abs() <= 2);
        assert!(centre.1 <= 1 && centre.2 <= 1);
    }

    #[test]
    fn scrolled_selection_and_revealed_states_render_distinct_deterministic_pngs() {
        let style = style();
        let target = RenderTarget::new(250.0, 250.0, 2.0);
        let mut top = input(&"line\n".repeat(40));
        let top_bytes = render_note_png(&style, &top, target).unwrap();
        top.scroll_offset = 40.0;
        let scrolled_bytes = render_note_png(&style, &top, target).unwrap();
        assert_ne!(top_bytes, scrolled_bytes);
        assert_eq!(
            scrolled_bytes,
            render_note_png(&style, &top, target).unwrap()
        );
        top.scroll_offset = 0.0;
        top.selection = Some((0, 12));
        let selected_bytes = render_note_png(&style, &top, target).unwrap();
        assert_ne!(top_bytes, selected_bytes);
        let mut gated = top.clone();
        gated.restoring = true;
        gated.pad_opacity = 0.0;
        let gated_bytes = render_note_png(&style, &gated, target).unwrap();
        let mut revealed = gated.clone();
        revealed.restoring = false;
        revealed.pad_opacity = 1.0;
        let revealed_bytes = render_note_png(&style, &revealed, target).unwrap();
        assert_ne!(gated_bytes, revealed_bytes);
    }

    #[test]
    fn typography_tokens_change_line_metrics() {
        let mut base = style();
        let frame = input("typography");
        let normal = note_geometry(&base, &frame, 250.0, 250.0);
        base.font_size = 24.0;
        let large = note_geometry(&base, &frame, 250.0, 250.0);
        assert!(large.line_height > normal.line_height);
        base.font_size = 16.0;
        base.padding = 16.0;
        let padded = note_geometry(&base, &frame, 250.0, 250.0);
        assert_eq!(padded.viewport.x, 16.0);
        assert_eq!(padded.viewport.width, 218.0);
    }
}
