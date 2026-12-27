//! Deterministic layout and Cairo/Pango rendering for note windows.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use cairo::ImageSurface;
use tinshell_draw::{Canvas, CornerRadii, Frost, Paint, Rect, TextStyle, TextStyleWeight};
use tinshell_ui::image::paint_image;
use tinshell_ui::scroll::{
    SCROLLBAR_RIGHT_INSET, SCROLLBAR_THIN_WIDTH, ScrollState, Scrollbar, ScrollbarSpec,
    ScrollbarVisibility,
};
use tinshell_ui::{HeadlessSurface, RenderTarget, TextEditMenu, TextEditMenuState, UiError};

use crate::editor::NoteEditor;
use crate::images::{self, IMAGE_BLOCK_MARGIN};
use crate::style::NotesStyle;

/// Scrollbar track width in logical pixels.
pub const SCROLLBAR_WIDTH: f64 = SCROLLBAR_THIN_WIDTH;
/// Scrollbar corner radius in logical pixels.
pub const SCROLLBAR_RADIUS: f64 = 1.0;
/// Caret width in logical pixels.
pub const CARET_WIDTH: f64 = 1.0;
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

#[derive(Clone, Copy)]
struct LineMeasure {
    height: f64,
    wrapped_lines: usize,
    render_len: usize,
}

type LineKey = (usize, u64);

fn char_len(line: &str) -> usize {
    line.chars().count()
}

fn line_measure_key(bounded: &str) -> LineKey {
    let bytes = bounded.as_bytes();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64;
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let value = u64::from_le_bytes(chunk.try_into().expect("eight-byte chunk"));
        hash = (hash ^ value)
            .rotate_left(13)
            .wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &byte in chunks.remainder() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    (bytes.len(), hash)
}

struct LineMetric {
    start_byte: usize,
    end_byte: usize,
    start_char: usize,
    end_char: usize,
    top: f64,
    height: f64,
    render_len: usize,
    wrapped_lines: usize,
    image: Option<ImageLine>,
}

struct LayoutModel {
    lines: Vec<LineMetric>,
    content_height: f64,
    line_count: usize,
    line_height: f64,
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
    entries: VecDeque<(usize, tinshell_ui::pango::Layout)>,
    #[cfg(test)]
    builds: u64,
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

fn build_model(
    text: &str,
    style: &NotesStyle,
    wrap_width: f64,
    note_path: Option<&Path>,
    reuse: Option<&HashMap<LineKey, LineMeasure>>,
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
        loop {
            let end_byte = text[start_byte..]
                .find('\n')
                .map(|offset| start_byte + offset)
                .unwrap_or(text.len());
            let line = &text[start_byte..end_byte];
            let end_char = start_char + char_len(line);
            if let Some(meta) = images::resolve_image_line(note_path, line, start_char) {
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
                lines.push(LineMetric {
                    start_byte,
                    end_byte,
                    start_char,
                    end_char,
                    top,
                    height,
                    render_len: 0,
                    wrapped_lines: 1,
                    image: Some(ImageLine {
                        path: meta.path,
                        rect,
                        animated: meta.animated,
                    }),
                });
                top += height.round();
                line_count += 1;
            } else {
                let bounded = bounded_layout_line(line);
                let key = line_measure_key(&bounded);
                let measure = if let Some(found) = reuse.and_then(|map| map.get(&key).copied()) {
                    found
                } else {
                    measure_misses += 1;
                    let layout =
                        canvas.pango_layout_logical(&bounded, &text_style(style, wrap_width));
                    let height = canvas
                        .layout_metrics(&layout)
                        .logical_height
                        .max(line_height);
                    let wrapped_lines = layout.lines().len().max(1);
                    LineMeasure {
                        height,
                        wrapped_lines,
                        render_len: bounded.len(),
                    }
                };
                measures.insert(key, measure);
                lines.push(LineMetric {
                    start_byte,
                    end_byte,
                    start_char,
                    end_char,
                    top,
                    height: measure.height,
                    render_len: measure.render_len,
                    wrapped_lines: measure.wrapped_lines,
                    image: None,
                });
                top += measure.height.round();
                line_count += measure.wrapped_lines;
            }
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
    let old_region_height = model.lines[end_idx].top + model.lines[end_idx].height - old_start_top;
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
    let region_text = &text[old_start_byte..new_end_byte];
    let (new_lines, new_measures, region_height, region_wrapped, misses) =
        measure_canvas(|canvas| {
            let mut new_lines = Vec::new();
            let mut new_measures = Vec::new();
            let mut misses = 0usize;
            let mut start_byte = old_start_byte;
            let mut start_char = old_start_char;
            let mut top = old_start_top;
            let mut wrapped_total = 0usize;
            loop {
                let relative = start_byte.saturating_sub(old_start_byte);
                let end_byte = region_text[relative..]
                    .find('\n')
                    .map(|offset| start_byte + offset)
                    .unwrap_or(new_end_byte);
                let line = &text[start_byte..end_byte];
                let end_char = start_char + char_len(line);
                if let Some(meta) = images::resolve_image_line(note_path, line, start_char) {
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
                    new_lines.push(LineMetric {
                        start_byte,
                        end_byte,
                        start_char,
                        end_char,
                        top,
                        height,
                        render_len: 0,
                        wrapped_lines: 1,
                        image: Some(ImageLine {
                            path: meta.path,
                            rect,
                            animated: meta.animated,
                        }),
                    });
                    top += height.round();
                    wrapped_total += 1;
                } else {
                    let bounded = bounded_layout_line(line);
                    let key = line_measure_key(&bounded);
                    let measure = if let Some(found) = measures.get(&key).copied() {
                        found
                    } else {
                        misses += 1;
                        let layout =
                            canvas.pango_layout_logical(&bounded, &text_style(style, wrap_width));
                        let height = canvas
                            .layout_metrics(&layout)
                            .logical_height
                            .max(line_height);
                        LineMeasure {
                            height,
                            wrapped_lines: layout.lines().len().max(1),
                            render_len: bounded.len(),
                        }
                    };
                    new_measures.push((key, measure));
                    new_lines.push(LineMetric {
                        start_byte,
                        end_byte,
                        start_char,
                        end_char,
                        top,
                        height: measure.height,
                        render_len: measure.render_len,
                        wrapped_lines: measure.wrapped_lines,
                        image: None,
                    });
                    top += measure.height.round();
                    wrapped_total += measure.wrapped_lines;
                }
                if end_byte == new_end_byte {
                    break;
                }
                start_byte = end_byte + 1;
                start_char = end_char + 1;
            }
            (
                new_lines,
                new_measures,
                top - old_start_top,
                wrapped_total,
                misses,
            )
        });
    let last_new = new_lines.last()?;
    if last_new.end_byte != new_end_byte {
        return None;
    }
    if last_new.end_char as isize != old_end_char as isize + char_delta {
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
    for (key, measure) in new_measures {
        measures.insert(key, measure);
    }
    let bound = model.lines.len().saturating_mul(2).saturating_add(1024);
    if measures.len() > bound {
        measures.clear();
    }
    Some(misses)
}

impl NoteLayoutCache {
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
        let key = LayoutKey {
            revision,
            content_len: text.len(),
            content_hash: if revision.is_some() {
                0
            } else {
                fnv1a_str(text)
            },
            wrap_bits: wrap_width.to_bits(),
            style: style.clone(),
            note_path: note_path.map(Path::to_path_buf),
        };
        if self.key.as_ref() != Some(&key) {
            let geometry_changed = self.key.as_ref().is_none_or(|old| {
                old.wrap_bits != key.wrap_bits
                    || old.style != key.style
                    || old.note_path != key.note_path
            });
            let mut patched = None;
            if !geometry_changed
                && let (Some(old), Some(edit)) = (self.key.as_ref(), frame.edit)
                && old
                    .revision
                    .is_some_and(|revision| revision.wrapping_add(1) == key.revision.unwrap_or(0))
                && let Some(model) = self.model.as_mut()
            {
                let old_len = old.content_len;
                patched = patch_model(
                    model,
                    &mut self.measures,
                    text,
                    style,
                    wrap_width,
                    note_path,
                    old_len,
                    edit,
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
                let (model, measures, misses) =
                    build_model(text, style, wrap_width, note_path, reuse);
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
            self.key = Some(key);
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
    text: &str,
    style: &NotesStyle,
    wrap_width: f64,
    model: &LayoutModel,
    index: usize,
) -> tinshell_ui::pango::Layout {
    if let Some(position) = layouts.entries.iter().position(|(line, _)| *line == index) {
        let (_, layout) = layouts
            .entries
            .remove(position)
            .expect("position came from iter");
        let clone = layout.clone();
        layouts.entries.push_back((index, layout));
        return clone;
    }
    let (start_byte, end_byte) = {
        let line = &model.lines[index];
        (line.start_byte, line.end_byte)
    };
    let bounded = bounded_layout_line(&text[start_byte..end_byte]);
    let layout = canvas.pango_layout_logical(&bounded, &text_style(style, wrap_width));
    let cap = capacity.max(8);
    while layouts.entries.len() >= cap {
        layouts.entries.pop_front();
    }
    layouts.entries.push_back((index, layout.clone()));
    #[cfg(test)]
    {
        layouts.builds += 1;
    }
    layout
}

fn char_in_line_to_byte(line: &str, local_char: usize, render_len: usize) -> usize {
    if local_char == 0 {
        return 0;
    }
    for (count, (index, _)) in line.char_indices().enumerate() {
        if count == local_char {
            return index.min(render_len);
        }
        if index >= render_len {
            return render_len;
        }
    }
    line.len().min(render_len)
}

fn byte_in_line_to_char(line: &str, byte: usize, render_len: usize) -> usize {
    let mut clamped = byte.min(line.len()).min(render_len);
    while clamped > 0 && !line.is_char_boundary(clamped) {
        clamped -= 1;
    }
    line[..clamped].chars().count()
}

/// Pointer hit result for a note viewport point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteHit {
    Caret(usize),
    Image { start: usize, end: usize },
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
        let line_text = &frame.text[line.start_byte..line.end_byte];
        let seg_start = char_in_line_to_byte(line_text, local_start_char, line.render_len) as i32;
        let seg_end = char_in_line_to_byte(line_text, local_end_char, line.render_len) as i32;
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
            let x_start = f64::from(start_pos.x()) / scale;
            let mut x_end = f64::from(last_pos.x() + last_pos.width()) / scale;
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
    let line_text = &frame.text[line.start_byte..line.end_byte];
    let local_char = cursor_char
        .saturating_sub(line.start_char)
        .min(line.end_char - line.start_char);
    let local_byte =
        char_in_line_to_byte(line_text, local_char, line.render_len).min(line.render_len);
    let layout = ensure_layout(
        layouts, layout_cap, canvas, frame.text, style, wrap_width, model, index,
    );
    let pos = layout.index_to_pos(local_byte as i32);
    let x = f64::from(pos.x()) / scale;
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
        caret_blink_alpha(frame.now_ms, frame.blink_origin_ms)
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
        let (current_visual, x) = if line.image.is_some() {
            (0usize, 0.0)
        } else {
            let line_text = &frame.text[line.start_byte..line.end_byte];
            let local_char = frame
                .cursor
                .saturating_sub(line.start_char)
                .min(line.end_char - line.start_char);
            let local_byte =
                char_in_line_to_byte(line_text, local_char, line.render_len).min(line.render_len);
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
            (visual, f64::from(pos.x()))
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
        let target_text = &frame.text[target_line.start_byte..target_line.end_byte];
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
        let (_inside, index, trailing) = target_layout.xy_to_index(x.round() as i32, target_y);
        let mut local =
            byte_in_line_to_char(target_text, index.max(0) as usize, target_line.render_len)
                .min(target_line.render_len);
        let local_byte = char_in_line_to_byte(target_text, local, target_line.render_len);
        let mut local_byte = local_byte;
        if trailing != 0 {
            let advanced = advance_trailing(target_text, local_byte, true);
            local_byte = advanced.min(target_line.render_len);
        }
        local = byte_in_line_to_char(target_text, local_byte, target_line.render_len)
            .min(target_line.render_len);
        let target_start_char =
            byte_in_line_to_char(target_text, target_start, target_line.render_len);
        let target_end_char = byte_in_line_to_char(
            target_text,
            target_start.saturating_add(target_len),
            target_line.render_len,
        );
        let local_char = local.clamp(target_start_char, target_end_char.max(target_start_char));
        Some(target_line.start_char + local_char)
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
        let scale = f64::from(tinshell_ui::pango::SCALE);
        let rel_y = ((local_y - line.top).max(0.0) * scale) as i32;
        let rel_x = (local_x * scale) as i32;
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
        let line_text = &frame.text[line.start_byte..line.end_byte];
        let mut local_byte =
            byte_in_line_to_char(line_text, hit_index.max(0) as usize, line.render_len)
                .min(line.render_len);
        local_byte = char_in_line_to_byte(line_text, local_byte, line.render_len);
        local_byte = advance_trailing(line_text, local_byte, trailing != 0).min(line.render_len);
        let local_char = byte_in_line_to_char(line_text, local_byte, line.render_len);
        Some(NoteHit::Caret(line.start_char + local_char))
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

fn render_with_cache(
    canvas: &Canvas,
    cache: &mut NoteLayoutCache,
    frame: &RenderFrame<'_>,
    style: &NotesStyle,
    width: f64,
    height: f64,
) -> NoteRenderGeometry {
    if frame.restoring {
        let geometry = hidden_restoring_geometry(frame, style, width, height);
        canvas.fill_rounded_rect(
            geometry.card,
            CornerRadii::uniform(style.panel_radius),
            style.card,
        );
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
    canvas.fill_rounded_rect(
        geometry.card,
        CornerRadii::uniform(style.panel_radius),
        style.card,
    );
    if geometry.pad_opacity <= 0.0
        || geometry.viewport.width <= 0.0
        || geometry.viewport.height <= 0.0
    {
        if let Some(menu) = &menu_layout {
            menu.draw(canvas);
        }
        return geometry;
    }
    let content_radius = content_clip_radius(style);
    let mut draw_content = |group: &Canvas| {
        let context = group.context();
        let _ = context.save();
        context.new_path();
        group.rounded_rect_path(viewport, CornerRadii::uniform(content_radius));
        context.clip();
        let (model, layouts, cap) =
            cache_parts(cache, frame, style, viewport.width, viewport.height);
        let visible = model.visible_range(geometry.scroll, viewport.height, 2.0);
        for index in visible {
            let line = &model.lines[index];
            if let Some(image) = &line.image {
                let surface = if image.animated {
                    frame
                        .editor
                        .and_then(|editor| editor.animated_image_surface(&image.path))
                } else {
                    None
                }
                .or_else(|| images::load_image(&image.path).ok());
                if let Some(surface) = surface {
                    let dest = Rect::new(
                        viewport.x + image.rect.x,
                        viewport.y + image.rect.y - geometry.scroll,
                        image.rect.width,
                        image.rect.height,
                    );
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
                group.draw_layout(viewport.x, viewport.y + line.top - geometry.scroll, &layout);
            }
        }
        if !geometry.selection.is_empty() {
            for rect in &geometry.selection {
                draw_selection(group, *rect, style.selection);
            }
        }
        if let Some(caret) = geometry.caret {
            draw_caret(group, caret, style, geometry.caret_opacity);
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
    let frame = RenderFrame::from_editor(editor, now_ms);
    HeadlessSurface::render(target, |canvas| {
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
}
