use super::*;

impl FilesApp {
    pub(super) fn scrollbar_target_at(
        &self,
        window_id: u64,
        x: f64,
        y: f64,
    ) -> Option<ScrollbarTarget> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        if let Some(menu) = &layout.breadcrumb_menu
            && menu.max_horizontal_scroll > 0.0
        {
            let state = ScrollState {
                offset: menu.horizontal_scroll_offset,
                content: menu.content_width,
                viewport: menu.label_viewport_width,
            };
            if Scrollbar::new(crate::render::BREADCRUMB_H_SCROLLBAR_SPEC)
                .hit_test(menu.rect, &state, point)
                .is_some()
            {
                return Some(ScrollbarTarget::BreadcrumbHorizontal);
            }
        }
        if let Some(list) = layout.list {
            let viewport = crate::render::listing_scrollbar_viewport(list);
            if window
                .listing_scrollbar
                .hit_test(viewport, &window.scroll, point)
                .is_some()
            {
                return Some(ScrollbarTarget::Listing);
            }
            if window.scroll.max_offset() > 0.0
                && crate::render::listing_scrollbar_gutter_contains(list, x, y)
            {
                return Some(ScrollbarTarget::Listing);
            }
        }
        if let Some(preview) = &layout.preview
            && let Some(details) = preview.details
        {
            let state = ScrollState {
                offset: preview.details_scroll_offset,
                content: preview.details_content_height,
                viewport: details.height,
            };
            if Scrollbar::new(crate::render::PREVIEW_DETAILS_SCROLLBAR_SPEC)
                .hit_test(details, &state, point)
                .is_some()
            {
                return Some(ScrollbarTarget::PreviewDetails);
            }
        }
        None
    }

    pub(super) fn begin_scrollbar_drag(&mut self, window_id: u64, x: f64, y: f64) -> bool {
        let now = self.now;
        let Some(window) = self.registry.get_mut(window_id) else {
            return false;
        };
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        if begin_breadcrumb_scrollbar_drag(
            window,
            &layout,
            point,
            window_id,
            &mut self.scrollbar_drag,
        ) {
            return true;
        }
        if let Some(list) = layout.list {
            let viewport = crate::render::listing_scrollbar_viewport(list);
            let in_gutter = crate::render::listing_scrollbar_gutter_contains(list, x, y);
            if in_gutter
                && window.scroll.max_offset() > 0.0
                && window
                    .listing_scrollbar
                    .hit_test(viewport, &window.scroll, point)
                    .is_none()
            {
                window.set_listing_scrollbar_pointer(true, true, now);
            }
            if let Some(hit) = window
                .listing_scrollbar
                .hit_test(viewport, &window.scroll, point)
            {
                if hit == ScrollbarHit::Track
                    && let Some(offset) =
                        window
                            .listing_scrollbar
                            .track_click_offset(viewport, &window.scroll, point)
                {
                    window.scroll.scroll_to(offset);
                    window.hover_row = None;
                }
                window.note_listing_scrollbar_activity(now);
                let grab_offset = window
                    .listing_scrollbar
                    .layout(viewport, &window.scroll)
                    .map(|scrollbar| point.y - scrollbar.thumb.y)
                    .unwrap_or(0.0);
                self.scrollbar_drag = Some(ScrollbarDrag {
                    window_id,
                    target: ScrollbarTarget::Listing,
                    grab_offset,
                });
                return true;
            }
        }
        if let Some(preview) = &layout.preview
            && let Some(details) = preview.details
        {
            let sb = Scrollbar::new(crate::render::PREVIEW_DETAILS_SCROLLBAR_SPEC);
            let initial = ScrollState {
                offset: preview.details_scroll_offset,
                content: preview.details_content_height,
                viewport: details.height,
            };
            if let Some(hit) = sb.hit_test(details, &initial, point) {
                window
                    .preview
                    .details_scroll
                    .resize(preview.details_content_height, details.height);
                if hit == ScrollbarHit::Track
                    && let Some(offset) = sb.track_click_offset(details, &initial, point)
                {
                    window.preview.details_scroll.scroll_to(offset);
                }
                let state = ScrollState {
                    offset: window.preview.details_scroll.offset,
                    content: window.preview.details_scroll.content,
                    viewport: window.preview.details_scroll.viewport,
                };
                let grab_offset = sb
                    .layout(details, &state)
                    .map(|scrollbar| point.y - scrollbar.thumb.y)
                    .unwrap_or(0.0);
                self.scrollbar_drag = Some(ScrollbarDrag {
                    window_id,
                    target: ScrollbarTarget::PreviewDetails,
                    grab_offset,
                });
                return true;
            }
        }
        false
    }

    pub(super) fn update_scrollbar_drag(&mut self, x: f64, y: f64) {
        let Some(drag) = self.scrollbar_drag else {
            return;
        };
        let now = self.now;
        let point = Point::new(x, y);
        let Some(window) = self.registry.get_mut(drag.window_id) else {
            self.scrollbar_drag = None;
            return;
        };
        let layout = crate::render::compute_layout(window);
        match drag.target {
            ScrollbarTarget::Listing => {
                if let Some(list) = layout.list {
                    let viewport = crate::render::listing_scrollbar_viewport(list);
                    if let Some(offset) = window.listing_scrollbar.drag_offset(
                        viewport,
                        &window.scroll,
                        point,
                        drag.grab_offset,
                    ) && window.scroll.scroll_to(offset)
                    {
                        window.hover_row = None;
                    }
                    window.note_listing_scrollbar_activity(now);
                }
            }
            ScrollbarTarget::BreadcrumbHorizontal => {
                if let Some(menu_layout) = &layout.breadcrumb_menu
                    && let Some(menu) = window.breadcrumb_menu.as_mut()
                    && let Some(offset) =
                        tinshell_ui::path_navigator::drag_breadcrumb_popup_scrollbar(
                            menu_layout,
                            point,
                            drag.grab_offset,
                        )
                {
                    menu.horizontal_scroll_offset = offset;
                }
            }
            ScrollbarTarget::PreviewDetails => {
                if let Some(preview) = &layout.preview
                    && let Some(details) = preview.details
                {
                    window
                        .preview
                        .details_scroll
                        .resize(preview.details_content_height, details.height);
                    let state = ScrollState {
                        offset: window.preview.details_scroll.offset,
                        content: window.preview.details_scroll.content,
                        viewport: window.preview.details_scroll.viewport,
                    };
                    if let Some(offset) = Scrollbar::new(
                        crate::render::PREVIEW_DETAILS_SCROLLBAR_SPEC,
                    )
                    .drag_offset(details, &state, point, drag.grab_offset)
                    {
                        window.preview.details_scroll.scroll_to(offset);
                    }
                }
            }
        }
    }

    pub(super) fn pointer_hit(&self, window_id: u64, x: f64, y: f64) -> Option<WidgetId> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        layout.hit_map(window).hit(Point::new(x, y))
    }

    pub(super) fn in_listing_scrollbar_gutter(&self, window_id: u64, x: f64, y: f64) -> bool {
        self.registry.get(window_id).is_some_and(|window| {
            crate::render::compute_layout(window)
                .list
                .is_some_and(|list| crate::render::listing_scrollbar_gutter_contains(list, x, y))
        })
    }

    pub(super) fn begin_divider_drag(&mut self, window_id: u64, x: f64) {
        let Some(window) = self.registry.get(window_id) else {
            return;
        };
        let start_width = window
            .preview
            .width
            .max(0.0)
            .min(crate::render::preview_max_width(window));
        self.divider_dragging = true;
        self.divider_drag = Some((
            window_id,
            tinshell_ui::preview_divider::PreviewDividerDrag::begin(x, start_width),
        ));
    }

    pub(super) fn update_divider_drag(&mut self, window_id: u64, x: f64) {
        let Some((owner, mut drag)) = self.divider_drag else {
            return;
        };
        if owner != window_id {
            return;
        }
        let limit = self
            .registry
            .get(window_id)
            .map(crate::render::preview_max_width)
            .unwrap_or(f64::INFINITY);
        let asked = drag.asked_width(x, limit);
        let reenable = drag.reenable(asked);
        let preview_store = &mut self.preview_store;
        let Some(window) = self.registry.get_mut(window_id) else {
            return;
        };
        if reenable {
            window
                .preview_session
                .set_enabled(true, preview_store, false);
        }
        let outcome =
            crate::preview::divider_drag(asked, &mut window.preview_session, preview_store);
        if !outcome.folded && outcome.width as i64 != preview_store.settings().width {
            preview_store.set_width(outcome.width as i64);
        }
        window.preview_settings = preview_store.settings();
        window.sync_preview_layout();
        window.follow_preview();
        drag.snapped = outcome.folded;
        self.divider_drag = Some((owner, drag));
        // The width is shared state; every other open browser takes the new
        // side-slot size in the same step as the dragged one.
        self.refresh_all();
    }

    pub(super) fn begin_column_drag(
        &mut self,
        window_id: u64,
        boundary: ColumnResizeBoundary,
        x: f64,
    ) {
        let Some(window) = self.registry.get(window_id) else {
            return;
        };
        let Some(columns) = crate::render::compute_layout(window).columns else {
            return;
        };
        let Some(resize) = ColumnResize::begin(
            boundary,
            x,
            columns.name_column.width,
            columns.size_column.map(|rect| rect.width).unwrap_or(0.0),
            columns
                .modified_column
                .map(|rect| rect.width)
                .unwrap_or(0.0),
            crate::render::column_title_widths(window),
        ) else {
            return;
        };
        self.column_drag = Some(ColumnDrag { window_id, resize });
    }

    pub(super) fn update_column_drag(&mut self, x: f64) {
        let Some(drag) = self.column_drag else {
            return;
        };
        let Some(window) = self.registry.get_mut(drag.window_id) else {
            self.column_drag = None;
            return;
        };
        let _ = drag.resize.update(x, &mut window.column_widths);
        window.hover_column = None;
    }

    pub(super) fn update_drag_motion(&mut self, window_id: u64, x: f64, y: f64) {
        let started = {
            let Some(drag) = self.drag.as_mut() else {
                return;
            };
            if drag.window_id != window_id {
                return;
            }
            drag.last_x = x;
            drag.last_y = y;
            if !drag.started {
                let dx = x - drag.start_x;
                let dy = y - drag.start_y;
                if dx * dx + dy * dy >= DRAG_THRESHOLD_PX * DRAG_THRESHOLD_PX {
                    drag.started = true;
                    if let Ok(icon) = crate::render::render_drag_icon(drag.emoji, drag.count) {
                        self.pending_drag_start = Some(DragStartRequest {
                            serial: drag.serial,
                            paths: drag.paths.clone(),
                            text: None,
                            icon,
                        });
                    }
                    self.last_row_press = None;
                }
            }
            if drag.started && !drag.wayland_requested {
                let ghost = DragGhostVisual {
                    x,
                    y,
                    emoji: drag.emoji,
                    count: drag.count,
                };
                if let Some(window) = self.registry.get_mut(window_id) {
                    window.drag_ghost = Some(ghost);
                }
            }
            drag.started
        };
        if started {
            self.update_drop_hover(window_id, x, y);
        }
    }

    pub(super) fn update_drop_hover(&mut self, window_id: u64, x: f64, y: f64) {
        let target = self.drop_hover_target_at(window_id, x, y);
        let now = self.now;
        if let Some(window) = self.registry.get_mut(window_id) {
            window.set_drop_hover(target, now);
        }
    }

    pub(super) fn clear_drop_hover_for(&mut self, window_id: u64) {
        if let Some(window) = self.registry.get_mut(window_id) {
            window.clear_drop_hover();
        }
    }

    pub(super) fn finish_drag_pointer(&mut self, window_id: u64, x: f64, y: f64) {
        self.pending_drag_start = None;
        let Some(drag) = self.drag.take() else {
            return;
        };
        if let Some(window) = self.registry.get_mut(window_id) {
            window.drag_ghost = None;
            window.clear_drop_hover();
        }
        if !drag.started {
            if drag.pressed_selected
                && let Some(window) = self.registry.get_mut(window_id)
            {
                window.click_row(drag.press_index);
            }
            return;
        }
        if drag.wayland_requested {
            return;
        }
        let Some(dest_dir) = self.drop_target_at(window_id, x, y) else {
            return;
        };
        let result = if let Some(window) = self.registry.get_mut(window_id) {
            window.drop_paths(&drag.paths, &dest_dir, DropAction::Move, &self.hub)
        } else {
            Ok(())
        };
        if let Err(error) = result
            && let Some(window) = self.registry.get_mut(window_id)
        {
            window.set_error(Some(error));
        }
    }

    pub(super) fn drop_target_at(&self, window_id: u64, x: f64, y: f64) -> Option<String> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        if window.breadcrumb_menu_interactive()
            && let Some(hit) = layout.hit_map(window).hit(point)
            && hit.0 >= HIT_BREADCRUMB_ROW_BASE
            && let Some(menu) = &window.breadcrumb_menu
        {
            let index = (hit.0 - HIT_BREADCRUMB_ROW_BASE) as usize;
            if let Some(entry) = menu.entries.get(index) {
                return Some(entry.path.clone());
            }
        }
        if let Some(hit) = layout.hit_map(window).hit(point) {
            let row_count = window.rows.len() as u64;
            if hit.0 >= HIT_ROW_BASE && hit.0 < HIT_ROW_BASE + row_count {
                let entry = &window.rows[(hit.0 - HIT_ROW_BASE) as usize];
                return is_directory_entry(entry).then(|| entry.path.clone());
            }
            if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&hit.0) {
                let index = (hit.0 - HIT_SEGMENT_BASE) as usize;
                if let Some(segment) = layout.segments.get(index)
                    && !segment.target.is_empty()
                {
                    return Some(segment.target.to_string());
                }
                return None;
            }
        }
        if let Some(list) = layout.list
            && x >= list.x
            && x < list.right()
            && y >= list.y
            && y < list.bottom()
        {
            return Some(window.path.clone());
        }
        None
    }

    pub(super) fn drop_target_valid(paths: &[String], dest_dir: &str) -> bool {
        if paths.is_empty() || !std::path::Path::new(dest_dir).is_dir() {
            return false;
        }
        for source in paths {
            if std::fs::symlink_metadata(source).is_err() {
                return false;
            }
            let target = crate::fs::join(dest_dir, &crate::fs::basename(source));
            if target == *source {
                return false;
            }
            let prefix = if source.ends_with('/') {
                source.clone()
            } else {
                format!("{source}/")
            };
            if target.starts_with(&prefix) {
                return false;
            }
        }
        true
    }

    pub(super) fn drop_hover_target_at(
        &self,
        window_id: u64,
        x: f64,
        y: f64,
    ) -> Option<DropHoverTarget> {
        let window = self.registry.get(window_id)?;
        let layout = crate::render::compute_layout(window);
        let point = Point::new(x, y);
        let paths = self
            .drag
            .as_ref()
            .filter(|drag| drag.window_id == window_id)
            .map(|drag| drag.paths.as_slice());
        let valid = |dest_dir: &str| -> bool {
            match paths {
                Some(paths) => Self::drop_target_valid(paths, dest_dir),
                None => std::path::Path::new(dest_dir).is_dir(),
            }
        };
        if window.breadcrumb_menu_interactive()
            && let Some(hit) = layout.hit_map(window).hit(point)
            && hit.0 >= HIT_BREADCRUMB_ROW_BASE
            && let Some(menu) = &window.breadcrumb_menu
        {
            let index = (hit.0 - HIT_BREADCRUMB_ROW_BASE) as usize;
            if let Some(entry) = menu.entries.get(index) {
                return valid(&entry.path).then_some(DropHoverTarget::BreadcrumbPopupRow(index));
            }
            return None;
        }
        if let Some(hit) = layout.hit_map(window).hit(point) {
            let row_count = window.rows.len() as u64;
            if hit.0 >= HIT_ROW_BASE && hit.0 < HIT_ROW_BASE + row_count {
                let index = (hit.0 - HIT_ROW_BASE) as usize;
                let entry = &window.rows[index];
                return (is_directory_entry(entry) && valid(&entry.path))
                    .then_some(DropHoverTarget::Row(index));
            }
            if (HIT_SEGMENT_BASE..=HIT_SEGMENT_END).contains(&hit.0) {
                let index = (hit.0 - HIT_SEGMENT_BASE) as usize;
                if let Some(segment) = layout.segments.get(index)
                    && !segment.target.is_empty()
                {
                    return valid(&segment.target)
                        .then_some(DropHoverTarget::BreadcrumbSegment(index));
                }
                return None;
            }
        }
        if let Some(list) = layout.list
            && x >= list.x
            && x < list.right()
            && y >= list.y
            && y < list.bottom()
            && valid(&window.path)
        {
            return Some(DropHoverTarget::ListingBackground);
        }
        None
    }
}

fn begin_breadcrumb_scrollbar_drag(
    window: &mut BrowserWindow,
    layout: &crate::render::BrowserLayout,
    point: Point,
    window_id: u64,
    scrollbar_drag: &mut Option<ScrollbarDrag>,
) -> bool {
    if let Some(menu_layout) = &layout.breadcrumb_menu
        && menu_layout.max_horizontal_scroll > 0.0
    {
        let sb = Scrollbar::new(crate::render::BREADCRUMB_H_SCROLLBAR_SPEC);
        let initial = ScrollState {
            offset: menu_layout.horizontal_scroll_offset,
            content: menu_layout.content_width,
            viewport: menu_layout.label_viewport_width,
        };
        if let Some(hit) = sb.hit_test(menu_layout.rect, &initial, point) {
            let mut grab_offset = 0.0;
            if let Some(menu) = window.breadcrumb_menu.as_mut() {
                if hit == ScrollbarHit::Track
                    && let Some(offset) = sb.track_click_offset(menu_layout.rect, &initial, point)
                {
                    menu.horizontal_scroll_offset =
                        offset.clamp(0.0, menu_layout.max_horizontal_scroll);
                }
                let state = ScrollState {
                    offset: menu.horizontal_scroll_offset,
                    content: menu_layout.content_width,
                    viewport: menu_layout.label_viewport_width,
                };
                grab_offset = sb
                    .layout(menu_layout.rect, &state)
                    .map(|scrollbar| point.x - scrollbar.thumb.x)
                    .unwrap_or(0.0);
            }
            *scrollbar_drag = Some(ScrollbarDrag {
                window_id,
                target: ScrollbarTarget::BreadcrumbHorizontal,
                grab_offset,
            });
            return true;
        }
    }
    false
}
