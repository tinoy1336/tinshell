use super::*;

/// Geometry of one rendered chooser frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ChooserLayout {
    pub surface: Rect,
    pub header: Rect,
    pub header_content: Rect,
    pub back_button: Rect,
    pub forward_button: Rect,
    pub up_button: Rect,
    pub path_area: Rect,
    pub path_nav: PathNavigatorLayout,
    pub breadcrumb_popup: Option<BreadcrumbPopupLayout>,
    pub hidden_button: Rect,
    pub preview_toggle: Rect,
    pub reload_button: Rect,
    pub body: Rect,
    pub places: Rect,
    pub listing: Rect,
    pub preview: Option<Rect>,
    pub status: Rect,
    pub modal_popup: Option<ConfirmPopupLayout>,
    pub name_entry: Option<Rect>,
    pub cancel_button: Rect,
    pub accept_button: Rect,
    pub columns: ColumnLayout,
}

/// Listing column rectangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnLayout {
    pub header: Rect,
    pub name_header: Rect,
    pub size_header: Rect,
    pub modified_header: Rect,
    pub name_column: Rect,
    pub size_column: Rect,
    pub modified_column: Rect,
}

impl ColumnLayout {
    /// Full cell rectangle for one column, header included.
    pub fn column(&self, key: SortKey) -> Rect {
        match key {
            SortKey::Name => Rect::new(
                self.name_column.x,
                self.header.y,
                self.name_column.width,
                self.header.height + self.name_column.height,
            ),
            SortKey::Size => Rect::new(
                self.size_column.x,
                self.header.y,
                self.size_column.width,
                self.header.height + self.size_column.height,
            ),
            SortKey::Modified => Rect::new(
                self.modified_column.x,
                self.header.y,
                self.modified_column.width,
                self.header.height + self.modified_column.height,
            ),
        }
    }

    /// Header cell rectangle used for painting clips and header clicks.
    pub fn header_cell(&self, key: SortKey) -> Rect {
        let column = self.column(key);
        Rect::new(column.x, self.header.y, column.width, self.header.height)
    }
}

pub(crate) fn meta_column_widths(rows: &[crate::fs::DirEntry], meta_size: f64) -> (f64, f64, f64) {
    let style = preview_style();
    let mins = column_min_widths(true, true);
    let meta_style = style_text(
        &style,
        meta_size,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
    );
    let mut size_cell = 0.0_f64;
    let mut modified_cell = 0.0_f64;
    for entry in rows {
        let (size_text, date_text) = listing_meta(entry);
        if !size_text.is_empty() {
            size_cell =
                size_cell.max(measure_text_width(&size_text, &meta_style) + META_CELL_EXTRA);
        }
        if !date_text.is_empty() {
            modified_cell =
                modified_cell.max(measure_text_width(&date_text, &meta_style) + META_CELL_EXTRA);
        }
    }
    (mins.0, mins.1.max(size_cell), mins.2.max(modified_cell))
}

impl ChooserLayout {
    /// Compute layout for the current chooser state.
    pub fn compute(window: &ChooserWindow) -> Self {
        let (width, height) = window.surface_size();
        let surface = Rect::new(0.0, 0.0, width, height);
        let slots = shared_header_layout(width, 3, 3, 0.0);
        let header = slots.bar.rect;
        let header_content = slots.bar.content;
        let back_button = slots.leading[0];
        let forward_button = slots.leading[1];
        let up_button = slots.leading[2];
        let hidden_button = slots.trailing[0];
        let preview_toggle = slots.trailing[1];
        let reload_button = slots.trailing[2];
        let path_area = slots.middle;
        let style = UiStyle::builtin();
        let display = window.display_path.as_deref().unwrap_or(&window.path);
        let bases = path_navigator::breadcrumb_bases_for_path(&style, display);
        let path_nav = path_navigator::layout_path_navigator(path_area, window.path_scroll, &bases);
        let breadcrumb_popup = window.breadcrumb_popup.as_ref().and_then(|menu| {
            let arrow = path_nav.segments.get(menu.arrow_index)?.rect;
            Some(layout_breadcrumb_popup(menu, arrow, surface, &style))
        });
        let modal_popup = window
            .modal
            .as_ref()
            .map(|modal| modal_confirm_popup(modal).layout(surface));
        let status = tinshell_ui::chrome::status_bar_rect(width, height);
        let body = Rect::new(
            0.0,
            HEADER_HEIGHT,
            width,
            (status.y - HEADER_HEIGHT).max(0.0),
        );
        let rail_y = HEADER_HEIGHT + 1.0;
        let rail_height = (status.y - rail_y).max(0.0);
        let places = Rect::new(0.0, rail_y, PLACES_WIDTH, rail_height);
        let rows = window.visible_entries();
        let (name_min, size_width, modified_width) =
            meta_column_widths(&rows, window.settings.list_meta_size());
        let list_min = name_min + size_width + modified_width;
        let pane_area = Rect::new(
            PLACES_WIDTH,
            rail_y,
            (width - PLACES_WIDTH).max(0.0),
            rail_height,
        );
        let (listing, preview) = if window.preview_session.enabled {
            let split = preview_divider::layout_preview_divider(
                pane_area,
                window.preview_width(),
                list_min,
            );
            (split.list, Some(split.pane))
        } else {
            (
                Rect::new(
                    PLACES_WIDTH,
                    rail_y,
                    (width - PLACES_WIDTH - 8.0).max(0.0),
                    rail_height,
                ),
                None,
            )
        };
        let (resolved_name, resolved_size, resolved_modified) = resolve_column_widths(
            listing.width,
            (name_min, size_width, modified_width),
            column_min_widths(true, true),
            window.column_widths,
        );
        let columns = compute_columns(listing, (resolved_name, resolved_size, resolved_modified));
        let accept_button = Rect::new(
            width - FOOTER_ACTION_PAD - FOOTER_ACTION_WIDTH,
            status.y,
            FOOTER_ACTION_WIDTH,
            STATUS_HEIGHT,
        );
        let cancel_button = Rect::new(
            accept_button.x - FOOTER_ACTION_GAP - FOOTER_ACTION_WIDTH,
            status.y,
            FOOTER_ACTION_WIDTH,
            STATUS_HEIGHT,
        );
        let name_entry = window.is_save().then(|| {
            let available = (cancel_button.x - 8.0 - 8.0).max(80.0);
            let entry_width = ENTRY_NATURAL_WIDTH.min(available);
            Rect::new(
                cancel_button.x - 8.0 - entry_width,
                status.y + 1.0,
                entry_width,
                (STATUS_HEIGHT - 2.0).max(0.0),
            )
        });
        Self {
            surface,
            header,
            header_content,
            back_button,
            forward_button,
            up_button,
            path_area,
            path_nav,
            breadcrumb_popup,
            hidden_button,
            preview_toggle,
            reload_button,
            body,
            places,
            listing,
            preview,
            status,
            modal_popup,
            name_entry,
            cancel_button,
            accept_button,
            columns,
        }
    }

    /// Row rectangle for one visible row index.
    pub fn row_rect(&self, index: usize, scroll: f64) -> Rect {
        file_row_rect(self.listing, index, scroll)
    }
}

/// Largest preview width that still leaves the listing columns at their floor.
pub fn preview_max_width(window: &ChooserWindow) -> f64 {
    let (width, _) = window.surface_size();
    let rows = window.visible_entries();
    let (name_min, size_width, modified_width) =
        meta_column_widths(&rows, window.settings.list_meta_size());
    let list_min = name_min + size_width + modified_width;
    preview_divider::preview_max_width((width - PLACES_WIDTH).max(0.0), list_min)
}

pub(crate) fn compute_columns(listing: Rect, widths: (f64, f64, f64)) -> ColumnLayout {
    let header = Rect::new(listing.x, listing.y, listing.width, COLUMN_HEADER_HEIGHT);
    let (name_min, size_width, modified_width) = widths;
    let name_width = (listing.width - size_width - modified_width).max(name_min);
    let size_column = Rect::new(
        listing.x + name_width,
        listing.y + COLUMN_HEADER_HEIGHT,
        size_width,
        (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let modified_column = Rect::new(
        size_column.right(),
        listing.y + COLUMN_HEADER_HEIGHT,
        modified_width,
        (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let name_column = Rect::new(
        listing.x,
        listing.y + COLUMN_HEADER_HEIGHT,
        name_width,
        (listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let title_pad = COLUMN_TITLE_PAD_X;
    let name_header = Rect::new(
        listing.x + title_pad,
        listing.y,
        (name_width - 2.0 * title_pad).max(0.0),
        COLUMN_HEADER_HEIGHT,
    );
    let size_header = Rect::new(
        size_column.x + title_pad,
        listing.y,
        (size_width - 2.0 * title_pad).max(0.0),
        COLUMN_HEADER_HEIGHT,
    );
    let modified_header = Rect::new(
        modified_column.x + title_pad,
        listing.y,
        (modified_width - 2.0 * title_pad).max(0.0),
        COLUMN_HEADER_HEIGHT,
    );
    ColumnLayout {
        header,
        name_header,
        size_header,
        modified_header,
        name_column,
        size_column,
        modified_column,
    }
}
