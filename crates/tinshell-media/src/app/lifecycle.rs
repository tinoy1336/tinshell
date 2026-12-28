//! Service hooks, deadlines, lazy mount and active window state.

use super::*;

impl MediaApp {
    /// Attach transport ticking to the shared service loop. No window means
    /// no timer work.
    pub fn attach_service_hooks(service: &mut Service<Self>) {
        service.set_hooks(
            ServiceHooks::new().with_tick(|app: &mut Self, now_ms: u64| {
                if !app.windows.is_empty() {
                    app.tick(now_ms as f64);
                }
            }),
        );
    }

    /// Wrap the app in the shared service loop with transport ticking attached.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        Self::attach_service_hooks(&mut service);
        Ok(service)
    }

    /// Next animation, control fade or position-poll deadline.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        if self.windows.is_empty() && self.state_deadline_ms.is_none() && self.loads.is_empty() {
            return None;
        }
        let mut next = Some(self.next_poll_ms.max(0.0) as u64);
        let now_u64 = self.now_ms.max(0.0) as u64;
        for window in &self.windows {
            if let Some(deadline) = window.state.next_tick_deadline_ms(self.now_ms) {
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
            if window.pipeline.is_playing()
                && (window.state.video_frame.is_some() || window.state.controls.visible)
            {
                let deadline = now_u64.saturating_add(VIDEO_FRAME_DEADLINE_MS);
                next = Some(next.map_or(deadline, |current| current.min(deadline)));
            }
        }
        for deadline in [
            self.state_deadline_ms,
            self.load_frame_ms,
            self.placement.poll_deadline(),
            self.placement.write_deadline(),
            self.placement.failsafe_deadline(),
        ]
        .into_iter()
        .flatten()
        {
            next = Some(next.map_or(deadline, |current| current.min(deadline)));
        }
        next
    }

    /// Hash of rendered window state so frame and transport updates present
    /// without redrawing an idle window.
    pub fn render_fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.frame_counter.hash(&mut hasher);
        self.preview.revision().hash(&mut hasher);
        for window in &self.windows {
            let state = &window.state;
            window.id.hash(&mut hasher);
            let mode = match state.mode {
                MediaWindowMode::Viewer => 0u8,
                MediaWindowMode::Transport => 1,
            };
            mode.hash(&mut hasher);
            state.empty.hash(&mut hasher);
            state.loading.hash(&mut hasher);
            state.loading_frame.hash(&mut hasher);
            state.path.hash(&mut hasher);
            state.ring.len().hash(&mut hasher);
            state.ring_index.hash(&mut hasher);
            state.zoom_label().hash(&mut hasher);
            match state.zoom {
                Zoom::Fit => 0u8.hash(&mut hasher),
                Zoom::Scaled(scale) => {
                    1u8.hash(&mut hasher);
                    scale.to_bits().hash(&mut hasher);
                }
            }
            state.pan.x.to_bits().hash(&mut hasher);
            state.pan.y.to_bits().hash(&mut hasher);
            state.device_scale.to_bits().hash(&mut hasher);
            state.img_w.hash(&mut hasher);
            state.img_h.hash(&mut hasher);
            state.vid_w.hash(&mut hasher);
            state.vid_h.hash(&mut hasher);
            state.time_pos.map(f64::to_bits).hash(&mut hasher);
            state.duration.map(f64::to_bits).hash(&mut hasher);
            state.controls.visible.hash(&mut hasher);
            state.controls.opacity.to_bits().hash(&mut hasher);
            state.scrubbing.hash(&mut hasher);
            state.scrub_fraction.to_bits().hash(&mut hasher);
            state.hover_name.hash(&mut hasher);
            state.hover_zoom.hash(&mut hasher);
            state.animation_frames().hash(&mut hasher);
            self.placement
                .is_sole_tiled(&media_window_key(window.id))
                .hash(&mut hasher);
            state.torn.hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn mount_lazy(&mut self) -> Result<(), String> {
        self.restore_once(self.now_ms.max(0.0) as u64);
        Ok(())
    }

    pub fn unmount_lazy(&mut self) {
        if !self.windows.is_empty() {
            self.placement.flush(self.hypr.as_mut());
            self.write_state_now();
        }
        self.destroy_windows();
        self.placement.reset();
        self.state_deadline_ms = None;
        self.restored = false;
        self.unload_requested = false;
        self.stop_mpris();
        for task in self.pickers.drain(..) {
            task.prompt.cancel();
        }
        self.loads.clear();
        self.load_frame_ms = None;
        self.windows.clear();
        self.active = ActiveMedia::new();
        self.preloads.clear();
    }

    /// True when the last media window closed and the host should arm idle
    /// unload.
    pub fn take_unload_request(&mut self) -> bool {
        std::mem::take(&mut self.unload_requested)
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn window_state(&self, id: usize) -> Option<&MediaWindowState> {
        self.window(id).map(|window| &window.state)
    }

    pub fn window_state_mut(&mut self, id: usize) -> Option<&mut MediaWindowState> {
        self.window_mut(id).map(|window| &mut window.state)
    }

    pub fn window_ids(&self) -> Vec<usize> {
        self.windows.iter().map(|window| window.id).collect()
    }

    pub fn active_window_id(&self) -> Option<usize> {
        self.active_index().map(|index| self.windows[index].id)
    }

    pub fn active_transport_id(&self) -> Option<usize> {
        self.active_transport_index()
            .map(|index| self.windows[index].id)
    }

    pub fn active_status(&self) -> Option<MediaStatus> {
        let index = self.active_transport_index()?;
        Some(self.windows[index].pipeline.status())
    }

    pub fn playlist(&self) -> Option<Vec<crate::types::PlaylistEntry>> {
        let index = self.active_transport_index()?;
        Some(self.windows[index].pipeline.playlist())
    }

    pub(super) fn window(&self, id: usize) -> Option<&MediaWindow> {
        self.windows.iter().find(|window| window.id == id)
    }

    pub(super) fn window_mut(&mut self, id: usize) -> Option<&mut MediaWindow> {
        self.windows.iter_mut().find(|window| window.id == id)
    }

    pub(super) fn index_of(&self, id: usize) -> Option<usize> {
        self.windows.iter().position(|window| window.id == id)
    }

    pub(super) fn active_index(&self) -> Option<usize> {
        if let Some(index) = self.last_focused.and_then(|id| self.index_of(id)) {
            return Some(index);
        }
        self.windows.len().checked_sub(1)
    }

    pub(super) fn active_transport_index(&self) -> Option<usize> {
        let active = self.active_index()?;
        if self.windows[active].state.mode == MediaWindowMode::Transport {
            return Some(active);
        }
        let last = self.last_transport.and_then(|id| self.index_of(id))?;
        (self.windows[last].state.mode == MediaWindowMode::Transport).then_some(last)
    }

    pub(super) fn active_viewer_index(&self) -> Option<usize> {
        let active = self.active_index()?;
        (self.windows[active].state.mode == MediaWindowMode::Viewer).then_some(active)
    }

    pub(super) fn transport_fallback(&self) -> Option<usize> {
        self.windows
            .iter()
            .rposition(|window| window.state.mode == MediaWindowMode::Transport)
    }

    pub(super) fn focus_id(&mut self, id: usize) {
        self.last_focused = Some(id);
        self.refresh_active();
    }

    pub(super) fn refresh_active(&mut self) {
        let last_valid = self
            .last_transport
            .and_then(|id| self.index_of(id))
            .filter(|index| self.windows[*index].state.mode == MediaWindowMode::Transport);
        if last_valid.is_none() {
            self.last_transport = self
                .transport_fallback()
                .map(|index| self.windows[index].id);
        }
        if let Some(active) = self.active_index() {
            let id = self.windows[active].id;
            if self.windows[active].state.mode == MediaWindowMode::Transport {
                self.last_transport = Some(id);
            }
            self.active.set_focused(Some(id));
        } else {
            self.active.set_focused(None);
        }
        let transport = self
            .active_transport_index()
            .map(|index| self.windows[index].id);
        self.active.set_playing(transport);
        let playable = self
            .active_transport_index()
            .is_some_and(|index| !self.windows[index].state.empty);
        if playable && !self.mpris_gate {
            self.mpris_gate = true;
            self.start_mpris();
        } else if !playable && self.mpris_gate {
            self.mpris_gate = false;
            self.stop_mpris();
        }
    }

    /// Attach the host loop readiness handle so D-Bus calls wake the media
    /// MPRIS server immediately instead of waiting for the next poll tick.
    pub fn attach_wake(&mut self, control: RuntimeControl) {
        self.control = Some(control);
        self.ensure_mpris_watch();
    }

    pub(super) fn ensure_mpris_watch(&mut self) {
        if self.mpris_watch.is_some() {
            return;
        }
        let (Some(control), Some(server)) = (&self.control, &self.mpris) else {
            return;
        };
        if let Ok(stream) = server.try_clone_stream() {
            self.mpris_watch = control.watch_readable(stream).ok();
        }
    }

    pub(super) fn start_mpris(&mut self) {
        if self.mpris.is_some() {
            self.ensure_mpris_watch();
            return;
        }
        let bus_name = self.env.identity.service_names().mpris_bus.clone();
        if let Ok(server) = MprisServer::start(&bus_name) {
            self.mpris = Some(server);
            self.ensure_mpris_watch();
        }
    }

    pub(super) fn stop_mpris(&mut self) {
        self.mpris_watch = None;
        self.mpris = None;
    }

    pub(super) fn config_size(&self) -> (f64, f64) {
        let width = self
            .config
            .get("window.width")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(670.0);
        let height = self
            .config
            .get("window.height")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(380.0);
        (width, height)
    }

    pub fn auto_hide_ms(&self) -> f64 {
        self.config
            .get("timing.autoHideMs")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(3000.0)
    }
}
