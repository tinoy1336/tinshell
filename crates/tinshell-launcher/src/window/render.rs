use super::*;

impl LauncherWindow {
    /// Render the card into an offscreen ARGB32 surface.
    pub fn render_surface(
        &self,
        target: RenderTarget,
        store: &ConfigStore,
    ) -> Result<cairo::ImageSurface, tinshell_ui::UiError> {
        HeadlessSurface::render(target, |canvas| {
            self.paint(canvas, target.width, target.height, store);
        })
    }

    /// Render the card into an offscreen PNG.
    pub fn render_png(
        &self,
        target: RenderTarget,
        store: &ConfigStore,
    ) -> Result<Vec<u8>, tinshell_ui::UiError> {
        HeadlessSurface::render_png(target, |canvas| {
            self.paint(canvas, target.width, target.height, store);
        })
    }

    pub(super) fn paint(&self, canvas: &Canvas, width: f64, height: f64, store: &ConfigStore) {
        crate::v1_render::paint(self, canvas, width, height, store);
    }

    #[allow(dead_code)]
    pub(super) fn legacy_paint(
        &self,
        canvas: &Canvas,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) {
        let layout = self.legacy_layout(width, height, store);
        let style = UiStyle::builtin();
        canvas.fill_rounded_rect(layout.card, CornerRadii::uniform(CARD_RADIUS), style.panel);
        self.paint_entry(canvas, &layout, &style, store);
        if layout.list.height > 0.0 {
            let cr = canvas.context();
            let _ = cr.save();
            cr.rectangle(
                layout.list.x,
                layout.list.y,
                layout.list.width,
                layout.list.height,
            );
            cr.clip();
            for slot in &layout.rows {
                if slot.rect.bottom() < layout.list.y || slot.rect.y > layout.list.bottom() {
                    continue;
                }
                self.paint_row(canvas, slot, &style, store);
            }
            let _ = cr.restore();
            self.paint_scrollbars(canvas, &layout, store);
        }
    }

    #[allow(dead_code)]
    pub(super) fn paint_scrollbars(
        &self,
        canvas: &Canvas,
        layout: &LauncherLayout,
        store: &ConfigStore,
    ) {
        let thumb = Paint::from_rgb8(255, 255, 255, 0.22);
        if layout.list_content_height > layout.list.height + 0.5 {
            let ratio = layout.list.height / layout.list_content_height;
            let thumb_h = (layout.list.height * ratio)
                .max(24.0)
                .min(layout.list.height);
            let range = (layout.list_content_height - layout.list.height).max(1.0);
            let progress = (self.scroll_offset * layout.row_pitch / range).clamp(0.0, 1.0);
            let y = layout.list.y + progress * (layout.list.height - thumb_h);
            canvas.fill_rounded_rect(
                Rect::new(layout.list.right() - 2.0, y, 2.0, thumb_h),
                CornerRadii::uniform(1.0),
                thumb,
            );
        }
        let Some(index) = self.emoji_row_index() else {
            return;
        };
        let Some(slot) = layout.rows.iter().find(|slot| slot.index == index) else {
            return;
        };
        let Some(grid) = slot.grid_viewport else {
            return;
        };
        let total = self.results[index].emoji_entries.len();
        let columns = config::emoji_columns(store).max(1);
        let total_rows = total.div_ceil(columns);
        let visible = config::emoji_visible_rows(store);
        if total_rows <= visible {
            return;
        }
        let thumb_h = (grid.height * visible as f64 / total_rows as f64)
            .max(24.0)
            .min(grid.height);
        let range = (total_rows - visible) as f64;
        let progress = (self.emoji_scroll_row as f64 / range).clamp(0.0, 1.0);
        let y = grid.y + progress * (grid.height - thumb_h);
        canvas.fill_rounded_rect(
            Rect::new(grid.right() - 2.0, y, 2.0, thumb_h),
            CornerRadii::uniform(1.0),
            thumb,
        );
    }

    #[allow(dead_code)]
    pub(super) fn paint_entry(
        &self,
        canvas: &Canvas,
        layout: &LauncherLayout,
        style: &UiStyle,
        store: &ConfigStore,
    ) {
        canvas.fill_rounded_rect(
            layout.entry_row,
            CornerRadii::uniform(ROW_RADIUS),
            style.hover,
        );
        let icon = if self.input.text().trim_start().starts_with("!py") {
            "\u{e73c}"
        } else {
            "\u{f002}"
        };
        let icon_rgb = style.ink_muted;
        let _ = tinshell_ui::icon::draw_icon(
            canvas,
            layout.entry_icon.x + 8.0,
            layout.entry_icon.y + 8.0,
            icon,
            style,
            16.0,
            icon_rgb,
        );
        let text_style = style_text(style, 16.0, style.ink, TextStyleWeight::Normal);
        let text = self.input.text();
        if let Some((start, end)) = self.selection_range_chars() {
            let prefix: String = text.chars().take(start).collect();
            let selected: String = text.chars().skip(start).take(end - start).collect();
            let metrics = tinshell_ui::text::measure_text(canvas, &prefix, &text_style);
            let sel_style = style_text(style, 16.0, style.ink_emphasis, TextStyleWeight::Normal);
            let sel_metrics = tinshell_ui::text::measure_text(canvas, &selected, &sel_style);
            canvas.fill_rect(
                Rect::new(
                    layout.entry_text.x + metrics.logical_width,
                    layout.entry_text.y + 6.0,
                    sel_metrics.logical_width,
                    layout.entry_text.height - 12.0,
                ),
                style.selected,
            );
            draw_text(
                canvas,
                layout.entry_text,
                text,
                &text_style,
                TextAlign::Left,
            );
        } else {
            draw_text(
                canvas,
                layout.entry_text,
                text,
                &text_style,
                TextAlign::Left,
            );
            if self.focused && self.show_cursor {
                let prefix: String = text.chars().take(self.input.cursor()).collect();
                let metrics = tinshell_ui::text::measure_text(canvas, &prefix, &text_style);
                let cursor_x = layout.entry_text.x + metrics.logical_width + 1.0;
                canvas.fill_rect(
                    Rect::new(
                        cursor_x,
                        layout.entry_cursor.y,
                        layout.entry_cursor.width,
                        layout.entry_cursor.height,
                    ),
                    style.accent,
                );
            }
        }
        if self.busy {
            let angle = self.spinner_angle();
            let cr = canvas.context();
            let rotated = angle.abs() > 0.005;
            if rotated {
                let cx = layout.spinner.x + layout.spinner.width / 2.0;
                let cy = layout.spinner.y + layout.spinner.height / 2.0;
                let _ = cr.save();
                cr.translate(cx, cy);
                cr.rotate(angle);
                cr.translate(-cx, -cy);
            }
            let _ = tinshell_ui::icon::draw_icon(
                canvas,
                layout.spinner.x + 8.0,
                layout.spinner.y + 8.0,
                "\u{f0450}",
                style,
                16.0,
                style.accent,
            );
            if rotated {
                let _ = cr.restore();
            }
        }
        let _ = store;
    }

    pub(super) fn selection_range_chars(&self) -> Option<(usize, usize)> {
        let start = self.selection_start?;
        let end = self.selection_end?;
        (end > start).then_some((start, end))
    }

    #[allow(dead_code)]
    pub(super) fn paint_row(
        &self,
        canvas: &Canvas,
        slot: &RowSlot,
        style: &UiStyle,
        store: &ConfigStore,
    ) {
        let row = &self.results[slot.index];
        let selected = slot.index == self.selected;
        if !row.emoji_entries.is_empty() {
            self.paint_emoji_row(canvas, slot, row, selected, style, store);
            return;
        }
        let background = if selected {
            parse_paint(
                &config::selection_colour(store),
                Paint::new(0.05, 0.1, 0.2, 0.22),
            )
        } else {
            style.hover
        };
        canvas.fill_rounded_rect(slot.rect, CornerRadii::uniform(ROW_RADIUS), background);
        let text_rect = Rect::new(
            slot.rect.x + ROW_PAD_X,
            slot.rect.y + ROW_PAD_Y,
            slot.rect.width - ROW_PAD_X * 2.0,
            slot.rect.height - ROW_PAD_Y * 2.0,
        );
        let text_rect = self.paint_row_icons(canvas, slot, row, style, selected, text_rect);
        let title_colour = if selected {
            style.ink_emphasis
        } else {
            style.ink_muted
        };
        let title_style = style_text(style, 12.0, title_colour, TextStyleWeight::Normal);
        if row.preview {
            if let Some(description) = row.description.as_deref() {
                let title_rect = Rect::new(text_rect.x, text_rect.y, text_rect.width, 18.0);
                draw_text(
                    canvas,
                    title_rect,
                    &truncate_for_width(&row.title, text_rect.width, CAP_PX_TITLE),
                    &title_style,
                    TextAlign::Left,
                );
                let desc_style = preview_desc_style(style, selected, text_rect.width);
                let _preview_lines = description_lines(true) as f64 * DESC_LINE_HEIGHT;
                let desc_rect = Rect::new(
                    text_rect.x,
                    text_rect.y + 18.0,
                    text_rect.width,
                    text_rect.height - 18.0,
                );
                let cr = canvas.context();
                let _ = cr.save();
                cr.rectangle(desc_rect.x, desc_rect.y, desc_rect.width, desc_rect.height);
                cr.clip();
                let layout = canvas.pango_layout(description, &desc_style);
                canvas.draw_layout(desc_rect.x, desc_rect.y, &layout);
                let _ = cr.restore();
            } else {
                draw_text(canvas, text_rect, &row.title, &title_style, TextAlign::Left);
            }
            return;
        }
        if let Some(description) = row.description.as_deref() {
            let half = text_rect.height / 2.0;
            let title_rect = Rect::new(text_rect.x, text_rect.y, text_rect.width, half);
            let desc_rect = Rect::new(text_rect.x, text_rect.y + half, text_rect.width, half);
            draw_text(
                canvas,
                title_rect,
                &truncate_for_width(&row.title, text_rect.width, CAP_PX_TITLE),
                &title_style,
                TextAlign::Left,
            );
            let desc_colour = if selected {
                Paint::from_rgb8(255, 255, 255, 0.8)
            } else {
                style.ink_faint
            };
            let desc_style = style_text(style, 10.0, desc_colour, TextStyleWeight::Normal);
            draw_text(
                canvas,
                desc_rect,
                &truncate_for_width(description, text_rect.width, CAP_PX_DESC),
                &desc_style,
                TextAlign::Left,
            );
        } else {
            draw_text(
                canvas,
                text_rect,
                &truncate_for_width(&row.title, text_rect.width, CAP_PX_TITLE),
                &title_style,
                TextAlign::Left,
            );
        }
    }

    fn paint_row_icons(
        &self,
        canvas: &Canvas,
        slot: &RowSlot,
        row: &LauncherRow,
        style: &UiStyle,
        selected: bool,
        mut text_rect: Rect,
    ) -> Rect {
        if let Some(icon) = row.icon.as_deref() {
            let icon_colour = if selected {
                style.ink_emphasis
            } else {
                style.ink_muted
            };
            let _ = tinshell_ui::icon::draw_icon(
                canvas,
                text_rect.x + ROW_ICON_SIZE / 2.0,
                slot.rect.y + slot.rect.height / 2.0,
                icon_glyph(icon),
                style,
                ROW_ICON_SIZE,
                icon_colour,
            );
            let offset = ROW_ICON_SIZE + ROW_SPACING;
            text_rect = Rect::new(
                text_rect.x + offset,
                text_rect.y,
                (text_rect.width - offset).max(0.0),
                text_rect.height,
            );
        }
        if let Some(prime_rect) = slot.prime_rect {
            let offset = 20.0 + 4.0;
            text_rect = Rect::new(
                text_rect.x,
                text_rect.y,
                (text_rect.width - offset).max(0.0),
                text_rect.height,
            );
            let green = (selected && self.ctrl_held) || self.hovered_prime == Some(slot.index);
            let colour = if green {
                Paint::from_rgb8(118, 185, 0, 1.0)
            } else {
                Paint::from_rgb8(255, 255, 255, 0.6)
            };
            let _ = tinshell_ui::icon::draw_icon(
                canvas,
                prime_rect.x + prime_rect.width / 2.0,
                prime_rect.y + prime_rect.height / 2.0,
                "\u{f0239}",
                style,
                16.0,
                colour,
            );
        }
        text_rect
    }

    #[allow(dead_code)]
    pub(super) fn paint_emoji_row(
        &self,
        canvas: &Canvas,
        slot: &RowSlot,
        row: &LauncherRow,
        selected: bool,
        style: &UiStyle,
        store: &ConfigStore,
    ) {
        let background = if selected {
            parse_paint(
                &config::selection_colour(store),
                Paint::new(0.05, 0.1, 0.2, 0.22),
            )
        } else {
            style.hover
        };
        canvas.fill_rounded_rect(slot.rect, CornerRadii::uniform(ROW_RADIUS), background);
        let title_rect = Rect::new(
            slot.rect.x + 8.0 + 6.0,
            slot.rect.y + 6.0,
            (slot.rect.width - 16.0 - 12.0).max(0.0),
            18.0,
        );
        let accent = parse_paint(&config::accent_colour(store), style.accent);
        let title_style = style_text(style, 12.0, accent, TextStyleWeight::Normal);
        draw_text(
            canvas,
            title_rect,
            &truncate_for_width(&row.title, title_rect.width, CAP_PX_TITLE),
            &title_style,
            TextAlign::Left,
        );
        if !self.pending_glyphs.is_empty() {
            let pending_rect = Rect::new(
                slot.rect.x + 8.0 + 6.0,
                title_rect.bottom() + 6.0,
                (slot.rect.width - 16.0 - 12.0).max(0.0),
                18.0,
            );
            let glyphs = self.pending_glyphs.join("");
            let text = format!("Pending ({}): {glyphs}", self.pending_glyphs.len());
            let pending_style = style_text(
                style,
                12.0,
                Paint::from_rgb8(255, 255, 255, 0.85),
                TextStyleWeight::Normal,
            );
            draw_text(canvas, pending_rect, &text, &pending_style, TextAlign::Left);
        }
        let Some(grid_rect) = slot.grid_rect else {
            return;
        };
        let glyph_size = config::emoji_glyph_size(store);
        let selected_colour = parse_paint(
            &config::selection_colour(store),
            Paint::new(0.05, 0.1, 0.2, 0.22),
        );
        let hover_colour =
            parse_paint(&config::hover_colour(store), Paint::new(1.0, 1.0, 1.0, 0.1));
        let cr = canvas.context();
        let _ = cr.save();
        cr.rectangle(grid_rect.x, grid_rect.y, grid_rect.width, grid_rect.height);
        cr.clip();
        let glyph_style = TextStyle {
            family: style.font_family.clone(),
            size_px: glyph_size,
            colour: style.ink,
            weight: TextStyleWeight::Normal,
            ellipsize: false,
            wrap_width: None,
            letter_spacing: 0.0,
            ligatures: false,
        };
        let grid_active = self.emoji_grid_active();
        for (entry_index, rect) in &slot.emoji_cells {
            let is_selected = grid_active && *entry_index == self.emoji_selected;
            let is_hovered = self.hovered_emoji == Some(*entry_index);
            if is_selected {
                canvas.fill_rounded_rect(*rect, CornerRadii::uniform(8.0), selected_colour);
            } else if is_hovered {
                canvas.fill_rounded_rect(*rect, CornerRadii::uniform(8.0), hover_colour);
            }
            if let Some(entry) = row.emoji_entries.get(*entry_index) {
                let metrics = tinshell_ui::text::measure_text(canvas, &entry.glyph, &glyph_style);
                let x = rect.x + (rect.width - metrics.logical_width) / 2.0;
                let y = rect.y + (rect.height - metrics.logical_height) / 2.0;
                canvas.draw_text(x, y, &entry.glyph, &glyph_style);
            }
        }
        let _ = cr.restore();
    }
}
