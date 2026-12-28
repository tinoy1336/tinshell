use super::*;

/// Listing column rectangles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnLayout {
    pub header: Rect,
    pub name_header: Rect,
    pub size_header: Option<Rect>,
    pub modified_header: Option<Rect>,
    pub name_column: Rect,
    pub size_column: Option<Rect>,
    pub modified_column: Option<Rect>,
    pub name_indicator: Rect,
    pub size_indicator: Option<Rect>,
    pub modified_indicator: Option<Rect>,
}

/// Preview pane geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLayout {
    pub pane: Rect,
    pub inner: Rect,
    pub view: Rect,
    pub details: Option<Rect>,
    pub details_content: Option<Rect>,
    pub details_content_height: f64,
    pub details_scroll_offset: f64,
    pub details_scrollbar: Option<Rect>,
    pub details_row_height: f64,
    pub details_label_width: f64,
    pub details_value_x: f64,
    pub placeholder_glyph_ink: Option<Rect>,
    pub placeholder_label_ink: Option<Rect>,
    pub loading_dots: Option<tinshell_ui::loading::LoadingDots>,
    pub open_button: Option<Rect>,
}

impl PreviewLayout {
    /// Largest useful scroll offset for the details viewport.
    pub fn details_max_scroll(&self) -> f64 {
        let viewport = self.details.map(|rect| rect.height).unwrap_or(0.0);
        (self.details_content_height - viewport).max(0.0)
    }

    /// Label and value rectangles for one detail row in painted coordinates.
    pub fn details_row_geometry(&self, index: usize) -> Option<(Rect, Rect)> {
        let content = self.details_content?;
        if self.details_row_height <= 0.0 {
            return None;
        }
        let step = self.details_row_height + PANE_DETAILS_ROW_SPACING;
        let y = content.y - self.details_scroll_offset + index as f64 * step;
        let label = Rect::new(
            content.x,
            y,
            self.details_label_width,
            self.details_row_height,
        );
        let value_width = (content.right() - self.details_value_x).max(0.0);
        let value = Rect::new(
            self.details_value_x,
            y,
            value_width,
            self.details_row_height,
        );
        Some((label, value))
    }
}

/// Geometry of one rendered browser frame.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowserLayout {
    pub surface: Rect,
    pub header: Rect,
    pub header_content: Rect,
    pub controls: Vec<ControlPlacement>,
    pub path_area: Rect,
    pub path_scroll: PathScrollLayout,
    pub segments: Vec<SegmentPlacement>,
    pub body: Rect,
    pub list: Option<Rect>,
    pub preview: Option<PreviewLayout>,
    pub preview_outer: Option<Rect>,
    pub divider_x: Option<f64>,
    pub columns: Option<ColumnLayout>,
    pub status: Rect,
    pub status_name: Option<Rect>,
    pub status_separator: Option<Rect>,
    pub status_counts: Option<Rect>,
    pub breadcrumb_menu: Option<BreadcrumbMenuLayout>,
    pub listing_scrollbar: Option<Rect>,
    pub confirm_popup: Option<ConfirmPopupLayout>,
}

impl BrowserLayout {
    pub fn control_rect(&self, control: BrowserControl) -> Option<Rect> {
        self.controls
            .iter()
            .find(|placement| placement.control == control)
            .map(|placement| placement.rect)
    }

    /// Hit map for controls, path segments, rows and the list scroll area.
    pub fn hit_map(&self, window: &BrowserWindow) -> HitMap {
        let mut map = HitMap::new();
        self.push_list_row_hits(&mut map, window);
        self.push_preview_hits(&mut map);
        self.push_status_hits(&mut map, window);
        self.push_header_hits(&mut map);
        self.push_path_and_column_hits(&mut map, window);
        self.push_breadcrumb_row_hits(&mut map, window);
        self.push_scrollbar_hits(&mut map, window);
        self.push_confirm_popup_hits(&mut map);
        map
    }

    fn push_list_row_hits(&self, map: &mut HitMap, window: &BrowserWindow) {
        let Some(list) = self.list else {
            return;
        };
        if window.rows.is_empty() {
            return;
        }
        map.push(HitRegion::new(WidgetId(10), list).scrollable());
        for index in self.visible_row_range(window) {
            let row = row_rect(list, index, window.scroll.offset);
            map.push(HitRegion::new(WidgetId(1000 + index as u64), row));
        }
    }

    fn push_preview_hits(&self, map: &mut HitMap) {
        if let Some(preview) = &self.preview
            && let Some(details) = preview.details
            && details.width > 0.0
            && details.height > 0.0
        {
            map.push(HitRegion::new(WidgetId(13), details).scrollable());
        }
        if let Some(divider_x) = self.divider_x {
            let divider = Rect::new(
                divider_x - DIVIDER_HIT_WIDTH / 2.0,
                self.body.y,
                DIVIDER_HIT_WIDTH,
                self.body.height,
            );
            map.push(HitRegion::new(WidgetId(400), divider).cursor(CursorRole::EwResize));
        }
        if let Some(preview) = &self.preview
            && let Some(button) = preview.open_button
        {
            map.push(HitRegion::new(WidgetId(300), button).focusable());
        }
    }

    fn push_status_hits(&self, map: &mut HitMap, window: &BrowserWindow) {
        map.push(status_bar_hit(WidgetId(11), self.status));
        if let Some(name) = self.status_name {
            map.push(status_name_hit(WidgetId(12), name));
        }
        if window.status_rename.is_some() {
            map.push(
                HitRegion::new(WidgetId(11), status_rename_area(self))
                    .cursor(tinshell_ui::text_input_cursor()),
            );
        }
    }

    fn push_header_hits(&self, map: &mut HitMap) {
        map.push(header_absorb_hit(
            WidgetId(HEADER_ABSORB_HIT_ID),
            self.surface.width,
        ));
        if let Some(list) = self.list {
            map.push(HitRegion::new(
                WidgetId(HEADER_ABSORB_HIT_ID),
                Rect::new(list.x, list.y, list.width, COLUMN_HEADER_HEIGHT),
            ));
        }
        for placement in &self.controls {
            map.push(header_control_hit(
                WidgetId(placement.control.id()),
                placement.rect,
            ));
        }
    }

    fn push_breadcrumb_row_hits(&self, map: &mut HitMap, window: &BrowserWindow) {
        let Some(menu) = &self.breadcrumb_menu else {
            return;
        };
        if !window.breadcrumb_menu_interactive() {
            return;
        }
        map.push(HitRegion::new(WidgetId(BREADCRUMB_MENU_HIT_ID), menu.rect).scrollable());
        for (rect, index) in path_navigator::breadcrumb_popup_hit_rows(menu) {
            map.push(
                HitRegion::new(WidgetId(BREADCRUMB_ROW_HIT_BASE + index as u64), rect).focusable(),
            );
        }
        if let Some(hit) = path_navigator::breadcrumb_popup_scrollbar_hit(menu) {
            map.push(HitRegion::new(WidgetId(660), hit).cursor(CursorRole::Grab));
        }
    }

    fn push_scrollbar_hits(&self, map: &mut HitMap, window: &BrowserWindow) {
        if let Some(list) = self.list {
            let viewport = listing_scrollbar_viewport(list);
            if let Some(rect) = window.listing_scrollbar.hit_rect(viewport, &window.scroll) {
                map.push(HitRegion::new(WidgetId(650), rect).cursor(CursorRole::Grab));
            }
        }
        if let Some(preview) = &self.preview
            && let Some(details) = preview.details
        {
            let state = ScrollState {
                offset: preview.details_scroll_offset,
                content: preview.details_content_height,
                viewport: details.height,
            };
            if let Some(rect) =
                Scrollbar::new(PREVIEW_DETAILS_SCROLLBAR_SPEC).hit_rect(details, &state)
            {
                map.push(HitRegion::new(WidgetId(651), rect).cursor(CursorRole::Grab));
            }
        }
    }

    fn push_confirm_popup_hits(&self, map: &mut HitMap) {
        if let Some(popup) = self.confirm_popup {
            map.push(HitRegion::new(WidgetId(602), popup.panel));
            map.push(HitRegion::new(WidgetId(600), popup.cancel).focusable());
            map.push(HitRegion::new(WidgetId(601), popup.confirm).focusable());
        }
    }

    fn push_path_and_column_hits(&self, map: &mut HitMap, window: &BrowserWindow) {
        if !window.path_bar.is_editing() {
            let tail_start = self
                .segments
                .iter()
                .rev()
                .find(|segment| !segment.target.is_empty())
                .map(|segment| segment.rect.right())
                .unwrap_or(self.path_area.x)
                .clamp(self.path_area.x, self.path_area.right());
            let tail_width = (self.path_area.right() - tail_start).max(0.0);
            if tail_width > 0.0 {
                map.push(
                    HitRegion::new(
                        WidgetId(9),
                        Rect::new(
                            tail_start,
                            self.path_area.y,
                            tail_width,
                            self.path_area.height,
                        ),
                    )
                    .focusable(),
                );
            }
            let nav = path_navigator::PathNavigatorLayout {
                area: self.path_area,
                segments: self.segments.clone(),
                path_scroll: self.path_scroll,
            };
            for (clipped, index) in path_navigator::breadcrumb_hit_boxes(&nav) {
                map.push(
                    HitRegion::new(WidgetId(PATH_SEGMENT_HIT_BASE + index as u64), clipped)
                        .focusable(),
                );
            }
        } else {
            map.push(
                HitRegion::new(WidgetId(9), self.path_area)
                    .focusable()
                    .cursor(tinshell_ui::text_input_cursor()),
            );
        }
        if let Some(columns) = &self.columns {
            if !window.rows.is_empty() {
                for header in [
                    Some(columns.name_header),
                    columns.size_header,
                    columns.modified_header,
                ]
                .into_iter()
                .flatten()
                {
                    map.push(HitRegion::new(WidgetId(200), header).focusable());
                }
            }
            for (id, _, rect) in column_separator_hits(
                columns.header,
                columns.name_column.height,
                columns.size_column.map(|column| column.x),
                columns.modified_column.map(|column| column.x),
            ) {
                map.push(HitRegion::new(WidgetId(id), rect).cursor(CursorRole::EwResize));
            }
        }
    }

    pub(crate) fn visible_row_range(&self, window: &BrowserWindow) -> std::ops::Range<usize> {
        let Some(list) = self.list else {
            return 0..0;
        };
        let viewport = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
        let start =
            ((window.scroll.offset / ROW_HEIGHT).floor().max(0.0) as usize).min(window.rows.len());
        let end = (((window.scroll.offset + viewport) / ROW_HEIGHT)
            .ceil()
            .max(0.0) as usize)
            .min(window.rows.len())
            .max(start);
        start..end
    }
}

/// Viewport handed to the shared listing scrollbar. Translating the rows
/// viewport by the notes spec inset keeps its 8 px margin at the row edges.
pub fn listing_scrollbar_viewport(list: Rect) -> Rect {
    let top = list.y + COLUMN_HEADER_HEIGHT;
    let rows_height = (list.height - COLUMN_HEADER_HEIGHT).max(0.0);
    Rect::new(
        list.x,
        top - SCROLLBAR_RIGHT_INSET,
        (list.width + GRAB_RESERVE).max(0.0),
        rows_height + 2.0 * SCROLLBAR_RIGHT_INSET,
    )
}

/// True when `(x, y)` is in the listing right gutter reserved beside rows.
pub(crate) fn listing_scrollbar_gutter_contains(list: Rect, x: f64, y: f64) -> bool {
    x >= list.right()
        && x <= list.right() + GRAB_RESERVE
        && y >= list.y + COLUMN_HEADER_HEIGHT
        && y <= list.bottom()
}

/// Row rectangle for one visible row index.
pub fn row_rect(list: Rect, index: usize, scroll: f64) -> Rect {
    Rect::new(
        list.x + 2.0,
        list.y + COLUMN_HEADER_HEIGHT + index as f64 * ROW_HEIGHT - scroll,
        (list.width - 4.0).max(0.0),
        ROW_HEIGHT,
    )
}

pub(crate) fn entry_text_style(ui_style: &UiStyle, size: f64, colour: Paint) -> TextStyle {
    let mut text_style = TextStyle::new(size, colour);
    text_style.family = ui_style.font_family.clone();
    text_style.weight = TextStyleWeight::Normal;
    text_style
}

pub(crate) fn text_layout(
    canvas: &Canvas,
    style: &UiStyle,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    text: &str,
) -> (Layout, LayoutMetrics) {
    let cached = cached_text_layout(
        TextLayoutRequest {
            family: &style.font_family,
            text,
            size,
            colour,
            weight,
            wrap_width: None,
            ellipsize: false,
        },
        || {
            let mut text_style = TextStyle::new(size, colour);
            text_style.family = style.font_family.clone();
            text_style.weight = weight;
            let layout = canvas.pango_layout_logical(text, &text_style);
            let metrics = canvas.layout_metrics(&layout);
            (layout, metrics)
        },
    );
    (cached.layout.clone(), cached.metrics)
}

pub(crate) fn styled_layout(
    canvas: &Canvas,
    style: &UiStyle,
    text: &str,
    spec: LayoutSpec,
) -> (Layout, LayoutMetrics) {
    let cached = cached_text_layout(
        TextLayoutRequest {
            family: &style.font_family,
            text,
            size: spec.size,
            colour: spec.colour,
            weight: spec.weight,
            wrap_width: spec.wrap_width,
            ellipsize: spec.ellipsize,
        },
        || {
            let mut text_style = TextStyle::new(spec.size, spec.colour);
            text_style.family = style.font_family.clone();
            text_style.weight = spec.weight;
            text_style.wrap_width = spec.wrap_width;
            text_style.ellipsize = spec.ellipsize;
            let layout = canvas.pango_layout_logical(text, &text_style);
            let metrics = canvas.layout_metrics(&layout);
            (layout, metrics)
        },
    );
    (cached.layout.clone(), cached.metrics)
}

#[derive(Clone, Copy)]
pub(crate) struct LayoutSpec {
    pub(crate) size: f64,
    pub(crate) colour: Paint,
    pub(crate) weight: TextStyleWeight,
    pub(crate) wrap_width: Option<f64>,
    pub(crate) ellipsize: bool,
}

pub(crate) fn natural_width(metrics: &LayoutMetrics) -> f64 {
    metrics.logical_width.ceil()
}

pub(crate) fn natural_height(metrics: &LayoutMetrics) -> f64 {
    metrics.logical_height.ceil()
}

pub(crate) fn text_metrics(
    style: &UiStyle,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    text: &str,
) -> LayoutMetrics {
    let cached = cached_text_layout(
        TextLayoutRequest {
            family: &style.font_family,
            text,
            size,
            colour,
            weight,
            wrap_width: None,
            ellipsize: false,
        },
        || {
            measure_canvas(|canvas| {
                let mut text_style = TextStyle::new(size, colour);
                text_style.family = style.font_family.clone();
                text_style.weight = weight;
                let layout = canvas.pango_layout_logical(text, &text_style);
                let metrics = canvas.layout_metrics(&layout);
                (layout, metrics)
            })
        },
    );
    cached.metrics
}

pub(crate) fn text_width(style: &UiStyle, size: f64, text: &str, weight: TextStyleWeight) -> f64 {
    let colour = Paint::new(1.0, 1.0, 1.0, 1.0);
    let cached = cached_text_layout(
        TextLayoutRequest {
            family: &style.font_family,
            text,
            size,
            colour,
            weight,
            wrap_width: None,
            ellipsize: false,
        },
        || {
            measure_canvas(|canvas| {
                let mut text_style = TextStyle::new(size, colour);
                text_style.family = style.font_family.clone();
                text_style.weight = weight;
                let layout = canvas.pango_layout_logical(text, &text_style);
                let metrics = canvas.layout_metrics(&layout);
                (layout, metrics)
            })
        },
    );
    natural_width(&cached.metrics)
}

/// Live window width clamped to the card minimum. The configured extent is
/// authoritative so rendered buffers and input geometry stay aligned with the
/// compositor window.
pub fn window_width(window: &BrowserWindow) -> f64 {
    window.width.max(window.frame.spec().min_width)
}

/// Minimum widths that still show each column's title.
pub(crate) fn column_title_widths(window: &BrowserWindow) -> (f64, f64, f64) {
    let visible = if window.rows.is_empty() {
        Vec::new()
    } else {
        window.policy.visible_columns()
    };
    column_min_widths(
        visible.contains(&SortKey::Size),
        visible.contains(&SortKey::Modified),
    )
}

pub(crate) fn meta_column_widths(window: &BrowserWindow) -> (f64, f64, f64) {
    let meta_size_bits = window.style.meta_size.to_bits();
    let show_size = window.policy.show_size && !window.rows.is_empty();
    let show_modified = window.policy.show_modified && !window.rows.is_empty();
    {
        let cache = window.render_cache.borrow();
        if let Some(meta) = &cache.meta
            && meta.rows_revision == window.rows_revision
            && meta.meta_size_bits == meta_size_bits
            && meta.show_size == show_size
            && meta.show_modified == show_modified
        {
            return meta.widths;
        }
    }
    let style = UiStyle::builtin();
    let (name, size_header, modified_header) = column_title_widths(window);
    let size = if show_size {
        let cells = window
            .rows
            .iter()
            .map(listing_size_text)
            .filter(|text| !text.is_empty())
            .map(|text| {
                text_width(
                    &style,
                    window.style.meta_size,
                    &text,
                    TextStyleWeight::Normal,
                ) + META_CELL_EXTRA
            })
            .fold(0.0_f64, f64::max);
        size_header.max(cells)
    } else {
        0.0
    };
    let modified = if show_modified {
        let cells = window
            .rows
            .iter()
            .map(listing_modified_text)
            .filter(|text| !text.is_empty())
            .map(|text| {
                text_width(
                    &style,
                    window.style.meta_size,
                    &text,
                    TextStyleWeight::Normal,
                ) + META_CELL_EXTRA
            })
            .fold(0.0_f64, f64::max);
        modified_header.max(cells)
    } else {
        0.0
    };
    let widths = (name, size, modified);
    let mut cache = window.render_cache.borrow_mut();
    cache.meta = Some(MetaWidthsCache {
        rows_revision: window.rows_revision,
        meta_size_bits,
        show_size,
        show_modified,
        widths,
    });
    #[cfg(test)]
    {
        cache.meta_builds += 1;
    }
    widths
}

/// Largest preview width that still leaves the listing columns at their minimum.
pub fn preview_max_width(window: &BrowserWindow) -> f64 {
    let width = window_width(window);
    let (name_min, size_width, modified_width) = meta_column_widths(window);
    let list_min = name_min + size_width + modified_width;
    (width - list_min - 2.0 * PANED_HANDLE_STRIP).max(0.0)
}

pub(crate) fn resolved_column_widths(
    listing_width: f64,
    window: &BrowserWindow,
) -> (f64, f64, f64) {
    resolve_column_widths(
        listing_width,
        meta_column_widths(window),
        column_title_widths(window),
        window.column_widths,
    )
}

/// Compute frame geometry for one browser window.
fn compute_body_preview(
    window: &BrowserWindow,
    body: Rect,
    style: &UiStyle,
) -> (
    Option<Rect>,
    Option<PreviewLayout>,
    Option<Rect>,
    Option<f64>,
) {
    let mut list = Some(Rect::new(
        body.x,
        body.y,
        (body.width - GRAB_RESERVE).max(0.0),
        body.height,
    ));
    let mut preview = None;
    let mut preview_outer = None;
    let mut divider_x = None;
    if window.preview.enabled {
        if window.preview.mode == PreviewMode::Full {
            list = None;
            preview_outer = Some(body);
            preview = Some(compute_preview_layout(
                &window.preview,
                body,
                style,
                window.style.font_size,
                window.style.icon_size,
            ));
        } else {
            let stored = window.preview.width.max(0.0);
            let (name_min, size_width, modified_width) = meta_column_widths(window);
            let list_min = name_min + size_width + modified_width;
            let split = preview_divider::layout_preview_divider(body, stored, list_min);
            divider_x = Some(split.divider_x);
            preview_outer = Some(split.outer);
            list = Some(split.list);
            preview = Some(compute_preview_layout(
                &window.preview,
                split.pane,
                style,
                window.style.font_size,
                window.style.icon_size,
            ));
        }
    }
    (list, preview, preview_outer, divider_x)
}

fn compute_status_slots(
    window: &BrowserWindow,
    status: Rect,
    style: &UiStyle,
) -> (Option<Rect>, Option<Rect>, Option<Rect>) {
    match window.status_name_label() {
        Some(label) => {
            let name_width = text_width(style, STATUS_FONT_SIZE, &label, TextStyleWeight::Normal);
            let separator_width = text_width(
                style,
                STATUS_FONT_SIZE,
                STATUS_SEPARATOR,
                TextStyleWeight::Normal,
            );
            let counts_width = text_width(
                style,
                STATUS_FONT_SIZE,
                &window.status_counts_text(),
                TextStyleWeight::Normal,
            );
            let details = [(window.status_counts_text(), counts_width)];
            let slots = layout_status(status, Some((label, name_width)), separator_width, &details);
            (
                slots.name.map(|span| span.rect),
                slots.separators.first().copied(),
                slots.details.first().map(|span| span.rect),
            )
        }
        None => (None, None, None),
    }
}

pub fn compute_layout(window: &BrowserWindow) -> BrowserLayout {
    let style = UiStyle::builtin();
    let width = window_width(window);
    let height = window.height.max(360.0);
    let surface = Rect::new(0.0, 0.0, width, height);
    let leading = [
        BrowserControl::Back,
        BrowserControl::Forward,
        BrowserControl::Up,
    ];
    let trailing = [
        BrowserControl::NewFolder,
        BrowserControl::NewWindow,
        BrowserControl::Hidden,
        BrowserControl::Preview,
        BrowserControl::Reload,
    ];
    let slots = shared_header_layout(width, leading.len(), trailing.len(), 0.0);
    let header = slots.bar.rect;
    let header_content = slots.bar.content;
    let mut controls: Vec<ControlPlacement> = leading
        .iter()
        .zip(slots.leading.iter())
        .map(|(control, rect)| ControlPlacement {
            control: *control,
            rect: *rect,
        })
        .collect();
    let trailing_placements: Vec<ControlPlacement> = trailing
        .iter()
        .zip(slots.trailing.iter())
        .map(|(control, rect)| ControlPlacement {
            control: *control,
            rect: *rect,
        })
        .collect();
    let path_area = slots.middle;
    controls.extend(trailing_placements);

    let (segments, path_scroll) = if window.path_bar.is_editing() {
        (Vec::new(), PathScrollLayout::none(path_area))
    } else {
        compute_segments(window, path_area, &style)
    };
    let body = Rect::new(
        0.0,
        HEADER_HEIGHT,
        width,
        (height - HEADER_HEIGHT - STATUS_HEIGHT).max(0.0),
    );
    let (list, preview, preview_outer, divider_x) = compute_body_preview(window, body, &style);
    let columns = list.map(|rect| compute_columns(rect, window));
    let status = status_bar_rect(width, height);
    let (status_name, status_separator, status_counts) =
        compute_status_slots(window, status, &style);
    let breadcrumb_menu = window.breadcrumb_menu.as_ref().and_then(|menu| {
        let arrow = segments.get(menu.arrow_index)?.rect;
        Some(path_navigator::layout_breadcrumb_popup(
            menu, arrow, surface, &style,
        ))
    });
    let listing_scrollbar = list.and_then(|list| {
        let viewport = listing_scrollbar_viewport(list);
        window
            .listing_scrollbar
            .layout(viewport, &window.scroll)
            .map(|layout| layout.thumb)
    });
    let confirm_popup = window
        .pending_confirmation
        .as_ref()
        .map(|pending| pending.popup.layout(surface));
    BrowserLayout {
        surface,
        header,
        header_content,
        controls,
        path_area,
        path_scroll,
        segments,
        body,
        list,
        preview,
        preview_outer,
        divider_x,
        columns,
        status,
        status_name,
        status_separator,
        status_counts,
        breadcrumb_menu,
        listing_scrollbar,
        confirm_popup,
    }
}

pub(crate) fn ensure_path_segments_cache(window: &BrowserWindow, style: &UiStyle) {
    let fresh = window
        .render_cache
        .borrow()
        .path_segments
        .as_ref()
        .is_some_and(|cache| cache.path == window.path_bar.path());
    if fresh {
        return;
    }
    let items = window.path_bar.items();
    let bases = path_navigator::breadcrumb_bases(style, &items);
    let content_width = path_navigator::breadcrumb_content_width(&bases);
    let mut cache = window.render_cache.borrow_mut();
    cache.path_segments = Some(PathSegmentsCache {
        path: window.path_bar.path().to_string(),
        bases,
        content_width,
    });
    #[cfg(test)]
    {
        cache.path_segment_builds += 1;
    }
}

pub(crate) fn compute_segments(
    window: &BrowserWindow,
    area: Rect,
    style: &UiStyle,
) -> (Vec<SegmentPlacement>, PathScrollLayout) {
    ensure_path_segments_cache(window, style);
    let cache = window.render_cache.borrow();
    let cached = cache.path_segments.as_ref().expect("path segment cache");
    let layout = path_navigator::layout_path_navigator(area, window.path_scroll, &cached.bases);
    (layout.segments, layout.path_scroll)
}

pub(crate) fn path_area_rect(width: f64) -> Rect {
    let inner_width = (width - 2.0 * HEADER_PAD_SIDE).max(0.0);
    let leading = 3.0 * (CONTROL_WIDTH + CONTROL_GAP);
    let trailing = 5.0 * CONTROL_WIDTH + 4.0 * CONTROL_GAP;
    Rect::new(
        HEADER_PAD_SIDE + leading,
        HEADER_PAD_TOP,
        (inner_width - leading - trailing - CONTROL_GAP).max(0.0),
        HEADER_CONTENT_HEIGHT,
    )
}

pub fn path_bar_area(window: &BrowserWindow) -> Rect {
    path_area_rect(window_width(window))
}

pub fn path_bar_scroll_bounds(window: &BrowserWindow) -> (Rect, f64, f64) {
    let style = UiStyle::builtin();
    ensure_path_segments_cache(window, &style);
    let area = path_bar_area(window);
    let content_width = window
        .render_cache
        .borrow()
        .path_segments
        .as_ref()
        .map(|cache| cache.content_width)
        .unwrap_or(0.0);
    let viewport_width = area.width.max(0.0);
    let max_offset = (content_width - viewport_width).max(0.0);
    let offset = window
        .path_scroll
        .unwrap_or(max_offset)
        .clamp(0.0, max_offset);
    (area, offset, max_offset)
}

pub fn scroll_path_bar_to(window: &mut BrowserWindow, target: f64) -> f64 {
    let (_, _, max_offset) = path_bar_scroll_bounds(window);
    let offset = target.clamp(0.0, max_offset);
    window.path_scroll = Some(offset);
    offset
}

pub(crate) fn compute_columns(listing: Rect, window: &BrowserWindow) -> ColumnLayout {
    let header = Rect::new(listing.x, listing.y, listing.width, COLUMN_HEADER_HEIGHT);
    let (name_min, size_width, modified_width) = resolved_column_widths(listing.width, window);
    let has_size = size_width > 0.0;
    let has_modified = modified_width > 0.0;
    let name_width = (listing.width - size_width - modified_width).max(name_min);
    let row_top = listing.y + COLUMN_HEADER_HEIGHT;
    let row_height = (listing.height - COLUMN_HEADER_HEIGHT).max(0.0);
    let size_column =
        has_size.then(|| Rect::new(listing.x + name_width, row_top, size_width, row_height));
    let modified_column = has_modified.then(|| {
        Rect::new(
            listing.x + name_width + size_width,
            row_top,
            modified_width,
            row_height,
        )
    });
    let name_column = Rect::new(listing.x, row_top, name_width, row_height);
    let name_header = Rect::new(listing.x, listing.y, name_width, COLUMN_HEADER_HEIGHT);
    let size_header =
        size_column.map(|rect| Rect::new(rect.x, listing.y, size_width, COLUMN_HEADER_HEIGHT));
    let modified_header = modified_column
        .map(|rect| Rect::new(rect.x, listing.y, modified_width, COLUMN_HEADER_HEIGHT));
    ColumnLayout {
        header,
        name_header,
        size_header,
        modified_header,
        name_column,
        size_column,
        modified_column,
        name_indicator: column_indicator_rect(name_header, true, column_header_title_width("name")),
        size_indicator: size_header
            .map(|rect| column_indicator_rect(rect, false, column_header_title_width("size"))),
        modified_indicator: modified_header
            .map(|rect| column_indicator_rect(rect, false, column_header_title_width("modified"))),
    }
}

pub(crate) fn preview_placeholder_content(preview: &PreviewView) -> (&'static str, &'static str) {
    match &preview.content {
        PreviewContent::Placeholder { glyph, note } => (glyph, note),
        PreviewContent::Loading { .. } => (crate::preview::PREVIEW_GLYPH_FILE, "..."),
        _ => (crate::preview::PREVIEW_GLYPH_FILE, "nothing selected"),
    }
}

pub(crate) fn placeholder_layout_metrics(
    style: &UiStyle,
    glyph_size: f64,
    note_size: f64,
    glyph: &str,
    note: &str,
) -> (LayoutMetrics, LayoutMetrics) {
    let white = Paint::new(1.0, 1.0, 1.0, 1.0);
    let glyph_metrics = text_metrics(style, glyph_size, white, TextStyleWeight::Normal, glyph);
    let note_metrics = text_metrics(style, note_size, white, TextStyleWeight::Normal, note);
    (glyph_metrics, note_metrics)
}

pub(crate) fn placeholder_geometry(
    style: &UiStyle,
    glyph_size: f64,
    note_size: f64,
    view: Rect,
    glyph: &str,
    note: &str,
) -> (Rect, Rect) {
    let (glyph_metrics, note_metrics) =
        placeholder_layout_metrics(style, glyph_size, note_size, glyph, note);
    let glyph_width = glyph_metrics.ink_width.max(1.0);
    let glyph_height = glyph_metrics.ink_height.max(1.0);
    let note_width = note_metrics.ink_width.max(1.0);
    let note_height = note_metrics.ink_height.max(1.0);
    let total = glyph_height + PLACEHOLDER_GAP + note_height;
    let top = (view.y + ((view.height - total) / 2.0).floor()).round();
    let glyph_x = (view.x + ((view.width - glyph_width) / 2.0).floor()).round();
    let note_x = (view.x + ((view.width - note_width) / 2.0).floor()).round();
    let glyph_rect = Rect::new(glyph_x, top, glyph_width, glyph_height);
    let note_rect = Rect::new(
        note_x,
        top + glyph_height + PLACEHOLDER_GAP,
        note_width,
        note_height,
    );
    (glyph_rect, note_rect)
}

struct PreviewMetrics {
    note_size: f64,
    row_height: f64,
    natural_details_height: f64,
}

fn preview_metrics(preview: &PreviewView, style: &UiStyle, font_size: f64) -> PreviewMetrics {
    let note_size = (font_size - 3.0).max(10.0);
    let note_metrics = text_metrics(
        style,
        note_size,
        Paint::new(1.0, 1.0, 1.0, 1.0),
        TextStyleWeight::Normal,
        "Ag",
    );
    let row_height = natural_height(&note_metrics);
    let natural_details_height = if preview.details.is_empty() {
        0.0
    } else {
        let rows = preview.details.len() as f64;
        rows * row_height + (rows - 1.0) * PANE_DETAILS_ROW_SPACING
    };
    PreviewMetrics {
        note_size,
        row_height,
        natural_details_height,
    }
}

struct PreviewStack {
    view: Rect,
    details: Option<Rect>,
    open_button: Option<Rect>,
}

fn stack_preview(
    pane: Rect,
    has_details: bool,
    button_size: (f64, f64),
    natural_details_height: f64,
    compact_view: Option<f64>,
) -> PreviewStack {
    let (button_width, button_height) = button_size;
    let has_button = button_height > 0.0;
    let mut gaps = 0.0;
    if has_details {
        gaps += PANE_SPACING;
    }
    if has_button {
        gaps += PANE_SPACING;
    }
    let other_fixed = (if has_button { button_height } else { 0.0 }) + gaps;
    let available_details = (pane.height - compact_view.unwrap_or(0.0) - other_fixed).max(0.0);
    let details_height = if has_details {
        natural_details_height.min(available_details)
    } else {
        0.0
    };
    let total_fixed = other_fixed + details_height;
    let view = if let Some(compact) = compact_view {
        let offset = ((pane.height - compact - total_fixed) / 2.0)
            .floor()
            .max(0.0);
        Rect::new(pane.x, pane.y + offset, pane.width, compact)
    } else {
        let view_height = (pane.height - total_fixed).max(0.0);
        Rect::new(pane.x, pane.y, pane.width, view_height)
    };
    let mut y = view.bottom();
    let details = has_details.then(|| {
        y = (y + PANE_SPACING).round();
        let rect = Rect::new(pane.x, y, pane.width, details_height);
        y = rect.bottom();
        rect
    });
    let open_button = has_button.then(|| {
        y = (y + PANE_SPACING).round();
        Rect::new(
            (pane.x + ((pane.width - button_width) / 2.0).floor()).round(),
            y,
            button_width,
            button_height,
        )
    });
    PreviewStack {
        view,
        details,
        open_button,
    }
}

struct PreviewDetailsLayout {
    content: Option<Rect>,
    scroll_offset: f64,
    scrollbar: Option<Rect>,
    label_width: f64,
    value_x: f64,
}

fn layout_preview_details(
    preview: &PreviewView,
    style: &UiStyle,
    note_size: f64,
    details: Option<Rect>,
    natural_details_height: f64,
) -> PreviewDetailsLayout {
    let content = details.map(|rect| {
        Rect::new(
            (rect.x + PANE_DETAILS_PAD_X).round(),
            rect.y,
            (rect.width - 2.0 * PANE_DETAILS_PAD_X).max(0.0).round(),
            rect.height,
        )
    });
    let details_height = details.map(|rect| rect.height).unwrap_or(0.0);
    let details_max_scroll = (natural_details_height - details_height).max(0.0);
    let scroll_offset = preview.details_scroll.offset.clamp(0.0, details_max_scroll);
    let scrollbar = details.and_then(|rect| {
        let state = ScrollState {
            offset: scroll_offset,
            content: natural_details_height,
            viewport: rect.height,
        };
        Scrollbar::new(PREVIEW_DETAILS_SCROLLBAR_SPEC)
            .layout(rect, &state)
            .map(|layout| layout.thumb)
    });
    let (label_width, value_x) = match content {
        Some(content) => {
            let label_width =
                preview_detail_label_width(style, note_size, &preview.details, content.width)
                    .ceil();
            (
                label_width,
                (content.x + label_width + PANE_DETAILS_COLUMN_SPACING).round(),
            )
        }
        None => (0.0, 0.0),
    };
    PreviewDetailsLayout {
        content,
        scroll_offset,
        scrollbar,
        label_width,
        value_x,
    }
}

pub(crate) fn compute_preview_layout(
    preview: &PreviewView,
    pane: Rect,
    style: &UiStyle,
    font_size: f64,
    icon_size: f64,
) -> PreviewLayout {
    let metrics = preview_metrics(preview, style, font_size);
    let note_size = metrics.note_size;
    let glyph_size = icon_size * 2.0;
    let button_size = preview_button_size(style, preview);
    let (placeholder_glyph, placeholder_note, compact_view) =
        preview_placeholder_layout(style, preview, glyph_size, note_size);
    let stack = stack_preview(
        pane,
        !preview.details.is_empty(),
        button_size,
        metrics.natural_details_height,
        compact_view,
    );
    let details = layout_preview_details(
        preview,
        style,
        note_size,
        stack.details,
        metrics.natural_details_height,
    );
    let (placeholder_glyph_ink, placeholder_label_ink, loading_dots) = preview_placeholder_parts(
        style,
        PreviewPlaceholderParts {
            preview,
            note_size,
            view: stack.view,
            glyph_size,
            compact_view,
            placeholder_glyph,
            placeholder_note,
        },
    );
    PreviewLayout {
        pane,
        inner: pane,
        view: stack.view,
        details: stack.details,
        details_content: details.content,
        details_content_height: metrics.natural_details_height,
        details_scroll_offset: details.scroll_offset,
        details_scrollbar: details.scrollbar,
        details_row_height: metrics.row_height,
        details_label_width: details.label_width,
        details_value_x: details.value_x,
        placeholder_glyph_ink,
        placeholder_label_ink,
        loading_dots,
        open_button: stack.open_button,
    }
}

struct PreviewPlaceholderParts<'a> {
    preview: &'a PreviewView,
    note_size: f64,
    view: Rect,
    glyph_size: f64,
    compact_view: Option<f64>,
    placeholder_glyph: &'static str,
    placeholder_note: &'static str,
}

fn preview_placeholder_parts(
    style: &UiStyle,
    parts: PreviewPlaceholderParts<'_>,
) -> (
    Option<Rect>,
    Option<Rect>,
    Option<tinshell_ui::loading::LoadingDots>,
) {
    let PreviewPlaceholderParts {
        preview,
        note_size,
        view,
        glyph_size,
        compact_view,
        placeholder_glyph,
        placeholder_note,
    } = parts;
    match &preview.content {
        PreviewContent::Loading { frame } => {
            let dots = tinshell_ui::loading::layout(&style.font_family, note_size, view, *frame);
            (None, Some(dots.bounds), Some(dots))
        }
        _ if compact_view.is_some() => {
            let (glyph_rect, note_rect) = placeholder_geometry(
                style,
                glyph_size,
                note_size,
                view,
                placeholder_glyph,
                placeholder_note,
            );
            (Some(glyph_rect), Some(note_rect), None)
        }
        _ => (None, None, None),
    }
}

fn preview_placeholder_layout(
    style: &UiStyle,
    preview: &PreviewView,
    glyph_size: f64,
    note_size: f64,
) -> (&'static str, &'static str, Option<f64>) {
    let (placeholder_glyph, placeholder_note) = preview_placeholder_content(preview);
    let compact_view = match &preview.content {
        PreviewContent::Still { .. }
        | PreviewContent::Animated { .. }
        | PreviewContent::Loading { .. } => None,
        _ => {
            let (glyph_metrics, note_metrics) = placeholder_layout_metrics(
                style,
                glyph_size,
                note_size,
                placeholder_glyph,
                placeholder_note,
            );
            Some(
                glyph_metrics.ink_height.max(1.0)
                    + PLACEHOLDER_GAP
                    + note_metrics.ink_height.max(1.0),
            )
        }
    };
    (placeholder_glyph, placeholder_note, compact_view)
}

fn preview_button_size(style: &UiStyle, preview: &PreviewView) -> (f64, f64) {
    let (button_width, button_height) = if preview.openable && preview.current.is_some() {
        let label_metrics = text_metrics(
            style,
            ACTION_FONT_SIZE,
            PRIMARY_INK,
            TextStyleWeight::SemiBold,
            "open",
        );
        (
            natural_width(&label_metrics) + 2.0 * PANE_BUTTON_PAD_X,
            (natural_height(&label_metrics) + 2.0 * PANE_BUTTON_PAD_Y).max(PANE_BUTTON_MIN_HEIGHT),
        )
    } else {
        (0.0, 0.0)
    };
    (button_width, button_height)
}

pub(crate) fn control_glyph(window: &BrowserWindow, control: BrowserControl) -> &'static str {
    match control {
        BrowserControl::Hidden if window.show_hidden => PREVIEW_GLYPH_HIDDEN_HIDE,
        BrowserControl::Preview if !window.preview_session.enabled => PREVIEW_GLYPH_EYE_OFF,
        _ => control.glyph(),
    }
}

pub(crate) fn control_enabled(window: &BrowserWindow, control: BrowserControl) -> bool {
    match control {
        BrowserControl::Back => window.can_go_back(),
        BrowserControl::Forward => window.can_go_forward(),
        BrowserControl::Up => window.can_go_up(),
        _ => true,
    }
}
