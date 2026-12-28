//! Window creation, opening, media loading, closing and surface rendering.

use super::*;

impl MediaApp {
    pub(super) fn create_window(&mut self, path: Option<String>, ring: Option<RingLoad>) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let used: BTreeSet<usize> = self
            .windows
            .iter()
            .map(|window| window.state.spec.index)
            .collect();
        let mut index = 0;
        while used.contains(&index) {
            index += 1;
        }
        let (width, height) = self.config_size();
        let mut spec = MediaWindowSpec::new(index, width, height);
        spec.mode = MediaWindowMode::Transport;
        let mut state = MediaWindowState::new(spec, self.env.paths.home.clone());
        let backend = Box::new(LazyBackend::new(Rc::clone(&self.factory)));
        let events: Rc<RefCell<Vec<MediaEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let queue = Rc::clone(&events);
        let mut pipeline = Pipeline::new(backend, self.env.paths.home.to_string_lossy());
        pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
        if let Some(load) = ring {
            state.load_ring("", Some(load));
        } else if let Some(path) = path {
            state.load(&path);
            if state.mode == MediaWindowMode::Transport {
                pipeline.open(&path);
            }
            state.show_controls(self.now_ms, self.auto_hide_ms());
        }
        self.windows.push(MediaWindow {
            id,
            state,
            pipeline,
            events,
            still_surface: None,
            restore_payload: None,
        });
        let title = self.windows[index].state.spec.title();
        let geometry = {
            let window = &self.windows[index];
            WindowGeometry::new(
                0.0,
                0.0,
                window.state.view_w.max(1.0),
                window.state.view_h.max(1.0),
            )
        };
        self.placement.track_window(
            &media_window_key(id),
            title,
            Some(geometry),
            self.now_ms.max(0.0) as u64,
        );
        self.focus_id(id);
        self.refresh_preload_schedule(id);
        self.pump();
        self.mark_state_changed();
        id
    }

    fn resolve_open_target(&self, path: Option<&str>) -> Result<Option<String>, String> {
        match path {
            Some(target) => match resolve_target(target, &self.env.paths.home) {
                Target::Resolved(path) => Ok(Some(path)),
                Target::Refused(reason) => Err(reason),
            },
            None => Ok(None),
        }
    }

    pub fn open_path(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = self.resolve_open_target(path)?;
        if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            if let Some(path) = resolved {
                self.load_into(id, &path);
            }
            return Ok(());
        }
        self.create_window(resolved, None);
        Ok(())
    }

    pub(super) fn load_into(&mut self, id: usize, path: &str) {
        self.loads.retain(|load| load.window_id != id);
        self.cancel_window_gestures(id);
        let transport = !crate::classify::is_still_image(path);
        let now = self.now_ms;
        let auto_hide = self.auto_hide_ms();
        if let Some(window) = self.window_mut(id) {
            window.state.end_loading();
            window.still_surface = None;
            window.restore_payload = None;
            window.state.load(path);
            if transport {
                window.pipeline.open(path);
                window.state.show_controls(now, auto_hide);
            } else {
                window.pipeline.clear_playlist();
                window.state.time_pos = None;
                window.state.duration = None;
            }
        }
        self.refresh_preload_schedule(id);
        self.refresh_active();
        self.pump();
        self.mark_state_changed();
    }

    /// Open a path through the deferred background loader used by commands
    /// and cold-start arguments.
    pub fn open_path_deferred(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = self.resolve_open_target(path)?;
        if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            if let Some(path) = resolved {
                self.begin_media_load(id, path, false)?;
            }
            return Ok(());
        }
        let id = self.create_window(None, None);
        if let Some(path) = resolved {
            self.begin_media_load(id, path, false)?;
        }
        Ok(())
    }

    /// Create one window and start its deferred background load.
    pub fn new_surface_deferred(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = self.resolve_open_target(path)?;
        let id = self.create_window(None, None);
        if let Some(path) = resolved {
            self.begin_media_load(id, path, false)?;
        }
        Ok(())
    }

    pub(super) fn begin_media_load(
        &mut self,
        id: usize,
        target: String,
        ring_request: bool,
    ) -> Result<(), String> {
        self.loads.retain(|load| load.window_id != id);
        self.cancel_window_gestures(id);
        let Some(window) = self.window_mut(id) else {
            return Err("media window is not open".to_string());
        };
        window.state.begin_loading();
        window.still_surface = None;
        window.restore_payload = None;
        let gif_cap = self
            .window(id)
            .and_then(|window| window.state.still_cap())
            .map_or(u32::MAX, |(width, height)| width.max(height));
        let now_u64 = self.now_ms.max(0.0) as u64;
        match PendingMediaLoad::spawn(
            id,
            target,
            ring_request,
            gif_cap,
            self.warm_backend_on_worker,
            self.env.paths.home.clone(),
        ) {
            Ok(load) => {
                self.loads.push(load);
                self.load_frame_ms = Some(now_u64.saturating_add(tinshell_ui::loading::FRAME_MS));
                self.refresh_active();
                self.mark_state_changed();
                self.pump();
                Ok(())
            }
            Err(error) => {
                if let Some(window) = self.window_mut(id) {
                    window.state.end_loading();
                }
                Err(error)
            }
        }
    }

    pub(super) fn poll_media_loads(&mut self) {
        if self.loads.is_empty() {
            return;
        }
        let mut remaining = Vec::new();
        let mut completed = Vec::new();
        for load in self.loads.drain(..) {
            match load.poll() {
                Some(result) => completed.push((load.window_id, result)),
                None => remaining.push(load),
            }
        }
        self.loads = remaining;
        for (id, result) in completed {
            match result {
                Ok(prepared) => self.apply_prepared_media(id, prepared),
                Err(_) => self.fail_media_load(id),
            }
        }
        if self.loads.is_empty() && !self.windows.iter().any(|window| window.state.loading) {
            self.load_frame_ms = None;
        }
    }

    pub(super) fn advance_loading_frames(&mut self, now_ms: u64) {
        if self.windows.iter().all(|window| !window.state.loading) && self.loads.is_empty() {
            self.load_frame_ms = None;
            return;
        }
        if self.load_frame_ms.is_none_or(|deadline| now_ms >= deadline) {
            for window in &mut self.windows {
                window.state.advance_loading_frame();
            }
            self.load_frame_ms = Some(now_ms.saturating_add(tinshell_ui::loading::FRAME_MS));
        }
    }

    pub(super) fn apply_prepared_media(&mut self, id: usize, prepared: PreparedMedia) {
        let PreparedMedia {
            path,
            mode,
            ring,
            ring_path,
            ring_index,
            still,
            animation,
            img_w,
            img_h,
            art,
            restore,
        } = prepared;
        let prepared_surface = if mode == MediaWindowMode::Viewer {
            match still {
                Some(still) => still.into_surface().ok().map(|surface| {
                    let surface = Rc::new(surface);
                    self.still_cache.insert(path.clone(), Rc::clone(&surface));
                    (path.clone(), surface)
                }),
                None => None,
            }
        } else {
            None
        };
        let now = self.now_ms;
        let auto_hide = self.auto_hide_ms();
        let prepared_art = if mode == MediaWindowMode::Transport {
            art
        } else {
            None
        };
        if let Some(window) = self.window_mut(id) {
            match restore {
                Some(RestoreSpec::Viewer {
                    zoom,
                    animation_frame,
                }) => {
                    window
                        .state
                        .apply_prepared_viewer(crate::window::PreparedViewer {
                            path: &path,
                            ring,
                            ring_path,
                            ring_index,
                            animation,
                            animation_frame,
                            img_w,
                            img_h,
                        });
                    window.state.zoom = zoom.to_zoom();
                    window.state.time_pos = None;
                    window.state.duration = None;
                    window.still_surface = prepared_surface;
                }
                Some(RestoreSpec::Transport) => {
                    window.state.end_loading();
                    window.pipeline.finish_restore();
                    window.state.show_controls(now, auto_hide);
                    window.still_surface = None;
                }
                None if mode == MediaWindowMode::Viewer => {
                    window
                        .state
                        .apply_prepared_viewer(crate::window::PreparedViewer {
                            path: &path,
                            ring,
                            ring_path,
                            ring_index,
                            animation,
                            animation_frame: None,
                            img_w,
                            img_h,
                        });
                    window.pipeline.clear_playlist();
                    window.state.time_pos = None;
                    window.state.duration = None;
                    window.still_surface = prepared_surface;
                }
                None => {
                    window.state.apply_prepared_transport(&path);
                    window.pipeline.open(&path);
                    window.state.show_controls(now, auto_hide);
                    window.still_surface = None;
                }
            }
            window.restore_payload = None;
        }
        self.refresh_preload_schedule(id);
        self.refresh_active();
        self.pump();
        if let Some(art) = prepared_art
            && let Some(window) = self.window_mut(id)
        {
            window.state.apply_art_frame(Some(art));
        }
        self.mark_state_changed();
    }

    pub(super) fn fail_media_load(&mut self, id: usize) {
        if let Some(window) = self.window_mut(id) {
            window.state.end_loading();
            window.restore_payload = None;
        }
        self.refresh_active();
        self.mark_state_changed();
    }

    pub fn active_window_loading(&self) -> bool {
        self.active_index()
            .is_some_and(|index| self.windows[index].state.loading)
    }

    /// True while any window or background loader is preparing media.
    pub fn has_pending_loads(&self) -> bool {
        !self.loads.is_empty() || self.windows.iter().any(|window| window.state.loading)
    }

    /// Current file backing a window, if it is a local path rather than a stream URL.
    pub(super) fn current_media_path(&self, id: usize) -> Option<String> {
        let window = self.window(id)?;
        if window.state.empty || window.state.loading {
            return None;
        }
        let path = if window.state.mode == MediaWindowMode::Transport {
            window.pipeline.current_path().unwrap_or(&window.state.path)
        } else {
            &window.state.path
        };
        file_backed_path(path)
    }

    /// First local media file in a dropped URI-list path set.
    pub(super) fn dropped_media_path(&self, paths: &[String]) -> Option<String> {
        for raw in paths {
            if is_stream_url(raw) || media_kind(raw) == crate::classify::MediaKind::Other {
                continue;
            }
            if let Target::Resolved(path) = resolve_target(raw, &self.env.paths.home)
                && media_kind(&path) != crate::classify::MediaKind::Other
            {
                return Some(path);
            }
        }
        None
    }

    /// Replace the target window's media with a dropped file, or open a window
    /// when the media app has none. Non-media drops leave state unchanged.
    pub fn drop_paths(&mut self, target: Option<usize>, paths: &[String]) -> bool {
        let Some(path) = self.dropped_media_path(paths) else {
            return false;
        };
        let window_id = target
            .filter(|id| self.index_of(*id).is_some())
            .or_else(|| self.active_index().map(|index| self.windows[index].id));
        if let Some(id) = window_id {
            if self.window(id).is_some_and(|window| window.state.loading) {
                return true;
            }
            self.cancel_picker(id);
            if let Some(window) = self.window_mut(id) {
                window.state.scrubbing = false;
            }
            self.focus_id(id);
            return self.begin_media_load(id, path, false).is_ok();
        }
        let id = self.create_window(None, None);
        self.focus_id(id);
        self.begin_media_load(id, path, false).is_ok()
    }

    pub fn new_surface(&mut self, path: Option<&str>) -> Result<(), String> {
        let resolved = match path {
            Some(target) => match resolve_target(target, &self.env.paths.home) {
                Target::Resolved(path) => Some(path),
                Target::Refused(reason) => return Err(reason),
            },
            None => None,
        };
        self.create_window(resolved, None);
        Ok(())
    }

    pub fn ring_path(&mut self, target: &str) -> bool {
        let Some(load) = ring_for(target) else {
            return false;
        };
        if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            let ok = self
                .window_mut(id)
                .is_some_and(|window| window.state.load_ring(target, Some(load)));
            if ok {
                self.refresh_preload_schedule(id);
            }
            self.pump();
            if ok {
                self.mark_state_changed();
            }
            return ok;
        }
        let id = self.create_window(None, Some(load));
        if let Some(window) = self.window_mut(id) {
            window.state.ring_path = Some(target.to_string());
        }
        true
    }

    pub fn ring_path_deferred(&mut self, target: &str) -> Result<(), String> {
        if ring_for(target).is_none() {
            return Err(format!("no still images at {target}"));
        }
        let id = if let Some(index) = self.active_index() {
            let id = self.windows[index].id;
            self.focus_id(id);
            id
        } else {
            self.create_window(None, None)
        };
        self.begin_media_load(id, target.to_string(), true)
    }

    pub fn append_to_active(&mut self, target: &str) -> Result<(), String> {
        let path = match resolve_target(target, &self.env.paths.home) {
            Target::Resolved(path) => path,
            Target::Refused(reason) => return Err(reason),
        };
        if self.active_window_loading() {
            return Ok(());
        }
        if let Some(index) = self.active_transport_index() {
            self.windows[index].pipeline.append(&path);
            self.pump();
            self.mark_state_changed();
            return Ok(());
        }
        let id = self.create_window(None, None);
        self.begin_media_load(id, path, false)
    }

    pub fn close_active(&mut self) -> bool {
        let Some(index) = self.active_index() else {
            return false;
        };
        let id = self.windows[index].id;
        self.close_window(id);
        true
    }

    pub fn close_window(&mut self, id: usize) {
        self.close_window_with_mode(id, CloseMode::User);
    }

    pub fn close_window_with_mode(&mut self, id: usize, mode: CloseMode) {
        let Some(index) = self.index_of(id) else {
            return;
        };
        let key = media_window_key(id);
        if mode.removes_record() {
            self.snapshot_live_position(index);
            let payload = self.build_payload(&self.windows[index]);
            let view_w = self.windows[index].state.view_w.max(1.0);
            let view_h = self.windows[index].state.view_h.max(1.0);
            let fallback = self
                .placement
                .geometry(&key)
                .cloned()
                .unwrap_or_else(|| WindowGeometry::new(0.0, 0.0, view_w, view_h));
            let sampled = self.placement.untrack_window(&key, self.hypr.as_mut());
            let mut geometry = sampled.unwrap_or(fallback);
            geometry.w = view_w;
            geometry.h = view_h;
            let mut context = self.context.clone();
            context.populate_from_hypr(self.hypr.as_mut());
            fill_output_identity(&mut geometry, &context);
            self.record_closed_window(payload, geometry);
        }
        self.loads.retain(|load| load.window_id != id);
        self.cancel_window_gestures(id);
        let mut window = self.windows.remove(index);
        window.state.torn = true;
        window.state.stop_animation();
        window.pipeline.shutdown();
        if self.last_focused == Some(id) {
            self.last_focused = self.windows.last().map(|window| window.id);
        }
        if self.last_transport == Some(id) {
            self.last_transport = None;
        }
        self.active.clear(id);
        self.cancel_preload(id);
        self.cancel_picker(id);
        self.refresh_active();
        if self.windows.is_empty() {
            self.unload_requested = true;
            self.preloads.clear();
            self.still_cache.clear();
        }
        if mode.removes_record() {
            self.write_state_now();
        }
    }

    /// Refresh a transport window's live playback position from its backend
    /// before a snapshot so an explicit close records the point actually
    /// reached rather than the last polled value.
    pub(super) fn snapshot_live_position(&mut self, index: usize) {
        if let Some(window) = self.windows.get_mut(index)
            && window.state.mode == MediaWindowMode::Transport
            && !window.state.loading
        {
            window.pipeline.poll_position();
        }
        self.pump_events();
    }

    /// Focus one media window as the active window.
    pub fn focus_window(&mut self, id: usize) {
        if self.index_of(id).is_some() {
            self.focus_id(id);
            self.mark_state_changed();
        }
    }

    /// Render one media window into a Cairo surface.
    pub fn render_window_surface(
        &mut self,
        id: usize,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        let index = self
            .index_of(id)
            .ok_or_else(|| format!("media window '{id}' is not open"))?;
        let still_path = {
            let state = &self.windows[index].state;
            (state.mode == MediaWindowMode::Viewer
                && !state.empty
                && !state.loading
                && !state.path.is_empty()
                && state.animation.is_none())
            .then(|| state.path.clone())
        };
        let square_corners = self.placement.is_sole_tiled(&media_window_key(id));
        let prepared_still = still_path.as_ref().and_then(|path| {
            self.windows[index]
                .still_surface
                .as_ref()
                .filter(|(cached, _)| cached == path)
                .map(|(_, surface)| Rc::clone(surface))
        });
        let still = match prepared_still {
            Some(surface) => Some(surface),
            None => still_path.and_then(|path| self.cached_still(&path).ok()),
        };
        if scale > 0.0 && scale.is_finite() {
            let state = &mut self.windows[index].state;
            if state.device_scale != scale {
                state.device_scale = scale;
                let _ = state.clamp_pan_to_view();
            }
        }
        let style = &self.render_style;
        let ui = &self.ui_style;
        let width_f = f64::from(width.max(1));
        let height_f = f64::from(height.max(1));
        let state = &self.windows[index].state;
        let input = MediaRenderInput {
            state,
            style,
            ui,
            still: still.as_deref(),
            hover: MediaHover {
                name: state.hover_name,
                zoom: state.hover_zoom,
            },
            width: width_f,
            height: height_f,
            square_corners,
        };
        HeadlessSurface::render(RenderTarget::new(width_f, height_f, scale), |canvas| {
            let _ = draw_media_window(canvas, &input);
        })
        .map_err(|error| error.to_string())
    }

    pub fn destroy_windows(&mut self) {
        let ids: Vec<usize> = self.windows.iter().map(|window| window.id).collect();
        for id in ids {
            self.close_window_with_mode(id, CloseMode::Unmount);
        }
    }

    /// Refresh config-derived footer and seek state on every open window.
    pub fn refresh_view(&mut self) {
        self.render_style = CardStyle::from_store(&self.config);
        self.poll_interval_ms = PipelineConfig::from_store(&self.config).poll_interval_ms;
        self.next_poll_ms = self.now_ms + self.poll_interval_ms;
        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.refresh_active();
    }

    pub(super) fn layout_for(&self, id: usize) -> Option<MediaLayout> {
        let window = self.window(id)?;
        Some(media_layout_for_state(
            &window.state,
            &self.render_style,
            &self.ui_style,
            window.state.view_w,
            window.state.view_h,
        ))
    }
}
