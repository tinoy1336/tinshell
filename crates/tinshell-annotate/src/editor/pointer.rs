//! Pointer, drag, text popover and flick input handling.

use super::*;

use crate::tools::stroke_width_for_image;

impl EditorWindow {
    /// Update hover state from a pointer position.
    pub fn pointer_move(&mut self, x: f64, y: f64, width: f64, height: f64) {
        if self.loading {
            self.hovered = None;
            self.clear_tooltip();
            return;
        }
        if self.pressed == Some(crate::layout::ids::TEXT_ENTRY) {
            self.text_pointer_drag(x, width, height);
        }
        let map = self.hit_map(width, height);
        let hovered = map.hit(tinshell_draw::Point::new(x, y));
        if hovered != self.hovered {
            self.tooltip = None;
            self.tooltip_since = hovered
                .filter(|id| crate::layout::tooltip_text(*id).is_some() && self.pressed.is_none())
                .map(|_| Instant::now());
            self.hovered = hovered;
        }
    }

    pub(super) fn text_popover_inner(
        &self,
        width: f64,
        height: f64,
    ) -> Option<tinshell_draw::Rect> {
        let popover = self.text_popover.as_ref()?;
        let popovers = self.popover_layout(width, height);
        let _ = popover;
        let text = popovers.text?;
        Some(tinshell_draw::Rect::new(
            text.rect.x + POPOVER_BORDER + POPOVER_PAD,
            text.rect.y + POPOVER_BORDER + POPOVER_PAD,
            180.0,
            24.0,
        ))
    }

    pub(super) fn text_popover_index_at(&self, x: f64, width: f64, height: f64) -> Option<usize> {
        let popover = self.text_popover.as_ref()?;
        let inner = self.text_popover_inner(width, height)?;
        let raw = popover.input.text();
        if raw.is_empty() {
            return Some(0);
        }
        let mut style =
            tinshell_draw::TextStyle::new(13.0, tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0));
        style.family = tinshell_ui::UiStyle::builtin().font_family;
        style.weight = tinshell_draw::TextStyleWeight::Normal;
        let (surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).ok()?;
        let canvas = tinshell_draw::Canvas::new(&cr);
        let layout = canvas.pango_layout_logical(raw, &style);
        let metrics = canvas.layout_metrics(&layout);
        let text_width = metrics.logical_width;
        let measure_prefix = |count: usize| -> f64 {
            if count == 0 {
                0.0
            } else {
                let prefix: String = raw.chars().take(count).collect();
                let prefix_layout = canvas.pango_layout_logical(&prefix, &style);
                canvas.layout_metrics(&prefix_layout).logical_width
            }
        };
        let cursor = popover.input.cursor().min(raw.chars().count());
        let caret_offset = measure_prefix(cursor);
        let max_scroll = (text_width + 2.0 - inner.width).max(0.0);
        let scroll = (caret_offset + 2.0 - inner.width).clamp(0.0, max_scroll);
        let target = x - inner.x + scroll;
        let index = tinshell_ui::layout_index_at_x(&layout, raw, target);
        drop(cr);
        drop(surface);
        Some(index)
    }

    /// Place the text popover caret under a pointer press and anchor a drag.
    pub fn text_pointer_press(&mut self, x: f64, width: f64, height: f64) -> bool {
        let Some(index) = self.text_popover_index_at(x, width, height) else {
            return false;
        };
        if let Some(popover) = self.text_popover.as_mut() {
            popover.input.begin_pointer_selection(index);
        }
        true
    }

    /// Extend the text popover selection drag to pointer x.
    pub fn text_pointer_drag(&mut self, x: f64, width: f64, height: f64) -> bool {
        let Some(index) = self.text_popover_index_at(x, width, height) else {
            return false;
        };
        if let Some(popover) = self.text_popover.as_mut() {
            popover.input.extend_pointer_selection(index);
        }
        true
    }

    /// Character boundary under pointer x in the text popover entry.
    pub fn text_popover_index_at_x(&self, x: f64, width: f64, height: f64) -> Option<usize> {
        self.text_popover_index_at(x, width, height)
    }

    /// Surface x of one character boundary in the text popover entry.
    pub fn text_popover_caret_x(&self, width: f64, height: f64, index: usize) -> Option<f64> {
        let popover = self.text_popover.as_ref()?;
        let inner = self.text_popover_inner(width, height)?;
        let raw = popover.input.text();
        if raw.is_empty() {
            return Some(inner.x);
        }
        let mut style =
            tinshell_draw::TextStyle::new(13.0, tinshell_draw::Paint::new(1.0, 1.0, 1.0, 1.0));
        style.family = tinshell_ui::UiStyle::builtin().font_family;
        style.weight = tinshell_draw::TextStyleWeight::Normal;
        let (surface, cr) = tinshell_draw::Canvas::new_surface(1, 1).ok()?;
        let canvas = tinshell_draw::Canvas::new(&cr);
        let layout = canvas.pango_layout_logical(raw, &style);
        let metrics = canvas.layout_metrics(&layout);
        let text_width = metrics.logical_width;
        let measure_prefix = |count: usize| -> f64 {
            if count == 0 {
                0.0
            } else {
                let prefix: String = raw.chars().take(count).collect();
                canvas
                    .layout_metrics(&canvas.pango_layout_logical(&prefix, &style))
                    .logical_width
            }
        };
        let cursor = popover.input.cursor().min(raw.chars().count());
        let caret_offset = measure_prefix(cursor);
        let max_scroll = (text_width + 2.0 - inner.width).max(0.0);
        let scroll = (caret_offset + 2.0 - inner.width).clamp(0.0, max_scroll);
        let result = inner.x - scroll + measure_prefix(index.min(raw.chars().count()));
        drop(cr);
        drop(surface);
        Some(result)
    }

    pub fn pointer_leave(&mut self) {
        self.hovered = None;
        self.clear_tooltip();
    }

    /// Pan the leading tool row by a raw wheel delta in logical pixels.
    pub fn scroll_tools(&mut self, delta_y: f64, window_width: f64) {
        if self.loading {
            return;
        }
        let (_, max) = crate::layout::clamp_tools_scroll(self.tools_scroll, window_width);
        let next = (self.tools_scroll + delta_y).clamp(0.0, max);
        if next != self.tools_scroll {
            self.clear_tooltip();
        }
        self.tools_scroll = next;
    }

    /// Feed one axis input to the tool row. Wheel input stays stepwise while
    /// touchpad input samples velocity for a kinetic glide.
    pub fn flick_scroll_tools(
        &mut self,
        dx: f64,
        dy: f64,
        source: ScrollSource,
        stop: bool,
        timestamp_ms: u64,
        window_width: f64,
    ) -> bool {
        if self.loading {
            return false;
        }
        self.flick.input(dx, dy, source, stop, timestamp_ms);
        if dy != 0.0 {
            self.scroll_tools(dy, window_width);
            true
        } else {
            false
        }
    }

    /// Cancel an active kinetic glide on the tool row.
    pub fn cancel_flick(&mut self) {
        self.flick.cancel();
    }

    /// Advance one kinetic frame against the tool row clamp.
    pub fn advance_flick(&mut self, now_ms: u64, window_width: f64) -> bool {
        if !self.flick.is_active() {
            return false;
        }
        let (_, max) = crate::layout::clamp_tools_scroll(self.tools_scroll, window_width);
        let mut offset = self.tools_scroll.clamp(0.0, max);
        let before = offset;
        let _ = self.flick.advance(now_ms as f64, |_dx, dy| {
            let next = (offset + dy).clamp(0.0, max);
            let applied = next - offset;
            offset = next;
            (0.0, applied)
        });
        if (offset - before).abs() <= f64::EPSILON {
            return false;
        }
        self.clear_tooltip();
        self.tools_scroll = offset;
        true
    }

    /// Next kinetic frame or gesture-release deadline for the tool row.
    pub fn flick_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.flick
            .next_deadline_ms(now_ms as f64, 60.0)
            .map(|deadline| deadline.ceil().max(now_ms as f64) as u64)
    }

    /// Press at a window-local point.
    pub fn pointer_down(&mut self, x: f64, y: f64, width: f64, height: f64) -> Option<WidgetId> {
        if self.loading {
            return None;
        }
        self.clear_tooltip();
        let map = self.hit_map(width, height);
        let point = tinshell_draw::Point::new(x, y);
        let target = map.hit(point);
        self.pressed = target;
        self.focused = map.resolve_focus(target);
        if target == Some(crate::layout::ids::TEXT_ENTRY) {
            self.text_pointer_press(x, width, height);
        }
        target
    }

    /// Release at a window-local point; returns the clicked control.
    pub fn pointer_up(&mut self, x: f64, y: f64, width: f64, height: f64) -> Option<WidgetId> {
        if self.loading {
            self.pressed = None;
            return None;
        }
        let map = self.hit_map(width, height);
        let target = map.hit(tinshell_draw::Point::new(x, y));
        let pressed = self.pressed.take();
        match (pressed, target) {
            (Some(pressed), Some(released)) if pressed == released => Some(released),
            _ => None,
        }
    }
    pub fn is_typing(&self) -> bool {
        self.text_popover.is_some()
    }

    pub(crate) fn push_stroke(&mut self, stroke: Stroke) {
        if self.loading {
            return;
        }
        self.history.push(HistoryEntry::Stroke(stroke.clone()));
        self.strokes.push(stroke);
        self.mark_drawn();
        self.touch_session();
    }

    /// Start a canvas drag gesture.
    pub fn drag_begin(
        &mut self,
        window_x: f64,
        window_y: f64,
        width: f64,
        height: f64,
        config: &ConfigStore,
    ) {
        if self.loading
            || self.image.is_none()
            || matches!(self.mode, ToolMode::Text | ToolMode::Cursor)
        {
            return;
        }
        let body = self.layout(width, height).body;
        let Some(image) = &self.image else {
            return;
        };
        let Some(point) = window_to_image(image.width(), image.height(), body, window_x, window_y)
        else {
            return;
        };
        self.dragged_this_press = true;
        self.drag = Some(DragState {
            last_start: (window_x, window_y),
        });
        let line_width = stroke_width_for_image(
            AnnotateConfig::from_store(config).line_width,
            image.width(),
            image.height(),
        );
        let stroke = match self.mode {
            ToolMode::Freehand | ToolMode::Highlight => Stroke::Freehand {
                colour: self.colour.clone(),
                width: line_width,
                points: vec![point],
                highlighter: self.mode == ToolMode::Highlight,
            },
            ToolMode::Arrow => Stroke::Arrow {
                colour: self.colour.clone(),
                width: line_width,
                from: point,
                to: point,
            },
            ToolMode::Rect | ToolMode::Ellipse => Stroke::Rect {
                colour: self.colour.clone(),
                width: line_width,
                from: point,
                to: point,
                ellipse: self.mode == ToolMode::Ellipse,
            },
            ToolMode::Text | ToolMode::Cursor => return,
        };
        self.push_stroke(stroke);
    }

    /// Update the active drag stroke to a window-local pointer point.
    pub fn drag_to(&mut self, window_x: f64, window_y: f64, width: f64, height: f64) {
        if self.loading {
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        self.drag_update(
            window_x - drag.last_start.0,
            window_y - drag.last_start.1,
            width,
            height,
        );
    }

    /// Update the active drag stroke from the press origin plus offset.
    pub fn drag_update(&mut self, dx: f64, dy: f64, width: f64, height: f64) {
        if self.loading
            || self.image.is_none()
            || matches!(self.mode, ToolMode::Text | ToolMode::Cursor)
        {
            return;
        }
        let Some(drag) = self.drag else {
            return;
        };
        let body = self.layout(width, height).body;
        let Some(image) = &self.image else {
            return;
        };
        let Some(current) = window_to_image(
            image.width(),
            image.height(),
            body,
            drag.last_start.0 + dx,
            drag.last_start.1 + dy,
        ) else {
            return;
        };
        let Some(last) = self.strokes.last_mut() else {
            return;
        };
        match last {
            Stroke::Freehand { points, .. } => {
                points.push(current);
            }
            Stroke::Arrow { to, .. } => {
                *to = current;
            }
            Stroke::Rect { to, .. } => {
                *to = current;
            }
            Stroke::Text { .. } => {}
        }
        if let Some(live) = self.strokes.last().cloned()
            && let Some(HistoryEntry::Stroke(snapshot)) = self.history.last_mut()
        {
            *snapshot = live;
        }
        self.touch_session();
    }

    pub fn drag_end(&mut self) {
        self.drag = None;
    }

    pub fn click_pressed(&mut self) {
        if self.loading {
            return;
        }
        self.dragged_this_press = false;
    }

    /// Finish a canvas click release and place single dots or open text entry.
    pub fn click_released(
        &mut self,
        window_x: f64,
        window_y: f64,
        width: f64,
        height: f64,
        config: &mut ConfigStore,
    ) {
        if self.loading || self.image.is_none() {
            return;
        }
        if self.colour_popover_open || self.width_popover_open {
            self.close_popovers(config);
            return;
        }
        if self.dragged_this_press {
            return;
        }
        let body = self.layout(width, height).body;
        let Some(image) = &self.image else {
            return;
        };
        let Some(point) = window_to_image(image.width(), image.height(), body, window_x, window_y)
        else {
            return;
        };
        match self.mode {
            ToolMode::Text => {
                self.text_popover = Some(TextPopover::new((window_x, window_y), point));
            }
            ToolMode::Freehand | ToolMode::Highlight => {
                let line_width = stroke_width_for_image(
                    AnnotateConfig::from_store(config).line_width,
                    image.width(),
                    image.height(),
                );
                let stroke = Stroke::Freehand {
                    colour: self.colour.clone(),
                    width: line_width,
                    points: vec![point],
                    highlighter: self.mode == ToolMode::Highlight,
                };
                self.push_stroke(stroke);
            }
            ToolMode::Arrow | ToolMode::Rect | ToolMode::Ellipse | ToolMode::Cursor => {}
        }
    }

    /// Push one character into the open text entry.
    pub fn text_push_char(&mut self, ch: char) {
        if self.loading {
            return;
        }
        if let Some(popover) = &mut self.text_popover {
            popover.input.insert_char(ch);
        }
    }

    /// Push committed multi-character text into the open text entry.
    pub fn text_push_str(&mut self, text: &str) {
        if self.loading {
            return;
        }
        if let Some(popover) = &mut self.text_popover {
            popover.input.insert_text(text);
        }
    }

    /// Remove the last character from the open text entry.
    pub fn text_backspace(&mut self) {
        if self.loading {
            return;
        }
        if let Some(popover) = &mut self.text_popover {
            popover.input.backspace();
        }
    }

    /// Commit the text entry as a text stroke when non-empty.
    pub fn commit_text(&mut self, config: &ConfigStore) {
        if self.loading {
            return;
        }
        let Some(popover) = self.text_popover.take() else {
            return;
        };
        let text = popover.input.text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let values = AnnotateConfig::from_store(config);
        let (image_width, image_height) = self
            .image
            .as_ref()
            .map(|image| (image.width(), image.height()))
            .unwrap_or((0.0, 0.0));
        let width = stroke_width_for_image(values.line_width, image_width, image_height);
        self.push_stroke(Stroke::Text {
            colour: self.colour.clone(),
            width,
            pos: popover.img_pos,
            text,
            font_size: values.font_size,
        });
    }

    /// Dismiss the text popover without adding a stroke.
    pub fn cancel_text(&mut self) {
        self.text_popover = None;
    }
}
