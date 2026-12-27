use super::*;

impl FilesApp {
    /// Restore recorded windows once at their saved view and placement.
    pub fn restore(&mut self) -> Result<(), String> {
        self.mount_lazy()
    }

    /// Restore recorded windows once at their saved view and placement.
    pub fn restore_once(&mut self, now_ms: u64) {
        self.now = now_ms;
        if self.session.is_restored() {
            return;
        }
        let stored = self.state.session();
        let mut valid_records = Vec::new();
        let mut payloads = Vec::new();
        for record in &stored.windows {
            let Some(payload) = FilesWindowPayload::parse(&record.state) else {
                continue;
            };
            if !Path::new(&payload.path).is_dir() {
                continue;
            }
            valid_records.push(record.clone());
            payloads.push(payload);
        }
        let active = stored
            .active
            .clone()
            .filter(|key| valid_records.iter().any(|record| &record.key == key));
        let saved_placement: Vec<PlacementWindow> = valid_records
            .iter()
            .map(|record| {
                PlacementWindow::new(
                    record.key.clone(),
                    record.title.clone(),
                    record.geometry.clone(),
                )
            })
            .collect();
        let _ = self
            .session
            .restore_begin(saved_placement, self.hypr.as_mut());
        let context = self.session.context();
        for record in &valid_records {
            let resolved = resolve_placement(&record.geometry, &context).geometry;
            self.session.set_geometry(record.key.clone(), resolved);
        }
        let pruned = WindowSession {
            windows: valid_records.clone(),
            active: active.clone(),
        };
        if pruned != stored {
            let _ = self.state.set_session(&pruned);
        }
        self.last_session = pruned;
        if valid_records.is_empty() {
            return;
        }
        let mut used_titles = BTreeSet::new();
        for (record, payload) in valid_records.iter().zip(payloads.iter()) {
            self.restore_window(record, payload, now_ms, &mut used_titles);
        }
        if let Some(active) = active
            && let Some(id) = self
                .registry
                .windows()
                .iter()
                .find(|window| window.key == active)
                .map(|window| window.id)
        {
            self.registry.focus(id);
        }
        self.session
            .restore_started(now_ms, FILES_PLACEMENT_POLL_MS);
    }

    pub(super) fn restore_window(
        &mut self,
        record: &WindowRecord,
        payload: &FilesWindowPayload,
        now_ms: u64,
        used_titles: &mut BTreeSet<String>,
    ) {
        let context = self.session.context();
        let resolved = resolve_placement(&record.geometry, &context);
        let geometry = resolved.geometry;
        let saved_width = if payload.width.is_finite() && payload.width > 0.0 {
            payload.width
        } else {
            geometry.w
        };
        let saved_height = if payload.height.is_finite() && payload.height > 0.0 {
            payload.height
        } else {
            geometry.h
        };
        let width = if resolved.clamped_output {
            saved_width.min(geometry.w)
        } else {
            saved_width
        };
        let height = if resolved.clamped_output {
            saved_height.min(geometry.h)
        } else {
            saved_height
        };
        let mut options = self.window_options();
        options.width = width.max(1.0);
        options.height = height.max(1.0);
        let id = match record
            .key
            .strip_prefix("files-")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|id| *id > 0 && self.registry.get(*id).is_none())
        {
            Some(id) => {
                self.registry.reserve_id(id);
                self.record_window_id(id);
                id
            }
            None => self.allocate_window_id(),
        };
        let mut window = BrowserWindow::new(id, &payload.path, options.clone());
        window.key = record.key.clone();
        let title = if !record.title.is_empty() && used_titles.insert(record.title.clone()) {
            record.title.clone()
        } else if used_titles.insert(record.key.clone()) {
            record.key.clone()
        } else {
            let mut candidate = format!("{}-{id}", record.key);
            while !used_titles.insert(candidate.clone()) {
                candidate.push('-');
            }
            candidate
        };
        window.title = title.clone();
        window.width = width;
        window.height = height;
        window.back_stack = payload.back_stack.clone();
        window.forward_stack = payload.forward_stack.clone();
        window.order = payload.sort_order();
        window.column_widths = payload.widths();
        window.pending_selection_path = payload.selected_path.clone();
        window.pending_selection_row = payload.selected_row;
        window.pending_scroll_offset = Some(payload.scroll_offset);
        window.pending_preview_item = payload.preview.item.clone();
        window.preview_session = payload.preview.session();
        window.preview_settings = payload.preview.settings(options.preview_settings);
        window.sync_preview_layout();
        window.frame.present();
        window.start_listing(&self.hub);
        self.registry.push(window);
        self.session
            .track_window(&record.key, title, Some(geometry), now_ms);
    }
}
