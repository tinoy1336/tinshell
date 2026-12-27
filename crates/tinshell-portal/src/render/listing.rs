use super::*;

pub(crate) fn draw_path_bar(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
) {
    if window.path_editing {
        let inner = path_edit_inner_rect(layout);
        let text_style = entry_text_style(PATH_FONT_SIZE, palette.ink);
        let _ = draw_shared_text_field(
            canvas,
            inner,
            &window.path_input,
            &text_style,
            None,
            window.focus == crate::window::Focus::Path,
            window.caret_pulse.opacity(window.now_ms),
            palette.accent,
            palette.selection,
        );
        return;
    }
    let _ = path_navigator::draw_path_navigator(
        canvas,
        style,
        &layout.path_nav,
        PathNavigatorPalette {
            ink: palette.ink,
            dim: palette.dim,
            accent: palette.accent,
        },
        PathNavigatorState {
            hovered: window.hover_segment,
            drop_target: None,
            drop_pulse: 1.0,
        },
    );
}

pub(crate) fn draw_places(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    let rail = layout.places;
    canvas.fill_rect(Rect::new(149.0, rail.y, 1.0, rail.height), palette.hairline);
    let places: Vec<PlaceRow> = window
        .places
        .iter()
        .map(|place| PlaceRow {
            label: place.label.clone(),
            glyph: place.glyph.clone(),
        })
        .collect();
    let active = window.places.iter().position(|place| {
        let place_path = place.path.trim_end_matches('/');
        let current_path = window.path.trim_end_matches('/');
        place_path == current_path || (place_path == "/" && current_path.is_empty())
    });
    let _ = draw_places_rail_active(
        canvas,
        style,
        rail,
        &places,
        window.places_scroll,
        hover.place,
        active,
        PlacesPalette {
            ink: palette.ink,
            icon: palette.icon,
            hover: palette.hover,
            selection: palette.accent,
            hairline: palette.hairline,
            font_size: DEFAULT_FONT_SIZE,
        },
    );
}

pub(crate) fn fitted_row_layout(
    canvas: &Canvas,
    style: &UiStyle,
    size: f64,
    colour: Paint,
    text: &str,
    width: f64,
) -> (tinshell_ui::pango::Layout, tinshell_draw::LayoutMetrics) {
    let plain_style = style_text(style, size, colour, TextStyleWeight::Normal);
    let plain = canvas.pango_layout_logical(text, &plain_style);
    let plain_metrics = canvas.layout_metrics(&plain);
    if text.is_empty() || plain_metrics.logical_width <= width.max(0.0) {
        return (plain, plain_metrics);
    }
    let mut fitted = plain_style;
    fitted.wrap_width = Some(width.max(0.0));
    fitted.ellipsize = true;
    let layout = canvas.pango_layout_logical(text, &fitted);
    let metrics = canvas.layout_metrics(&layout);
    (layout, metrics)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_listing(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
    icon_size: f64,
    meta_size: f64,
    body_size: f64,
) {
    let columns = layout.columns;
    let rows = window.visible_entries();
    if !rows.is_empty() {
        draw_listing_headers(canvas, window, columns, style, palette);
    }

    let scroll = window.scroll_offset;
    let viewport = Rect::new(
        layout.listing.x,
        layout.listing.y + COLUMN_HEADER_HEIGHT,
        layout.listing.width,
        (layout.listing.height - COLUMN_HEADER_HEIGHT).max(0.0),
    );
    let cr = canvas.context();
    let _ = cr.save();
    cr.new_path();
    cr.rectangle(viewport.x, viewport.y, viewport.width, viewport.height);
    cr.clip();
    let clip_top = viewport.y;
    let clip_bottom = viewport.bottom();
    let cells = ListingCells {
        name: columns.column(SortKey::Name),
        size: columns.column(SortKey::Size),
        modified: columns.column(SortKey::Modified),
    };
    for (index, entry) in rows.iter().enumerate() {
        let row = layout.row_rect(index, scroll);
        if row.bottom() < clip_top || row.y > clip_bottom {
            continue;
        }
        draw_listing_row(
            canvas,
            window,
            &columns,
            cells,
            style,
            palette,
            hover,
            index,
            entry,
            row,
            (icon_size, meta_size, body_size),
        );
    }
    let _ = cr.restore();
    if scroll > 0.0 {
        draw_undershoot_top(canvas, layout.listing);
        draw_list_scrollbar(canvas, layout.listing, rows.len(), scroll);
    }
    if rows.is_empty() && !window.loading {
        let empty_style = style_text(style, 14.0, palette.muted, TextStyleWeight::Normal);
        let text = window.empty_text();
        let layout_obj = canvas.pango_layout_logical(text, &empty_style);
        let (w, h) = canvas.layout_pixel_size(&layout_obj);
        let w = f64::from(w);
        let h = f64::from(h);
        let area = Rect::new(
            layout.listing.x,
            48.0,
            layout.listing.width,
            layout.status.y - 48.0,
        );
        let x = area.x + ((area.width - w) / 2.0).floor();
        let y = area.y + ((area.height - h) / 2.0).floor();
        let metrics = canvas.layout_metrics(&layout_obj);
        // Gtk drops the top antialias row at integer label positions.
        if y.fract() == 0.0 {
            canvas.draw_layout_clipped(
                x,
                y,
                -1000.0,
                y + metrics.ink_y + 0.25,
                4000.0,
                4000.0,
                &layout_obj,
            );
        } else {
            canvas.draw_layout(x, y, &layout_obj);
        }
    }
}

#[derive(Clone, Copy)]
struct ListingCells {
    name: Rect,
    size: Rect,
    modified: Rect,
}

fn draw_listing_headers(
    canvas: &Canvas,
    window: &ChooserWindow,
    columns: ColumnLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
) {
    let headers = [
        ColumnHeaderCell {
            key: ColumnKey::Name,
            title: "name",
            cell: Rect::new(
                columns.name_column.x,
                columns.header.y,
                columns.name_column.width,
                COLUMN_HEADER_HEIGHT,
            ),
            first: true,
        },
        ColumnHeaderCell {
            key: ColumnKey::Size,
            title: "size",
            cell: Rect::new(
                columns.size_column.x,
                columns.header.y,
                columns.size_column.width,
                COLUMN_HEADER_HEIGHT,
            ),
            first: false,
        },
        ColumnHeaderCell {
            key: ColumnKey::Modified,
            title: "modified",
            cell: Rect::new(
                columns.modified_column.x,
                columns.header.y,
                columns.modified_column.width,
                COLUMN_HEADER_HEIGHT,
            ),
            first: false,
        },
    ];
    let sort_key = |key: SortKey| match key {
        SortKey::Name => ColumnKey::Name,
        SortKey::Size => ColumnKey::Size,
        SortKey::Modified => ColumnKey::Modified,
    };
    draw_column_headers(
        canvas,
        style,
        &headers,
        ColumnHeaderState {
            sorted: Some(sort_key(window.sort.key)),
            ascending: window.sort.ascending,
            hovered: None,
        },
        palette.muted,
        palette.ink,
    );
    draw_column_separators(
        canvas,
        columns.header,
        columns.name_column.height,
        &[columns.size_column.x, columns.modified_column.x],
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_listing_row(
    canvas: &Canvas,
    window: &ChooserWindow,
    columns: &ColumnLayout,
    cells: ListingCells,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
    index: usize,
    entry: &crate::fs::DirEntry,
    row: Rect,
    sizes: (f64, f64, f64),
) {
    let (icon_size, meta_size, body_size) = sizes;
    let selected = window
        .cursor
        .as_ref()
        .is_some_and(|path| path == &entry.path)
        || window.picked.contains(&entry.path);
    let highlight = if selected {
        RowHighlight::Selected
    } else if hover.row == Some(index) {
        RowHighlight::Hovered
    } else {
        RowHighlight::None
    };
    let ink = if entry.hidden {
        palette.dim
    } else {
        palette.ink
    };
    let name_ink = highlight.name_colour(ink, palette.selection);
    let meta_ink = highlight.meta_colour(
        if entry.hidden {
            palette.dim
        } else {
            palette.text
        },
        palette.selection,
    );
    let icon_rect = Rect::new(row.x + 6.0, row.y + 8.0, 14.0, 30.0);
    let icon_style = style_text(
        style,
        icon_size,
        if entry.hidden {
            palette.dim
        } else {
            palette.icon
        },
        TextStyleWeight::Normal,
    );
    let glyph_layout = canvas.pango_layout_logical(glyph_for(entry), &icon_style);
    let (_, glyph_h) = canvas.layout_pixel_size(&glyph_layout);
    let glyph_y = icon_rect.y + ((icon_rect.height - f64::from(glyph_h)) / 2.0).floor();
    canvas.draw_layout(icon_rect.x, glyph_y, &glyph_layout);
    let name_rect = Rect::new(
        row.x + 30.0,
        row.y + 8.0,
        (columns.name_column.right() - (row.x + 30.0) - 6.0).max(0.0),
        30.0,
    );
    let (size_text, date_text) = listing_meta(entry);
    let column_name_width = columns.name_column.width;
    let size_rect = Rect::new(
        row.x + column_name_width + 6.0,
        row.y + 8.0,
        (columns.size_column.width - 12.0).max(0.0),
        30.0,
    );
    let modified_rect = Rect::new(
        row.x + column_name_width + columns.size_column.width + 7.0,
        row.y + 8.0,
        (columns.modified_column.width - 12.0).max(0.0),
        30.0,
    );
    draw_listing_row_glow(
        canvas,
        style,
        palette,
        highlight,
        name_rect,
        size_rect,
        modified_rect,
        row,
        &entry.display_name,
        &size_text,
        &date_text,
        name_ink,
        meta_ink,
        body_size,
        meta_size,
    );
    draw_listing_row_text(
        canvas,
        row,
        cells,
        style,
        name_rect,
        size_rect,
        modified_rect,
        &entry.display_name,
        &size_text,
        &date_text,
        name_ink,
        meta_ink,
        body_size,
        meta_size,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_listing_row_text(
    canvas: &Canvas,
    row: Rect,
    cells: ListingCells,
    style: &mut UiStyle,
    name_rect: Rect,
    size_rect: Rect,
    modified_rect: Rect,
    name: &str,
    size_text: &str,
    date_text: &str,
    name_ink: Paint,
    meta_ink: Paint,
    body_size: f64,
    meta_size: f64,
) {
    let cr = canvas.context();
    let name_cell = cells.name;
    let size_cell = cells.size;
    let modified_cell = cells.modified;
    let name_style = style_text(style, body_size, name_ink, TextStyleWeight::Normal);
    let _ = cr.save();
    cr.rectangle(name_cell.x, row.y, name_cell.width.max(0.0), row.height);
    cr.clip();
    draw_text(canvas, name_rect, name, &name_style, TextAlign::Left);
    let _ = cr.restore();
    let meta_style = style_text(style, meta_size, meta_ink, TextStyleWeight::Normal);
    let _ = cr.save();
    cr.rectangle(size_cell.x, row.y, size_cell.width.max(0.0), row.height);
    cr.clip();
    draw_text(canvas, size_rect, size_text, &meta_style, TextAlign::Right);
    let _ = cr.restore();
    let _ = cr.save();
    cr.rectangle(
        modified_cell.x,
        row.y,
        modified_cell.width.max(0.0),
        row.height,
    );
    cr.clip();
    draw_text(
        canvas,
        modified_rect,
        date_text,
        &meta_style,
        TextAlign::Right,
    );
    let _ = cr.restore();
}

#[allow(clippy::too_many_arguments)]
fn draw_listing_row_glow(
    canvas: &Canvas,
    style: &mut UiStyle,
    palette: ChooserPalette,
    highlight: RowHighlight,
    name_rect: Rect,
    size_rect: Rect,
    modified_rect: Rect,
    row: Rect,
    name: &str,
    size_text: &str,
    date_text: &str,
    name_ink: Paint,
    meta_ink: Paint,
    body_size: f64,
    meta_size: f64,
) {
    let Some(colour) = highlight.glow_colour(palette.selection) else {
        return;
    };
    let (name_layout, name_metrics) =
        fitted_row_layout(canvas, style, body_size, name_ink, name, name_rect.width);
    let (size_layout, size_metrics) = fitted_row_layout(
        canvas,
        style,
        meta_size,
        meta_ink,
        size_text,
        size_rect.width,
    );
    let (modified_layout, modified_metrics) = fitted_row_layout(
        canvas,
        style,
        meta_size,
        meta_ink,
        date_text,
        modified_rect.width,
    );
    if colour.a >= 1.0 && highlight.glow_opacity(1.0) >= 1.0 {
        draw_row_glow(
            canvas,
            row,
            name_rect,
            &name_metrics,
            (&name_layout, &name_metrics),
            Some((size_rect, &size_layout, &size_metrics)),
            Some((modified_rect, &modified_layout, &modified_metrics)),
            colour,
        );
    } else {
        canvas.paint_group(colour.a * highlight.glow_opacity(1.0), |group| {
            draw_row_glow(
                group,
                row,
                name_rect,
                &name_metrics,
                (&name_layout, &name_metrics),
                Some((size_rect, &size_layout, &size_metrics)),
                Some((modified_rect, &modified_layout, &modified_metrics)),
                colour,
            );
        });
    }
}

pub(crate) fn draw_status(
    canvas: &Canvas,
    window: &ChooserWindow,
    layout: &ChooserLayout,
    style: &mut UiStyle,
    palette: ChooserPalette,
    hover: &ChooserHover,
) {
    let status_right = layout
        .name_entry
        .map(|rect| rect.x - 8.0)
        .unwrap_or(layout.cancel_button.x - 8.0)
        .min(layout.status.right());
    let status_rect = Rect::new(
        layout.status.x,
        layout.status.y,
        (status_right - layout.status.x).max(0.0),
        layout.status.height,
    );
    let cr = canvas.context();
    let _ = cr.save();
    cr.rectangle(
        status_rect.x,
        status_rect.y,
        status_rect.width,
        status_rect.height,
    );
    cr.clip();
    draw_status_fallback_line(
        canvas,
        &UiStyle::builtin().font_family,
        status_rect,
        &window.status_text(),
        palette.muted,
    );
    let _ = cr.restore();
    if let Some(rect) = layout.name_entry {
        draw_name_entry(canvas, window, rect, palette);
    }
    draw_footer_glyph_button(
        canvas,
        style,
        layout.cancel_button,
        GLYPH_CANCEL,
        palette.ink,
        hover.cancel,
        false,
        palette,
    );
    draw_footer_glyph_button(
        canvas,
        style,
        layout.accept_button,
        GLYPH_ACCEPT,
        palette.accent,
        hover.accept,
        true,
        palette,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_footer_glyph_button(
    canvas: &Canvas,
    style: &UiStyle,
    rect: Rect,
    glyph: &str,
    colour: Paint,
    hovered: bool,
    active: bool,
    palette: ChooserPalette,
) {
    let draw_colour = if active { palette.accent } else { colour };
    let text_style = style_text(style, FOOTER_GLYPH_SIZE, draw_colour, TextStyleWeight::Bold);
    let layout = canvas.pango_layout_logical(glyph, &text_style);
    let metrics = canvas.layout_metrics(&layout);
    let x = rect.x + ((rect.width - metrics.logical_width.ceil()) * 0.5).floor();
    let y = rect.y + ((rect.height - metrics.logical_height.ceil()) * 0.5).floor();
    let glow = if active || hovered {
        Some(if active {
            palette.accent
        } else {
            HOVER_GLOW_COLOUR
        })
    } else {
        None
    };
    if let Some(glow_colour) = glow {
        glow::draw_text_glow(
            canvas,
            &layout,
            x,
            y,
            &metrics,
            glow_colour,
            HOVER_GLOW_BLUR,
        );
    }
    canvas.draw_layout(x, y, &layout);
}

pub(crate) fn draw_name_entry(
    canvas: &Canvas,
    window: &ChooserWindow,
    rect: Rect,
    palette: ChooserPalette,
) {
    let inner = name_entry_inner_rect(rect);
    let text_style = name_entry_text_style(window);
    let _ = draw_shared_text_field(
        canvas,
        inner,
        &window.name_input,
        &text_style,
        Some("file name"),
        window.focus == crate::window::Focus::Name,
        window.caret_pulse.opacity(window.now_ms),
        palette.accent,
        palette.selection,
    );
}
