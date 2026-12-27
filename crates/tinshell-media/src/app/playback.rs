//! Backend pumping, ticking, picker and preview preferences.

use super::*;

impl MediaApp {
    pub fn poll_positions(&mut self) {
        for window in &mut self.windows {
            window.pipeline.poll_position();
        }
        self.pump_events();
    }

    /// Pump all window pipelines, apply events, and poll MPRIS calls.
    pub fn pump(&mut self) {
        for window in &mut self.windows {
            window.pipeline.pump();
        }
        self.pump_events();
    }

    pub(super) fn pump_events(&mut self) {
        let mut focus_playing: Option<usize> = None;
        for index in 0..self.windows.len() {
            let events: Vec<MediaEvent> =
                self.windows[index].events.borrow_mut().drain(..).collect();
            if events.is_empty() || self.windows[index].state.loading {
                continue;
            }
            let id = self.windows[index].id;
            let mut playing_now = false;
            let mut position_changed = false;
            for event in events {
                match event {
                    MediaEvent::State { playing } => {
                        self.pending_mpris_state = true;
                        if playing {
                            playing_now = true;
                        }
                    }
                    MediaEvent::Position { time_pos, duration } => {
                        let previous = self.windows[index].state.time_pos;
                        self.windows[index].state.apply_position(time_pos, duration);
                        if self.windows[index].state.mode == MediaWindowMode::Transport
                            && previous != self.windows[index].state.time_pos
                        {
                            position_changed = true;
                        }
                    }
                    MediaEvent::Title(_) => {
                        self.pending_mpris_metadata = true;
                    }
                    MediaEvent::Volume { .. } => {
                        self.pending_mpris_volume = true;
                    }
                    MediaEvent::Playlist { .. } | MediaEvent::Ended => {}
                    MediaEvent::Error(_) => {}
                    MediaEvent::VideoFrame(frame) => {
                        if frame.is_some() {
                            self.frame_counter = self.frame_counter.wrapping_add(1);
                        }
                        self.windows[index].state.apply_video_frame(frame);
                    }
                    MediaEvent::Art(frame) => {
                        if frame.is_some() {
                            self.frame_counter = self.frame_counter.wrapping_add(1);
                        }
                        self.windows[index].state.apply_art_frame(frame);
                    }
                }
            }
            if playing_now {
                focus_playing = Some(id);
            }
            if position_changed {
                self.mark_state_changed();
            }
        }
        if let Some(id) = focus_playing {
            self.focus_id(id);
        }
        self.refresh_active();
        self.flush_mpris();
    }

    pub(super) fn flush_mpris(&mut self) {
        let status = self.active_status();
        if let (Some(server), Some(status)) = (self.mpris.as_mut(), status) {
            if self.pending_mpris_state {
                server.emit_changed(&status, &["PlaybackStatus", "CanGoNext", "CanGoPrevious"]);
            }
            if self.pending_mpris_metadata {
                server.emit_changed(&status, &["Metadata"]);
            }
            if self.pending_mpris_volume {
                server.emit_changed(&status, &["Volume"]);
            }
        }
        self.pending_mpris_state = false;
        self.pending_mpris_metadata = false;
        self.pending_mpris_volume = false;
    }

    /// Advance timers, the animation clock, polling and MPRIS calls.
    pub fn tick(&mut self, now_ms: f64) {
        let elapsed = (now_ms - self.last_tick_ms).max(0.0);
        self.last_tick_ms = now_ms;
        self.now_ms = now_ms;
        self.poll_media_loads();
        self.drain_pickers();
        for window in &mut self.windows {
            window.state.tick_controls(now_ms);
            if !window.state.loading {
                window.state.advance_animation(elapsed.round() as u64);
            }
        }
        self.advance_loading_frames(now_ms.max(0.0) as u64);
        while let Some((_, target)) = self.take_preload_due(now_ms) {
            let _ = self.cached_still(&target);
        }
        if now_ms >= self.next_poll_ms {
            self.next_poll_ms = now_ms + self.poll_interval_ms;
            self.poll_positions();
        } else {
            self.pump();
        }
        let now_u64 = now_ms.max(0.0) as u64;
        let poll_ms = self.placement_poll_ms();
        let placement_tick =
            self.placement
                .tick(now_u64, self.hypr.as_mut(), poll_ms, &self.context);
        if placement_tick.dirty {
            self.write_state_now();
        }
        if self
            .state_deadline_ms
            .is_some_and(|deadline| deadline <= now_u64)
        {
            self.write_state_now();
        }
        self.poll_mpris();
    }

    pub(super) fn take_preload_due(&mut self, now_ms: f64) -> Option<(usize, String)> {
        if let Some((_, _, due)) = self.preloads.front()
            && *due <= now_ms
        {
            return self
                .preloads
                .pop_front()
                .map(|(id, target, _)| (id, target));
        }
        None
    }

    pub(super) fn request_picker(&mut self, id: usize) {
        let Some(window) = self.window(id) else {
            return;
        };
        if window.state.torn || window.state.loading {
            return;
        }
        let existing = self
            .pickers
            .iter()
            .find(|task| task.window_id == id)
            .or_else(|| self.pickers.first());
        if let Some(task) = existing {
            let _ = (self.picker_focus)(&task.prompt);
            return;
        }
        let wake = self.control.as_ref().map(|control| control.notifier());
        let prompt = spawn_file_chooser_prompt(
            self.picker_bus_address.clone(),
            FileChooserPromptRequest::Open(picker::media_open_request()),
            wake,
        );
        self.pickers.push(PickerTask {
            window_id: id,
            prompt,
        });
    }

    pub(super) fn cancel_picker(&mut self, id: usize) {
        if let Some(index) = self.pickers.iter().position(|task| task.window_id == id) {
            let task = self.pickers.remove(index);
            task.prompt.cancel();
        }
    }

    pub(super) fn drain_pickers(&mut self) {
        if self.pickers.is_empty() {
            return;
        }
        let mut remaining = Vec::new();
        let mut picked = Vec::new();
        for task in self.pickers.drain(..) {
            match task.prompt.poll() {
                Some(FileChooserPromptResult::Selected(path)) => {
                    picked.push((task.window_id, path));
                }
                Some(FileChooserPromptResult::Cancelled) => {}
                Some(FileChooserPromptResult::Failed(error)) => {
                    eprintln!("media: file prompt failed: {error}");
                }
                None => remaining.push(task),
            }
        }
        self.pickers = remaining;
        for (id, path) in picked {
            if self.window(id).is_none_or(|window| window.state.torn) {
                continue;
            }
            if media_kind(&path) == crate::classify::MediaKind::Other {
                eprintln!("media: ignored non-media file prompt selection: {path}");
                continue;
            }
            let _ = self.begin_media_load(id, path, false);
        }
    }

    pub(super) fn refresh_preload_schedule(&mut self, id: usize) {
        let target = self
            .window(id)
            .filter(|window| {
                !window.state.torn
                    && window.state.mode == MediaWindowMode::Viewer
                    && !window.state.empty
            })
            .and_then(|window| window.state.preload_target());
        match target {
            Some(target) => self.schedule_preload(id, target),
            None => self.cancel_preload(id),
        }
    }

    pub(super) fn cancel_preload(&mut self, id: usize) {
        self.preloads.retain(|(window_id, _, _)| *window_id != id);
    }
    pub fn preview_settings(&self) -> PreviewSettings {
        self.preview.settings()
    }

    pub fn preview_set_mode(&mut self, mode: PreviewMode) -> PreviewSettings {
        self.preview.set_mode(mode)
    }

    pub fn preview_toggle(&mut self) -> PreviewSettings {
        self.preview.toggle()
    }

    pub fn preview_set_enabled(&mut self, enabled: bool) -> PreviewSettings {
        self.preview.set_enabled(enabled)
    }

    pub fn preview_set_width(&mut self, width: i64) -> PreviewSettings {
        self.preview.set_width(width)
    }

    pub fn pipeline_volume(&self) -> f64 {
        self.active_transport_index()
            .map_or(100.0, |index| self.windows[index].pipeline.volume())
    }

    pub fn pipeline_set_volume(&mut self, volume: f64) {
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.set_volume(volume);
        }
        self.pump();
        self.mark_state_changed();
    }

    pub fn schedule_preload(&mut self, id: usize, target: String) {
        self.preloads.retain(|(window_id, _, _)| *window_id != id);
        let due = self.now_ms + crate::window::PRELOAD_DELAY_MS as f64;
        self.preloads.push_back((id, target, due));
    }

    /// Return `path`'s decoded still, decoding and caching it on first use.
    pub fn cached_still(
        &mut self,
        path: &str,
    ) -> Result<Rc<cairo::ImageSurface>, crate::cache::StillCacheError> {
        if let Some(hit) = self.still_cache.get(path) {
            return Ok(hit);
        }
        let surface = tinshell_ui::load_still(std::path::Path::new(path))
            .map_err(|error| crate::cache::StillCacheError::Decode(error.to_string()))?;
        let surface = Rc::new(surface);
        self.still_cache.insert(path, Rc::clone(&surface));
        Ok(surface)
    }

    pub fn clear_still_cache(&mut self) {
        self.still_cache.clear();
    }
}
