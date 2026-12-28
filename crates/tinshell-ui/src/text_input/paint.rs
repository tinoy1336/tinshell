//! Single-line input caret, selection and field painting.
use super::*;

/// Shared caret width for single-line editable text fields.
pub const ENTRY_CARET_WIDTH: f64 = 1.5;

/// Shared pulsing caret state for single-line editable text fields, using the
/// same GTK blink timeline as Notes and Launcher.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct TextCaretPulse {
    origin_ms: Option<u64>,
}

impl TextCaretPulse {
    /// Restart the caret pulse from `now_ms` after focus or edit input.
    pub fn touch(&mut self, now_ms: u64) {
        self.origin_ms = Some(now_ms);
    }

    pub fn clear(&mut self) {
        self.origin_ms = None;
    }

    pub fn origin_ms(&self) -> Option<u64> {
        self.origin_ms
    }

    /// Caret alpha at `now_ms`; one while no pulse origin was recorded.
    pub fn opacity(&self, now_ms: u64) -> f64 {
        self.origin_ms
            .map(|origin| tinshell_draw::caret::blink_alpha(now_ms, origin))
            .unwrap_or(1.0)
    }

    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.origin_ms
            .and_then(|origin| tinshell_draw::caret::next_deadline(now_ms, origin))
    }

    /// True while the caret timeline can still schedule another frame.
    pub fn is_animating(&self, now_ms: u64) -> bool {
        self.next_deadline_ms(now_ms).is_some()
    }
}

#[cfg(test)]
mod caret_pulse_tests {
    use super::*;

    #[test]
    fn shared_input_style_keeps_ligatures_off_even_on_prose_style() {
        let base = TextStyle::new(14.0, tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0));
        assert!(!base.ligatures);
        assert!(!input_text_style(&base).ligatures);
        let prose = base.with_ligatures();
        assert!(prose.ligatures);
        assert!(!input_text_style(&prose).ligatures);
    }

    #[test]
    fn shared_input_paint_disables_contextual_ligatures() {
        let (_surface, cr) = Canvas::new_surface(1, 1).unwrap();
        let canvas = Canvas::new(&cr);
        let mut prose =
            TextStyle::new(14.0, tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0)).with_ligatures();
        prose.family = "JetBrainsMono Nerd Font".to_string();
        let field = input_text_style(&prose);
        let glyphs = |style: &TextStyle| -> Vec<u32> {
            canvas
                .pango_layout_logical("->", style)
                .lines()
                .iter()
                .flat_map(|line| line.runs())
                .flat_map(|run| {
                    run.glyph_string()
                        .glyph_info()
                        .iter()
                        .map(|info| info.glyph())
                        .collect::<Vec<u32>>()
                })
                .collect()
        };
        assert_eq!(glyphs(&field).len(), 2);
        assert_ne!(
            glyphs(&field),
            glyphs(&prose),
            "input field style must disable calt ligatures on the paint style"
        );
    }

    #[test]
    fn caret_pulse_timeline_matches_notes_blink_and_rearms_across_cycles() {
        let mut pulse = TextCaretPulse::default();
        assert_eq!(pulse.opacity(0), 1.0);
        assert_eq!(pulse.next_deadline_ms(0), None);
        pulse.touch(0);
        for (now, expected) in [
            (0, 1.0),
            (899, 1.0),
            (1050, 0.5),
            (1200, 0.0),
            (1650, 0.5),
            (1800, 1.0),
        ] {
            assert_eq!(
                pulse.opacity(now),
                tinshell_draw::caret::blink_alpha(now, 0)
            );
            assert!((pulse.opacity(now) - expected).abs() < 1e-6, "at {now}");
        }
        let mut deadline = pulse.next_deadline_ms(0).unwrap();
        let mut samples = Vec::new();
        for _ in 0..1000 {
            assert!(deadline <= 10_000);
            samples.push(deadline);
            let Some(next) = pulse.next_deadline_ms(deadline) else {
                break;
            };
            deadline = next;
        }
        assert!(*samples.last().unwrap() <= 10_000);
        assert!(samples.windows(2).all(|pair| pair[1] > pair[0]));
        assert!(samples.contains(&900));
        assert!(samples.contains(&2100));
        assert!(pulse.is_animating(5_000));
        assert_eq!(pulse.next_deadline_ms(10_000), None);
        pulse.touch(4_000);
        assert_eq!(pulse.opacity(4_000), 1.0);
        assert_eq!(pulse.next_deadline_ms(4_000), Some(4_900));
        pulse.clear();
        assert_eq!(pulse.opacity(4_000), 1.0);
        assert_eq!(pulse.next_deadline_ms(4_000), None);
    }
}

/// Shared pointer cursor role for editable text inputs.
pub const fn text_input_cursor() -> CursorRole {
    CursorRole::Text
}

/// Shared single-line field style: OpenType ligatures stay off while typing.
pub fn input_text_style(style: &TextStyle) -> TextStyle {
    style.clone().without_ligatures()
}

/// Shared cursor role for an editable text input rectangle.
pub fn text_input_cursor_at(rect: Rect, x: f64, y: f64) -> CursorRole {
    if x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom() {
        text_input_cursor()
    } else {
        CursorRole::Default
    }
}

/// Painted text geometry and styling for one single-line field overlay.
#[derive(Debug, Clone, Copy)]
pub struct TextCaretSpec<'a> {
    /// Text as painted, including mask glyphs; empty for a placeholder-only field.
    pub text: &'a str,
    /// Pango style used to paint `text`.
    pub style: &'a TextStyle,
    /// Text viewport; selection and caret are clipped to this rectangle.
    pub inner: Rect,
    /// Cursor position in character indices.
    pub cursor: usize,
    /// Selection endpoints in character indices, in any order.
    pub selection: Option<(usize, usize)>,
    /// Horizontal scroll offset; text is painted at `inner.x - scroll`.
    pub scroll: f64,
    /// True when the field owns keyboard focus.
    pub focused: bool,
    /// Blink phase; false hides the caret while focused.
    pub caret_visible: bool,
    /// Caret colour.
    pub caret_colour: Paint,
    /// Selection highlight colour.
    pub selection_colour: Paint,
}

/// Shared paint configuration for one single-line editable text field.
/// Callers own border/background chrome; this paints placeholder or text,
/// scroll offset, selection fill and caret through the shared caret spec.
pub struct TextFieldPaint<'a> {
    pub text_style: &'a TextStyle,
    pub inner: Rect,
    pub placeholder: Option<&'a str>,
    pub placeholder_colour: Paint,
    pub focused: bool,
    pub caret_visible: bool,
    /// Pulsing caret opacity in 0..=1; 1 paints a solid caret.
    pub caret_opacity: f64,
    pub caret_colour: Paint,
    pub selection_colour: Paint,
}

/// Paint one single-line text field's text, placeholder, selection and caret
/// using the shared text input and caret primitives. Returns the scroll clamp.
pub fn draw_text_input(canvas: &Canvas, input: &TextInput, paint: &TextFieldPaint<'_>) -> f64 {
    let field_style = input_text_style(paint.text_style);
    let style = &field_style;
    let display = input.visible_text();
    let text = display.as_str();
    if input.text().is_empty() {
        if let Some(hint) = paint.placeholder {
            let mut hint_style = style.clone();
            hint_style.colour = paint.placeholder_colour;
            let hint_layout = canvas.pango_layout_logical(hint, &hint_style);
            let hint_metrics = canvas.layout_metrics(&hint_layout);
            let y = paint.inner.y
                + ((paint.inner.height - hint_metrics.logical_height.ceil()) * 0.5).floor();
            let cr = canvas.context();
            let _ = cr.save();
            cr.rectangle(
                paint.inner.x,
                paint.inner.y,
                paint.inner.width,
                paint.inner.height,
            );
            cr.clip();
            if y.fract() == 0.0 {
                canvas.draw_layout_clipped(
                    paint.inner.x,
                    y,
                    tinshell_draw::Rect::new(-1000.0, y + hint_metrics.ink_y + 0.2, 4000.0, 4000.0),
                    &hint_layout,
                );
            } else {
                canvas.draw_layout(paint.inner.x, y, &hint_layout);
            }
            let _ = cr.restore();
        }
        draw_text_caret_and_selection_with_opacity(
            canvas,
            &TextCaretSpec {
                text: "",
                style,
                inner: paint.inner,
                cursor: 0,
                selection: None,
                scroll: 0.0,
                focused: paint.focused,
                caret_visible: paint.caret_visible,
                caret_colour: paint.caret_colour,
                selection_colour: paint.selection_colour,
            },
            paint.caret_opacity,
        );
        return 0.0;
    }
    let layout = canvas.pango_layout_logical(text, style);
    let metrics = canvas.layout_metrics(&layout);
    let cursor = input.cursor();
    let scroll = input.scroll_offset(canvas, paint.inner.width, style);
    let line_height = metrics.logical_height.ceil().max(1.0);
    let y = paint.inner.y + ((paint.inner.height - line_height) * 0.5).floor();
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        paint.inner.x,
        paint.inner.y,
        paint.inner.width,
        paint.inner.height,
    );
    cr.clip();
    if y.fract() == 0.0 {
        canvas.draw_layout_clipped(
            paint.inner.x - scroll,
            y,
            tinshell_draw::Rect::new(-1000.0, y + metrics.ink_y + 0.25, 4000.0, 4000.0),
            &layout,
        );
    } else {
        canvas.draw_layout(paint.inner.x - scroll, y, &layout);
    }
    draw_text_caret_and_selection_with_opacity(
        canvas,
        &TextCaretSpec {
            text,
            style,
            inner: paint.inner,
            cursor,
            selection: input.selection(),
            scroll,
            focused: paint.focused,
            caret_visible: paint.caret_visible,
            caret_colour: paint.caret_colour,
            selection_colour: paint.selection_colour,
        },
        paint.caret_opacity,
    );
    let _ = cr.restore();
    scroll
}

/// Draw the focused selection or caret for a single-line text field.
/// Selection suppresses the caret; positions use the painted text layout,
/// stay clipped to `inner`, and clamp so a scrolled caret stays fully visible.
pub fn draw_text_caret_and_selection(canvas: &Canvas, spec: &TextCaretSpec<'_>) {
    draw_text_caret_and_selection_with_opacity(canvas, spec, 1.0);
}

/// Shared caret/selection painter with a pulsing caret opacity.
pub fn draw_text_caret_and_selection_with_opacity(
    canvas: &Canvas,
    spec: &TextCaretSpec<'_>,
    caret_opacity: f64,
) {
    let layout = canvas.pango_layout_logical(spec.text, spec.style);
    let metrics = canvas.layout_metrics(&layout);
    let count = spec.text.chars().count();
    let line_height = if spec.text.is_empty() || metrics.logical_height.ceil() <= 0.0 {
        let probe = canvas.pango_layout_logical("Ag", spec.style);
        canvas
            .layout_metrics(&probe)
            .logical_height
            .ceil()
            .max(spec.style.size_px + 2.0)
    } else {
        metrics.logical_height.ceil().max(1.0)
    };
    let y = spec.inner.y + ((spec.inner.height - line_height) * 0.5).floor();
    let text_x = spec.inner.x - spec.scroll;
    let selection = spec.selection.and_then(|(start, end)| {
        let start = start.min(count);
        let end = end.min(count);
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        (end > start).then_some((start, end))
    });
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(
        spec.inner.x,
        spec.inner.y,
        spec.inner.width,
        spec.inner.height,
    );
    cr.clip();
    if let Some((start, end)) = selection {
        let x0 = text_x + layout_caret_x(&layout, spec.text, start);
        let x1 = text_x + layout_caret_x(&layout, spec.text, end);
        let left = x0.max(spec.inner.x);
        let right = x1.min(spec.inner.right());
        if right > left {
            canvas.fill_rect(
                Rect::new(left, y, right - left, line_height),
                spec.selection_colour,
            );
        }
    } else if spec.focused && spec.caret_visible && caret_opacity > 0.0 {
        let boundary = layout_caret_x(&layout, spec.text, spec.cursor.min(count));
        let max_x = (spec.inner.right() - ENTRY_CARET_WIDTH).max(spec.inner.x);
        let x = (text_x + boundary).round().clamp(spec.inner.x, max_x);
        tinshell_draw::caret::draw(
            canvas,
            Rect::new(x, y, ENTRY_CARET_WIDTH, line_height),
            spec.caret_colour,
            caret_opacity,
        );
    }
    let _ = cr.restore();
}
