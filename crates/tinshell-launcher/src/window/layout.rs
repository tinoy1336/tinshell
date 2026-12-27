use super::*;

pub(super) struct LegacyCard {
    card: Rect,
    entry_row: Rect,
    entry_icon: Rect,
    entry_text: Rect,
    entry_cursor: Rect,
    spinner: Rect,
    list: Rect,
    list_viewport_height: f64,
}

impl LauncherWindow {
    pub(super) fn block_height(&self, row: &LauncherRow, store: &ConfigStore) -> f64 {
        if !row.emoji_entries.is_empty() {
            let columns = config::emoji_columns(store).max(1);
            let total_rows = row.emoji_entries.len().div_ceil(columns);
            let visible = config::emoji_visible_rows(store);
            let grid_h = total_rows.min(visible) as f64 * EMOJI_ROW_PITCH;
            let pending = if self.pending_glyphs.is_empty() {
                0.0
            } else {
                18.0 + 6.0
            };
            return ROW_GAP + 6.0 + 18.0 + 6.0 + pending + grid_h + 8.0;
        }
        if row.preview {
            ROW_GAP + PREVIEW_CONTENT_HEIGHT
        } else {
            ROW_GAP + ROW_CONTENT_HEIGHT
        }
    }

    pub(super) fn content_height(&self, store: &ConfigStore) -> f64 {
        self.results
            .iter()
            .map(|row| self.block_height(row, store))
            .sum()
    }

    /// Compute the complete geometry for a surface size.
    pub fn layout(&self, width: f64, height: f64, store: &ConfigStore) -> LauncherLayout {
        crate::v1_render::layout(self, width, height, store)
    }

    #[allow(dead_code)]
    pub(super) fn legacy_layout(
        &self,
        width: f64,
        height: f64,
        store: &ConfigStore,
    ) -> LauncherLayout {
        let card = self.legacy_card(width, height, store);
        let pitch = self.list_pitch(store);
        let content_height = self.content_height(store);
        let scroll_px = self.scroll_offset * pitch;
        let mut block_top = -scroll_px;
        let mut rows = Vec::with_capacity(self.results.len());
        for (index, row) in self.results.iter().enumerate() {
            let slot = self.legacy_row_slot(index, row, card.list, block_top, store);
            block_top += slot.block_height;
            rows.push(slot);
        }
        LauncherLayout {
            surface: Size::new(width, height),
            card: card.card,
            entry_row: card.entry_row,
            entry_icon: card.entry_icon,
            entry_text: card.entry_text,
            entry_cursor: card.entry_cursor,
            spinner: card.spinner,
            list: card.list,
            list_content_height: content_height,
            list_viewport_height: card.list_viewport_height,
            row_pitch: pitch,
            rows,
        }
    }

    pub(super) fn legacy_card(&self, width: f64, height: f64, store: &ConfigStore) -> LegacyCard {
        let card_width = self
            .card_width_override
            .unwrap_or_else(|| config::card_width(store, width));
        let content_height = self.content_height(store);
        let viewport_px = self.viewport_height(store);
        let list_viewport_height = if self.results.is_empty() {
            0.0
        } else {
            content_height.min(viewport_px)
        };
        let card_height = CARD_PADDING * 2.0 + ENTRY_HEIGHT + list_viewport_height;
        let card_x = ((width - card_width) / 2.0).round();
        let card_y = ((height - card_height) / 2.0).round();
        let card = Rect::new(card_x, card_y, card_width, card_height);
        let entry_row = Rect::new(
            card.x + CARD_PADDING,
            card.y + CARD_PADDING,
            card.width - CARD_PADDING * 2.0,
            ENTRY_HEIGHT,
        );
        let entry_icon = Rect::new(
            entry_row.x + ROW_PAD_X,
            entry_row.y + (ENTRY_HEIGHT - 16.0) / 2.0 + 1.0,
            16.0,
            16.0,
        );
        let text_left = entry_icon.x + 16.0 + 14.0;
        let spinner_width = 20.0;
        let entry_text = Rect::new(
            text_left,
            entry_row.y,
            (entry_row.right() - ROW_PAD_X - spinner_width - text_left).max(0.0),
            entry_row.height,
        );
        let entry_cursor = Rect::new(
            entry_text.x,
            entry_row.y + (entry_row.height - 20.0) / 2.0,
            1.5,
            20.0,
        );
        let spinner = Rect::new(
            entry_row.right() - ROW_PAD_X - 16.0,
            entry_row.y + (ENTRY_HEIGHT - 16.0) / 2.0,
            16.0,
            16.0,
        );
        let list = Rect::new(
            card.x + CARD_PADDING,
            entry_row.bottom(),
            card.width - CARD_PADDING * 2.0,
            list_viewport_height,
        );
        LegacyCard {
            card,
            entry_row,
            entry_icon,
            entry_text,
            entry_cursor,
            spinner,
            list,
            list_viewport_height,
        }
    }

    pub(super) fn legacy_row_slot(
        &self,
        index: usize,
        row: &LauncherRow,
        list: Rect,
        block_top: f64,
        store: &ConfigStore,
    ) -> RowSlot {
        let block_height = self.block_height(row, store);
        let rect = if !row.emoji_entries.is_empty() {
            Rect::new(
                list.x,
                list.y + block_top + ROW_GAP,
                list.width,
                block_height - ROW_GAP,
            )
        } else if row.preview {
            Rect::new(
                list.x,
                list.y + block_top + ROW_GAP,
                list.width,
                PREVIEW_CONTENT_HEIGHT,
            )
        } else {
            Rect::new(
                list.x,
                list.y + block_top + ROW_GAP,
                list.width,
                ROW_CONTENT_HEIGHT,
            )
        };
        let mut slot = RowSlot {
            index,
            rect,
            block_top: list.y + block_top,
            block_height,
            prime_rect: None,
            emoji_cells: Vec::new(),
            grid_rect: None,
            grid_viewport: None,
        };
        if row.run_prime.is_some() && row.emoji_entries.is_empty() {
            slot.prime_rect = Some(Rect::new(
                rect.right() - ROW_PAD_X - 20.0,
                rect.y + (rect.height - 20.0) / 2.0,
                20.0,
                20.0,
            ));
        }
        if !row.emoji_entries.is_empty() {
            let (cells, grid_rect) = self.legacy_emoji_cells(rect, row, store);
            slot.emoji_cells = cells;
            slot.grid_rect = Some(grid_rect);
            slot.grid_viewport = Some(grid_rect);
        }
        slot
    }

    pub(super) fn legacy_emoji_cells(
        &self,
        rect: Rect,
        row: &LauncherRow,
        store: &ConfigStore,
    ) -> (Vec<(usize, Rect)>, Rect) {
        let columns = config::emoji_columns(store).max(1);
        let pending_h = if self.pending_glyphs.is_empty() {
            0.0
        } else {
            18.0 + 6.0
        };
        let grid_top = rect.y + 6.0 + 18.0 + 6.0 + pending_h;
        let grid_inner_x = rect.x + 8.0;
        let grid_inner_w = (rect.width - 16.0).max(0.0);
        let total_rows = row.emoji_entries.len().div_ceil(columns);
        let visible = config::emoji_visible_rows(store);
        let viewport_h = total_rows.min(visible) as f64 * EMOJI_ROW_PITCH;
        let grid_rect = Rect::new(grid_inner_x, grid_top, grid_inner_w, viewport_h);
        let cell_w =
            ((grid_inner_w - EMOJI_GAP * (columns as f64 - 1.0)) / columns as f64).max(0.0);
        let mut cells = Vec::new();
        let first_row = self.emoji_scroll_row;
        for row_index in first_row..(first_row + visible).min(total_rows) {
            for col in 0..columns {
                let entry_index = row_index * columns + col;
                if entry_index >= row.emoji_entries.len() {
                    break;
                }
                let cell_x = grid_inner_x + col as f64 * (cell_w + EMOJI_GAP);
                let cell_y = grid_top + row_index as f64 * EMOJI_ROW_PITCH
                    - first_row as f64 * EMOJI_ROW_PITCH;
                cells.push((
                    entry_index,
                    Rect::new(cell_x, cell_y, cell_w, EMOJI_CELL_HEIGHT),
                ));
            }
        }
        (cells, grid_rect)
    }

    pub fn row_pitch(&self, store: &ConfigStore) -> f64 {
        let _ = self.list_pitch(store);
        let width = self
            .card_width_override
            .unwrap_or_else(|| config::card_width(store, 1280.0));
        self.layout(1280.0, 900.0, store)
            .rows
            .first()
            .map(|slot| slot.block_height)
            .unwrap_or_else(|| {
                let _ = width;
                ROW_PITCH_FALLBACK_PX
            })
    }

    /// Build the hit map for the current layout.
    pub fn hit_map(&self, width: f64, height: f64, store: &ConfigStore) -> tinshell_ui::HitMap {
        let layout = self.layout(width, height, store);
        let mut hits = tinshell_ui::HitMap::new();
        hits.push(
            tinshell_ui::HitRegion::new(tinshell_ui::WidgetId(1), layout.entry_row).focusable(),
        );
        for slot in &layout.rows {
            let id = tinshell_ui::WidgetId(100 + slot.index as u64);
            hits.push(tinshell_ui::HitRegion::new(id, slot.rect).focusable());
            if let Some(prime) = slot.prime_rect {
                hits.push(tinshell_ui::HitRegion::new(
                    tinshell_ui::WidgetId(10_000 + slot.index as u64),
                    prime,
                ));
            }
            for (entry_index, rect) in &slot.emoji_cells {
                hits.push(tinshell_ui::HitRegion::new(
                    tinshell_ui::WidgetId(20_000 + *entry_index as u64),
                    *rect,
                ));
            }
        }
        hits
    }
}
