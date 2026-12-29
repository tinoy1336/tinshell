//! Layout model, line measurement and incremental layout cache.

use super::*;

pub(crate) struct ImageLine {
    pub(crate) path: PathBuf,
    pub(crate) rect: Rect,
    pub(crate) animated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum LineMarker {
    None,
    Bullet,
    Ordered(u32),
    Checkbox { checked: bool },
    QuoteBar { level: usize },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LineSpec {
    pub(crate) indent: f64,
    pub(crate) wrap_width: f64,
    pub(crate) scale: f64,
    pub(crate) bold_base: bool,
    pub(crate) code: bool,
    pub(crate) quote: bool,
    pub(crate) marker: LineMarker,
    pub(crate) marker_hidden: bool,
    pub(crate) marker_x: f64,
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

pub(crate) const LIST_INDENT_PX: f64 = 18.0;
pub(crate) const LIST_LEVEL_PX: f64 = 12.0;
pub(crate) const CHECKBOX_SIZE: f64 = 12.0;
pub(crate) const CHECKBOX_X_INSET: f64 = 1.0;

pub(crate) fn heading_scale(level: u8) -> f64 {
    match level {
        1 => 1.6,
        2 => 1.4,
        3 => 1.22,
        4 => 1.12,
        5 => 1.06,
        _ => 1.0,
    }
}

pub(crate) fn line_spec(
    display: Option<&DisplayLine>,
    block: BlockKind,
    wrap_width: f64,
) -> LineSpec {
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
pub(crate) struct LineMeasure {
    pub(crate) height: f64,
    pub(crate) first_line_height: f64,
    pub(crate) wrapped_lines: usize,
}

pub(crate) type LineKey = (usize, u64);

pub(crate) fn char_len(line: &str) -> usize {
    line.chars().count()
}

pub(crate) fn fnv_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    hash ^= bytes.len() as u64;
    for &byte in bytes {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn fnv_u64(hash: u64, value: u64) -> u64 {
    fnv_bytes(hash, &value.to_le_bytes())
}

pub(crate) fn block_hash(block: BlockKind) -> u64 {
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

pub(crate) fn line_projection_key(
    display: &DisplayLine,
    reveal: &LineReveal,
    spec: &LineSpec,
) -> LineKey {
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

pub(crate) struct LineMetric {
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) start_char: usize,
    pub(crate) end_char: usize,
    pub(crate) top: f64,
    pub(crate) height: f64,
    pub(crate) first_line_height: f64,
    pub(crate) render_raw_len: usize,
    pub(crate) wrapped_lines: usize,
    pub(crate) image: Option<ImageLine>,
    pub(crate) parsed: Option<ParsedLine>,
    pub(crate) reveal: LineReveal,
    pub(crate) display: Option<DisplayLine>,
    pub(crate) spec: LineSpec,
    pub(crate) layout_hash: u64,
    pub(crate) context_after: BlockContext,
}

pub(crate) struct LayoutModel {
    pub(crate) lines: Vec<LineMetric>,
    pub(crate) content_height: f64,
    pub(crate) line_count: usize,
    pub(crate) line_height: f64,
    pub(crate) view_cursor: usize,
    pub(crate) view_selection: Option<(usize, usize)>,
}

impl LayoutModel {
    pub(crate) fn line_for_char(&self, char_index: usize) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        self.lines
            .partition_point(|line| line.end_char < char_index)
            .min(self.lines.len() - 1)
    }

    pub(crate) fn visible_range(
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
pub(crate) struct LayoutKey {
    pub(crate) revision: Option<u64>,
    pub(crate) content_len: usize,
    pub(crate) content_hash: u64,
    pub(crate) wrap_bits: u64,
    pub(crate) style: NotesStyle,
    pub(crate) note_path: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct LayoutLru {
    pub(crate) entries: VecDeque<(usize, u64, tinshell_ui::pango::Layout)>,
    pub(crate) markers: HashMap<LineMarker, tinshell_ui::pango::Layout>,
    #[cfg(test)]
    pub(crate) builds: u64,
    #[cfg(test)]
    pub(crate) marker_builds: u64,
}

impl LayoutLru {
    pub(crate) fn marker_layout(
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
    pub(crate) key: Option<LayoutKey>,
    pub(crate) model: Option<LayoutModel>,
    pub(crate) measures: HashMap<LineKey, LineMeasure>,
    pub(crate) layouts: LayoutLru,
    #[cfg(test)]
    pub(crate) measure_misses: usize,
    #[cfg(test)]
    pub(crate) full_builds: u64,
}

pub(crate) fn fnv1a_str(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub(crate) fn layout_capacity(viewport_height: f64, line_height: f64) -> usize {
    let visible =
        ((viewport_height.max(1.0) / line_height.max(1.0)).ceil() as usize).saturating_add(8);
    visible.saturating_mul(4).clamp(64, 512)
}

pub(crate) fn line_text_style(style: &NotesStyle, spec: &LineSpec) -> TextStyle {
    let colour = if spec.code {
        code_colour(style)
    } else if spec.quote {
        quote_colour(style)
    } else {
        style.text
    };
    let mut text_style = TextStyle::new(style.font_size * spec.scale, colour).with_ligatures();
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

pub(crate) fn link_colour(style: &NotesStyle) -> Paint {
    style.caret
}

pub(crate) fn code_colour(style: &NotesStyle) -> Paint {
    Paint::from_rgb8(210, 190, 150, style.text.a)
}

pub(crate) fn quote_colour(style: &NotesStyle) -> Paint {
    style.text.with_alpha(style.text.a * 0.72)
}

pub(crate) fn line_text_spans(
    display: &DisplayLine,
    style: &NotesStyle,
    spec: &LineSpec,
) -> Vec<TextSpan> {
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

pub(crate) fn build_line_layout(
    canvas: &Canvas,
    display: &DisplayLine,
    style: &NotesStyle,
    spec: &LineSpec,
) -> tinshell_ui::pango::Layout {
    let base = line_text_style(style, spec);
    let spans = line_text_spans(display, style, spec);
    canvas.pango_layout_attributed_logical(&display.text, &base, &spans)
}

pub(crate) struct DisplayLineInput<'a> {
    pub(crate) display: &'a DisplayLine,
    pub(crate) reveal: &'a LineReveal,
    pub(crate) spec: &'a LineSpec,
    pub(crate) style: &'a NotesStyle,
    pub(crate) natural_line_height: f64,
}

pub(crate) struct MeasureSink<'a> {
    pub(crate) measures: &'a mut HashMap<LineKey, LineMeasure>,
    pub(crate) misses: &'a mut usize,
    pub(crate) reuse: Option<&'a HashMap<LineKey, LineMeasure>>,
}

pub(crate) fn measure_display_line(
    canvas: &Canvas,
    input: DisplayLineInput<'_>,
    sink: MeasureSink<'_>,
) -> (LineMeasure, u64) {
    let DisplayLineInput {
        display,
        reveal,
        spec,
        style,
        natural_line_height,
    } = input;
    let MeasureSink {
        measures,
        misses,
        reuse,
    } = sink;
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

pub(crate) struct ImageLineSpec {
    pub(crate) meta: images::ResolvedImageMeta,
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) start_char: usize,
    pub(crate) end_char: usize,
    pub(crate) top: f64,
    pub(crate) wrap_width: f64,
    pub(crate) context_after: BlockContext,
}

pub(crate) fn image_line_metric(spec: ImageLineSpec) -> LineMetric {
    let ImageLineSpec {
        meta,
        start_byte,
        end_byte,
        start_char,
        end_char,
        top,
        wrap_width,
        context_after,
    } = spec;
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

pub(crate) fn build_model(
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
                let metric = image_line_metric(ImageLineSpec {
                    meta,
                    start_byte,
                    end_byte,
                    start_char,
                    end_char,
                    top,
                    wrap_width,
                    context_after,
                });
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
                DisplayLineInput {
                    display: &display,
                    reveal: &reveal,
                    spec: &spec,
                    style,
                    natural_line_height: line_height,
                },
                MeasureSink {
                    measures: &mut measures,
                    misses: &mut measure_misses,
                    reuse,
                },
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

pub(crate) struct PatchRegion {
    pub(crate) start_idx: usize,
    pub(crate) end_idx: usize,
    pub(crate) old_start_byte: usize,
    pub(crate) old_start_char: usize,
    pub(crate) old_end_char: usize,
    pub(crate) old_start_top: f64,
    pub(crate) old_region_height: f64,
    pub(crate) old_affected_wrapped: usize,
    pub(crate) byte_delta: isize,
    pub(crate) char_delta: isize,
    pub(crate) new_end_byte: usize,
    pub(crate) start_block_context: BlockContext,
    pub(crate) old_end_context: BlockContext,
}

pub(crate) fn resolve_patch_region(
    model: &LayoutModel,
    text: &str,
    old_len: usize,
    edit: NoteEdit,
) -> Option<PatchRegion> {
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
    let start_block_context = if start_idx == 0 {
        BlockContext::default()
    } else {
        model.lines[start_idx - 1].context_after
    };
    let old_end_context = model.lines[end_idx].context_after;
    Some(PatchRegion {
        start_idx,
        end_idx,
        old_start_byte,
        old_start_char,
        old_end_char,
        old_start_top,
        old_region_height,
        old_affected_wrapped,
        byte_delta,
        char_delta,
        new_end_byte,
        start_block_context,
        old_end_context,
    })
}

pub(crate) struct PatchMeasureInput<'a> {
    pub(crate) canvas: &'a Canvas<'a>,
    pub(crate) text: &'a str,
    pub(crate) style: &'a NotesStyle,
    pub(crate) wrap_width: f64,
    pub(crate) note_path: Option<&'a Path>,
    pub(crate) region: &'a PatchRegion,
    pub(crate) line_height: f64,
    pub(crate) cursor: usize,
    pub(crate) selection: Option<(usize, usize)>,
}

pub(crate) fn measure_patch_region(
    input: PatchMeasureInput<'_>,
    measures: &mut HashMap<LineKey, LineMeasure>,
) -> (Vec<LineMetric>, f64, usize, usize) {
    let PatchMeasureInput {
        canvas,
        text,
        style,
        wrap_width,
        note_path,
        region,
        line_height,
        cursor,
        selection,
    } = input;
    let region_text = &text[region.old_start_byte..region.new_end_byte];
    let mut new_lines: Vec<LineMetric> = Vec::new();
    let mut misses = 0usize;
    let mut start_byte = region.old_start_byte;
    let mut start_char = region.old_start_char;
    let mut top = region.old_start_top;
    let mut wrapped_total = 0usize;
    let mut block_context = region.start_block_context;
    loop {
        let relative = start_byte.saturating_sub(region.old_start_byte);
        let end_byte = region_text[relative..]
            .find('\n')
            .map(|offset| start_byte + offset)
            .unwrap_or(region.new_end_byte);
        let line = &text[start_byte..end_byte];
        let end_char = start_char + char_len(line);
        let bounded = bounded_layout_line(line);
        let parsed = ParsedLine::parse(&bounded, block_context);
        let context_after = parsed.context_after;
        if parsed.block == BlockKind::Image
            && let Some(meta) = images::resolve_image_line(note_path, line, start_char)
        {
            let metric = image_line_metric(ImageLineSpec {
                meta,
                start_byte,
                end_byte,
                start_char,
                end_char,
                top,
                wrap_width,
                context_after,
            });
            top += metric.height.round();
            wrapped_total += 1;
            new_lines.push(metric);
            block_context = context_after;
            if end_byte == region.new_end_byte {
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
            DisplayLineInput {
                display: &display,
                reveal: &reveal,
                spec: &spec,
                style,
                natural_line_height: line_height,
            },
            MeasureSink {
                measures,
                misses: &mut misses,
                reuse: None,
            },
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
        if end_byte == region.new_end_byte {
            break;
        }
        start_byte = end_byte + 1;
        start_char = end_char + 1;
    }
    (new_lines, top - region.old_start_top, wrapped_total, misses)
}

pub(crate) struct PatchModelInput<'a> {
    pub(crate) model: &'a mut LayoutModel,
    pub(crate) measures: &'a mut HashMap<LineKey, LineMeasure>,
    pub(crate) text: &'a str,
    pub(crate) style: &'a NotesStyle,
    pub(crate) wrap_width: f64,
    pub(crate) note_path: Option<&'a Path>,
    pub(crate) old_len: usize,
    pub(crate) edit: NoteEdit,
    pub(crate) cursor: usize,
    pub(crate) selection: Option<(usize, usize)>,
}

pub(crate) fn patch_model(input: PatchModelInput<'_>) -> Option<usize> {
    let PatchModelInput {
        model,
        measures,
        text,
        style,
        wrap_width,
        note_path,
        old_len,
        edit,
        cursor,
        selection,
    } = input;
    let region = resolve_patch_region(model, text, old_len, edit)?;
    let line_height = model.line_height;
    let (new_lines, region_height, region_wrapped, misses) = measure_canvas(|canvas| {
        measure_patch_region(
            PatchMeasureInput {
                canvas,
                text,
                style,
                wrap_width,
                note_path,
                region: &region,
                line_height,
                cursor,
                selection,
            },
            measures,
        )
    });
    let last_new = new_lines.last()?;
    if last_new.end_byte != region.new_end_byte {
        return None;
    }
    if last_new.end_char as isize != region.old_end_char as isize + region.char_delta {
        return None;
    }
    if last_new.context_after != region.old_end_context {
        return None;
    }
    let height_delta = region_height - region.old_region_height;
    let suffix = model.lines.split_off(region.end_idx + 1);
    model.lines.truncate(region.start_idx);
    model.lines.extend(new_lines);
    for mut line in suffix {
        line.start_byte = (line.start_byte as isize + region.byte_delta) as usize;
        line.end_byte = (line.end_byte as isize + region.byte_delta) as usize;
        line.start_char = (line.start_char as isize + region.char_delta) as usize;
        line.end_char = (line.end_char as isize + region.char_delta) as usize;
        line.top += height_delta;
        if let Some(image) = line.image.as_mut() {
            image.rect.y += height_delta;
        }
        model.lines.push(line);
    }
    model.line_count = (model.line_count as isize + region_wrapped as isize
        - region.old_affected_wrapped as isize)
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

pub(crate) fn update_reveals(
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
                    DisplayLineInput {
                        display: &display,
                        reveal: &reveal,
                        spec: &spec,
                        style,
                        natural_line_height: line_height,
                    },
                    MeasureSink {
                        measures,
                        misses: &mut misses,
                        reuse: None,
                    },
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
    pub(crate) text_len: usize,
    pub(crate) wrap_width: f64,
    pub(crate) style: NotesStyle,
    pub(crate) note_path: PathBuf,
    pub(crate) model: LayoutModel,
    pub(crate) measures: HashMap<LineKey, LineMeasure>,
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

    pub(crate) fn sync(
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
                patched = patch_model(PatchModelInput {
                    model,
                    measures: &mut self.measures,
                    text,
                    style,
                    wrap_width,
                    note_path,
                    old_len: old_content_len,
                    edit,
                    cursor: frame.cursor,
                    selection: frame.selection,
                });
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

pub(crate) fn cache_parts<'a>(
    cache: &'a mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    wrap_width: f64,
    viewport_height: f64,
) -> Option<(&'a LayoutModel, &'a mut LayoutLru, usize)> {
    let cap = cache.sync(frame, style, wrap_width, viewport_height);
    let NoteLayoutCache { model, layouts, .. } = cache;
    let model = model.as_ref()?;
    Some((model, layouts, cap))
}

fn empty_line_layout(canvas: &Canvas, style: &NotesStyle) -> tinshell_ui::pango::Layout {
    canvas.pango_layout_logical("", &line_text_style(style, &LineSpec::default()))
}

pub(crate) fn ensure_layout(
    layouts: &mut LayoutLru,
    capacity: usize,
    canvas: &Canvas,
    style: &NotesStyle,
    model: &LayoutModel,
    index: usize,
) -> tinshell_ui::pango::Layout {
    let Some(line) = model.lines.get(index) else {
        return empty_line_layout(canvas, style);
    };
    let hash = line.layout_hash;
    if let Some(position) = layouts
        .entries
        .iter()
        .position(|(line_index, layout_hash, _)| *line_index == index && *layout_hash == hash)
        && let Some((_, _, layout)) = layouts.entries.remove(position)
    {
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
    let Some(display) = line.display.as_ref() else {
        return empty_line_layout(canvas, style);
    };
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

pub(crate) fn display_char_to_byte(text: &str, char_index: usize) -> usize {
    if char_index == 0 {
        return 0;
    }
    text.char_indices()
        .nth(char_index)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

pub(crate) fn display_byte_to_char(text: &str, byte: usize) -> usize {
    let mut clamped = byte.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    text[..clamped].chars().count()
}

pub(crate) fn raw_to_display_local(line: &LineMetric, local_raw_char: usize) -> usize {
    let Some(display) = line.display.as_ref() else {
        return 0;
    };
    display.raw_to_display(local_raw_char.min(display.raw_char_len))
}

pub(crate) fn display_to_raw_local(line: &LineMetric, display_char: usize) -> usize {
    let Some(display) = line.display.as_ref() else {
        return 0;
    };
    display
        .display_to_raw(display_char.min(display.display_char_len()))
        .min(display.raw_char_len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_without_display(image: Option<ImageLine>) -> LineMetric {
        LineMetric {
            start_byte: 0,
            end_byte: 4,
            start_char: 0,
            end_char: 4,
            top: 0.0,
            height: 18.0,
            first_line_height: 18.0,
            render_raw_len: 4,
            wrapped_lines: 1,
            image,
            parsed: None,
            reveal: LineReveal::default(),
            display: None,
            spec: LineSpec::default(),
            layout_hash: 0,
            context_after: BlockContext::default(),
        }
    }

    fn model_with_line(line: LineMetric) -> LayoutModel {
        LayoutModel {
            lines: vec![line],
            content_height: 18.0,
            line_count: 1,
            line_height: 18.0,
            view_cursor: 0,
            view_selection: None,
        }
    }

    #[test]
    fn ensure_layout_uses_empty_layout_for_missing_lines_and_display() {
        let style = NotesStyle::default();
        let mut layouts = LayoutLru::default();
        measure_canvas(|canvas| {
            let empty_model = LayoutModel {
                lines: Vec::new(),
                content_height: 18.0,
                line_count: 0,
                line_height: 18.0,
                view_cursor: 0,
                view_selection: None,
            };
            let missing = ensure_layout(&mut layouts, 64, canvas, &style, &empty_model, 0);
            assert!(missing.lines().iter().all(|line| line.length() == 0));
            assert!(layouts.entries.is_empty());

            let image_model = model_with_line(line_without_display(Some(ImageLine {
                path: PathBuf::from("pic.png"),
                rect: Rect::new(0.0, 0.0, 10.0, 10.0),
                animated: false,
            })));
            let image = ensure_layout(&mut layouts, 64, canvas, &style, &image_model, 0);
            assert!(image.lines().iter().all(|line| line.length() == 0));
            assert!(layouts.entries.is_empty());

            let text_model = model_with_line(line_without_display(None));
            let text = ensure_layout(&mut layouts, 64, canvas, &style, &text_model, 0);
            assert!(text.lines().iter().all(|line| line.length() == 0));
            assert!(layouts.entries.is_empty());
        });
    }
}
