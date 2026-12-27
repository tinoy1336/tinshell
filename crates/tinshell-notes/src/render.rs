//! Deterministic layout and Cairo/Pango rendering for note windows.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_draw::{
    Canvas, CornerRadii, Frost, Paint, Rect, TextSpan, TextStyle, TextStyleWeight,
};
use tinshell_ui::image::paint_image;
use tinshell_ui::scroll::{
    SCROLLBAR_RIGHT_INSET, SCROLLBAR_THIN_WIDTH, ScrollState, Scrollbar, ScrollbarSpec,
    ScrollbarVisibility,
};
use tinshell_ui::{HeadlessSurface, RenderTarget, TextEditMenu, TextEditMenuState, UiError};

use crate::editor::NoteEditor;
use crate::images::{self, IMAGE_BLOCK_MARGIN};
use crate::markdown::{
    BlockContext, BlockKind, DisplayLine, FenceKind, InlineStyle, LineReveal, ParsedLine,
};
use crate::style::NotesStyle;

/// Scrollbar track width in logical pixels.
pub const SCROLLBAR_WIDTH: f64 = SCROLLBAR_THIN_WIDTH;
/// Scrollbar corner radius in logical pixels.
pub const SCROLLBAR_RADIUS: f64 = 1.0;
/// Caret width in logical pixels.
pub const CARET_WIDTH: f64 = 1.0;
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

struct ImageLine {
    path: PathBuf,
    rect: Rect,
    animated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LineMarker {
    None,
    Bullet,
    Ordered(u32),
    Checkbox { checked: bool },
    QuoteBar { level: usize },
}

#[derive(Debug, Clone, PartialEq)]
struct LineSpec {
    indent: f64,
    wrap_width: f64,
    scale: f64,
    bold_base: bool,
    code: bool,
    quote: bool,
    marker: LineMarker,
    marker_hidden: bool,
    marker_x: f64,
}

impl Default for LineSpec {
    fn default() -> Self {
        Self {
            indent: 0.0,
            wrap_width: 1.0,
            scale: 1.0,
            bold_base: false,
            code: false,
            quote: false,
            marker: LineMarker::None,
            marker_hidden: false,
            marker_x: 0.0,
        }
    }
}

const LIST_INDENT_PX: f64 = 18.0;
const LIST_LEVEL_PX: f64 = 12.0;
const CHECKBOX_SIZE: f64 = 12.0;
const CHECKBOX_X_INSET: f64 = 1.0;

fn heading_scale(level: u8) -> f64 {
    match level {
        1 => 1.6,
        2 => 1.4,
        3 => 1.22,
        4 => 1.12,
        5 => 1.06,
        _ => 1.0,
    }
}

fn line_spec(display: Option<&DisplayLine>, block: BlockKind, wrap_width: f64) -> LineSpec {
    let mut spec = LineSpec {
        wrap_width: wrap_width.max(1.0),
        ..LineSpec::default()
    };
    match block {
        BlockKind::Heading(level) => {
            spec.scale = heading_scale(level);
            spec.bold_base = true;
        }
        BlockKind::List {
            ordered,
            number,
            level,
        } => {
            if display.is_some_and(|display| display.marker_hidden) {
                spec.marker_hidden = true;
                spec.marker_x = level as f64 * LIST_LEVEL_PX;
                spec.indent = spec.marker_x + LIST_INDENT_PX;
                spec.marker = if ordered {
                    LineMarker::Ordered(number)
                } else {
                    LineMarker::Bullet
                };
            }
        }
        BlockKind::Checkbox { checked, level } => {
            spec.quote = false;
            if display.is_some_and(|display| display.marker_hidden) {
                spec.marker_hidden = true;
                spec.marker_x = level as f64 * LIST_LEVEL_PX;
                spec.indent = spec.marker_x + LIST_INDENT_PX + 2.0;
                spec.marker = LineMarker::Checkbox { checked };
            }
        }
        BlockKind::Quote { level } => {
            spec.quote = true;
            if display.is_some_and(|display| display.marker_hidden) {
                spec.marker_hidden = true;
                spec.marker_x = (level.saturating_sub(1)) as f64 * LIST_LEVEL_PX;
                spec.indent = level as f64 * LIST_LEVEL_PX;
                spec.marker = LineMarker::QuoteBar { level };
            }
        }
        BlockKind::CodeFence(FenceKind::Open) | BlockKind::CodeFence(FenceKind::Close) => {
            spec.code = true;
        }
        BlockKind::CodeBlockLine => {
            spec.code = true;
            spec.indent = 8.0;
        }
        BlockKind::Paragraph | BlockKind::Image => {}
    }
    spec.wrap_width = (wrap_width - spec.indent).max(1.0);
    spec
}

#[derive(Clone, Copy)]
struct LineMeasure {
    height: f64,
    first_line_height: f64,
    wrapped_lines: usize,
}

type LineKey = (usize, u64);

fn char_len(line: &str) -> usize {
    line.chars().count()
}

fn fnv_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    hash ^= bytes.len() as u64;
    for &byte in bytes {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn fnv_u64(hash: u64, value: u64) -> u64 {
    fnv_bytes(hash, &value.to_le_bytes())
}

fn block_hash(block: BlockKind) -> u64 {
    match block {
        BlockKind::Paragraph => 1,
        BlockKind::Heading(level) => 2 + u64::from(level),
        BlockKind::List {
            ordered,
            number,
            level,
        } => 20 + u64::from(ordered) * 1000 + u64::from(number) + level as u64 * 11,
        BlockKind::Checkbox { checked, level } => {
            40 + u64::from(checked) * 1000 + level as u64 * 11
        }
        BlockKind::Quote { level } => 60 + level as u64,
        BlockKind::CodeFence(FenceKind::Open) => 80,
        BlockKind::CodeFence(FenceKind::Close) => 81,
        BlockKind::CodeBlockLine => 82,
        BlockKind::Image => 90,
    }
}

fn line_projection_key(display: &DisplayLine, reveal: &LineReveal, spec: &LineSpec) -> LineKey {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    hash = fnv_bytes(hash, display.text.as_bytes());
    hash = fnv_u64(hash, display.spans.len() as u64);
    for span in &display.spans {
        hash = fnv_u64(hash, span.start as u64);
        hash = fnv_u64(hash, span.end as u64);
        let mut flags = 0u64;
        if span.style.bold {
            flags |= 1;
        }
        if span.style.italic {
            flags |= 2;
        }
        if span.style.code {
            flags |= 4;
        }
        if span.style.strike {
            flags |= 8;
        }
        if span.style.link {
            flags |= 16;
        }
        hash = fnv_u64(hash, flags);
    }
    hash = fnv_u64(hash, block_hash(display.block));
    hash = fnv_u64(hash, u64::from(display.marker_hidden));
    hash = fnv_u64(hash, u64::from(reveal.block));
    hash = fnv_u64(hash, reveal.tokens.len() as u64);
    for revealed in &reveal.tokens {
        hash = fnv_u64(hash, u64::from(*revealed));
    }
    hash = fnv_u64(hash, reveal.escapes.len() as u64);
    for revealed in &reveal.escapes {
        hash = fnv_u64(hash, u64::from(*revealed));
    }
    hash = fnv_u64(hash, spec.indent.to_bits());
    hash = fnv_u64(hash, spec.wrap_width.to_bits());
    hash = fnv_u64(hash, spec.scale.to_bits());
    hash = fnv_u64(hash, u64::from(spec.bold_base));
    hash = fnv_u64(hash, u64::from(spec.code));
    hash = fnv_u64(hash, u64::from(spec.quote));
    hash = fnv_u64(hash, spec.marker_x.to_bits());
    (display.text.len(), hash)
}

struct LineMetric {
    start_byte: usize,
    end_byte: usize,
    start_char: usize,
    end_char: usize,
    top: f64,
    height: f64,
    first_line_height: f64,
    render_raw_len: usize,
    wrapped_lines: usize,
    image: Option<ImageLine>,
    parsed: Option<ParsedLine>,
    reveal: LineReveal,
    display: Option<DisplayLine>,
    spec: LineSpec,
    layout_hash: u64,
    context_after: BlockContext,
}

struct LayoutModel {
    lines: Vec<LineMetric>,
    content_height: f64,
    line_count: usize,
    line_height: f64,
    view_cursor: usize,
    view_selection: Option<(usize, usize)>,
}

impl LayoutModel {
    fn line_for_char(&self, char_index: usize) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        self.lines
            .partition_point(|line| line.end_char < char_index)
            .min(self.lines.len() - 1)
    }

    fn visible_range(
        &self,
        scroll: f64,
        viewport_height: f64,
        margin_lines: f64,
    ) -> std::ops::Range<usize> {
        let margin = self.line_height.max(0.0) * margin_lines.max(0.0);
        let top = (scroll - margin).max(0.0);
        let bottom = scroll + viewport_height.max(0.0) + margin;
        let start = self
            .lines
            .partition_point(|line| line.top + line.height <= top);
        let end = self
            .lines
            .partition_point(|line| line.top < bottom)
            .max(start);
        start..end.min(self.lines.len())
    }
}

#[derive(PartialEq)]
struct LayoutKey {
    revision: Option<u64>,
    content_len: usize,
    content_hash: u64,
    wrap_bits: u64,
    style: NotesStyle,
    note_path: Option<PathBuf>,
}

#[derive(Default)]
struct LayoutLru {
    entries: VecDeque<(usize, u64, tinshell_ui::pango::Layout)>,
    markers: HashMap<LineMarker, tinshell_ui::pango::Layout>,
    #[cfg(test)]
    builds: u64,
    #[cfg(test)]
    marker_builds: u64,
}

impl LayoutLru {
    fn marker_layout(
        &mut self,
        canvas: &Canvas,
        marker: LineMarker,
        style: &NotesStyle,
    ) -> tinshell_ui::pango::Layout {
        if let Some(layout) = self.markers.get(&marker) {
            return layout.clone();
        }
        let (text, scale) = match marker {
            LineMarker::Bullet => ("•".to_string(), 0.9),
            LineMarker::Ordered(number) => (format!("{number}."), 0.85),
            _ => return canvas.pango_layout_logical("", &marker_text_style(style, 1.0)),
        };
        let layout = canvas.pango_layout_logical(&text, &marker_text_style(style, scale));
        if self.markers.len() >= 256 {
            self.markers.clear();
        }
        self.markers.insert(marker, layout.clone());
        #[cfg(test)]
        {
            self.marker_builds += 1;
        }
        layout
    }
}

/// Bounded per-note layout cache: compact line metrics for the whole buffer
/// plus an LRU of shaped Pango layouts sized to the visible viewport.
#[derive(Default)]
pub(crate) struct NoteLayoutCache {
    key: Option<LayoutKey>,
    model: Option<LayoutModel>,
    measures: HashMap<LineKey, LineMeasure>,
    layouts: LayoutLru,
    #[cfg(test)]
    measure_misses: usize,
    #[cfg(test)]
    full_builds: u64,
}

fn fnv1a_str(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn layout_capacity(viewport_height: f64, line_height: f64) -> usize {
    let visible =
        ((viewport_height.max(1.0) / line_height.max(1.0)).ceil() as usize).saturating_add(8);
    visible.saturating_mul(4).clamp(64, 512)
}

fn line_text_style(style: &NotesStyle, spec: &LineSpec) -> TextStyle {
    let colour = if spec.code {
        code_colour(style)
    } else if spec.quote {
        quote_colour(style)
    } else {
        style.text
    };
    let mut text_style = TextStyle::new(style.font_size * spec.scale, colour);
    text_style.family = if spec.code {
        "monospace".to_string()
    } else {
        style.font_family.clone()
    };
    text_style.weight = if spec.bold_base {
        TextStyleWeight::Bold
    } else {
        TextStyleWeight::Normal
    };
    text_style.wrap_width = Some(spec.wrap_width.max(1.0));
    text_style
}

fn link_colour(style: &NotesStyle) -> Paint {
    style.caret
}

fn code_colour(style: &NotesStyle) -> Paint {
    Paint::from_rgb8(210, 190, 150, style.text.a)
}

fn quote_colour(style: &NotesStyle) -> Paint {
    style.text.with_alpha(style.text.a * 0.72)
}

fn line_text_spans(display: &DisplayLine, style: &NotesStyle, spec: &LineSpec) -> Vec<TextSpan> {
    let needs_attrs = |inline: InlineStyle| {
        inline.bold
            || inline.italic
            || inline.strike
            || inline.link
            || spec.quote
            || (inline.code && !spec.code)
    };
    if !display.spans.iter().any(|span| needs_attrs(span.style)) {
        return Vec::new();
    }
    let mut spans = Vec::new();
    for (start, end, inline) in display.byte_spans() {
        if !needs_attrs(inline) {
            continue;
        }
        let mut span = TextSpan::new(start, end);
        if inline.bold {
            span.weight = Some(TextStyleWeight::Bold);
        }
        if inline.italic || spec.quote {
            span.italic = true;
        }
        if inline.code && !spec.code {
            span.family = Some("monospace".to_string());
        }
        if inline.strike {
            span.strikethrough = true;
        }
        if inline.link {
            span.underline = true;
            span.colour = Some(link_colour(style));
        } else if inline.code && !spec.code {
            span.colour = Some(code_colour(style));
        }
        spans.push(span);
    }
    spans
}

fn build_line_layout(
    canvas: &Canvas,
    display: &DisplayLine,
    style: &NotesStyle,
    spec: &LineSpec,
) -> tinshell_ui::pango::Layout {
    let base = line_text_style(style, spec);
    let spans = line_text_spans(display, style, spec);
    canvas.pango_layout_attributed_logical(&display.text, &base, &spans)
}

#[allow(clippy::too_many_arguments)]
fn measure_display_line(
    canvas: &Canvas,
    display: &DisplayLine,
    reveal: &LineReveal,
    spec: &LineSpec,
    style: &NotesStyle,
    natural_line_height: f64,
    measures: &mut HashMap<LineKey, LineMeasure>,
    misses: &mut usize,
    reuse: Option<&HashMap<LineKey, LineMeasure>>,
) -> (LineMeasure, u64) {
    let (key_len, hash) = line_projection_key(display, reveal, spec);
    let key = (key_len, hash);
    let found = reuse
        .and_then(|map| map.get(&key).copied())
        .or_else(|| measures.get(&key).copied());
    let measure = if let Some(found) = found {
        found
    } else {
        *misses += 1;
        let layout = build_line_layout(canvas, display, style, spec);
        let hidden_fence = display.block.is_fence() && display.marker_hidden;
        let (height, first_line_height) = if hidden_fence {
            (0.0, 0.0)
        } else {
            let metrics = canvas.layout_metrics(&layout);
            let scale = f64::from(tinshell_ui::pango::SCALE);
            let first_line_height = layout
                .lines()
                .first()
                .map(|line| f64::from(line.extents().1.height()) / scale)
                .filter(|height| height.is_finite() && *height > 0.0)
                .unwrap_or(metrics.logical_height);
            (
                metrics.logical_height.max(natural_line_height),
                first_line_height,
            )
        };
        let wrapped_lines = layout.lines().len().max(1);
        LineMeasure {
            height,
            first_line_height,
            wrapped_lines,
        }
    };
    measures.insert(key, measure);
    (measure, hash)
}

#[allow(clippy::too_many_arguments)]
fn image_line_metric(
    meta: images::ResolvedImageMeta,
    start_byte: usize,
    end_byte: usize,
    start_char: usize,
    end_char: usize,
    top: f64,
    wrap_width: f64,
    context_after: BlockContext,
) -> LineMetric {
    let natural_w = f64::from(meta.width);
    let natural_h = f64::from(meta.height);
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
    LineMetric {
        start_byte,
        end_byte,
        start_char,
        end_char,
        top,
        height,
        first_line_height: height,
        render_raw_len: 0,
        wrapped_lines: 1,
        image: Some(ImageLine {
            path: meta.path,
            rect,
            animated: meta.animated,
        }),
        parsed: None,
        reveal: LineReveal::default(),
        display: None,
        spec: LineSpec::default(),
        layout_hash: 0,
        context_after,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_model(
    text: &str,
    style: &NotesStyle,
    wrap_width: f64,
    note_path: Option<&Path>,
    reuse: Option<&HashMap<LineKey, LineMeasure>>,
    cursor: usize,
    selection: Option<(usize, usize)>,
) -> (LayoutModel, HashMap<LineKey, LineMeasure>, usize) {
    measure_canvas(|canvas| {
        let line_height = line_height_for(canvas, style);
        let mut lines = Vec::new();
        let mut measures: HashMap<LineKey, LineMeasure> = HashMap::new();
        let mut measure_misses = 0usize;
        let mut start_byte = 0usize;
        let mut start_char = 0usize;
        let mut top = 0.0;
        let mut line_count = 0usize;
        let mut block_context = BlockContext::default();
        loop {
            let end_byte = text[start_byte..]
                .find('\n')
                .map(|offset| start_byte + offset)
                .unwrap_or(text.len());
            let line = &text[start_byte..end_byte];
            let line_chars = char_len(line);
            let end_char = start_char + line_chars;
            let bounded = bounded_layout_line(line);
            let parsed = ParsedLine::parse(&bounded, block_context);
            let context_after = parsed.context_after;
            if parsed.block == BlockKind::Image
                && let Some(meta) = images::resolve_image_line(note_path, line, start_char)
            {
                let metric = image_line_metric(
                    meta,
                    start_byte,
                    end_byte,
                    start_char,
                    end_char,
                    top,
                    wrap_width,
                    context_after,
                );
                top += metric.height.round();
                line_count += 1;
                lines.push(metric);
                block_context = context_after;
                if end_byte == text.len() {
                    break;
                }
                start_byte = end_byte + 1;
                start_char = end_char + 1;
                continue;
            }
            let reveal = parsed.reveal_for(start_char, cursor, selection);
            let display = parsed.project(&bounded, &reveal);
            let spec = line_spec(Some(&display), parsed.block, wrap_width);
            let (measure, layout_hash) = measure_display_line(
                canvas,
                &display,
                &reveal,
                &spec,
                style,
                line_height,
                &mut measures,
                &mut measure_misses,
                reuse,
            );
            lines.push(LineMetric {
                start_byte,
                end_byte,
                start_char,
                end_char,
                top,
                height: measure.height,
                first_line_height: measure.first_line_height,
                render_raw_len: display.raw_char_len,
                wrapped_lines: measure.wrapped_lines,
                image: None,
                parsed: Some(parsed),
                reveal,
                display: Some(display),
                spec,
                layout_hash,
                context_after,
            });
            top += measure.height.round();
            line_count += measure.wrapped_lines;
            block_context = context_after;
            if end_byte == text.len() {
                break;
            }
            start_byte = end_byte + 1;
            start_char = end_char + 1;
        }
        let content_height = lines
            .last()
            .map(|line| line.top + line.height)
            .unwrap_or(line_height);
        (
            LayoutModel {
                lines,
                content_height,
                line_count,
                line_height,
                view_cursor: cursor,
                view_selection: selection,
            },
            measures,
            measure_misses,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn patch_model(
    model: &mut LayoutModel,
    measures: &mut HashMap<LineKey, LineMeasure>,
    text: &str,
    style: &NotesStyle,
    wrap_width: f64,
    note_path: Option<&Path>,
    old_len: usize,
    edit: NoteEdit,
    cursor: usize,
    selection: Option<(usize, usize)>,
) -> Option<usize> {
    let old_last = model.lines.last()?;
    if old_last.end_byte != old_len {
        return None;
    }
    let old_total_chars = old_last.end_char;
    if edit.start_char > old_total_chars
        || edit.start_char.saturating_add(edit.removed_chars) > old_total_chars
    {
        return None;
    }
    let start_idx = model.line_for_char(edit.start_char);
    let end_idx = if edit.removed_chars == 0 {
        start_idx
    } else {
        model
            .line_for_char(edit.start_char + edit.removed_chars)
            .min(model.lines.len() - 1)
    };
    let old_start_byte = model.lines[start_idx].start_byte;
    let old_end_byte = model.lines[end_idx].end_byte;
    let old_start_char = model.lines[start_idx].start_char;
    let old_end_char = model.lines[end_idx].end_char;
    let old_start_top = model.lines[start_idx].top;
    let old_region_height =
        model.lines[end_idx].top + model.lines[end_idx].height.round() - old_start_top;
    let old_affected_wrapped: usize = model.lines[start_idx..=end_idx]
        .iter()
        .map(|line| line.wrapped_lines)
        .sum();
    let byte_delta = text.len() as isize - old_len as isize;
    let char_delta = edit.inserted_chars as isize - edit.removed_chars as isize;
    let new_end_byte_signed = old_end_byte as isize + byte_delta;
    if new_end_byte_signed < old_start_byte as isize {
        return None;
    }
    let new_end_byte = new_end_byte_signed as usize;
    if old_start_byte > text.len() || new_end_byte > text.len() {
        return None;
    }
    let predicted_final_byte = old_len as isize + byte_delta;
    if predicted_final_byte != text.len() as isize {
        return None;
    }
    let line_height = model.line_height;
    let start_block_context = if start_idx == 0 {
        BlockContext::default()
    } else {
        model.lines[start_idx - 1].context_after
    };
    let old_end_context = model.lines[end_idx].context_after;
    let region_text = &text[old_start_byte..new_end_byte];
    let (new_lines, region_height, region_wrapped, misses) = measure_canvas(|canvas| {
        let mut new_lines: Vec<LineMetric> = Vec::new();
        let mut misses = 0usize;
        let mut start_byte = old_start_byte;
        let mut start_char = old_start_char;
        let mut top = old_start_top;
        let mut wrapped_total = 0usize;
        let mut block_context = start_block_context;
        loop {
            let relative = start_byte.saturating_sub(old_start_byte);
            let end_byte = region_text[relative..]
                .find('\n')
                .map(|offset| start_byte + offset)
                .unwrap_or(new_end_byte);
            let line = &text[start_byte..end_byte];
            let end_char = start_char + char_len(line);
            let bounded = bounded_layout_line(line);
            let parsed = ParsedLine::parse(&bounded, block_context);
            let context_after = parsed.context_after;
            if parsed.block == BlockKind::Image
                && let Some(meta) = images::resolve_image_line(note_path, line, start_char)
            {
                let metric = image_line_metric(
                    meta,
                    start_byte,
                    end_byte,
                    start_char,
                    end_char,
                    top,
                    wrap_width,
                    context_after,
                );
                top += metric.height.round();
                wrapped_total += 1;
                new_lines.push(metric);
                block_context = context_after;
                if end_byte == new_end_byte {
                    break;
                }
                start_byte = end_byte + 1;
                start_char = end_char + 1;
                continue;
            }
            let reveal = parsed.reveal_for(start_char, cursor, selection);
            let display = parsed.project(&bounded, &reveal);
            let spec = line_spec(Some(&display), parsed.block, wrap_width);
            let (measure, layout_hash) = measure_display_line(
                canvas,
                &display,
                &reveal,
                &spec,
                style,
                line_height,
                measures,
                &mut misses,
                None,
            );
            new_lines.push(LineMetric {
                start_byte,
                end_byte,
                start_char,
                end_char,
                top,
                height: measure.height,
                first_line_height: measure.first_line_height,
                render_raw_len: display.raw_char_len,
                wrapped_lines: measure.wrapped_lines,
                image: None,
                parsed: Some(parsed),
                reveal,
                display: Some(display),
                spec,
                layout_hash,
                context_after,
            });
            top += measure.height.round();
            wrapped_total += measure.wrapped_lines;
            block_context = context_after;
            if end_byte == new_end_byte {
                break;
            }
            start_byte = end_byte + 1;
            start_char = end_char + 1;
        }
        (new_lines, top - old_start_top, wrapped_total, misses)
    });
    let last_new = new_lines.last()?;
    if last_new.end_byte != new_end_byte {
        return None;
    }
    if last_new.end_char as isize != old_end_char as isize + char_delta {
        return None;
    }
    if last_new.context_after != old_end_context {
        return None;
    }
    let height_delta = region_height - old_region_height;
    let suffix = model.lines.split_off(end_idx + 1);
    model.lines.truncate(start_idx);
    model.lines.extend(new_lines);
    for mut line in suffix {
        line.start_byte = (line.start_byte as isize + byte_delta) as usize;
        line.end_byte = (line.end_byte as isize + byte_delta) as usize;
        line.start_char = (line.start_char as isize + char_delta) as usize;
        line.end_char = (line.end_char as isize + char_delta) as usize;
        line.top += height_delta;
        if let Some(image) = line.image.as_mut() {
            image.rect.y += height_delta;
        }
        model.lines.push(line);
    }
    model.line_count = (model.line_count as isize + region_wrapped as isize
        - old_affected_wrapped as isize)
        .max(1) as usize;
    model.content_height = model
        .lines
        .last()
        .map(|line| line.top + line.height)
        .unwrap_or(model.line_height);
    let bound = model.lines.len().saturating_mul(2).saturating_add(1024);
    if measures.len() > bound {
        measures.clear();
    }
    Some(misses)
}

#[allow(clippy::too_many_arguments)]
fn update_reveals(
    model: &mut LayoutModel,
    measures: &mut HashMap<LineKey, LineMeasure>,
    text: &str,
    style: &NotesStyle,
    wrap_width: f64,
    cursor: usize,
    selection: Option<(usize, usize)>,
) -> usize {
    if model.view_cursor == cursor && model.view_selection == selection {
        return 0;
    }
    let old_cursor = model.view_cursor;
    let old_selection = model.view_selection;
    let mut candidates = std::collections::BTreeSet::new();
    if !model.lines.is_empty() {
        candidates.insert(model.line_for_char(old_cursor));
        candidates.insert(model.line_for_char(cursor));
        for range in [old_selection, selection].into_iter().flatten() {
            let (start, end) = if range.0 <= range.1 {
                (range.0, range.1)
            } else {
                (range.1, range.0)
            };
            let start_line = model.line_for_char(start);
            let end_line = model.line_for_char(end.saturating_sub(1));
            for line in start_line..=end_line.min(model.lines.len().saturating_sub(1)) {
                candidates.insert(line);
            }
        }
    }
    let mut pending = Vec::new();
    for index in candidates {
        let Some(line) = model.lines.get(index) else {
            continue;
        };
        let Some(parsed) = &line.parsed else {
            continue;
        };
        let reveal = parsed.reveal_for(line.start_char, cursor, selection);
        if reveal == line.reveal {
            continue;
        }
        let bounded = bounded_layout_line(&text[line.start_byte..line.end_byte]);
        let display = parsed.project(&bounded, &reveal);
        let spec = line_spec(Some(&display), parsed.block, wrap_width);
        pending.push((index, reveal, display, spec));
    }
    let mut updates = Vec::with_capacity(pending.len());
    let mut misses = 0usize;
    if !pending.is_empty() {
        measure_canvas(|canvas| {
            let line_height = model.line_height;
            for (index, reveal, display, spec) in pending {
                let (measure, layout_hash) = measure_display_line(
                    canvas,
                    &display,
                    &reveal,
                    &spec,
                    style,
                    line_height,
                    measures,
                    &mut misses,
                    None,
                );
                updates.push((index, reveal, display, spec, measure, layout_hash));
            }
        });
    }
    let mut height_changed = false;
    let mut any_changed = false;
    for (index, reveal, display, spec, measure, layout_hash) in updates {
        any_changed = true;
        let line = &mut model.lines[index];
        if (line.height - measure.height).abs() > f64::EPSILON {
            height_changed = true;
        }
        line.reveal = reveal;
        line.display = Some(display);
        line.spec = spec;
        line.height = measure.height;
        line.first_line_height = measure.first_line_height;
        line.wrapped_lines = measure.wrapped_lines;
        line.layout_hash = layout_hash;
        line.render_raw_len = line.display.as_ref().map(|d| d.raw_char_len).unwrap_or(0);
    }
    model.view_cursor = cursor;
    model.view_selection = selection;
    if any_changed {
        model.line_count = model
            .lines
            .iter()
            .map(|line| line.wrapped_lines.max(1))
            .sum::<usize>()
            .max(1);
    }
    if height_changed {
        let mut top = 0.0;
        for line in &mut model.lines {
            line.top = top;
            if let Some(image) = line.image.as_mut() {
                image.rect.y = top + IMAGE_BLOCK_MARGIN;
            }
            top += line.height.round();
        }
        model.content_height = model
            .lines
            .last()
            .map(|line| line.top + line.height)
            .unwrap_or(model.line_height);
    }
    misses
}

/// Layout model and per-line measurements prepared off the UI thread.
pub(crate) struct PreparedLayout {
    text_len: usize,
    wrap_width: f64,
    style: NotesStyle,
    note_path: PathBuf,
    model: LayoutModel,
    measures: HashMap<LineKey, LineMeasure>,
}

/// Build the markdown/image layout model for `text` at the given window size.
pub(crate) fn prepare_layout(
    note_path: &Path,
    text: &str,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> Option<PreparedLayout> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    if viewport.width <= 0.0 {
        return None;
    }
    let (model, measures, _) =
        build_model(text, style, viewport.width, Some(note_path), None, 0, None);
    Some(PreparedLayout {
        text_len: text.len(),
        wrap_width: viewport.width,
        style: style.clone(),
        note_path: note_path.to_path_buf(),
        model,
        measures,
    })
}

impl NoteLayoutCache {
    pub(crate) fn install_prepared(
        &mut self,
        prepared: PreparedLayout,
        revision: u64,
        note_path: &Path,
        text_len: usize,
    ) -> bool {
        if prepared.note_path != note_path || prepared.text_len != text_len {
            return false;
        }
        self.model = Some(prepared.model);
        self.measures = prepared.measures;
        self.layouts.entries.clear();
        self.layouts.markers.clear();
        self.key = Some(LayoutKey {
            revision: Some(revision),
            content_len: prepared.text_len,
            content_hash: 0,
            wrap_bits: prepared.wrap_width.to_bits(),
            style: prepared.style,
            note_path: Some(prepared.note_path),
        });
        true
    }

    fn sync(
        &mut self,
        frame: &RenderFrame<'_>,
        style: &NotesStyle,
        wrap_width: f64,
        viewport_height: f64,
    ) -> usize {
        let revision = frame.revision;
        let text = frame.text;
        let note_path = frame.note_path;
        let content_hash = if revision.is_some() {
            0
        } else {
            fnv1a_str(text)
        };
        let wrap_bits = wrap_width.to_bits();
        let key_matches = self.key.as_ref().is_some_and(|old| {
            old.revision == revision
                && old.content_len == text.len()
                && old.content_hash == content_hash
                && old.wrap_bits == wrap_bits
                && &old.style == style
                && old.note_path.as_deref() == note_path
        });
        if !key_matches {
            let old_key = self.key.take();
            let old_revision = old_key.as_ref().and_then(|old| old.revision);
            let old_content_len = old_key
                .as_ref()
                .map(|old| old.content_len)
                .unwrap_or(text.len());
            let geometry_changed = old_key.as_ref().is_none_or(|old| {
                old.wrap_bits != wrap_bits
                    || &old.style != style
                    || old.note_path.as_deref() != note_path
            });
            let mut patched = None;
            if !geometry_changed
                && let Some(edit) = frame.edit
                && old_revision.is_some_and(|old_revision| {
                    old_revision.wrapping_add(1) == revision.unwrap_or(0)
                })
                && let Some(model) = self.model.as_mut()
            {
                patched = patch_model(
                    model,
                    &mut self.measures,
                    text,
                    style,
                    wrap_width,
                    note_path,
                    old_content_len,
                    edit,
                    frame.cursor,
                    frame.selection,
                );
            }
            if let Some(misses) = patched {
                #[cfg(test)]
                {
                    self.measure_misses = misses;
                }
                #[cfg(not(test))]
                let _ = misses;
            } else {
                let reuse = (!geometry_changed).then_some(&self.measures);
                let (model, measures, misses) = build_model(
                    text,
                    style,
                    wrap_width,
                    note_path,
                    reuse,
                    frame.cursor,
                    frame.selection,
                );
                self.model = Some(model);
                self.measures = measures;
                #[cfg(test)]
                {
                    self.measure_misses = misses;
                    self.full_builds += 1;
                }
                #[cfg(not(test))]
                let _ = misses;
            }
            self.layouts.entries.clear();
            self.layouts.markers.clear();
            self.key = Some(LayoutKey {
                revision,
                content_len: text.len(),
                content_hash,
                wrap_bits,
                style: style.clone(),
                note_path: note_path.map(Path::to_path_buf),
            });
        }
        if let Some(model) = self.model.as_mut() {
            let misses = update_reveals(
                model,
                &mut self.measures,
                frame.text,
                style,
                wrap_width,
                frame.cursor,
                frame.selection,
            );
            #[cfg(test)]
            {
                if misses > 0 {
                    self.measure_misses = misses;
                }
            }
            #[cfg(not(test))]
            let _ = misses;
        }
        let line_height = self
            .model
            .as_ref()
            .map(|model| model.line_height)
            .unwrap_or(style.font_size);
        layout_capacity(viewport_height, line_height)
    }

    #[cfg(test)]
    pub(crate) fn test_stats(&self) -> (usize, usize, u64, usize) {
        (
            self.model
                .as_ref()
                .map(|model| model.lines.len())
                .unwrap_or(0),
            self.layouts.entries.len(),
            self.layouts.builds,
            self.measure_misses,
        )
    }

    #[cfg(test)]
    pub(crate) fn test_full_builds(&self) -> u64 {
        self.full_builds
    }

    #[cfg(test)]
    pub(crate) fn test_marker_builds(&self) -> u64 {
        self.layouts.marker_builds
    }

    #[cfg(test)]
    pub(crate) fn test_line_display_text(&self, index: usize) -> Option<String> {
        self.model
            .as_ref()?
            .lines
            .get(index)?
            .display
            .as_ref()
            .map(|display| display.text.clone())
    }
}

fn cache_parts<'a>(
    cache: &'a mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    wrap_width: f64,
    viewport_height: f64,
) -> (&'a LayoutModel, &'a mut LayoutLru, usize) {
    let cap = cache.sync(frame, style, wrap_width, viewport_height);
    let NoteLayoutCache { model, layouts, .. } = cache;
    (model.as_ref().expect("layout model"), layouts, cap)
}

#[allow(clippy::too_many_arguments)]
fn ensure_layout(
    layouts: &mut LayoutLru,
    capacity: usize,
    canvas: &Canvas,
    _text: &str,
    style: &NotesStyle,
    _wrap_width: f64,
    model: &LayoutModel,
    index: usize,
) -> tinshell_ui::pango::Layout {
    let line = &model.lines[index];
    let hash = line.layout_hash;
    if let Some(position) = layouts
        .entries
        .iter()
        .position(|(line_index, layout_hash, _)| *line_index == index && *layout_hash == hash)
    {
        let (_, _, layout) = layouts
            .entries
            .remove(position)
            .expect("position came from iter");
        let clone = layout.clone();
        layouts.entries.push_back((index, hash, layout));
        return clone;
    }
    if let Some(position) = layouts
        .entries
        .iter()
        .position(|(line_index, _, _)| *line_index == index)
    {
        layouts.entries.remove(position);
    }
    let display = line.display.as_ref().expect("non-image line has display");
    let layout = build_line_layout(canvas, display, style, &line.spec);
    let cap = capacity.max(8);
    while layouts.entries.len() >= cap {
        layouts.entries.pop_front();
    }
    layouts.entries.push_back((index, hash, layout.clone()));
    #[cfg(test)]
    {
        layouts.builds += 1;
    }
    layout
}

fn display_char_to_byte(text: &str, char_index: usize) -> usize {
    if char_index == 0 {
        return 0;
    }
    text.char_indices()
        .nth(char_index)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

fn display_byte_to_char(text: &str, byte: usize) -> usize {
    let mut clamped = byte.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    text[..clamped].chars().count()
}

fn raw_to_display_local(line: &LineMetric, local_raw_char: usize) -> usize {
    let Some(display) = line.display.as_ref() else {
        return 0;
    };
    display.raw_to_display(local_raw_char.min(display.raw_char_len))
}

fn display_to_raw_local(line: &LineMetric, display_char: usize) -> usize {
    let Some(display) = line.display.as_ref() else {
        return 0;
    };
    display
        .display_to_raw(display_char.min(display.display_char_len()))
        .min(display.raw_char_len)
}

fn checkbox_rect_for_line(line: &LineMetric) -> Rect {
    let size = CHECKBOX_SIZE;
    let first_line_height = if line.first_line_height > 0.0 {
        line.first_line_height
    } else {
        line.height
    };
    Rect::new(
        line.spec.marker_x + CHECKBOX_X_INSET,
        line.top + ((first_line_height - size) / 2.0).max(0.0),
        size,
        size,
    )
}

/// Pointer hit result for a note viewport point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteHit {
    Caret(usize),
    Image {
        start: usize,
        end: usize,
    },
    Link {
        destination: String,
        caret: usize,
    },
    Checkbox {
        toggle_char: usize,
        checked: bool,
        caret: usize,
    },
}

/// Character-range edit used to patch the cached layout incrementally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoteEdit {
    pub start_char: usize,
    pub removed_chars: usize,
    pub inserted_chars: usize,
}

struct RenderFrame<'a> {
    text: &'a str,
    cursor: usize,
    selection: Option<(usize, usize)>,
    focused: bool,
    restoring: bool,
    pad_opacity: f64,
    scroll_offset: f64,
    scrollbar: Scrollbar,
    now_ms: u64,
    blink_origin_ms: u64,
    context_menu: Option<&'a TextEditMenuState>,
    note_path: Option<&'a Path>,
    revision: Option<u64>,
    edit: Option<NoteEdit>,
    editor: Option<&'a NoteEditor>,
}

impl<'a> RenderFrame<'a> {
    fn from_input(input: &'a NoteRenderInput) -> Self {
        Self {
            text: &input.text,
            cursor: input.cursor,
            selection: input.selection,
            focused: input.focused,
            restoring: input.restoring,
            pad_opacity: input.pad_opacity,
            scroll_offset: input.scroll_offset,
            scrollbar: {
                let mut scrollbar = Scrollbar::new(ScrollbarSpec::notes());
                if input.scroll_indicator_visible {
                    scrollbar.note_activity(input.now_ms as f64);
                }
                scrollbar
            },
            now_ms: input.now_ms,
            blink_origin_ms: input.blink_origin_ms,
            context_menu: input.context_menu.as_ref(),
            note_path: input.note_path.as_deref(),
            revision: None,
            edit: None,
            editor: None,
        }
    }

    fn from_editor(editor: &'a NoteEditor, now_ms: u64) -> Self {
        Self {
            text: editor.text(),
            cursor: editor.buffer().cursor(),
            selection: editor.buffer().selection(),
            focused: editor.is_focused(),
            restoring: editor.is_restoring(),
            pad_opacity: editor.pad_opacity(now_ms),
            scroll_offset: editor.scroll_offset(),
            scrollbar: editor.scrollbar().clone(),
            now_ms,
            blink_origin_ms: editor.blink_origin_ms(),
            context_menu: editor.context_menu(),
            note_path: Some(Path::new(editor.path())),
            revision: Some(editor.text_revision()),
            edit: editor.take_layout_edit(),
            editor: Some(editor),
        }
    }
}

thread_local! {
    static SCRATCH_LAYOUT_CACHE: RefCell<NoteLayoutCache> =
        RefCell::new(NoteLayoutCache::default());
}

fn with_scratch_cache<R>(draw: impl FnOnce(&mut NoteLayoutCache) -> R) -> R {
    SCRATCH_LAYOUT_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        draw(&mut cache)
    })
}

fn viewport_rects(width: f64, height: f64, padding: f64) -> (Rect, Rect) {
    let pad = padding.max(0.0);
    let content_width = (width - 2.0 * pad).max(0.0);
    let content_height = (height - 2.0 * pad).max(0.0);
    let pad_rect = Rect::new(pad, pad, content_width, content_height);
    let viewport = Rect::new(pad, pad, content_width, content_height);
    (pad_rect, viewport)
}

/// Inner content radius stays concentric with the card radius at this padding.
fn content_clip_radius(style: &NotesStyle) -> f64 {
    (style.panel_radius - style.padding.max(0.0)).max(0.0)
}

/// Rectangular text viewport inside the card padding.
pub(crate) fn notes_viewport(style: &NotesStyle, width: f64, height: f64) -> Rect {
    viewport_rects(width, height, style.padding).1
}

/// Viewport handed to the shared notes scrollbar. The notes spec carries the
/// canonical 8 px inset/margin; translating the viewport centres the thin rail
/// in the right padding gutter so it never consumes text width.
pub(crate) fn notes_scrollbar_viewport(style: &NotesStyle, width: f64, height: f64) -> Rect {
    let pad = style.padding.max(0.0);
    let gutter_left = (width - pad).max(0.0);
    let slack = (pad - SCROLLBAR_THIN_WIDTH).max(0.0);
    let track_x = (gutter_left + slack / 2.0)
        .min((width - SCROLLBAR_THIN_WIDTH).max(0.0))
        .max(0.0);
    let min_x = pad - SCROLLBAR_RIGHT_INSET;
    let right = track_x + SCROLLBAR_RIGHT_INSET + SCROLLBAR_THIN_WIDTH;
    Rect::new(
        min_x,
        pad - SCROLLBAR_RIGHT_INSET,
        (right - min_x).max(0.0),
        (height - 2.0 * pad + 2.0 * SCROLLBAR_RIGHT_INSET).max(0.0),
    )
}

fn notes_scrollbar_track(style: &NotesStyle, width: f64, height: f64) -> Rect {
    let viewport = notes_scrollbar_viewport(style, width, height);
    let mut spec = ScrollbarSpec::notes();
    spec.visibility = ScrollbarVisibility::AlwaysVisible;
    spec.retractible = false;
    let bar = Scrollbar::new(spec);
    let state = ScrollState {
        offset: 0.0,
        content: 1.0,
        viewport: 1.0,
    };
    bar.layout(viewport, &state)
        .map(|layout| layout.track)
        .unwrap_or(Rect::new(
            viewport.x,
            viewport.y,
            SCROLLBAR_WIDTH,
            viewport.height,
        ))
}

/// Right-edge strip where the thin shared scrollbar reacts to pointer hover.
pub fn scrollbar_hit_rect(style: &NotesStyle, width: f64, height: f64) -> Rect {
    let viewport = notes_scrollbar_viewport(style, width, height);
    Scrollbar::new(ScrollbarSpec::notes()).hover_rect(viewport)
}

#[allow(clippy::too_many_arguments)]
fn selection_rects_model(
    canvas: &Canvas,
    layouts: &mut LayoutLru,
    layout_cap: usize,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    wrap_width: f64,
    model: &LayoutModel,
    selection: (usize, usize),
    visible: std::ops::Range<usize>,
) -> Vec<Rect> {
    let (start_char, end_char) = selection;
    if start_char >= end_char {
        return Vec::new();
    }
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let mut rects = Vec::new();
    for index in visible {
        let line = &model.lines[index];
        if end_char <= line.start_char || start_char > line.end_char {
            continue;
        }
        if let Some(image) = &line.image {
            if start_char < line.end_char && end_char > line.start_char {
                rects.push(Rect::new(
                    0.0,
                    line.top,
                    image.rect.width.max(0.0),
                    line.height.max(0.0),
                ));
            }
            continue;
        }
        let local_start_char = start_char.max(line.start_char) - line.start_char;
        let local_end_char = end_char.min(line.end_char) - line.start_char;
        if local_end_char <= local_start_char {
            continue;
        }
        let Some(display) = line.display.as_ref() else {
            continue;
        };
        let seg_start_disp = raw_to_display_local(line, local_start_char);
        let seg_end_disp = raw_to_display_local(line, local_end_char);
        let seg_start = display_char_to_byte(&display.text, seg_start_disp) as i32;
        let seg_end = display_char_to_byte(&display.text, seg_end_disp) as i32;
        if seg_end <= seg_start {
            continue;
        }
        let layout = ensure_layout(
            layouts, layout_cap, canvas, frame.text, style, wrap_width, model, index,
        );
        for layout_line in layout.lines().iter() {
            let line_start = layout_line.start_index();
            let line_length = layout_line.length();
            let line_end = line_start + line_length;
            if line_end <= seg_start || line_start >= seg_end {
                continue;
            }
            let part_start = seg_start.max(line_start);
            let part_end = seg_end.min(line_end);
            if part_end <= part_start {
                continue;
            }
            let start_pos = layout.index_to_pos(part_start);
            let last_pos = layout.index_to_pos(part_end - 1);
            let x_start = line.spec.indent + f64::from(start_pos.x()) / scale;
            let mut x_end = line.spec.indent + f64::from(last_pos.x() + last_pos.width()) / scale;
            if seg_end > line_end {
                x_end = x_end.max(wrap_width.max(x_start));
            }
            let y = line.top + f64::from(start_pos.y()) / scale;
            let height = f64::from(start_pos.height()) / scale;
            let width = (x_end - x_start).max(0.0);
            if width > 0.0 && height > 0.0 {
                rects.push(Rect::new(x_start, y, width, height));
            }
        }
    }
    rects
}

#[allow(clippy::too_many_arguments)]
fn caret_rect_model(
    canvas: &Canvas,
    layouts: &mut LayoutLru,
    layout_cap: usize,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    wrap_width: f64,
    model: &LayoutModel,
    cursor_char: usize,
    line_height: f64,
) -> Rect {
    let scale = f64::from(tinshell_ui::pango::SCALE);
    let index = model.line_for_char(cursor_char);
    let line = &model.lines[index];
    if let Some(image) = &line.image
        && cursor_char >= line.start_char
        && cursor_char <= line.end_char
    {
        let x = if cursor_char <= line.start_char {
            0.0
        } else {
            image.rect.width.max(0.0)
        };
        return Rect::new(x, image.rect.y, CARET_WIDTH, line_height);
    }
    let local_char = cursor_char
        .saturating_sub(line.start_char)
        .min(line.end_char - line.start_char);
    let display_char = raw_to_display_local(line, local_char);
    let display = line.display.as_ref().expect("non-image line has display");
    let local_byte = display_char_to_byte(&display.text, display_char);
    let layout = ensure_layout(
        layouts, layout_cap, canvas, frame.text, style, wrap_width, model, index,
    );
    let pos = layout.index_to_pos(local_byte as i32);
    let x = line.spec.indent + f64::from(pos.x()) / scale;
    let y = line.top + f64::from(pos.y()) / scale;
    let height = f64::from(pos.height()) / scale;
    Rect::new(x, y, CARET_WIDTH, line_height.max(height))
}

#[allow(clippy::too_many_arguments)]
fn metrics_with_model(
    canvas: &Canvas,
    layouts: &mut LayoutLru,
    layout_cap: usize,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    wrap_width: f64,
    viewport: Rect,
    model: &LayoutModel,
) -> TextMetrics {
    let natural_line_height = model.line_height;
    let caret_height = natural_line_height.ceil();
    let has_selection = frame.selection.is_some_and(|(start, end)| start < end);
    let selection = if frame.restoring || !has_selection {
        Vec::new()
    } else {
        let selection = frame.selection.expect("checked has_selection");
        let visible = model.visible_range(frame.scroll_offset, viewport.height, 2.0);
        selection_rects_model(
            canvas, layouts, layout_cap, frame, style, wrap_width, model, selection, visible,
        )
    };
    let caret = (frame.focused && !frame.restoring && !has_selection).then(|| {
        caret_rect_model(
            canvas,
            layouts,
            layout_cap,
            frame,
            style,
            wrap_width,
            model,
            frame.cursor,
            caret_height,
        )
    });
    TextMetrics {
        content_height: model.content_height,
        line_height: natural_line_height,
        line_count: model.line_count.max(1),
        caret,
        selection,
    }
}

#[allow(clippy::too_many_arguments)]
fn geometry_inner(
    canvas: &Canvas,
    model: &LayoutModel,
    layouts: &mut LayoutLru,
    layout_cap: usize,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let (pad_rect, viewport) = viewport_rects(width, height, style.padding);
    let metrics = metrics_with_model(
        canvas,
        layouts,
        layout_cap,
        frame,
        style,
        viewport.width,
        viewport,
        model,
    );
    let max_scroll = (metrics.content_height - viewport.height).max(0.0);
    let scroll = frame.scroll_offset.clamp(0.0, max_scroll);
    let card = Rect::new(0.0, 0.0, width, height);
    let scrollbar_track = notes_scrollbar_track(style, width, height);
    let scroll_state = ScrollState {
        offset: scroll,
        content: metrics.content_height,
        viewport: viewport.height,
    };
    let scrollbar_visible = frame
        .scrollbar
        .layout(
            notes_scrollbar_viewport(style, width, height),
            &scroll_state,
        )
        .is_some();
    let transform = |rect: Rect| {
        Rect::new(
            viewport.x + rect.x,
            viewport.y - scroll + rect.y,
            rect.width,
            rect.height,
        )
    };
    let has_selection = frame.selection.is_some_and(|(start, end)| start < end);
    let caret_opacity = if !frame.focused || frame.restoring || has_selection {
        0.0
    } else {
        tinshell_draw::caret::blink_alpha(frame.now_ms, frame.blink_origin_ms)
    };
    let caret =
        (frame.focused && !frame.restoring && !has_selection && caret_opacity > 0.0).then(|| {
            transform(metrics.caret.unwrap_or(Rect::new(
                0.0,
                0.0,
                CARET_WIDTH,
                metrics.line_height,
            )))
        });
    let menu = if frame.restoring {
        None
    } else {
        frame.context_menu.map(|state| {
            TextEditMenu::layout(
                state,
                Rect::new(0.0, 0.0, width, height),
                style.text_edit_menu_theme(),
            )
            .rect
        })
    };
    let selection = if frame.restoring {
        Vec::new()
    } else {
        metrics.selection.into_iter().map(transform).collect()
    };
    let frost = (!frame.restoring).then_some(Frost {
        colour: style.card,
        radius: style.blur,
        ignore_alpha: 0.2,
    });
    let pad_opacity = if frame.restoring {
        0.0
    } else {
        frame.pad_opacity.clamp(0.0, 1.0)
    };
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

fn hidden_restoring_geometry(
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let (pad_rect, viewport) = viewport_rects(width, height, style.padding);
    let card = Rect::new(0.0, 0.0, width, height);
    let scrollbar_track = notes_scrollbar_track(style, width, height);
    NoteRenderGeometry {
        card,
        pad: pad_rect,
        viewport,
        scrollbar_track,
        scrollbar_visible: false,
        content_height: viewport.height,
        max_scroll: 0.0,
        scroll: frame.scroll_offset.max(0.0),
        caret: None,
        selection: Vec::new(),
        line_count: 1,
        line_height: style.font_size,
        frost: None,
        pad_opacity: 0.0,
        caret_opacity: 0.0,
        menu: None,
    }
}

fn geometry_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    if frame.restoring {
        return hidden_restoring_geometry(frame, style, width, height);
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height);
        geometry_inner(canvas, model, layouts, cap, frame, style, width, height)
    })
}

fn clamp_scroll_offset_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let (model, _, _) = cache_parts(cache, frame, style, viewport.width, viewport.height);
    let max_scroll = (model.content_height - viewport.height).max(0.0);
    scroll_offset.clamp(0.0, max_scroll)
}

fn reveal_caret_offset_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height);
        let line_height = model.line_height;
        let caret = caret_rect_model(
            canvas,
            layouts,
            cap,
            frame,
            style,
            viewport.width,
            model,
            frame.cursor,
            line_height.ceil(),
        );
        let max_scroll = (model.content_height - viewport.height).max(0.0);
        let mut scroll = scroll_offset.clamp(0.0, max_scroll);
        if caret.y < scroll {
            scroll = caret.y;
        } else if caret.y + caret.height > scroll + viewport.height {
            scroll = caret.y + caret.height - viewport.height;
        }
        scroll.clamp(0.0, max_scroll)
    })
}

fn line_visual_count(line: &LineMetric) -> usize {
    if line.image.is_some() {
        1
    } else {
        line.wrapped_lines.max(1)
    }
}

#[allow(clippy::too_many_arguments)]
fn visual_move_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height);
        if model.lines.is_empty() {
            return None;
        }
        let line_index = model.line_for_char(frame.cursor);
        let line = &model.lines[line_index];
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let (current_visual, x) = if line.image.is_some() {
            (0usize, 0.0)
        } else {
            let local_char = frame
                .cursor
                .saturating_sub(line.start_char)
                .min(line.end_char - line.start_char);
            let display_char = raw_to_display_local(line, local_char);
            let display = line.display.as_ref().expect("non-image line has display");
            let local_byte = display_char_to_byte(&display.text, display_char);
            let layout = ensure_layout(
                layouts,
                cap,
                canvas,
                frame.text,
                style,
                viewport.width,
                model,
                line_index,
            );
            let mut visual = 0usize;
            for (index, layout_line) in layout.lines().iter().enumerate() {
                if layout_line.start_index().max(0) as usize <= local_byte {
                    visual = index;
                }
            }
            let pos = layout.index_to_pos(local_byte as i32);
            (visual, line.spec.indent * scale + f64::from(pos.x()))
        };
        let current_count = line_visual_count(line);
        let target = if up {
            if current_visual > 0 {
                (line_index, current_visual - 1)
            } else if line_index > 0 {
                let previous = line_index - 1;
                let last_visual = line_visual_count(&model.lines[previous]).saturating_sub(1);
                (previous, last_visual)
            } else {
                return None;
            }
        } else if current_visual + 1 < current_count {
            (line_index, current_visual + 1)
        } else if line_index + 1 < model.lines.len() {
            (line_index + 1, 0)
        } else {
            return Some(line.end_char);
        };
        let (target_line_index, target_visual) = target;
        let target_line = &model.lines[target_line_index];
        if let Some(image) = &target_line.image {
            return Some(image_start_char(target_line, image));
        }
        let target_display = target_line
            .display
            .as_ref()
            .expect("non-image target has display");
        let target_layout = ensure_layout(
            layouts,
            cap,
            canvas,
            frame.text,
            style,
            viewport.width,
            model,
            target_line_index,
        );
        let target_lines = target_layout.lines();
        let (target_start, target_len) = if target_lines.is_empty() {
            (0usize, 0usize)
        } else {
            let visual_line = target_lines
                .get(target_visual)
                .or_else(|| target_lines.iter().last())
                .expect("non-empty lines");
            (
                visual_line.start_index().max(0) as usize,
                visual_line.length().max(0) as usize,
            )
        };
        let target_pos = target_layout.index_to_pos(target_start as i32);
        let target_y = target_pos.y() + target_pos.height() / 2;
        let target_x = (x - target_line.spec.indent * scale).max(0.0);
        let (_inside, index, trailing) =
            target_layout.xy_to_index(target_x.round() as i32, target_y);
        let mut display_char = display_byte_to_char(&target_display.text, index.max(0) as usize);
        if trailing != 0 {
            display_char = (display_char + 1).min(target_display.display_char_len());
        }
        let local = display_to_raw_local(target_line, display_char);
        let target_start_char = display_to_raw_local(
            target_line,
            display_byte_to_char(&target_display.text, target_start),
        );
        let target_end_char = display_to_raw_local(
            target_line,
            display_byte_to_char(
                &target_display.text,
                target_start.saturating_add(target_len),
            ),
        );
        let local_char = local.clamp(target_start_char, target_end_char.max(target_start_char));
        let max_local = target_line.end_char.saturating_sub(target_line.start_char);
        Some(target_line.start_char + local_char.min(max_local))
    })
}

fn image_start_char(line: &LineMetric, _image: &ImageLine) -> usize {
    line.start_char
}

#[allow(clippy::too_many_arguments)]
fn hit_test_with_cache(
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
    x: f64,
    y: f64,
) -> Option<NoteHit> {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    measure_canvas(|canvas| {
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height);
        if model.lines.is_empty() {
            return None;
        }
        let max_scroll = (model.content_height - viewport.height).max(0.0);
        let scroll = scroll_offset.clamp(0.0, max_scroll);
        let local_x = (x - viewport.x).max(0.0);
        let local_y = y - viewport.y + scroll;
        let index = model
            .lines
            .partition_point(|line| line.top + line.height <= local_y)
            .min(model.lines.len() - 1);
        let line = &model.lines[index];
        if let Some(_image) = &line.image {
            return Some(NoteHit::Image {
                start: line.start_char,
                end: line.end_char,
            });
        }
        let display = line.display.as_ref().expect("non-image line has display");
        if let Some(info) = display.checkbox {
            let rect = checkbox_rect_for_line(line);
            if local_x >= rect.x
                && local_x <= rect.right()
                && local_y >= rect.y
                && local_y <= rect.bottom()
            {
                return Some(NoteHit::Checkbox {
                    toggle_char: line.start_char + info.toggle_char,
                    checked: info.checked,
                    caret: line.start_char,
                });
            }
        }
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let rel_y = ((local_y - line.top).max(0.0) * scale) as i32;
        let rel_x = (((local_x - line.spec.indent).max(0.0)) * scale) as i32;
        let layout = ensure_layout(
            layouts,
            cap,
            canvas,
            frame.text,
            style,
            viewport.width,
            model,
            index,
        );
        let (_inside, hit_index, trailing) = layout.xy_to_index(rel_x, rel_y);
        let mut hit_display_char = display_byte_to_char(&display.text, hit_index.max(0) as usize);
        if trailing != 0 {
            hit_display_char = (hit_display_char + 1).min(display.display_char_len());
        }
        let hit_caret = line.start_char + display_to_raw_local(line, hit_display_char);
        for link in &display.links {
            let seg_start = display_char_to_byte(&display.text, link.disp_start) as i32;
            let seg_end = display_char_to_byte(&display.text, link.disp_end) as i32;
            if seg_end <= seg_start {
                continue;
            }
            for layout_line in layout.lines().iter() {
                let line_start = layout_line.start_index();
                let line_end = line_start + layout_line.length();
                if line_end <= seg_start || line_start >= seg_end {
                    continue;
                }
                let part_start = seg_start.max(line_start);
                let part_end = seg_end.min(line_end);
                if part_end <= part_start {
                    continue;
                }
                let start_pos = layout.index_to_pos(part_start);
                let last_pos = layout.index_to_pos(part_end - 1);
                let x_start = line.spec.indent + f64::from(start_pos.x()) / scale;
                let x_end = line.spec.indent + f64::from(last_pos.x() + last_pos.width()) / scale;
                let y_start = line.top + f64::from(start_pos.y()) / scale;
                let y_end = y_start + f64::from(start_pos.height()) / scale;
                if local_x >= x_start && local_x <= x_end && local_y >= y_start && local_y <= y_end
                {
                    return Some(NoteHit::Link {
                        destination: link.destination.clone(),
                        caret: hit_caret,
                    });
                }
            }
        }
        Some(NoteHit::Caret(hit_caret))
    })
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

pub(crate) fn clamp_scroll_offset_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame {
        text,
        cursor: 0,
        selection: None,
        focused: false,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| {
        clamp_scroll_offset_with_cache(cache, &frame, style, width, height, scroll_offset)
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

pub(crate) fn reveal_caret_offset_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    cursor: usize,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame {
        text,
        cursor,
        selection: None,
        focused: true,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| {
        reveal_caret_offset_with_cache(cache, &frame, style, width, height, scroll_offset)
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

pub(crate) fn visual_caret_move_in(
    style: &NotesStyle,
    text: &str,
    note_path: Option<&Path>,
    cursor: usize,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    let frame = RenderFrame {
        text,
        cursor,
        selection: None,
        focused: true,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset: 0.0,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| visual_move_with_cache(cache, &frame, style, width, height, up))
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
    let frame = RenderFrame {
        text,
        cursor: 0,
        selection: None,
        focused: false,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path: None,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| {
        match hit_test_with_cache(cache, &frame, style, width, height, scroll_offset, x, y) {
            Some(NoteHit::Caret(index)) => Some(index),
            _ => None,
        }
    })
}

/// Hit-test a window-local pointer point, returning an image block selection
/// or a text caret index.
#[cfg(test)]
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
    let frame = RenderFrame {
        text,
        cursor: 0,
        selection: None,
        focused: false,
        restoring: false,
        pad_opacity: 1.0,
        scroll_offset,
        scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
        now_ms: 0,
        blink_origin_ms: 0,
        context_menu: None,
        note_path,
        revision: None,
        edit: None,
        editor: None,
    };
    with_scratch_cache(|cache| {
        hit_test_with_cache(cache, &frame, style, width, height, scroll_offset, x, y)
    })
}

/// Compute geometry and text metrics without drawing.
pub fn note_geometry(
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_input(input);
    with_scratch_cache(|cache| geometry_with_cache(cache, &frame, style, width, height))
}

/// Compute note geometry through the editor's cached layout.
pub(crate) fn editor_note_geometry(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    now_ms: u64,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_editor(editor, now_ms);
    let mut cache = editor.layout_cache().borrow_mut();
    geometry_with_cache(&mut cache, &frame, style, width, height)
}

/// Content height and viewport height for scroll clamping without caret work.
pub(crate) fn editor_scroll_extent(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> (f64, f64) {
    let frame = RenderFrame::from_editor(editor, 0);
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let mut cache = editor.layout_cache().borrow_mut();
    let (model, _, _) = cache_parts(&mut cache, &frame, style, viewport.width, viewport.height);
    (model.content_height, viewport.height)
}

pub(crate) fn editor_clamp_scroll(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    clamp_scroll_offset_with_cache(&mut cache, &frame, style, width, height, scroll_offset)
}

pub(crate) fn editor_reveal_caret(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
) -> f64 {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    reveal_caret_offset_with_cache(&mut cache, &frame, style, width, height, scroll_offset)
}

pub(crate) fn editor_visual_caret_move(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    up: bool,
) -> Option<usize> {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    visual_move_with_cache(&mut cache, &frame, style, width, height, up)
}

/// True unless the current revision's cached model proves no image lines.
pub(crate) fn editor_visible_animated_paths(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> Option<Vec<PathBuf>> {
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let cache = editor.layout_cache().borrow();
    let key = cache.key.as_ref()?;
    if key.revision != Some(editor.text_revision())
        || key.wrap_bits != viewport.width.max(1.0).to_bits()
        || &key.style != style
    {
        return None;
    }
    let model = cache.model.as_ref()?;
    let max_scroll = (model.content_height - viewport.height).max(0.0);
    let scroll = editor.scroll_offset().clamp(0.0, max_scroll);
    let visible = model.visible_range(scroll, viewport.height, 0.0);
    let mut paths = Vec::new();
    for line in &model.lines[visible] {
        if let Some(image) = &line.image
            && image.animated
            && !paths.contains(&image.path)
        {
            paths.push(image.path.clone());
        }
    }
    Some(paths)
}

pub(crate) fn editor_may_have_images(editor: &NoteEditor) -> bool {
    let cache = editor.layout_cache().borrow();
    match cache.key.as_ref() {
        Some(key) if key.revision == Some(editor.text_revision()) => cache
            .model
            .as_ref()
            .is_some_and(|model| model.lines.iter().any(|line| line.image.is_some())),
        _ => true,
    }
}

pub(crate) fn editor_hit_test(
    editor: &NoteEditor,
    style: &NotesStyle,
    width: f64,
    height: f64,
    scroll_offset: f64,
    x: f64,
    y: f64,
) -> Option<NoteHit> {
    let frame = RenderFrame::from_editor(editor, 0);
    let mut cache = editor.layout_cache().borrow_mut();
    hit_test_with_cache(
        &mut cache,
        &frame,
        style,
        width,
        height,
        scroll_offset,
        x,
        y,
    )
}

fn draw_selection(canvas: &Canvas, rect: Rect, colour: Paint) {
    let x0 = rect.x.round();
    let x1 = (rect.x + rect.width).round();
    let y0 = rect.y.round();
    let y1 = (rect.y + rect.height).round();
    canvas.fill_rect(
        Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)),
        colour,
    );
}

fn marker_text_style(style: &NotesStyle, scale: f64) -> TextStyle {
    let mut text_style = TextStyle::new(
        style.font_size * scale,
        style.text.with_alpha(style.text.a * 0.8),
    );
    text_style.family = style.font_family.clone();
    text_style.weight = TextStyleWeight::Normal;
    text_style
}

fn paint_line_decoration(
    canvas: &Canvas,
    line: &LineMetric,
    style: &NotesStyle,
    viewport: Rect,
    scroll: f64,
    layouts: &mut LayoutLru,
) {
    let top = viewport.y + line.top - scroll;
    match line.spec.marker {
        LineMarker::None => {}
        LineMarker::Bullet => {
            let layout = layouts.marker_layout(canvas, LineMarker::Bullet, style);
            canvas.draw_layout(viewport.x + line.spec.marker_x, top, &layout);
        }
        LineMarker::Ordered(_) => {
            let layout = layouts.marker_layout(canvas, line.spec.marker, style);
            canvas.draw_layout(viewport.x + line.spec.marker_x, top, &layout);
        }
        LineMarker::Checkbox { checked } => {
            let rect = checkbox_rect_for_line(line);
            let translated = Rect::new(
                viewport.x + rect.x,
                viewport.y + rect.y - scroll,
                rect.width,
                rect.height,
            );
            let colour = if checked {
                link_colour(style)
            } else {
                style.text.with_alpha(style.text.a * 0.72)
            };
            canvas.stroke_rounded_rect(translated, CornerRadii::uniform(2.0), colour, 1.2);
            if checked {
                canvas.fill_rounded_rect(
                    Rect::new(
                        translated.x + 3.0,
                        translated.y + 3.0,
                        (translated.width - 6.0).max(0.0),
                        (translated.height - 6.0).max(0.0),
                    ),
                    CornerRadii::uniform(1.0),
                    colour,
                );
            }
        }
        LineMarker::QuoteBar { .. } => {
            let x = viewport.x + line.spec.marker_x;
            canvas.fill_rect(
                Rect::new(x, top + 2.0, 2.0, (line.height - 4.0).max(0.0)),
                quote_colour(style).with_alpha(style.text.a * 0.45),
            );
        }
    }
}

fn render_with_cache(
    canvas: &Canvas,
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    render_with_cache_corners(canvas, cache, frame, style, width, height, false)
}

fn render_with_cache_corners(
    canvas: &Canvas,
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
    square_corners: bool,
) -> NoteRenderGeometry {
    let fill_card = |canvas: &Canvas, rect: Rect| {
        if square_corners {
            canvas.fill_rect(rect, style.card);
        } else {
            canvas.fill_rounded_rect(rect, CornerRadii::uniform(style.panel_radius), style.card);
        }
    };
    if frame.restoring {
        let geometry = hidden_restoring_geometry(frame, style, width, height);
        fill_card(canvas, geometry.card);
        return geometry;
    }
    let (_, viewport) = viewport_rects(width, height, style.padding);
    let geometry = {
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height);
        geometry_inner(canvas, model, layouts, cap, frame, style, width, height)
    };
    let menu_layout = frame.context_menu.map(|state| {
        TextEditMenu::layout(
            state,
            Rect::new(0.0, 0.0, width, height),
            style.text_edit_menu_theme(),
        )
    });
    fill_card(canvas, geometry.card);
    if geometry.pad_opacity <= 0.0
        || geometry.viewport.width <= 0.0
        || geometry.viewport.height <= 0.0
    {
        if let Some(menu) = &menu_layout {
            menu.draw(canvas);
        }
        return geometry;
    }
    let content_radius = if square_corners {
        0.0
    } else {
        content_clip_radius(style)
    };
    let mut draw_content = |group: &Canvas| {
        let context = group.context();
        let _ = context.save();
        context.new_path();
        if square_corners {
            context.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
        } else {
            group.rounded_rect_path(viewport, CornerRadii::uniform(content_radius));
        }
        context.clip();
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height);
        let visible = model.visible_range(geometry.scroll, viewport.height, 2.0);
        for index in visible {
            let line = &model.lines[index];
            if let Some(image) = &line.image {
                let dest = Rect::new(
                    viewport.x + image.rect.x,
                    viewport.y + image.rect.y - geometry.scroll,
                    image.rect.width,
                    image.rect.height,
                );
                let painted_animated = image.animated
                    && frame.editor.is_some_and(|editor| {
                        editor.paint_animated_image(group, &image.path, dest)
                    });
                if !painted_animated && let Ok(surface) = images::load_image(&image.path) {
                    paint_image(group, &surface, dest, 1.0);
                }
            } else {
                let layout = ensure_layout(
                    layouts,
                    cap,
                    group,
                    frame.text,
                    style,
                    viewport.width,
                    model,
                    index,
                );
                paint_line_decoration(group, line, style, viewport, geometry.scroll, layouts);
                group.draw_layout(
                    viewport.x + line.spec.indent,
                    viewport.y + line.top - geometry.scroll,
                    &layout,
                );
            }
        }
        if !geometry.selection.is_empty() {
            for rect in &geometry.selection {
                draw_selection(group, *rect, style.selection);
            }
        }
        if let Some(caret) = geometry.caret {
            tinshell_draw::caret::draw(group, caret, style.caret, geometry.caret_opacity);
        }
        let _ = context.restore();
        let scroll_state = ScrollState {
            offset: geometry.scroll,
            content: geometry.content_height,
            viewport: geometry.viewport.height,
        };
        frame.scrollbar.paint(
            group,
            notes_scrollbar_viewport(style, width, height),
            &scroll_state,
        );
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

/// Paint one note frame into `canvas` and return its geometry.
pub fn render_note(
    canvas: &Canvas,
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_input(input);
    with_scratch_cache(|cache| render_with_cache(canvas, cache, &frame, style, width, height))
}

/// Render one note frame with square card corners when the window is the sole
/// tiled window in its workspace.
pub fn render_note_with_corners(
    canvas: &Canvas,
    style: &NotesStyle,
    input: &NoteRenderInput,
    width: f64,
    height: f64,
    square_corners: bool,
) -> NoteRenderGeometry {
    let frame = RenderFrame::from_input(input);
    with_scratch_cache(|cache| {
        render_with_cache_corners(canvas, cache, &frame, style, width, height, square_corners)
    })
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
    render_editor_surface_with_corners(editor, style, target, now_ms, false)
}

/// Render the current editor state with square card corners when the window is
/// the sole tiled window in its workspace.
/// Render the shared centred loading placeholder while a note loads.
pub fn render_loading_surface_with_corners(
    style: &NotesStyle,
    target: RenderTarget,
    frame: u8,
    square_corners: bool,
) -> Result<ImageSurface, UiError> {
    HeadlessSurface::render(target, |canvas| {
        if square_corners {
            canvas.fill_rect(Rect::new(0.0, 0.0, target.width, target.height), style.card);
        } else {
            canvas.fill_rounded_rect(
                Rect::new(0.0, 0.0, target.width, target.height),
                CornerRadii::uniform(style.panel_radius),
                style.card,
            );
        }
        let (_, viewport) = viewport_rects(target.width, target.height, style.padding);
        if viewport.width <= 0.0 || viewport.height <= 0.0 {
            return;
        }
        let size = tinshell_ui::loading::call_site_size(viewport);
        let dots = tinshell_ui::loading::layout(&style.font_family, size, viewport, frame);
        dots.paint(
            canvas,
            &style.font_family,
            size,
            style.text.with_alpha(0.45),
            style.text,
        );
    })
}

pub fn render_editor_surface_with_corners(
    editor: &NoteEditor,
    style: &NotesStyle,
    target: RenderTarget,
    now_ms: u64,
    square_corners: bool,
) -> Result<ImageSurface, UiError> {
    let frame = RenderFrame::from_editor(editor, now_ms);
    HeadlessSurface::render(target, |canvas| {
        let mut cache = editor.layout_cache().borrow_mut();
        render_with_cache_corners(
            canvas,
            &mut cache,
            &frame,
            style,
            target.width,
            target.height,
            square_corners,
        );
    })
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
    let frame = RenderFrame::from_editor(editor, now_ms);
    HeadlessSurface::render_png(target, |canvas| {
        let mut cache = editor.layout_cache().borrow_mut();
        render_with_cache(
            canvas,
            &mut cache,
            &frame,
            style,
            target.width,
            target.height,
        );
    })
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

    fn render_frame<'a>(text: &'a str, scroll: f64, revision: u64) -> RenderFrame<'a> {
        RenderFrame {
            text,
            cursor: 0,
            selection: None,
            focused: true,
            restoring: false,
            pad_opacity: 1.0,
            scroll_offset: scroll,
            scrollbar: Scrollbar::new(ScrollbarSpec::notes()),
            now_ms: 0,
            blink_origin_ms: 0,
            context_menu: None,
            note_path: None,
            revision: Some(revision),
            edit: None,
            editor: None,
        }
    }

    #[test]
    fn square_corners_fill_the_card_corner_and_rounded_keeps_it_clear() {
        let style = style();
        let frame = input("");
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let rounded = HeadlessSurface::render(target, |canvas| {
            render_note(canvas, &style, &frame, 250.0, 250.0);
        })
        .unwrap();
        let square = HeadlessSurface::render(target, |canvas| {
            render_note_with_corners(canvas, &style, &frame, 250.0, 250.0, true);
        })
        .unwrap();
        let corner_alpha = |surface: &ImageSurface| {
            let mut alpha = 0;
            let _ = surface.with_data(|data| alpha = data[3]);
            alpha
        };
        assert_eq!(corner_alpha(&rounded), 0);
        assert!(corner_alpha(&square) >= 120);
    }

    #[test]
    fn escaped_backslash_reveals_for_caret_and_hides_away() {
        let style = style();
        let text = r"a \* b";
        let hidden = build_model(text, &style, 234.0, None, None, 0, None).0;
        assert_eq!(hidden.lines[0].display.as_ref().unwrap().text, "a * b");
        for cursor in [2, 3, 4] {
            let shown = build_model(text, &style, 234.0, None, None, cursor, None).0;
            assert_eq!(
                shown.lines[0].display.as_ref().unwrap().text,
                text,
                "cursor {cursor} reveals the raw escape"
            );
        }
        for cursor in 0..=text.chars().count() {
            let model = build_model(text, &style, 234.0, None, None, cursor, None).0;
            assert_eq!(model.lines[0].display.as_ref().unwrap().raw_char_len, 6);
        }
        let escaped = r"\* x";
        let viewport = notes_viewport(&style, 250.0, 250.0);
        let mut hits = std::collections::BTreeSet::new();
        for offset in 0..120 {
            if let Some(NoteHit::Caret(index)) = hit_test_point_in(
                &style,
                escaped,
                None,
                250.0,
                250.0,
                0.0,
                viewport.x + f64::from(offset),
                viewport.y + 15.0,
            ) {
                hits.insert(index);
            }
        }
        assert!(
            hits.contains(&0) && hits.contains(&1) && hits.contains(&2),
            "raw backslash and escaped char stay hit-testable: {hits:?}"
        );
    }

    #[test]
    fn notes_loading_placeholder_uses_shared_call_site_size() {
        let style = style();
        let (_, viewport) = viewport_rects(250.0, 250.0, style.padding);
        let size = tinshell_ui::loading::call_site_size(viewport);
        assert_eq!(size, 33.0);
        assert!(size > 18.0);
        let dots = tinshell_ui::loading::layout(&style.font_family, size, viewport, 0);
        let old = tinshell_ui::loading::layout(&style.font_family, 18.0, viewport, 0);
        assert!(dots.bounds.height > old.bounds.height);
    }

    #[test]
    fn note_geometry_uses_shared_caret_pulse() {
        let style = style();
        let mut frame = input("alpha beta");
        frame.now_ms = 1050;
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert!((geometry.caret_opacity - 0.5).abs() < 1e-6);
        frame.now_ms = 1200;
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(geometry.caret_opacity, 0.0);
        assert!(geometry.caret.is_none());
        frame.now_ms = 10_001;
        assert_eq!(
            note_geometry(&style, &frame, 250.0, 250.0).caret_opacity,
            1.0
        );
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
        assert_eq!(geometry.scrollbar_track.x, 245.0);
        assert_eq!(geometry.scrollbar_track.width, 2.0);
        assert_eq!(geometry.scrollbar_track.y, 8.0);
        assert_eq!(geometry.scrollbar_track.height, 234.0);
        assert_eq!(geometry.viewport.x, style.padding);
        assert_eq!(
            geometry.card.right() - geometry.viewport.right(),
            style.padding
        );
        assert!(geometry.scrollbar_track.x >= geometry.viewport.right());
        assert!(geometry.scrollbar_track.right() <= geometry.card.right());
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
    fn selection_rects_fill_the_symmetric_viewport_width() {
        let style = style();
        let text = "word ".repeat(120);
        let mut frame = input(&text);
        frame.selection = Some((0, text.chars().count()));
        let geometry = note_geometry(&style, &frame, 250.0, 250.0);
        assert_eq!(geometry.viewport.x, style.padding);
        assert_eq!(
            geometry.card.right() - geometry.viewport.right(),
            style.padding
        );
        assert_eq!(
            geometry.card.bottom() - geometry.viewport.bottom(),
            style.padding
        );
        let first = geometry
            .selection
            .iter()
            .find(|rect| (rect.y - geometry.viewport.y).abs() < 0.01)
            .expect("first visual line selection");
        assert_eq!(first.x, geometry.viewport.x);
        assert_eq!(first.width, geometry.viewport.width);
    }

    #[test]
    fn note_content_padding_is_even_and_clips_rounded_inner_viewport() {
        let style = style();
        let text = "word ".repeat(120);
        let mut selected = input(&text);
        selected.focused = false;
        selected.selection = Some((0, text.chars().count()));
        let mut plain = selected.clone();
        plain.selection = None;
        let geometry = note_geometry(&style, &selected, 250.0, 250.0);
        let viewport = geometry.viewport;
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
        let left = viewport.x as usize;
        let right = (viewport.right() - 1.0).ceil() as usize;
        let top = viewport.y as usize;
        let bottom = (viewport.bottom() - 1.0).ceil() as usize;
        let mid_x = (viewport.x + viewport.width / 2.0).floor() as usize;
        let mid_y = (viewport.y + viewport.height / 2.0).floor() as usize;
        for (x, y) in [(left, mid_y), (right, mid_y), (mid_x, top), (mid_x, bottom)] {
            assert_ne!(
                pixel(&selected_surface, x, y),
                pixel(&plain_surface, x, y),
                "content missing at {x},{y}"
            );
        }
        for (x, y) in [
            (left - 1, mid_y),
            (right + 1, mid_y),
            (mid_x, top - 1),
            (mid_x, bottom + 1),
        ] {
            assert_eq!(
                pixel(&selected_surface, x, y),
                pixel(&plain_surface, x, y),
                "padding mismatch at {x},{y}"
            );
        }
        let radius = content_clip_radius(&style);
        assert!(radius > 0.0);
        let inside_offset = (radius / 2.0).floor() as usize;
        for (corner_x, corner_y, ax, ay) in [
            (left, top, left + inside_offset, top + inside_offset),
            (right, top, right - inside_offset, top + inside_offset),
            (left, bottom, left + inside_offset, bottom - inside_offset),
            (right, bottom, right - inside_offset, bottom - inside_offset),
        ] {
            assert_eq!(
                pixel(&selected_surface, corner_x, corner_y),
                pixel(&plain_surface, corner_x, corner_y),
                "square corner leaked at {corner_x},{corner_y}"
            );
            assert_ne!(
                pixel(&selected_surface, ax, ay),
                pixel(&plain_surface, ax, ay),
                "inner corner should stay filled at {ax},{ay}"
            );
        }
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
        assert_eq!(geometry.viewport.x, style.padding);
        assert_eq!(
            geometry.card.right() - geometry.viewport.right(),
            style.padding
        );
        assert!(geometry.scrollbar_track.x >= geometry.viewport.right());
        assert!(geometry.scrollbar_track.right() <= geometry.card.right());
    }

    #[test]
    fn notes_padding_is_symmetric_and_scrollbar_occupies_right_gutter_only() {
        for padding in [2.0, 8.0, 16.0] {
            let mut style = style();
            style.padding = padding;
            let long = "line\n".repeat(40);
            let mut frame = input(&long);
            frame.selection = Some((0, 4));
            let plain = note_geometry(&style, &frame, 250.0, 250.0);
            assert_eq!(plain.viewport.x, padding);
            assert_eq!(plain.card.right() - plain.viewport.right(), padding);
            assert_eq!(plain.pad.x, padding);
            assert_eq!(plain.card.right() - plain.pad.right(), padding);
            assert_eq!(plain.scrollbar_track.width, SCROLLBAR_WIDTH);
            assert!(plain.scrollbar_track.x >= plain.viewport.right());
            assert!(plain.scrollbar_track.right() <= plain.card.right());
            assert_eq!(plain.scrollbar_track.y, padding);
            assert_eq!(
                plain.card.bottom() - plain.scrollbar_track.bottom(),
                padding
            );
            assert!(!plain.scrollbar_visible);

            frame.scroll_indicator_visible = true;
            let shown = note_geometry(&style, &frame, 250.0, 250.0);
            assert!(shown.scrollbar_visible);
            assert_eq!(shown.viewport, plain.viewport);
            assert_eq!(shown.pad, plain.pad);
            assert_eq!(shown.selection, plain.selection);
            assert_eq!(shown.caret, plain.caret);
            assert_eq!(shown.content_height, plain.content_height);
            assert_eq!(shown.line_count, plain.line_count);
            assert!(shown.scrollbar_track.x >= shown.viewport.right());
            assert!(shown.scrollbar_track.right() <= shown.card.right());

            let mut restoring = frame.clone();
            restoring.restoring = true;
            let hidden = note_geometry(&style, &restoring, 250.0, 250.0);
            assert_eq!(hidden.viewport.x, padding);
            assert_eq!(hidden.card.right() - hidden.viewport.right(), padding);
            assert!(hidden.scrollbar_track.x >= hidden.viewport.right());
            assert!(hidden.scrollbar_track.right() <= hidden.card.right());
            assert!(!hidden.scrollbar_visible);
        }
    }

    #[test]
    fn render_png_is_deterministic_and_restoring_paints_card_without_content() {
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
        let mut restoring_centre = (0u8, 0u8, 0u8, 0u8);
        let mut restoring_max_alpha = 0u8;
        let restoring_stride = restoring_surface.stride();
        restoring_surface
            .with_data(|data| {
                let offset = (250 * restoring_stride + 250 * 4) as usize;
                restoring_centre = (
                    data[offset + 2],
                    data[offset + 1],
                    data[offset],
                    data[offset + 3],
                );
                for y in 0..250 {
                    for x in 0..250 {
                        let alpha = data[(y * restoring_stride + x * 4) as usize + 3];
                        restoring_max_alpha = restoring_max_alpha.max(alpha);
                    }
                }
            })
            .unwrap();
        assert_eq!(restoring_centre, centre);
        assert!(restoring_centre.3 >= 126);
        assert!(
            restoring_max_alpha <= 132,
            "restoring frame painted content above card fill"
        );
    }

    #[test]
    fn restoring_frame_paints_themed_dark_card_before_huge_content() {
        let mut style = style();
        style.card = Paint::from_rgb8(28, 46, 64, 0.5);
        style.panel_radius = 12.0;
        let mut frame = input(&"line\n".repeat(2000));
        frame.restoring = true;
        frame.pad_opacity = 0.0;
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let plain = render_note_surface(&style, &input(""), target).unwrap();
        let restoring = render_note_surface(&style, &frame, target).unwrap();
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
        let expected = pixel(&plain, 125, 125);
        let got = pixel(&restoring, 125, 125);
        assert_eq!(got, expected);
        assert!(got[3] >= 126);
        assert!(got[0] < 80 && got[1] < 80 && got[2] < 80);
        for (x, y) in [(0, 0), (249, 0), (0, 249), (249, 249)] {
            assert_eq!(pixel(&restoring, x, y)[3], 0, "rounded corner {x},{y}");
        }
        let mut max_alpha = 0u8;
        let stride = restoring.stride() as usize;
        restoring
            .with_data(|data| {
                for y in 0..250 {
                    for x in 0..250 {
                        max_alpha = max_alpha.max(data[y * stride + x * 4 + 3]);
                    }
                }
            })
            .unwrap();
        assert!(
            max_alpha <= 132,
            "content painted before reveal: {max_alpha}"
        );

        frame.restoring = false;
        frame.pad_opacity = 1.0;
        let loaded = render_note_surface(&style, &frame, target).unwrap();
        let mut loaded_max_alpha = 0u8;
        loaded
            .with_data(|data| {
                for y in 0..250 {
                    for x in 0..250 {
                        loaded_max_alpha = loaded_max_alpha.max(data[y * stride + x * 4 + 3]);
                    }
                }
            })
            .unwrap();
        assert!(loaded_max_alpha > 140, "loaded content missing");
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
    fn overlay_scrollbar_is_hidden_at_rest_and_shows_thin_strip() {
        let style = style();
        let long = "line\n".repeat(80);
        let mut frame = input(&long);
        let rest = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(rest.max_scroll > 0.0);
        assert!(!rest.scrollbar_visible);
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let plain = render_note_surface(&style, &frame, target).unwrap();

        frame.scroll_indicator_visible = true;
        let shown = note_geometry(&style, &frame, 250.0, 250.0);
        assert!(shown.scrollbar_visible);
        let scrolled = render_note_surface(&style, &frame, target).unwrap();

        let viewport = notes_scrollbar_viewport(&style, 250.0, 250.0);
        let spec = ScrollbarSpec::notes();
        assert_eq!(spec.thin_width, SCROLLBAR_WIDTH);
        assert_eq!(spec.metrics(0.0), spec.metrics(1.0));
        let mut shared = Scrollbar::new(spec);
        shared.note_activity(0.0);
        let state = ScrollState {
            offset: shown.scroll,
            content: shown.content_height,
            viewport: shown.viewport.height,
        };
        let layout = shared.layout(viewport, &state).unwrap();
        assert_eq!(shown.scrollbar_track, layout.track);
        assert_eq!(shown.scrollbar_visible, shared.is_visible(viewport, &state));
        let thumb = layout.thumb;
        assert_eq!(thumb.x, 245.0);
        assert_eq!(thumb.width, 2.0);
        assert!(thumb.height >= 12.0);
        assert_eq!(shown.viewport, rest.viewport);
        assert_eq!(shown.viewport.x, style.padding);
        assert_eq!(shown.card.right() - shown.viewport.right(), style.padding);
        assert!(shown.scrollbar_track.x >= shown.viewport.right());
        assert!(shown.scrollbar_track.right() <= shown.card.right());
        assert_eq!(shown.caret, rest.caret);
        assert_eq!(shown.content_height, rest.content_height);

        let mut hovered = shared.clone();
        hovered.set_pointer(true, true, 0.0);
        hovered.tick(160.0);
        let hover_layout = hovered
            .layout(
                viewport,
                &ScrollState {
                    offset: shown.scroll,
                    content: shown.content_height,
                    viewport: shown.viewport.height,
                },
            )
            .unwrap();
        assert_eq!(hover_layout.width, thumb.width);
        assert_eq!(hover_layout.thumb, thumb);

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
        let sample_y = (thumb.y + thumb.height / 2.0).floor() as usize;
        for x in 232..245 {
            assert_eq!(
                pixel(&scrolled, x, sample_y),
                pixel(&plain, x, sample_y),
                "scrollbar painted outside right gutter at x={x}"
            );
        }
        for x in 247..250 {
            assert_eq!(
                pixel(&scrolled, x, sample_y),
                pixel(&plain, x, sample_y),
                "wider cue/track painted at x={x}"
            );
        }
        assert_ne!(
            pixel(&scrolled, 245, sample_y),
            pixel(&plain, 245, sample_y),
            "thin strip thumb missing in right gutter"
        );

        let mut padded = style.clone();
        padded.padding = 16.0;
        let mut padded_frame = input(&long);
        padded_frame.scroll_indicator_visible = true;
        let padded_geometry = note_geometry(&padded, &padded_frame, 250.0, 250.0);
        assert_eq!(
            padded_geometry.scrollbar_track,
            Rect::new(241.0, 16.0, 2.0, 218.0)
        );
        assert_eq!(padded_geometry.viewport.x, 16.0);
        assert_eq!(
            padded_geometry.card.right() - padded_geometry.viewport.right(),
            16.0
        );
        assert!(padded_geometry.scrollbar_track.x >= padded_geometry.viewport.right());
        assert!(padded_geometry.scrollbar_track.right() <= padded_geometry.card.right());
        let plain_again =
            render_note_png(&style, &input(&long), RenderTarget::new(250.0, 250.0, 2.0)).unwrap();
        assert_eq!(
            plain_again,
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
    fn visual_down_at_last_line_moves_to_line_end_including_wrapped_rows() {
        let style = style();
        let text = "alpha\nbeta gamma";
        assert_eq!(
            visual_caret_move(&style, text, 7, 250.0, 250.0, false),
            Some(text.chars().count())
        );
        let last_line_start = 6;
        assert_eq!(
            visual_caret_move(&style, text, last_line_start, 250.0, 250.0, false),
            Some(text.chars().count())
        );
        assert_eq!(
            visual_caret_move(&style, text, text.chars().count(), 250.0, 250.0, false),
            Some(text.chars().count())
        );
        let long = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau omega";
        let last = long.chars().count();
        let on_last_row = (0..last).rev().find(|cursor| {
            visual_caret_move(&style, long, *cursor, 250.0, 250.0, false) == Some(last)
        });
        assert!(on_last_row.is_some());
        assert_eq!(
            visual_caret_move(&style, long, 3, 250.0, 250.0, false)
                .and_then(|down| visual_caret_move(&style, long, down, 250.0, 250.0, true)),
            Some(3)
        );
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

    #[test]
    fn large_note_cache_reuses_layouts_evicts_offscreen_and_reuses_measures() {
        let style = style();
        let text: String = (0..3000)
            .map(|index| format!("line {index} sample body text for wrapping measurement"))
            .collect::<Vec<_>>()
            .join("\n");
        let target = RenderTarget::new(600.0, 400.0, 1.0);
        let frame = render_frame(&text, 0.0, 1);
        let mut cache = NoteLayoutCache::default();
        let _ = HeadlessSurface::render(target, |canvas| {
            render_with_cache(canvas, &mut cache, &frame, &style, 600.0, 400.0);
        })
        .unwrap();
        let (lines, retained, builds_first, misses) = cache.test_stats();
        assert_eq!(lines, 3000);
        assert_eq!(misses, 3000);
        assert!(
            builds_first > 0 && builds_first < 200,
            "builds {builds_first}"
        );
        assert!(retained > 0 && retained < 200, "retained {retained}");

        let _ = HeadlessSurface::render(target, |canvas| {
            render_with_cache(canvas, &mut cache, &frame, &style, 600.0, 400.0);
        })
        .unwrap();
        let (_, retained_repeat, builds_repeat, misses_repeat) = cache.test_stats();
        assert_eq!(builds_repeat, builds_first);
        assert_eq!(retained_repeat, retained);
        assert_eq!(misses_repeat, misses);

        let scrolled = render_frame(&text, 30_000.0, 1);
        let _ = HeadlessSurface::render(target, |canvas| {
            render_with_cache(canvas, &mut cache, &scrolled, &style, 600.0, 400.0);
        })
        .unwrap();
        let (_, retained_scrolled, builds_scrolled, misses_scrolled) = cache.test_stats();
        assert_eq!(misses_scrolled, misses);
        assert!(builds_scrolled > builds_repeat);
        assert!(
            builds_scrolled - builds_repeat < 200,
            "scroll rebuilt too many layouts"
        );
        assert!(retained_scrolled < 200, "retained {retained_scrolled}");

        let old_line = "line 1500 sample body text for wrapping measurement";
        let new_line = "line 1500 SAMPLE body text for wrapping measurement";
        let edited = text.replacen(old_line, new_line, 1);
        let start_char = text.find(old_line).expect("old line offset");
        let mut edited_frame = render_frame(&edited, 30_000.0, 2);
        edited_frame.edit = Some(NoteEdit {
            start_char,
            removed_chars: "sample".chars().count(),
            inserted_chars: "SAMPLE".chars().count(),
        });
        let geometry = geometry_with_cache(&mut cache, &edited_frame, &style, 600.0, 400.0);
        assert!(geometry.content_height > 0.0);
        let (edited_lines, retained_edited, _, edit_misses) = cache.test_stats();
        assert_eq!(edited_lines, 3000);
        assert!(edit_misses <= 2, "edit remeasured {edit_misses} lines");
        assert_eq!(
            cache.test_full_builds(),
            1,
            "incremental edit rebuilt model"
        );
        assert!(retained_edited < 200, "retained {retained_edited}");

        let line0_end = edited.find('\n').expect("first newline");
        let inserted = format!("{}\n{}", &edited[..line0_end], &edited[line0_end..]);
        let mut split_frame = render_frame(&inserted, 0.0, 3);
        split_frame.edit = Some(NoteEdit {
            start_char: line0_end,
            removed_chars: 0,
            inserted_chars: 1,
        });
        let split_geometry = geometry_with_cache(&mut cache, &split_frame, &style, 600.0, 400.0);
        assert!(split_geometry.content_height > geometry.content_height);
        assert_eq!(cache.test_stats().0, 3001);
        assert_eq!(cache.test_full_builds(), 1, "split edit rebuilt model");

        let merged = format!("{}{}", &inserted[..line0_end], &inserted[line0_end + 1..]);
        let mut merge_frame = render_frame(&merged, 0.0, 4);
        merge_frame.edit = Some(NoteEdit {
            start_char: line0_end,
            removed_chars: 1,
            inserted_chars: 0,
        });
        let merge_geometry = geometry_with_cache(&mut cache, &merge_frame, &style, 600.0, 400.0);
        assert!(merge_geometry.content_height > 0.0);
        assert_eq!(cache.test_stats().0, 3000);
        assert_eq!(cache.test_full_builds(), 1, "merge edit rebuilt model");
    }

    #[test]
    fn markdown_projection_hides_and_reveals_without_rebuilding_note() {
        let style = style();
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let mut cache = NoteLayoutCache::default();
        let hidden = render_frame("**bold** plain", 0.0, 1);
        let _ = HeadlessSurface::render(target, |canvas| {
            render_with_cache(canvas, &mut cache, &hidden, &style, 250.0, 250.0);
        })
        .unwrap();
        assert_eq!(
            cache.model.as_ref().unwrap().lines[0]
                .display
                .as_ref()
                .unwrap()
                .text,
            "bold plain"
        );
        let (_, _, builds_hidden, _) = cache.test_stats();
        let full_hidden = cache.test_full_builds();

        let mut revealed = render_frame("**bold** plain", 0.0, 1);
        revealed.cursor = 4;
        let geometry = geometry_with_cache(&mut cache, &revealed, &style, 250.0, 250.0);
        assert!(geometry.caret.is_some());
        assert_eq!(
            cache.model.as_ref().unwrap().lines[0]
                .display
                .as_ref()
                .unwrap()
                .text,
            "**bold** plain"
        );
        assert_eq!(cache.test_full_builds(), full_hidden, "reveal rebuilt note");
        assert!(
            cache.test_stats().2 > builds_hidden,
            "revealed layout not rebuilt"
        );

        let mut hidden_again = render_frame("**bold** plain", 0.0, 1);
        hidden_again.cursor = 8;
        let hidden_caret = geometry_with_cache(&mut cache, &hidden_again, &style, 250.0, 250.0)
            .caret
            .unwrap();
        assert_eq!(
            cache.model.as_ref().unwrap().lines[0]
                .display
                .as_ref()
                .unwrap()
                .text,
            "bold plain"
        );
        let at_zero = geometry_with_cache(
            &mut cache,
            &render_frame("**bold** plain", 0.0, 1),
            &style,
            250.0,
            250.0,
        )
        .caret
        .unwrap();
        assert!(hidden_caret.x > at_zero.x);

        let (good, _, _) = build_model("**foo**", &style, 234.0, None, None, 7, None);
        let (broken, _, _) = build_model("**foo*", &style, 234.0, None, None, 0, None);
        let good_display = good.lines[0].display.as_ref().unwrap();
        let broken_display = broken.lines[0].display.as_ref().unwrap();
        assert_eq!(good_display.text, "foo");
        assert_eq!(broken_display.text, "*foo");
        let italic_flags: Vec<bool> = broken_display
            .spans
            .iter()
            .map(|span| span.style.italic)
            .collect();
        assert!(italic_flags.contains(&true));
        assert_ne!(good.lines[0].layout_hash, broken.lines[0].layout_hash);
        let (_, hidden_hash) =
            line_projection_key(good_display, &good.lines[0].reveal, &good.lines[0].spec);
        let reveal_inside =
            ParsedLine::parse("**foo**", BlockContext::default()).reveal_for(0, 4, None);
        let (_, revealed_hash) =
            line_projection_key(good_display, &reveal_inside, &good.lines[0].spec);
        assert_ne!(hidden_hash, revealed_hash);
    }

    #[test]
    fn markdown_blocks_project_and_paint_headings_lists_quotes_fences_and_checkboxes() {
        let style = style();
        let (model, _, _) = build_model(
            "# Heading\n- item\n> quote\n```\ncode\n```\n- [ ] task",
            &style,
            234.0,
            None,
            None,
            0,
            None,
        );
        assert_eq!(model.lines.len(), 7);
        assert!(model.lines[0].height > model.lines[1].height);
        assert_eq!(model.lines[0].display.as_ref().unwrap().text, "Heading");
        assert_eq!(model.lines[1].display.as_ref().unwrap().text, "item");
        assert!(model.lines[1].spec.indent > 0.0);
        assert_eq!(model.lines[1].spec.marker, LineMarker::Bullet);
        assert_eq!(model.lines[2].display.as_ref().unwrap().text, "quote");
        assert_eq!(
            model.lines[2].spec.marker,
            LineMarker::QuoteBar { level: 1 }
        );
        assert_eq!(model.lines[3].display.as_ref().unwrap().text, "");
        assert!(model.lines[3].spec.code);
        assert_eq!(model.lines[4].display.as_ref().unwrap().text, "code");
        assert!(model.lines[4].spec.code);
        assert_eq!(model.lines[6].display.as_ref().unwrap().text, "task");
        assert_eq!(
            model.lines[6].spec.marker,
            LineMarker::Checkbox { checked: false }
        );

        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let unchecked = input("- [ ] task");
        let checked = input("- [x] task");
        let unchecked_png = render_note_png(&style, &unchecked, target).unwrap();
        let checked_png = render_note_png(&style, &checked, target).unwrap();
        assert_ne!(unchecked_png, checked_png);
        let markdown = "# **Hello** *world*\n- item\n> quote\n```\n`code`\n```\n~~gone~~ [link](https://example.com)";
        let rendered = render_note_png(&style, &input(markdown), target).unwrap();
        assert_eq!(
            rendered,
            render_note_png(&style, &input(markdown), target).unwrap()
        );
        assert!(rendered.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn wrapped_checkbox_incremental_edits_match_full_rebuild_and_align_first_line() {
        let style = style();
        let width = 180.0;
        let height = 300.0;
        let base = "- [ ] long checklist label that wraps across several visual lines in a narrow viewport\nfollowing line";
        let toggled = base.replace("[ ]", "[x]");
        let mut cache = NoteLayoutCache::default();
        let frame = render_frame(base, 0.0, 1);
        let _ = geometry_with_cache(&mut cache, &frame, &style, width, height);
        let toggle = NoteEdit {
            start_char: 3,
            removed_chars: 1,
            inserted_chars: 1,
        };
        let mut toggle_frame = render_frame(&toggled, 0.0, 2);
        toggle_frame.edit = Some(toggle);
        let _ = geometry_with_cache(&mut cache, &toggle_frame, &style, width, height);
        assert_eq!(cache.test_full_builds(), 1, "checkbox toggle rebuilt");

        let mut fresh = NoteLayoutCache::default();
        let fresh_frame = render_frame(&toggled, 0.0, 1);
        let _ = geometry_with_cache(&mut fresh, &fresh_frame, &style, width, height);
        let incremental = cache.model.as_ref().unwrap();
        let full = fresh.model.as_ref().unwrap();
        assert_eq!(incremental.lines.len(), full.lines.len());
        for (left, right) in incremental.lines.iter().zip(&full.lines) {
            assert_eq!(left.top.to_bits(), right.top.to_bits());
            assert_eq!(left.height.to_bits(), right.height.to_bits());
            assert_eq!(
                left.first_line_height.to_bits(),
                right.first_line_height.to_bits()
            );
            assert_eq!(left.wrapped_lines, right.wrapped_lines);
        }
        let line = &incremental.lines[0];
        assert!(line.wrapped_lines > 1, "task label must wrap");
        let rect = checkbox_rect_for_line(line);
        assert!(rect.y >= line.top);
        assert!(
            rect.bottom() <= line.top + line.first_line_height + 0.01,
            "checkbox stays on first visual line: rect {rect:?} top {} first {} height {}",
            line.top,
            line.first_line_height,
            line.height
        );
        assert!(rect.y < line.top + line.height / 2.0 - 1.0);
        assert!(line.spec.indent >= line.spec.marker_x + CHECKBOX_SIZE);
        let viewport = notes_viewport(&style, width, height);
        let hit = hit_test_point_in(
            &style,
            &toggled,
            None,
            width,
            height,
            0.0,
            viewport.x + rect.x + rect.width / 2.0,
            viewport.y + rect.y + rect.height / 2.0,
        );
        assert!(matches!(hit, Some(NoteHit::Checkbox { .. })));

        let marker = toggled.find("checklist").unwrap() + "checklist".chars().count();
        let typed = format!("{} extended{}", &toggled[..marker], &toggled[marker..]);
        let insert_chars = " extended".chars().count();
        let mut typed_frame = render_frame(&typed, 0.0, 3);
        typed_frame.edit = Some(NoteEdit {
            start_char: toggled[..marker].chars().count(),
            removed_chars: 0,
            inserted_chars: insert_chars,
        });
        let _ = geometry_with_cache(&mut cache, &typed_frame, &style, width, height);
        assert_eq!(cache.test_full_builds(), 1, "typed edit rebuilt");
        let mut typed_fresh = NoteLayoutCache::default();
        let typed_fresh_frame = render_frame(&typed, 0.0, 1);
        let _ = geometry_with_cache(&mut typed_fresh, &typed_fresh_frame, &style, width, height);
        let incremental = cache.model.as_ref().unwrap();
        let full = typed_fresh.model.as_ref().unwrap();
        assert_eq!(incremental.lines.len(), full.lines.len());
        for (left, right) in incremental.lines.iter().zip(&full.lines) {
            assert_eq!(left.top.to_bits(), right.top.to_bits());
            assert_eq!(left.height.to_bits(), right.height.to_bits());
            assert_eq!(left.wrapped_lines, right.wrapped_lines);
        }
    }

    #[test]
    fn checkbox_toggle_keeps_following_line_top_matching_full_rebuild() {
        let style = style();
        let base = "- [ ] task\nfollower";
        let toggled = "- [x] task\nfollower";
        let mut cache = NoteLayoutCache::default();
        let frame = render_frame(base, 0.0, 1);
        let _ = geometry_with_cache(&mut cache, &frame, &style, 250.0, 250.0);
        let old = cache.model.as_ref().unwrap().lines[0].height;
        assert!(
            old.fract() > 0.05,
            "test needs fractional line height: {old}"
        );
        let mut edit = render_frame(toggled, 0.0, 2);
        edit.edit = Some(NoteEdit {
            start_char: 3,
            removed_chars: 1,
            inserted_chars: 1,
        });
        let _ = geometry_with_cache(&mut cache, &edit, &style, 250.0, 250.0);
        assert_eq!(cache.test_full_builds(), 1);
        let incremental = cache.model.as_ref().unwrap();
        let mut fresh = NoteLayoutCache::default();
        let fresh_frame = render_frame(toggled, 0.0, 1);
        let _ = geometry_with_cache(&mut fresh, &fresh_frame, &style, 250.0, 250.0);
        let full = fresh.model.as_ref().unwrap();
        assert_eq!(
            incremental.lines[1].top.to_bits(),
            full.lines[1].top.to_bits()
        );
    }

    #[test]
    fn checkbox_left_stroke_is_not_clipped_at_viewport_edge() {
        let style = style();
        let mut cache = NoteLayoutCache::default();
        let frame = render_frame("- [ ] task", 0.0, 1);
        let surface = HeadlessSurface::render(RenderTarget::new(250.0, 120.0, 1.0), |canvas| {
            render_with_cache(canvas, &mut cache, &frame, &style, 250.0, 120.0);
        })
        .unwrap();
        let line = &cache.model.as_ref().unwrap().lines[0];
        let rect = checkbox_rect_for_line(line);
        let viewport = notes_viewport(&style, 250.0, 120.0);
        let x = (viewport.x + rect.x).floor() as i32 - 1;
        let y = (viewport.y + rect.y + rect.height / 2.0).floor() as i32;
        let mut alpha = 0u8;
        let stride = surface.stride() as usize;
        surface.flush();
        surface
            .with_data(|data| {
                alpha = data[y.max(0) as usize * stride + x.max(0) as usize * 4 + 3];
            })
            .unwrap();
        assert!(
            alpha > 0,
            "left checkbox stroke clipped at x={x}, alpha={alpha}"
        );
    }

    #[test]
    fn markdown_checkbox_and_link_hit_regions_map_back_to_raw_indices() {
        let style = style();
        let text = "- [ ] task";
        let (model, _, _) = build_model(text, &style, 234.0, None, None, 8, None);
        let line = &model.lines[0];
        let rect = checkbox_rect_for_line(line);
        let viewport = notes_viewport(&style, 250.0, 250.0);
        let hit = hit_test_point_in(
            &style,
            text,
            None,
            250.0,
            250.0,
            0.0,
            viewport.x + rect.x + rect.width / 2.0,
            viewport.y + rect.y + rect.height / 2.0,
        );
        assert_eq!(
            hit,
            Some(NoteHit::Checkbox {
                toggle_char: 3,
                checked: false,
                caret: 0
            })
        );
        let link_text = "see [docs](https://example.com) now";
        let mut found = None;
        for x in 8..240 {
            if let Some(NoteHit::Link { destination, caret }) =
                hit_test_point_in(&style, link_text, None, 250.0, 250.0, 0.0, x as f64, 15.0)
            {
                found = Some((destination, caret));
                break;
            }
        }
        let (destination, caret) = found.expect("link hit region");
        assert_eq!(destination, "https://example.com");
        assert!((4..=27).contains(&caret));
        let _ = build_model(link_text, &style, 234.0, None, None, 0, None);
    }

    #[test]
    fn fenced_code_suppresses_image_blocks_and_reveals_fence_markers() {
        let style = style();
        let (note, full_text, _, _) = image_note_fixture("fenced", 40, 20);
        let markdown = full_text
            .lines()
            .nth(1)
            .expect("image markdown line")
            .to_string();
        let fenced = format!("```\n{markdown}\n```");
        let (model, _, _) =
            build_model(&fenced, &style, 234.0, Some(note.as_path()), None, 0, None);
        assert!(model.lines[1].image.is_none());
        assert_eq!(model.lines[1].context_after, BlockContext { in_code: true });
        assert_eq!(model.lines[1].display.as_ref().unwrap().text, markdown);
        let (outside, _, _) = build_model(
            &markdown,
            &style,
            234.0,
            Some(note.as_path()),
            None,
            0,
            None,
        );
        assert!(outside.lines[0].image.is_some());
        let (revealed, _, _) =
            build_model(&fenced, &style, 234.0, Some(note.as_path()), None, 1, None);
        assert_eq!(revealed.lines[0].display.as_ref().unwrap().text, "```");
        let _ = std::fs::remove_dir_all(note.parent().unwrap());
    }

    #[test]
    fn block_state_change_invalidates_suffix_lines() {
        let style = style();
        let old = "alpha\n**bold**\ngamma";
        let new = "```\n**bold**\ngamma";
        let mut cache = NoteLayoutCache::default();
        let frame = render_frame(old, 0.0, 1);
        let _ = geometry_with_cache(&mut cache, &frame, &style, 250.0, 250.0);
        assert_eq!(cache.test_full_builds(), 1);
        assert_eq!(
            cache.model.as_ref().unwrap().lines[1]
                .display
                .as_ref()
                .unwrap()
                .text,
            "bold"
        );
        let mut edited = render_frame(new, 0.0, 2);
        edited.edit = Some(NoteEdit {
            start_char: 0,
            removed_chars: "alpha".chars().count(),
            inserted_chars: "```".chars().count(),
        });
        let _ = geometry_with_cache(&mut cache, &edited, &style, 250.0, 250.0);
        assert_eq!(
            cache.test_full_builds(),
            2,
            "fence edit reused stale suffix"
        );
        assert_eq!(
            cache.model.as_ref().unwrap().lines[1]
                .display
                .as_ref()
                .unwrap()
                .text,
            "**bold**"
        );
        assert!(
            cache.model.as_ref().unwrap().lines[1]
                .parsed
                .as_ref()
                .unwrap()
                .tokens
                .is_empty()
        );
    }

    #[test]
    fn repeated_frames_reuse_marker_layouts_and_plain_cursor_moves_do_not_remeasure() {
        let style = style();
        let target = RenderTarget::new(250.0, 250.0, 1.0);
        let mut cache = NoteLayoutCache::default();
        let list_frame = render_frame("- one\n- two\n1. three", 0.0, 1);
        let render = |cache: &mut NoteLayoutCache, frame: &RenderFrame<'_>| {
            HeadlessSurface::render(target, |canvas| {
                render_with_cache(canvas, cache, frame, &style, 250.0, 250.0);
            })
            .unwrap();
        };
        render(&mut cache, &list_frame);
        assert_eq!(cache.test_marker_builds(), 2, "bullet and ordered marker");
        render(&mut cache, &list_frame);
        render(&mut cache, &list_frame);
        assert_eq!(cache.test_marker_builds(), 2, "marker layouts rebuilt");

        let mut plain_cache = NoteLayoutCache::default();
        let plain = render_frame("plain words here\nanother plain line", 0.0, 1);
        let _ = geometry_with_cache(&mut plain_cache, &plain, &style, 250.0, 250.0);
        assert_eq!(plain_cache.test_full_builds(), 1);
        let misses_before = plain_cache.test_stats().3;
        let mut moved = render_frame("plain words here\nanother plain line", 0.0, 1);
        moved.cursor = 5;
        let _ = geometry_with_cache(&mut plain_cache, &moved, &style, 250.0, 250.0);
        assert_eq!(plain_cache.test_full_builds(), 1);
        assert_eq!(plain_cache.test_stats().3, misses_before);
        assert!(
            plain_cache.model.as_ref().unwrap().lines[0]
                .parsed
                .as_ref()
                .unwrap()
                .cells
                .is_empty()
        );
    }
}
