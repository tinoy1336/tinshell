//! Deterministic layout and Cairo/Pango rendering for note windows.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_draw::{Canvas, CornerRadii, Frost, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::image::paint_image;
use tinshell_ui::{HeadlessSurface, RenderTarget, TextEditMenu, TextEditMenuState, UiError};

use crate::editor::NoteEditor;
use crate::images::{self, IMAGE_BLOCK_MARGIN};
use crate::style::NotesStyle;

/// Scrollbar track width in logical pixels.
pub const SCROLLBAR_WIDTH: f64 = 2.0;
/// Scrollbar corner radius in logical pixels.
pub const SCROLLBAR_RADIUS: f64 = 1.0;
/// Caret width in logical pixels.
pub const CARET_WIDTH: f64 = 1.0;
/// Horizontal inset that keeps selection fill off the card edge.
pub const SELECTION_EDGE_INSET: f64 = 4.0;
/// GTK gtk-cursor-blink-time cycle length in milliseconds.
pub const CARET_BLINK_CYCLE_MS: u64 = 1200;
/// Half-cycle delay before the initial fade-out begins.
pub const CARET_BLINK_HALF_MS: u64 = 600;
/// GTK gtk-cursor-blink-timeout stop threshold in milliseconds.
pub const CARET_BLINK_TIMEOUT_MS: u64 = 10_000;
/// Longest logical line handed to Pango; longer lines render a clipped prefix
/// with an ellipsis so corrupted binary text stays cheap to lay out.
const MAX_LAYOUT_LINE_BYTES: usize = 4096;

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
    pub scroll_indicator_visible: bool,
    pub now_ms: u64,
    pub blink_origin_ms: u64,
    pub context_menu: Option<TextEditMenuState>,
    pub note_path: Option<PathBuf>,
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
            scroll_indicator_visible: editor.scroll_indicator_visible(now_ms),
            now_ms,
            blink_origin_ms: editor.blink_origin_ms(),
            context_menu: editor.context_menu().cloned(),
            note_path: Some(PathBuf::from(editor.path())),
        }
    }
}

/// GTK cursor blink alpha for the current time and last interaction origin.
pub fn caret_blink_alpha(now_ms: u64, origin_ms: u64) -> f64 {
    let elapsed = now_ms.saturating_sub(origin_ms);
    if elapsed > CARET_BLINK_TIMEOUT_MS {
        return 1.0;
    }
    if elapsed < CARET_BLINK_HALF_MS {
        return 1.0;
    }
    let phase = ((elapsed - CARET_BLINK_HALF_MS) % CARET_BLINK_CYCLE_MS) as f64
        / CARET_BLINK_CYCLE_MS as f64;
    if phase < 0.25 {
        1.0
    } else if phase < 0.5 {
        1.0 - 4.0 * (phase - 0.25)
    } else if phase < 0.75 {
        0.0
    } else {
        4.0 * (phase - 0.75)
    }
}

/// Next frame deadline for the cursor blink while a caret can blink.
pub fn caret_blink_next_deadline(now_ms: u64, origin_ms: u64) -> Option<u64> {
    let end = origin_ms.saturating_add(CARET_BLINK_TIMEOUT_MS);
    if now_ms >= end {
        return None;
    }
    let fade_start = origin_ms.saturating_add(CARET_BLINK_HALF_MS + 300);
    if now_ms < origin_ms.saturating_add(CARET_BLINK_HALF_MS) {
        return Some(fade_start.min(end));
    }
    let since_half = now_ms - origin_ms - CARET_BLINK_HALF_MS;
    let cycles = since_half / CARET_BLINK_CYCLE_MS;
    let base = origin_ms + CARET_BLINK_HALF_MS + cycles * CARET_BLINK_CYCLE_MS;
    let phase = (now_ms - base) as f64 / CARET_BLINK_CYCLE_MS as f64;
    let next = if phase < 0.25 {
        base + CARET_BLINK_CYCLE_MS / 4
    } else if phase < 0.5 {
        now_ms.saturating_add(16)
    } else if phase < 0.75 {
        base + CARET_BLINK_CYCLE_MS * 3 / 4
    } else {
        now_ms.saturating_add(16)
    };
    Some(next.min(end))
}

/// Computed note window geometry in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteRenderGeometry {
    pub card: Rect,
    pub pad: Rect,
    pub viewport: Rect,
    pub scrollbar_track: Rect,
    pub scrollbar_visible: bool,
    pub content_height: f64,
    pub max_scroll: f64,
    pub scroll: f64,
    pub caret: Option<Rect>,
    pub selection: Vec<Rect>,
    pub line_count: usize,
    pub line_height: f64,
    pub frost: Option<Frost>,
    pub pad_opacity: f64,
    pub caret_opacity: f64,
    pub menu: Option<Rect>,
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

fn byte_to_char(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].chars().count()
}

fn advance_trailing(text: &str, byte: usize, trailing: bool) -> usize {
    let mut index = byte.min(text.len());
    if trailing
        && index < text.len()
        && let Some(ch) = text[index..].chars().next()
    {
        index += ch.len_utf8();
    }
    index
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

struct Paragraph {
    layout: tinshell_ui::pango::Layout,
    start_byte: usize,
    end_byte: usize,
    render_len: usize,
    top: f64,
    height: f64,
}

fn bounded_layout_line(line: &str) -> Cow<'_, str> {
    if line.len() <= MAX_LAYOUT_LINE_BYTES {
        return Cow::Borrowed(line);
    }
    let mut end = MAX_LAYOUT_LINE_BYTES;
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut clipped = String::with_capacity(end + '…'.len_utf8());
    clipped.push_str(&line[..end]);
    clipped.push('…');
    Cow::Owned(clipped)
}

fn paragraph_for_line(
    canvas: &Canvas,
    line: &str,
    style: &NotesStyle,
    wrap_width: f64,
    line_height: f64,
    start_byte: usize,
    top: f64,
) -> Paragraph {
    let bounded = bounded_layout_line(line);
    let layout = canvas.pango_layout_logical(&bounded, &text_style(style, wrap_width));
    let height = canvas
        .layout_metrics(&layout)
        .logical_height
        .max(line_height);
    Paragraph {
        layout,
        start_byte,
        end_byte: start_byte + line.len(),
        render_len: bounded.len(),
        top,
        height,
    }
}

fn build_paragraphs(
    canvas: &Canvas,
    text: &str,
    style: &NotesStyle,
    wrap_width: f64,
    line_height: f64,
) -> (Vec<Paragraph>, f64) {
    let mut paragraphs = Vec::new();
    let mut start = 0usize;
    let mut top = 0.0;
    loop {
        let end = text[start..]
            .find('\n')
            .map(|offset| start + offset)
            .unwrap_or(text.len());
        let paragraph = paragraph_for_line(
            canvas,
            &text[start..end],
            style,
            wrap_width,
            line_height,
            start,
            top,
        );
        top += paragraph.height.round();
        paragraphs.push(paragraph);
        if end == text.len() {
            break;
        }
        start = end + 1;
    }
    let content_height = paragraphs
        .last()
        .map(|para| para.top + para.height)
        .unwrap_or(line_height);
    (paragraphs, content_height)
}

/// Pointer hit result for a note viewport point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteHit {
    Caret(usize),
    Image { start: usize, end: usize },
}

struct ImageBlock {
    start_char: usize,
    end_char: usize,
    top: f64,
    height: f64,
    rect: Rect,
    surface: ImageSurface,
}

enum Block {
    Text(Paragraph),
    Image(ImageBlock),
}

impl Block {
    fn top(&self) -> f64 {
        match self {
            Self::Text(para) => para.top,
            Self::Image(image) => image.top,
        }
    }

    fn height(&self) -> f64 {
        match self {
            Self::Text(para) => para.height,
            Self::Image(image) => image.height,
        }
    }
}

struct BlockLayout {
    blocks: Vec<Block>,
    content_height: f64,
    line_count: usize,
}

fn build_blocks(
    canvas: &Canvas,
    text: &str,
    style: &NotesStyle,
    wrap_width: f64,
    line_height: f64,
    note_path: Option<&Path>,
) -> BlockLayout {
    let mut blocks = Vec::new();
    let mut resolved = images::resolved_images(note_path, text)
        .into_iter()
        .peekable();
    let mut start_byte = 0usize;
    let mut start_char = 0usize;
    let mut top = 0.0;
    let mut line_count = 0usize;
    loop {
        let end_byte = text[start_byte..]
            .find('\n')
            .map(|offset| start_byte + offset)
            .unwrap_or(text.len());
        let line = &text[start_byte..end_byte];
        let end_char = start_char + line.chars().count();
        let take_image = resolved
            .peek()
            .is_some_and(|image| image.token_start == start_char && image.token_end == end_char);
        if take_image {
            let image = resolved.next().expect("peeked resolved image");
            let natural_w = f64::from(image.surface.width());
            let natural_h = f64::from(image.surface.height());
            let avail = wrap_width.max(0.0);
            let scale = if avail > 0.0 && natural_w > avail {
                avail / natural_w
            } else {
                1.0
            };
            let display_w = (natural_w * scale).max(0.0);
            let display_h = (natural_h * scale).max(0.0);
            let height = display_h + 2.0 * IMAGE_BLOCK_MARGIN;
            let rect = Rect::new(0.0, top + IMAGE_BLOCK_MARGIN, display_w, display_h);
            blocks.push(Block::Image(ImageBlock {
                start_char,
                end_char,
                top,
                height,
                rect,
                surface: image.surface,
            }));
            top += height.round();
            line_count += 1;
        } else {
            let paragraph = paragraph_for_line(
                canvas,
                line,
                style,
                wrap_width,
                line_height,
                start_byte,
                top,
            );
            line_count += paragraph.layout.lines().len().max(1);
            top += paragraph.height.round();
            blocks.push(Block::Text(paragraph));
        }
        if end_byte == text.len() {
            break;
        }
        start_byte = end_byte + 1;
        start_char = end_char + 1;
    }
    let content_height = blocks
        .last()
        .map(|block| block.top() + block.height())
        .unwrap_or(line_height);
    BlockLayout {
        blocks,
        content_height,
        line_count,
    }
}

fn selection_rects_blocks(
    layout: &BlockLayout,
    text: &str,
    selection: Option<(usize, usize)>,
    wrap_width: f64,
) -> Vec<Rect> {
    let Some((start_char, end_char)) = selection else {
        return Vec::new();
    };
    if start_char >= end_char {
        return Vec::new();
    }
    let start_byte = char_to_byte(text, start_char);
    let end_byte = char_to_byte(text, end_char);
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let mut rects = Vec::new();
    for block in &layout.blocks {
        match block {
            Block::Text(paragraph) => {
                let seg_start_byte = start_byte.max(paragraph.start_byte);
                let seg_end_byte = end_byte.min(paragraph.end_byte);
                if seg_end_byte <= seg_start_byte {
                    continue;
                }
                let seg_start =
                    (seg_start_byte - paragraph.start_byte).min(paragraph.render_len) as i32;
                let seg_end =
                    (seg_end_byte - paragraph.start_byte).min(paragraph.render_len) as i32;
                if seg_end <= seg_start {
                    continue;
                }
                for line in paragraph.layout.lines().iter() {
                    let line_start = line.start_index();
                    let line_length = line.length();
                    let line_end = line_start + line_length;
                    if line_end <= seg_start || line_start >= seg_end {
                        continue;
                    }
                    let part_start = seg_start.max(line_start);
                    let part_end = seg_end.min(line_end);
                    if part_end <= part_start {
                        continue;
                    }
                    let start_pos = paragraph.layout.index_to_pos(part_start);
                    let last_pos = paragraph.layout.index_to_pos(part_end - 1);
                    let x_start = f64::from(start_pos.x()) / scale;
                    let mut x_end = f64::from(last_pos.x() + last_pos.width()) / scale;
                    if seg_end > line_end {
                        x_end = x_end.max((wrap_width - 1.0).max(x_start));
                    }
                    let y = paragraph.top + f64::from(start_pos.y()) / scale;
                    let height = f64::from(start_pos.height()) / scale;
                    let width = (x_end - x_start).max(0.0);
                    if width > 0.0 && height > 0.0 {
                        rects.push(Rect::new(x_start, y, width, height));
                    }
                }
            }
            Block::Image(image) => {
                if start_char < image.end_char && end_char > image.start_char {
                    rects.push(Rect::new(
                        0.0,
                        image.top,
                        image.rect.width.max(0.0),
                        image.height.max(0.0),
                    ));
                }
            }
        }
    }
    rects
}

fn caret_rect_blocks(
    layout: &BlockLayout,
    text: &str,
    cursor_char: usize,
    line_height: f64,
) -> Rect {
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let byte = char_to_byte(text, cursor_char);
    for block in &layout.blocks {
        match block {
            Block::Image(image) => {
                if cursor_char >= image.start_char && cursor_char <= image.end_char {
                    let x = if cursor_char <= image.start_char {
                        0.0
                    } else {
                        image.rect.width.max(0.0)
                    };
                    return Rect::new(x, image.rect.y, CARET_WIDTH, line_height);
                }
            }
            Block::Text(paragraph) => {
                if byte <= paragraph.end_byte {
                    let local = byte
                        .saturating_sub(paragraph.start_byte)
                        .min(paragraph.end_byte - paragraph.start_byte)
                        .min(paragraph.render_len);
                    let pos = paragraph.layout.index_to_pos(local as i32);
                    let x = f64::from(pos.x()) / scale;
                    let y = paragraph.top + f64::from(pos.y()) / scale;
                    let height = f64::from(pos.height()) / scale;
                    return Rect::new(x, y, CARET_WIDTH, line_height.max(height));
                }
            }
        }
    }
    layout
        .blocks
        .last()
        .map(|block| match block {
            Block::Text(paragraph) => {
                let local = byte
                    .saturating_sub(paragraph.start_byte)
                    .min(paragraph.end_byte - paragraph.start_byte)
                    .min(paragraph.render_len);
                let pos = paragraph.layout.index_to_pos(local as i32);
                Rect::new(
                    f64::from(pos.x()) / scale,
                    paragraph.top + f64::from(pos.y()) / scale,
                    CARET_WIDTH,
                    line_height,
                )
            }
            Block::Image(image) => Rect::new(
                image.rect.width.max(0.0),
                image.rect.y,
                CARET_WIDTH,
                line_height,
            ),
        })
        .unwrap_or(Rect::new(0.0, 0.0, CARET_WIDTH, line_height))
}

fn selection_rects(
    paragraphs: &[Paragraph],
    text: &str,
    selection: Option<(usize, usize)>,
    wrap_width: f64,
) -> Vec<Rect> {
    let Some((start_char, end_char)) = selection else {
        return Vec::new();
    };
    if start_char >= end_char {
        return Vec::new();
    }
    let start_byte = char_to_byte(text, start_char);
    let end_byte = char_to_byte(text, end_char);
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let mut rects = Vec::new();
    for paragraph in paragraphs {
        let seg_start_byte = start_byte.max(paragraph.start_byte);
        let seg_end_byte = end_byte.min(paragraph.end_byte);
        if seg_end_byte <= seg_start_byte {
            continue;
        }
        let seg_start = (seg_start_byte - paragraph.start_byte).min(paragraph.render_len) as i32;
        let seg_end = (seg_end_byte - paragraph.start_byte).min(paragraph.render_len) as i32;
        if seg_end <= seg_start {
            continue;
        }
        for line in paragraph.layout.lines().iter() {
            let line_start = line.start_index();
            let line_length = line.length();
            let line_end = line_start + line_length;
            if line_end <= seg_start || line_start >= seg_end {
                continue;
            }
            let part_start = seg_start.max(line_start);
            let part_end = seg_end.min(line_end);
            if part_end <= part_start {
                continue;
            }
            let start_pos = paragraph.layout.index_to_pos(part_start);
            let last_pos = paragraph.layout.index_to_pos(part_end - 1);
            let x_start = f64::from(start_pos.x()) / scale;
            let mut x_end = f64::from(last_pos.x() + last_pos.width()) / scale;
            if seg_end > line_end {
                x_end = x_end.max((wrap_width - 1.0).max(x_start));
            }
            let y = paragraph.top + f64::from(start_pos.y()) / scale;
            let height = f64::from(start_pos.height()) / scale;
            let width = (x_end - x_start).max(0.0);
            if width > 0.0 && height > 0.0 {
                rects.push(Rect::new(x_start, y, width, height));
            }
        }
    }
    rects
}

fn caret_rect(paragraphs: &[Paragraph], text: &str, cursor_char: usize, line_height: f64) -> Rect {
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let byte = char_to_byte(text, cursor_char);
    let paragraph = paragraphs
        .iter()
        .find(|para| byte <= para.end_byte)
        .or_else(|| paragraphs.last())
        .expect("at least one paragraph");
    let local = byte
        .saturating_sub(paragraph.start_byte)
        .min(paragraph.end_byte - paragraph.start_byte)
        .min(paragraph.render_len);
    let pos = paragraph.layout.index_to_pos(local as i32);
    let x = f64::from(pos.x()) / scale;
    let y = paragraph.top + f64::from(pos.y()) / scale;
    let height = f64::from(pos.height()) / scale;
    Rect::new(x, y, CARET_WIDTH, line_height.max(height))
}

fn metrics_with_canvas(
    canvas: &Canvas,
    style: &NotesStyle,
    input: &NoteRenderInput,
    wrap_width: f64,
) -> TextMetrics {
    let natural_line_height = line_height_for(canvas, style);
    let caret_height = natural_line_height.ceil();
    let note_path = input.note_path.as_deref();
    if images::has_resolved_images(note_path, &input.text) {
        let layout = build_blocks(
            canvas,
            &input.text,
            style,
            wrap_width,
            natural_line_height,
            note_path,
        );
        let selection = selection_rects_blocks(&layout, &input.text, input.selection, wrap_width);
        let has_selection = input.selection.is_some_and(|(start, end)| start < end);
        let caret = (input.focused && !has_selection)
            .then(|| caret_rect_blocks(&layout, &input.text, input.cursor, caret_height));
        return TextMetrics {
            content_height: layout.content_height,
            line_height: natural_line_height,
            line_count: layout.line_count.max(1),
            caret,
            selection,
        };
    }
    let (paragraphs, content_height) =
        build_paragraphs(canvas, &input.text, style, wrap_width, natural_line_height);
    let selection = selection_rects(&paragraphs, &input.text, input.selection, wrap_width);
    let has_selection = input.selection.is_some_and(|(start, end)| start < end);
    let caret = (input.focused && !has_selection)
        .then(|| caret_rect(&paragraphs, &input.text, input.cursor, caret_height));
    let line_count: usize = paragraphs
        .iter()
        .map(|para| para.layout.lines().len().max(1))
        .sum();
    TextMetrics {
        content_height,
        line_height: natural_line_height,
        line_count: line_count.max(1),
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

/// Right-edge strip where the overlay scrollbar reacts to pointer hover.
pub fn scrollbar_hit_rect(style: &NotesStyle, width: f64, height: f64) -> Rect {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    Rect::new(
        (viewport.right() - 10.0).max(viewport.x),
        viewport.y,
        viewport.width.min(10.0),
        viewport.height,
    )
}

/// Clamp a scroll offset to the current wrapped content bounds.
pub fn clamp_scroll_offset(
    style: &NotesStyle,
    text: &str,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    clamp_scroll_offset_in(style, text, None, width, height, scroll_offset)
}

fn clamp_scroll_offset_text(
    style: &NotesStyle,
    text: &str,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let (_, content_height) =
            build_paragraphs(canvas, text, style, viewport.width, line_height);
        let max_scroll = (content_height - viewport.height).max(0.0);
        scroll_offset.clamp(0.0, max_scroll)
    })
}

pub(crate) fn clamp_scroll_offset_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    if !images::has_resolved_images(note_path, text) {
        return clamp_scroll_offset_text(style, text, width, height, scroll_offset);
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let layout = build_blocks(canvas, text, style, viewport.width, line_height, note_path);
        let max_scroll = (layout.content_height - viewport.height).max(0.0);
        scroll_offset.clamp(0.0, max_scroll)
    })
}

/// Scroll offset that keeps the caret inside the viewport.
pub fn reveal_caret_offset(
    style: &NotesStyle,
    text: &str,
    cursor: usize,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    reveal_caret_offset_in(style, text, None, cursor, width, height, scroll_offset)
}

fn reveal_caret_offset_text(
    style: &NotesStyle,
    text: &str,
    cursor: usize,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let caret_height = line_height.ceil();
        let (paragraphs, content_height) =
            build_paragraphs(canvas, text, style, viewport.width, line_height);
        let caret = caret_rect(&paragraphs, text, cursor, caret_height);
        let max_scroll = (content_height - viewport.height).max(0.0);
        let mut scroll = scroll_offset.clamp(0.0, max_scroll);
        if caret.y < scroll {
            scroll = caret.y;
        } else if caret.y + caret.height > scroll + viewport.height {
            scroll = caret.y + caret.height - viewport.height;
        }
        scroll.clamp(0.0, max_scroll)
    })
}

pub(crate) fn reveal_caret_offset_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    cursor: usize,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    if !images::has_resolved_images(note_path, text) {
        return reveal_caret_offset_text(style, text, cursor, width, height, scroll_offset);
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let caret_height = line_height.ceil();
        let layout = build_blocks(canvas, text, style, viewport.width, line_height, note_path);
        let caret = caret_rect_blocks(&layout, text, cursor, caret_height);
        let max_scroll = (layout.content_height - viewport.height).max(0.0);
        let mut scroll = scroll_offset.clamp(0.0, max_scroll);
        if caret.y < scroll {
            scroll = caret.y;
        } else if caret.y + caret.height > scroll + viewport.height {
            scroll = caret.y + caret.height - viewport.height;
        }
        scroll.clamp(0.0, max_scroll)
    })
}

/// Move the caret one visual line up or down, preserving its horizontal
/// offset where the target line reaches it.
pub fn visual_caret_move(
    style: &NotesStyle,
    text: &str,
    cursor: usize,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    visual_caret_move_in(style, text, None, cursor, width, height, up)
}

fn visual_caret_move_text(
    style: &NotesStyle,
    text: &str,
    cursor: usize,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let (paragraphs, _) = build_paragraphs(canvas, text, style, viewport.width, line_height);
        let cursor_byte = char_to_byte(text, cursor);
        let current_para = paragraphs
            .iter()
            .position(|para| cursor_byte <= para.end_byte)
            .or_else(|| paragraphs.len().checked_sub(1))?;
        let mut lines: Vec<(usize, usize, usize)> = Vec::new();
        for (para_index, paragraph) in paragraphs.iter().enumerate() {
            let para_lines = paragraph.layout.lines();
            if para_lines.is_empty() {
                lines.push((para_index, 0, 0));
                continue;
            }
            for line in para_lines.iter() {
                lines.push((
                    para_index,
                    line.start_index().max(0) as usize,
                    line.length().max(0) as usize,
                ));
            }
        }
        let paragraph = &paragraphs[current_para];
        let local_byte = cursor_byte
            .saturating_sub(paragraph.start_byte)
            .min(paragraph.end_byte - paragraph.start_byte)
            .min(paragraph.render_len);
        let mut current_line = paragraphs
            .iter()
            .take(current_para)
            .map(|para| para.layout.lines().len().max(1))
            .sum::<usize>();
        let mut para_line_index = 0usize;
        for (index, line) in paragraph.layout.lines().iter().enumerate() {
            if line.start_index().max(0) as usize <= local_byte {
                para_line_index = index;
            }
        }
        current_line += para_line_index;
        let pos = paragraph.layout.index_to_pos(local_byte as i32);
        let x = f64::from(pos.x());
        let target_line = if up {
            current_line.checked_sub(1)?
        } else {
            current_line
                .checked_add(1)
                .filter(|index| *index < lines.len())?
        };
        let (target_para_index, target_start, target_len) = lines[target_line];
        let target_para = &paragraphs[target_para_index];
        let target_pos = target_para.layout.index_to_pos(target_start as i32);
        let target_y = target_pos.y() + target_pos.height() / 2;
        let (_inside, index, trailing) = target_para.layout.xy_to_index(x.round() as i32, target_y);
        let local_text = &text[target_para.start_byte..target_para.end_byte];
        let mut local = (index.max(0) as usize)
            .min(local_text.len())
            .min(target_para.render_len);
        local = advance_trailing(local_text, local, trailing != 0).min(target_para.render_len);
        let target_end =
            target_start + target_len.min(local_text.len().saturating_sub(target_start));
        local = local.clamp(target_start, target_end);
        let absolute = (target_para.start_byte + local).min(text.len());
        Some(byte_to_char(text, absolute))
    })
}

enum VisualLine {
    Text {
        block_index: usize,
        start: usize,
        len: usize,
    },
    Image {
        start_char: usize,
    },
}

fn visual_caret_move_blocks(
    layout: &BlockLayout,
    text: &str,
    cursor: usize,
    up: bool,
) -> Option<usize> {
    let cursor_byte = char_to_byte(text, cursor);
    let mut lines = Vec::new();
    let mut block_line_offsets = Vec::with_capacity(layout.blocks.len());
    for (block_index, block) in layout.blocks.iter().enumerate() {
        block_line_offsets.push(lines.len());
        match block {
            Block::Text(paragraph) => {
                let para_lines = paragraph.layout.lines();
                if para_lines.is_empty() {
                    lines.push(VisualLine::Text {
                        block_index,
                        start: 0,
                        len: 0,
                    });
                } else {
                    for line in para_lines.iter() {
                        lines.push(VisualLine::Text {
                            block_index,
                            start: line.start_index().max(0) as usize,
                            len: line.length().max(0) as usize,
                        });
                    }
                }
            }
            Block::Image(image) => lines.push(VisualLine::Image {
                start_char: image.start_char,
            }),
        }
    }
    if lines.is_empty() {
        return None;
    }
    let image_block = layout.blocks.iter().enumerate().find_map(|(index, block)| {
        if let Block::Image(image) = block
            && cursor >= image.start_char
            && cursor <= image.end_char
        {
            Some(index)
        } else {
            None
        }
    });
    let (current_line, x) = if let Some(block_index) = image_block {
        (block_line_offsets[block_index], 0.0)
    } else {
        let current_para_index = layout
            .blocks
            .iter()
            .position(|block| match block {
                Block::Text(paragraph) => cursor_byte <= paragraph.end_byte,
                Block::Image(_) => false,
            })
            .or_else(|| {
                layout
                    .blocks
                    .iter()
                    .rposition(|block| matches!(block, Block::Text(_)))
            })?;
        let Block::Text(paragraph) = &layout.blocks[current_para_index] else {
            return None;
        };
        let local_byte = cursor_byte
            .saturating_sub(paragraph.start_byte)
            .min(paragraph.end_byte - paragraph.start_byte)
            .min(paragraph.render_len);
        let mut para_line_index = 0usize;
        for (index, line) in paragraph.layout.lines().iter().enumerate() {
            if line.start_index().max(0) as usize <= local_byte {
                para_line_index = index;
            }
        }
        let pos = paragraph.layout.index_to_pos(local_byte as i32);
        (
            block_line_offsets[current_para_index] + para_line_index,
            f64::from(pos.x()),
        )
    };
    let target_line = if up {
        current_line.checked_sub(1)?
    } else {
        current_line
            .checked_add(1)
            .filter(|index| *index < lines.len())?
    };
    match lines[target_line] {
        VisualLine::Image { start_char, .. } => Some(start_char),
        VisualLine::Text {
            block_index,
            start: target_start,
            len: target_len,
        } => {
            let Block::Text(target_para) = &layout.blocks[block_index] else {
                return None;
            };
            let target_pos = target_para.layout.index_to_pos(target_start as i32);
            let target_y = target_pos.y() + target_pos.height() / 2;
            let (_inside, index, trailing) =
                target_para.layout.xy_to_index(x.round() as i32, target_y);
            let local_text = &text[target_para.start_byte..target_para.end_byte];
            let mut local = (index.max(0) as usize)
                .min(local_text.len())
                .min(target_para.render_len);
            local = advance_trailing(local_text, local, trailing != 0).min(target_para.render_len);
            let target_end =
                target_start + target_len.min(local_text.len().saturating_sub(target_start));
            local = local.clamp(target_start, target_end);
            let absolute = (target_para.start_byte + local).min(text.len());
            Some(byte_to_char(text, absolute))
        }
    }
}

pub(crate) fn visual_caret_move_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    cursor: usize,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    if !images::has_resolved_images(note_path, text) {
        return visual_caret_move_text(style, text, cursor, width, height, up);
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let layout = build_blocks(canvas, text, style, viewport.width, line_height, note_path);
        visual_caret_move_blocks(&layout, text, cursor, up)
    })
}

/// Map one window-local pointer point to a buffer character index.
pub fn caret_index_for_point(
    style: &NotesStyle,
    text: &str,
    width: f64,
    height: f64,
    scroll_offset: f64,
    x: f64,
    y: f64,
) -> Option<usize> {
    caret_index_for_point_text(style, text, width, height, scroll_offset, x, y)
}

fn caret_index_for_point_text(
    style: &NotesStyle,
    text: &str,
    width: f64,
    height: f64,
    scroll_offset: f64,
    x: f64,
    y: f64,
) -> Option<usize> {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let scale = f64::from(tinshell_ui::pango::SCALE);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let (paragraphs, content_height) =
            build_paragraphs(canvas, text, style, viewport.width, line_height);
        let max_scroll = (content_height - viewport.height).max(0.0);
        let scroll = scroll_offset.clamp(0.0, max_scroll);
        let local_x = (x - viewport.x).max(0.0);
        let local_y = y - viewport.y + scroll;
        let paragraph = paragraphs
            .iter()
            .find(|para| local_y < para.top + para.height)
            .or_else(|| paragraphs.last())?;
        let rel_y = ((local_y - paragraph.top).max(0.0) * scale) as i32;
        let rel_x = (local_x * scale) as i32;
        let (_inside, index, trailing) = paragraph.layout.xy_to_index(rel_x, rel_y);
        let local_text = &text[paragraph.start_byte..paragraph.end_byte];
        let mut local = (index.max(0) as usize)
            .min(local_text.len())
            .min(paragraph.render_len);
        local = advance_trailing(local_text, local, trailing != 0).min(paragraph.render_len);
        let absolute = (paragraph.start_byte + local).min(text.len());
        Some(byte_to_char(text, absolute))
    })
}

/// Hit-test a window-local pointer point, returning an image block selection
/// or a text caret index.
#[allow(clippy::too_many_arguments)]
pub(crate) fn hit_test_point_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    width: f64,
    height: f64,
    scroll_offset: f64,
    x: f64,
    y: f64,
) -> Option<NoteHit> {
    if !images::has_resolved_images(note_path, text) {
        return caret_index_for_point_text(style, text, width, height, scroll_offset, x, y)
            .map(NoteHit::Caret);
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let scale = f64::from(tinshell_ui::pango::SCALE);
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let layout = build_blocks(canvas, text, style, viewport.width, line_height, note_path);
        let max_scroll = (layout.content_height - viewport.height).max(0.0);
        let scroll = scroll_offset.clamp(0.0, max_scroll);
        let local_x = (x - viewport.x).max(0.0);
        let local_y = y - viewport.y + scroll;
        let block = layout
            .blocks
            .iter()
            .find(|block| local_y < block.top() + block.height())
            .or_else(|| layout.blocks.last())?;
        match block {
            Block::Image(image) => Some(NoteHit::Image {
                start: image.start_char,
                end: image.end_char,
            }),
            Block::Text(paragraph) => {
                let rel_y = ((local_y - paragraph.top).max(0.0) * scale) as i32;
                let rel_x = (local_x * scale) as i32;
                let (_inside, index, trailing) = paragraph.layout.xy_to_index(rel_x, rel_y);
                let local_text = &text[paragraph.start_byte..paragraph.end_byte];
                let mut local = (index.max(0) as usize)
                    .min(local_text.len())
                    .min(paragraph.render_len);
                local =
                    advance_trailing(local_text, local, trailing != 0).min(paragraph.render_len);
                let absolute = (paragraph.start_byte + local).min(text.len());
                Some(NoteHit::Caret(byte_to_char(text, absolute)))
            }
        }
    })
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
    let has_selection = input.selection.is_some_and(|(start, end)| start < end);
    let caret_opacity = if !input.focused || input.restoring || has_selection {
        0.0
    } else {
        caret_blink_alpha(input.now_ms, input.blink_origin_ms)
    };
    let caret =
        (input.focused && !input.restoring && !has_selection && caret_opacity > 0.0).then(|| {
            transform(metrics.caret.unwrap_or(Rect::new(
                0.0,
                0.0,
                CARET_WIDTH,
                metrics.line_height,
            )))
        });
    let menu = if input.restoring {
        None
    } else {
        input.context_menu.as_ref().map(|state| {
            TextEditMenu::layout(
                state,
                Rect::new(0.0, 0.0, width, height),
                style.text_edit_menu_theme(),
            )
            .rect
        })
    };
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
    let scrollbar_visible =
        input.scroll_indicator_visible && metrics.content_height > viewport.height;
    NoteRenderGeometry {
        card,
        pad: pad_rect,
        viewport,
        scrollbar_track,
        scrollbar_visible,
        content_height: metrics.content_height,
        max_scroll,
        scroll,
        caret,
        selection,
        line_count: metrics.line_count,
        line_height: metrics.line_height,
        frost,
        pad_opacity,
        caret_opacity,
        menu,
    }
}

fn draw_selection(canvas: &Canvas, rect: Rect, colour: Paint) {
    // GTK snaps selection rectangles to whole logical pixels; snapping each
    // line rect keeps wrapped lines meeting without a blended seam.
    let x0 = rect.x.round();
    let x1 = (rect.x + rect.width).round();
    let y0 = rect.y.round();
    let y1 = (rect.y + rect.height).round();
    canvas.fill_rect(
        Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)),
        colour,
    );
}

fn draw_caret(canvas: &Canvas, rect: Rect, style: &NotesStyle, opacity: f64) {
    if opacity >= 0.999 {
        canvas.fill_rect(rect, style.caret);
        return;
    }
    let cr = canvas.context();
    let _ = cr.save();
    cr.push_group();
    canvas.fill_rect(rect, style.caret);
    let _ = cr.pop_group_to_source();
    let _ = cr.paint_with_alpha(opacity.clamp(0.0, 1.0));
    let _ = cr.restore();
}

fn overlay_scrollbar_rects(geometry: &NoteRenderGeometry) -> Option<(Rect, Rect)> {
    if !geometry.scrollbar_visible
        || geometry.viewport.height <= 0.0
        || geometry.scrollbar_track.width <= 0.0
    {
        return None;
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
    let top = y.floor();
    let bottom = (y + height).floor();
    let thumb = Rect::new(
        geometry.scrollbar_track.x,
        top,
        geometry.scrollbar_track.width,
        (bottom - top).max(1.0),
    );
    let wash = Rect::new(
        thumb.x - 3.0,
        thumb.y + 5.0,
        8.0,
        (thumb.height - 10.0).max(0.0),
    );
    Some((thumb, wash))
}

fn draw_scrollbar(canvas: &Canvas, geometry: &NoteRenderGeometry, style: &NotesStyle) {
    let Some((thumb, wash)) = overlay_scrollbar_rects(geometry) else {
        return;
    };
    canvas.fill_rounded_rect(
        thumb,
        CornerRadii::uniform(SCROLLBAR_RADIUS),
        style.scrollbar_thumb,
    );
    canvas.fill_rect(wash, Paint::new(0.0, 0.0, 0.0, 44.0 / 255.0));
    let overlap_top = thumb.y.max(wash.y);
    let overlap_bottom = (thumb.y + thumb.height).min(wash.y + wash.height);
    let overlap = Rect::new(
        thumb.x,
        overlap_top,
        thumb.width,
        (overlap_bottom - overlap_top).max(0.0),
    );
    let context = canvas.context();
    let _ = context.save();
    context.set_operator(cairo::Operator::Source);
    context.set_source_rgba(74.0 / 255.0, 74.0 / 255.0, 75.0 / 255.0, 173.0 / 255.0);
    if overlap.width > 0.0 && overlap.height > 0.0 {
        context.rectangle(overlap.x, overlap.y, overlap.width, overlap.height);
        let _ = context.fill();
    }
    let _ = context.restore();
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
    let menu_layout = if input.restoring {
        None
    } else {
        input.context_menu.as_ref().map(|state| {
            TextEditMenu::layout(
                state,
                Rect::new(0.0, 0.0, width, height),
                style.text_edit_menu_theme(),
            )
        })
    };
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
        if let Some(menu) = &menu_layout {
            menu.draw(canvas);
        }
        return geometry;
    }
    let viewport = geometry.viewport;
    let scroll = geometry.scroll;
    let draw_content = |group: &Canvas| {
        let context = group.context();
        let _ = context.save();
        context.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
        context.clip();
        let natural_line_height = line_height_for(group, style);
        let note_path = input.note_path.as_deref();
        if images::has_resolved_images(note_path, &input.text) {
            let layout = build_blocks(
                group,
                &input.text,
                style,
                viewport.width,
                natural_line_height,
                note_path,
            );
            for block in &layout.blocks {
                match block {
                    Block::Text(paragraph) => {
                        group.draw_layout(
                            viewport.x,
                            viewport.y + paragraph.top - scroll,
                            &paragraph.layout,
                        );
                    }
                    Block::Image(image) => {
                        let dest = Rect::new(
                            viewport.x + image.rect.x,
                            viewport.y + image.rect.y - scroll,
                            image.rect.width,
                            image.rect.height,
                        );
                        paint_image(group, &image.surface, dest, 1.0);
                    }
                }
            }
        } else {
            let (paragraphs, _) = build_paragraphs(
                group,
                &input.text,
                style,
                viewport.width,
                natural_line_height,
            );
            for paragraph in &paragraphs {
                group.draw_layout(
                    viewport.x,
                    viewport.y + paragraph.top - scroll,
                    &paragraph.layout,
                );
            }
        }
        if !geometry.selection.is_empty() {
            let clip_x0 = viewport.x.max(geometry.card.x + SELECTION_EDGE_INSET);
            let clip_x1 = viewport
                .right()
                .min(geometry.card.right() - SELECTION_EDGE_INSET);
            let _ = context.save();
            if clip_x1 > clip_x0 {
                context.rectangle(clip_x0, viewport.y, clip_x1 - clip_x0, viewport.height);
                context.clip();
            } else {
                context.rectangle(0.0, 0.0, 0.0, 0.0);
                context.clip();
            }
            context.new_path();
            group.rounded_rect_path(geometry.card, CornerRadii::uniform(style.panel_radius));
            context.clip();
            for rect in &geometry.selection {
                draw_selection(group, *rect, style.selection);
            }
            let _ = context.restore();
        }
        if let Some(caret) = geometry.caret {
            draw_caret(group, caret, style, geometry.caret_opacity);
        }
        let _ = context.restore();
        draw_scrollbar(group, &geometry, style);
    };
    if geometry.pad_opacity >= 0.999 {
        draw_content(canvas);
    } else {
        canvas.paint_group(geometry.pad_opacity, draw_content);
    }
    if let Some(menu) = &menu_layout {
        menu.draw(canvas);
    }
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
            scroll_indicator_visible: false,
            now_ms: 0,
            blink_origin_ms: 0,
            context_menu: None,
            note_path: None,
        }
    }

    #[test]
    fn caret_blink_follows_gtk_cycle_fade_and_stops_after_timeout() {
        assert_eq!(caret_blink_alpha(0, 0), 1.0);
        assert_eq!(caret_blink_alpha(899, 0), 1.0);
        assert!((caret_blink_alpha(1050, 0) - 0.5).abs() < 1e-6);
        assert_eq!(caret_blink_alpha(1200, 0), 0.0);
        assert_eq!(caret_blink_alpha(1500, 0), 0.0);
        assert!((caret_blink_alpha(1650, 0) - 0.5).abs() < 1e-6);
        assert_eq!(caret_blink_alpha(1800, 0), 1.0);
        assert_eq!(caret_blink_alpha(10_001, 0), 1.0);
        assert_eq!(caret_blink_next_deadline(0, 0), Some(900));
        assert_eq!(caret_blink_next_deadline(900, 0), Some(916));
        assert_eq!(caret_blink_next_deadline(1200, 0), Some(1500));
        assert_eq!(caret_blink_next_deadline(10_000, 0), None);
    }

    #[test]
    fn selection_hides_caret_and_menu_geometry_draws_over_content() {
        let style = style();
        let mut frame = input("alpha beta");
        frame.selection = Some((0, 5));
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(geometry.caret.is_none());
        assert_eq!(geometry.caret_opacity, 0.0);
        frame.selection = None;
        frame.context_menu = Some(TextEditMenuState::new(
            tinshell_draw::Point::new(40.0, 30.0),
            tinshell_ui::TextEditCapabilities::from_text(true, true, true, true),
        ));
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(geometry.menu.is_some());
        let bytes = render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 1.0)).unwrap();
        let plain = render_note_png(
            &style,
            &input("alpha beta"),
            RenderTarget::new(250.0, 250.0, 1.0),
        )
        .unwrap();
        assert_ne!(bytes, plain);
    }

    #[test]
    fn card_background_and_viewport_follow_live_window_dimensions() {
        let style = style();
        let frame = input("resized note");
        for (width, height) in [
            (250.0, 250.0),
            (640.0, 480.0),
            (900.0, 300.0),
            (300.0, 700.0),
        ] {
            let geometry = note_geometry(&style, &frame, width, height);
            assert_eq!(geometry.card, Rect::new(0.0, 0.0, width, height));
            assert_eq!(geometry.viewport.width, width - 2.0 * style.padding);
            assert_eq!(geometry.viewport.height, height - 2.0 * style.padding);
            let mut surface =
                render_note_surface(&style, &frame, RenderTarget::new(width, height, 1.0)).unwrap();
            assert_eq!(
                (f64::from(surface.width()), f64::from(surface.height())),
                (width, height)
            );
            let stride = surface.stride() as usize;
            let data = surface.data().unwrap();
            let alpha = |x: usize, y: usize| data[y * stride + x * 4 + 3];
            let edge_x = width as usize - 2;
            let edge_y = height as usize - 2;
            let mid_x = (width / 2.0) as usize;
            let mid_y = (height / 2.0) as usize;
            assert!(alpha(edge_x, mid_y) >= 120, "{width}x{height} right edge");
            assert!(alpha(mid_x, edge_y) >= 120, "{width}x{height} bottom edge");
            assert_eq!(alpha(0, 0), 0, "{width}x{height} rounded corner");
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
        assert!(geometry.caret.is_none());
        frame.selection = None;
        let caret = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
        assert!(caret.x > selection.x);
        assert_eq!(caret.width, CARET_WIDTH);
        frame.selection = Some((2, 16));
        let multiline = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(multiline.selection.len(), 2);
        assert!(multiline.caret.is_none());
        frame.focused = false;
        let unfocused = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(unfocused.caret.is_none());
    }

    #[test]
    fn selection_fill_clips_to_card_rounded_path_and_edge_inset() {
        let mut style = style();
        style.padding = 0.0;
        let text = "a".repeat(400);
        let mut selected = input(&text);
        selected.focused = false;
        selected.selection = Some((0, text.chars().count()));
        let geometry = note_geometry(&style, &selected, 250.0, 250.0);
        let rect = geometry.selection[0];
        assert_eq!(rect.x, 0.0);
        assert!(rect.width > 240.0);
        let mut plain = selected.clone();
        plain.selection = None;
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let selected_surface = render_note_surface(&style, &selected, target).unwrap();
        let plain_surface = render_note_surface(&style, &plain, target).unwrap();
        let pixel = |surface: &ImageSurface, x: usize, y: usize| {
            let stride = surface.stride() as usize;
            let mut bytes = [0u8; 4];
            surface
                .with_data(|data| {
                    let offset = y * stride + x * 4;
                    bytes.copy_from_slice(&data[offset..offset + 4]);
                })
                .unwrap();
            bytes
        };
        let mid_y = (rect.y + rect.height / 2.0).floor() as usize;
        assert_eq!(pixel(&selected_surface, 1, 1), pixel(&plain_surface, 1, 1));
        assert!(pixel(&plain_surface, 2, mid_y)[3] > 0);
        assert!(pixel(&plain_surface, 248, mid_y)[3] > 0);
        assert_eq!(
            pixel(&selected_surface, 2, mid_y),
            pixel(&plain_surface, 2, mid_y)
        );
        assert_eq!(
            pixel(&selected_surface, 248, mid_y),
            pixel(&plain_surface, 248, mid_y)
        );
        assert_ne!(
            pixel(&selected_surface, 40, mid_y),
            pixel(&plain_surface, 40, mid_y)
        );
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
    fn overlay_scrollbar_is_hidden_at_rest_and_shows_with_gtk_wash_geometry() {
        let style = style();
        let long = "line\n".repeat(80);
        let mut frame = input(&long);
        let rest = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(rest.max_scroll > 0.0);
        assert!(!rest.scrollbar_visible);
        let plain = render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 2.0)).unwrap();

        frame.scroll_indicator_visible = true;
        let shown = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(shown.scrollbar_visible);
        let scrolled =
            render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 2.0)).unwrap();
        assert_ne!(plain, scrolled);

        let (thumb, wash) = overlay_scrollbar_rects(&shown).unwrap();
        assert_eq!(thumb.x, 240.0);
        assert_eq!(thumb.width, 2.0);
        assert_eq!(wash.x, thumb.x - 3.0);
        assert_eq!(wash.width, 8.0);
        assert_eq!(wash.y, thumb.y + 5.0);
        assert_eq!(wash.height, thumb.height - 10.0);
        assert!(thumb.height >= 12.0);
        assert_eq!(
            plain,
            render_note_png(&style, &input(&long), RenderTarget::new(250.0, 250.0, 2.0)).unwrap()
        );
    }

    #[test]
    fn click_at_end_of_text_places_caret_after_last_character() {
        let style = style();
        assert_eq!(
            caret_index_for_point(&style, "hello", 250.0, 250.0, 0.0, 200.0, 15.0),
            Some(5)
        );
        assert_eq!(
            caret_index_for_point(&style, "abc\ndef", 250.0, 250.0, 0.0, 200.0, 45.0),
            Some(7)
        );
    }

    #[test]
    fn unfocused_note_draws_no_caret_line() {
        let style = style();
        let mut frame = input("");
        frame.focused = false;
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(geometry.caret.is_none());
        assert_eq!(geometry.caret_opacity, 0.0);
        let unfocused =
            render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 1.0)).unwrap();
        frame.focused = true;
        let focused =
            render_note_png(&style, &frame, RenderTarget::new(250.0, 250.0, 1.0)).unwrap();
        assert_ne!(focused, unfocused);
    }

    #[test]
    fn click_mapping_clamps_scroll_after_content_shrinks() {
        let style = style();
        let text = "alpha\nbeta\ngamma";
        let clamped = clamp_scroll_offset(&style, text, 250.0, 250.0, 9999.0);
        assert_eq!(clamped, 0.0);
        let mut frame = input(text);
        frame.cursor = 6;
        let caret = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
        assert_eq!(
            caret_index_for_point(
                &style,
                text,
                250.0,
                250.0,
                clamped,
                caret.x,
                caret.y + caret.height / 2.0,
            ),
            Some(6)
        );
    }

    #[test]
    fn visual_up_down_moves_across_wrapped_rows_and_keeps_column() {
        let style = style();
        let text = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau";
        let down = visual_caret_move(&style, text, 0, 250.0, 250.0, false).unwrap();
        assert!(down > 0);
        assert_eq!(
            visual_caret_move(&style, text, down, 250.0, 250.0, true),
            Some(0)
        );
        let start = 10usize.min(text.chars().count());
        let moved = visual_caret_move(&style, text, start, 250.0, 250.0, false).unwrap();
        assert_ne!(moved, start);
        let mut first = input(text);
        first.cursor = start;
        let mut second = input(text);
        second.cursor = moved;
        let first_caret = note_geometry(&style, &first, 250.0, 250.0).caret.unwrap();
        let second_caret = note_geometry(&style, &second, 250.0, 250.0).caret.unwrap();
        assert!(second_caret.y > first_caret.y);
        assert!((first_caret.x - second_caret.x).abs() < 12.0);
    }

    #[test]
    fn reveal_caret_scrolls_caret_into_viewport() {
        let style = style();
        let text = (0..80)
            .map(|index| format!("line {index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let cursor = text.chars().count();
        let scroll = reveal_caret_offset(&style, &text, cursor, 250.0, 250.0, 0.0);
        assert!(scroll > 0.0);
        let mut frame = input(&text);
        frame.cursor = cursor;
        frame.scroll_offset = scroll;
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        let caret = geometry.caret.unwrap();
        assert!(caret.y >= geometry.viewport.y - 0.01);
        assert!(caret.y + caret.height <= geometry.viewport.bottom() + 1.0);
        assert_eq!(
            reveal_caret_offset(&style, &text, cursor, 250.0, 250.0, scroll),
            scroll
        );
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

    fn fixture_png(width: i32, height: i32) -> Vec<u8> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).unwrap();
        {
            let context = cairo::Context::new(&surface).unwrap();
            context.set_source_rgb(1.0, 0.0, 0.0);
            let _ = context.paint();
        }
        surface.flush();
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        bytes
    }

    fn image_note_fixture(name: &str, width: i32, height: i32) -> (PathBuf, String, usize, usize) {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-render-image-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join("note.md");
        std::fs::write(&note, "").unwrap();
        let asset = images::save_image_asset(&note, &fixture_png(width, height)).unwrap();
        let markdown = images::image_markdown("pic", &asset.relative_link);
        let text = format!("head\n{markdown}\ntail");
        let start = 5usize;
        let end = start + markdown.chars().count();
        (note, text, start, end)
    }

    #[test]
    fn image_block_layout_paints_fits_width_and_missing_falls_back() {
        let style = style();
        let (note, text, start, end) = image_note_fixture("layout", 100, 50);
        let mut frame = input(&text);
        frame.note_path = Some(note.clone());
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(geometry.line_count, 3);
        assert!(geometry.content_height > geometry.line_height * 3.0);
        frame.selection = Some((start, end));
        let selected = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(selected.selection.len(), 1);
        assert!((selected.selection[0].width - 100.0).abs() < 0.01);
        assert!((selected.selection[0].height - 58.0).abs() < 0.01);
        let hit_y = selected.selection[0].y + selected.selection[0].height / 2.0;
        assert_eq!(
            hit_test_point_in(
                &style,
                &text,
                Some(note.as_path()),
                250.0,
                250.0,
                0.0,
                20.0,
                hit_y,
            ),
            Some(NoteHit::Image { start, end })
        );

        frame.selection = None;
        frame.cursor = start;
        let before = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
        assert_eq!(before.x, selected.viewport.x);
        frame.cursor = end;
        let after = note_geometry(&style, &frame, 250.0, 250.0).caret.unwrap();
        assert!((after.x - (selected.viewport.x + 100.0)).abs() < 0.01);

        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let first = render_note_png(&style, &frame, target).unwrap();
        let second = render_note_png(&style, &frame, target).unwrap();
        assert_eq!(first, second);
        let mut surface = render_note_surface(&style, &frame, target).unwrap();
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let sample_x = (selected.viewport.x + 10.0) as usize;
        let sample_y = hit_y as usize;
        let offset = sample_y * stride + sample_x * 4;
        assert!(data[offset + 2] > 200, "image paint missing at sample");

        let missing = "![pic](gone.png)";
        let mut missing_frame = input(missing);
        missing_frame.note_path = Some(note.clone());
        let mut plain_frame = input(missing);
        plain_frame.note_path = None;
        assert_eq!(
            render_note_png(&style, &missing_frame, target).unwrap(),
            render_note_png(&style, &plain_frame, target).unwrap()
        );

        let wide = style.clone();
        let (wide_note, wide_text, wide_start, wide_end) = image_note_fixture("wide", 400, 100);
        let mut wide_frame = input(&wide_text);
        wide_frame.note_path = Some(wide_note.clone());
        wide_frame.selection = Some((wide_start, wide_end));
        let wide_geometry = note_geometry(&wide, &wide_frame, 250.0, 250.0);
        assert!((wide_geometry.selection[0].width - 234.0).abs() < 0.01);
        assert!((wide_geometry.selection[0].height - 66.5).abs() < 0.01);
        let _ = std::fs::remove_dir_all(note.parent().unwrap());
        let _ = std::fs::remove_dir_all(wide_note.parent().unwrap());
    }

    #[test]
    fn image_block_vertical_scroll_reveal_and_visual_navigation() {
        let style = style();
        let (note, text, start, end) = image_note_fixture("scroll", 100, 400);
        let mut frame = input(&text);
        frame.note_path = Some(note.clone());
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(geometry.max_scroll > 0.0);
        let tail_start = end + 1;
        assert_eq!(
            visual_caret_move_in(&style, &text, Some(note.as_path()), 4, 250.0, 250.0, false,),
            Some(start)
        );
        assert_eq!(
            visual_caret_move_in(
                &style,
                &text,
                Some(note.as_path()),
                end,
                250.0,
                250.0,
                false,
            ),
            Some(tail_start)
        );
        let scroll = reveal_caret_offset_in(
            &style,
            &text,
            Some(note.as_path()),
            text.chars().count(),
            250.0,
            250.0,
            0.0,
        );
        assert!(scroll > 0.0);
        assert_eq!(
            clamp_scroll_offset_in(&style, &text, Some(note.as_path()), 250.0, 250.0, 10_000.0,),
            geometry.max_scroll
        );
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let top = render_note_png(&style, &frame, target).unwrap();
        frame.scroll_offset = scroll;
        let scrolled = render_note_png(&style, &frame, target).unwrap();
        assert_ne!(top, scrolled);
        let _ = std::fs::remove_dir_all(note.parent().unwrap());
    }

    #[test]
    fn huge_binary_like_line_layout_and_scroll_stay_bounded() {
        let style = style();
        let junk: String = "\u{FFFD}".repeat(80_000);
        let clipped = bounded_layout_line(&junk);
        assert!(clipped.ends_with('…'));
        assert!(clipped.len() <= MAX_LAYOUT_LINE_BYTES + '…'.len_utf8());
        assert_eq!(bounded_layout_line("normal line"), "normal line");

        let mut frame = input(&junk);
        frame.cursor = junk.chars().count();
        let geometry = note_geometry(&style, &frame, 600.0, 300.0);
        assert!(
            geometry.line_count <= 100,
            "line_count: {}",
            geometry.line_count
        );
        assert!(geometry.content_height < 4000.0);
        assert!(frame.cursor > 0);
        assert!(geometry.caret.is_some());

        frame.selection = Some((0, junk.chars().count()));
        let selected = note_geometry(&style, &frame, 600.0, 300.0);
        assert!(!selected.selection.is_empty());
        frame.selection = None;
        frame.scroll_offset = 1_000_000.0;
        let clamped = note_geometry(&style, &frame, 600.0, 300.0);
        assert!(clamped.scroll <= clamped.max_scroll);

        let bytes = render_note_png(&style, &frame, RenderTarget::new(600.0, 300.0, 1.0)).unwrap();
        assert!(!bytes.is_empty());

        let dir = std::env::temp_dir().join(format!(
            "tinshell-notes-render-huge-line-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join("note.md");
        std::fs::write(&note, "").unwrap();
        let asset = images::save_image_asset(&note, &fixture_png(4, 4)).unwrap();
        let markdown = images::image_markdown("pic", &asset.relative_link);
        let mut mixed = input(&format!("{markdown}\n{junk}"));
        mixed.note_path = Some(note.clone());
        let mixed_geometry = note_geometry(&style, &mixed, 600.0, 300.0);
        assert!(
            mixed_geometry.line_count <= 102,
            "line_count: {}",
            mixed_geometry.line_count
        );
        let mixed_bytes =
            render_note_png(&style, &mixed, RenderTarget::new(600.0, 300.0, 1.0)).unwrap();
        assert!(!mixed_bytes.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
