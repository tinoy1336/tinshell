//! Session payloads, closed-window stack and restore planning.

use super::*;

impl MediaApp {
    pub(crate) fn mark_state_changed(&mut self) {
        self.mark_state_dirty(self.now_ms.max(0.0) as u64);
    }

    pub(super) fn mark_state_dirty(&mut self, now_ms: u64) {
        let due = now_ms.saturating_add(STATE_WRITE_DEBOUNCE_MS);
        self.state_deadline_ms = match self.state_deadline_ms {
            Some(current) => Some(current.min(due)),
            None => Some(due),
        };
    }

    pub(super) fn placement_poll_ms(&self) -> u64 {
        self.poll_interval_ms
            .max(crate::pipeline::MIN_POLL_MS)
            .round()
            .max(1.0) as u64
    }

    pub(super) fn build_payload(&self, window: &MediaWindow) -> MediaWindowPayload {
        if let Some(saved) = &window.restore_payload {
            let mut payload = saved.clone();
            payload.paused = true;
            payload.width = window.state.view_w.max(1.0);
            payload.height = window.state.view_h.max(1.0);
            return payload;
        }
        let status = window.pipeline.status();
        let playlist: Vec<String> = if window.state.mode == MediaWindowMode::Transport {
            window
                .pipeline
                .playlist()
                .into_iter()
                .map(|entry| entry.filename)
                .collect()
        } else {
            Vec::new()
        };
        let playlist_pos = if playlist.is_empty() {
            -1
        } else {
            let mut pos = window.pipeline.playlist_position() as i64;
            if pos < 0 || pos >= playlist.len() as i64 {
                pos = playlist
                    .iter()
                    .position(|entry| entry == &window.state.path)
                    .map_or(0, |index| index as i64);
            }
            pos
        };
        let current_path = if window.state.mode == MediaWindowMode::Transport
            && playlist_pos >= 0
            && let Some(entry) = playlist.get(playlist_pos as usize)
        {
            entry.clone()
        } else {
            window.state.path.clone()
        };
        let time_pos = if window.state.mode == MediaWindowMode::Transport {
            status
                .time_pos
                .or(window.state.time_pos)
                .filter(|value| value.is_finite() && *value >= 0.0)
        } else {
            None
        };
        let paused = if window.state.mode == MediaWindowMode::Transport {
            status.pause
        } else {
            true
        };
        let ring_path = window
            .state
            .ring_path
            .clone()
            .filter(|path| !path.is_empty());
        let ring_index = if ring_path.is_some() {
            window.state.ring_index.max(0) as i64
        } else {
            -1
        };
        MediaWindowPayload {
            mode: window.state.mode,
            path: current_path,
            ring_path,
            ring_index,
            playlist,
            playlist_pos,
            volume: status.volume.clamp(0.0, 100.0),
            muted: status.mute,
            speed: if status.speed.is_finite() && status.speed > 0.0 {
                status.speed
            } else {
                1.0
            },
            zoom: MediaZoomPayload::from_zoom(window.state.zoom),
            animation_frame: window
                .state
                .animation
                .as_ref()
                .map(|animation| animation.current_index() as u64),
            time_pos,
            paused,
            width: window.state.view_w.max(1.0),
            height: window.state.view_h.max(1.0),
        }
    }

    pub(super) fn build_session(&self) -> WindowSession {
        let mut session = WindowSession::default();
        for window in &self.windows {
            if window.state.torn {
                continue;
            }
            let key = media_window_key(window.id);
            let mut geometry = self.placement.geometry(&key).cloned().unwrap_or_else(|| {
                WindowGeometry::new(
                    0.0,
                    0.0,
                    window.state.view_w.max(1.0),
                    window.state.view_h.max(1.0),
                )
            });
            geometry.w = window.state.view_w.max(1.0);
            geometry.h = window.state.view_h.max(1.0);
            let payload = self.build_payload(window);
            let record = WindowRecord::new(key, window.state.spec.title(), geometry)
                .with_state(payload.to_value());
            session.windows.push(record);
        }
        session.active = self.active_window_id().map(media_window_key);
        session
    }

    pub(super) fn write_state_now(&mut self) {
        let session = self.build_session();
        if self.state.session() == session {
            self.state_deadline_ms = None;
            return;
        }
        let _ = self.state.set_session(&session);
        self.state_deadline_ms = None;
    }

    pub(super) fn record_closed_window(
        &mut self,
        payload: MediaWindowPayload,
        geometry: WindowGeometry,
    ) {
        let mut stack = self.state.closed();
        stack.retain(|entry| entry.payload.path != payload.path);
        stack.insert(0, ClosedMediaWindow { geometry, payload });
        stack.truncate(CLOSED_STACK_MAX);
        let _ = self.state.set_closed(&stack);
    }

    pub(super) fn open_closed_window(&mut self, entry: ClosedMediaWindow, now_ms: u64) -> bool {
        let ClosedMediaWindow { geometry, payload } = entry;
        let geometry = saved_geometry_with_workspace_name(geometry);
        let mut context = self.context.clone();
        context.populate_from_hypr(self.hypr.as_mut());
        let context = with_saved_workspaces(context, std::slice::from_ref(&geometry));
        let resolved = resolve_placement(&geometry, &context);
        let used_indices: BTreeSet<usize> = self
            .windows
            .iter()
            .map(|window| window.state.spec.index)
            .collect();
        let mut title_index = 0usize;
        while used_indices.contains(&title_index) {
            title_index += 1;
        }
        let title = window_title(title_index);
        let id = self.next_id;
        self.next_id += 1;
        let key = media_window_key(id);
        let config = self.placement.config().clone();
        let seq = self.placement.next_rule_seq();
        let placement_window =
            PlacementWindow::new(key.clone(), title.clone(), resolved.geometry.clone());
        let rule_name = unique_restore_rule_name(&config.rule_prefix, seq);
        let code = map_rule_code_named(&rule_name, &placement_window, &config);
        let _ = self.hypr.eval(&code);
        if let Some(workspace) = resolved.geometry.workspace_id {
            let _ = self.hypr.dispatch(&workspace_focus_dispatch(workspace));
        }
        self.placement.set_geometry(&key, resolved.geometry.clone());
        let plan = RestoredWindowPlan {
            id,
            key,
            title_index,
            title,
            geometry: resolved.geometry,
            payload,
        };
        self.restore_plan_window(plan, now_ms);
        self.focus_id(id);
        self.refresh_preload_schedule(id);
        self.pump();
        self.mark_state_changed();
        true
    }

    /// Pop the newest restorable closed media window and place it on its saved
    /// workspace and geometry.
    pub fn reopen_last_closed(&mut self, now_ms: u64) -> bool {
        let mut stack = self.state.closed();
        while !stack.is_empty() {
            let entry = stack.remove(0);
            let _ = self.state.set_closed(&stack);
            if !entry.is_restorable() {
                continue;
            }
            if self.open_closed_window(entry, now_ms) {
                return true;
            }
        }
        false
    }

    /// Reopen the newest restorable closed media window, or open a blank one.
    pub fn reopen_or_open_window(&mut self, now_ms: u64) -> Result<(), String> {
        if self.reopen_last_closed(now_ms) {
            Ok(())
        } else {
            self.new_surface(None)
        }
    }

    /// Restore recorded media windows once, paused at their saved positions.
    pub fn restore_once(&mut self, now_ms: u64) {
        if self.restored {
            return;
        }
        self.restored = true;
        self.state.reload();
        let session = self.state.session();
        let mut kept: Vec<(WindowRecord, MediaWindowPayload)> = Vec::new();
        let mut pruned = false;
        for record in &session.windows {
            let Some(payload) = MediaWindowPayload::from_value(&record.state) else {
                pruned = true;
                continue;
            };
            if !payload.is_restorable() {
                pruned = true;
                continue;
            }
            kept.push((record.clone(), payload));
        }
        if pruned {
            let windows: Vec<WindowRecord> =
                kept.iter().map(|(record, _)| record.clone()).collect();
            let active = session
                .active
                .clone()
                .filter(|key| windows.iter().any(|record| &record.key == key));
            let _ = self.state.set_session(&WindowSession { windows, active });
        }
        if kept.is_empty() {
            return;
        }
        let mut used_ids: BTreeSet<usize> = self.windows.iter().map(|window| window.id).collect();
        let mut used_titles: BTreeSet<String> = self
            .windows
            .iter()
            .map(|window| window.state.spec.title())
            .collect();
        let mut next_id = self.next_id;
        let mut plans = Vec::new();
        for (record, payload) in kept {
            let saved_id = media_id_from_key(&record.key).filter(|id| !used_ids.contains(id));
            let id = match saved_id {
                Some(id) => id,
                None => {
                    while used_ids.contains(&next_id) {
                        next_id += 1;
                    }
                    let id = next_id;
                    next_id += 1;
                    id
                }
            };
            if id >= next_id {
                next_id = id + 1;
            }
            used_ids.insert(id);
            let key = media_window_key(id);
            let title_index = title_index_from_title(&record.title)
                .filter(|index| !used_titles.contains(&window_title(*index)))
                .unwrap_or_else(|| {
                    let mut index = 0;
                    while used_titles.contains(&window_title(index)) {
                        index += 1;
                    }
                    index
                });
            let title = window_title(title_index);
            used_titles.insert(title.clone());
            plans.push(RestoredWindowPlan {
                id,
                key,
                title_index,
                title,
                geometry: record.geometry.clone(),
                payload,
            });
        }
        let saved_placements: Vec<PlacementWindow> = plans
            .iter()
            .map(|plan| {
                PlacementWindow::new(plan.key.clone(), plan.title.clone(), plan.geometry.clone())
            })
            .collect();
        let _ =
            self.placement
                .restore_begin(saved_placements, true, self.hypr.as_mut(), &self.context);
        for plan in plans {
            self.restore_plan_window(plan, now_ms);
        }
        self.next_id = next_id;
        let active_id = session
            .active
            .as_deref()
            .and_then(|key| {
                self.windows
                    .iter()
                    .find(|window| media_window_key(window.id) == key)
                    .map(|window| window.id)
            })
            .or_else(|| self.windows.last().map(|window| window.id));
        self.last_focused = active_id;
        let active_transport = active_id.filter(|id| {
            self.window(*id)
                .is_some_and(|window| window.state.mode == MediaWindowMode::Transport)
        });
        self.last_transport = active_transport.or_else(|| {
            self.windows
                .iter()
                .rev()
                .find(|window| window.state.mode == MediaWindowMode::Transport)
                .map(|window| window.id)
        });
        self.refresh_active();
        self.pump();
        if !self.windows.is_empty() {
            let poll_ms = self.placement_poll_ms();
            self.placement.restore_started(now_ms, poll_ms);
        }
    }

    pub(super) fn restore_plan_window(&mut self, plan: RestoredWindowPlan, now_ms: u64) {
        let width = plan.payload.width.max(1.0);
        let height = plan.payload.height.max(1.0);
        let mut spec = MediaWindowSpec::new(plan.title_index, width, height);
        spec.mode = plan.payload.mode;
        let mut state = MediaWindowState::new(spec, self.env.paths.home.clone());
        let backend = Box::new(LazyBackend::new(Rc::clone(&self.factory)));
        let events: Rc<RefCell<Vec<MediaEvent>>> = Rc::new(RefCell::new(Vec::new()));
        let queue = Rc::clone(&events);
        let mut pipeline = Pipeline::new(backend, self.env.paths.home.to_string_lossy());
        pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
        let payload = &plan.payload;
        let mut deferred_restore: Option<MediaWindowPayload> = None;
        if payload.path.is_empty() {
            state.empty = true;
            state.path.clear();
            state.enter_mode(payload.mode);
            state.zoom = payload.zoom.to_zoom();
            pipeline.restore_deferred(crate::pipeline::RestoreOptions {
                playlist: Vec::new(),
                playlist_pos: -1,
                time_pos: None,
                volume: payload.volume,
                muted: payload.muted,
                rate: payload.speed,
            });
        } else if payload.mode == MediaWindowMode::Viewer {
            state.empty = false;
            state.path = payload.path.clone();
            state.ring_path = payload.ring_path.clone().filter(|path| !path.is_empty());
            state.ring_index = if state.ring_path.is_some() {
                payload.ring_index.max(0) as isize
            } else {
                -1
            };
            state.enter_mode(MediaWindowMode::Viewer);
            state.zoom = payload.zoom.to_zoom();
            state.time_pos = None;
            state.duration = None;
            state.begin_loading();
            pipeline.restore_deferred(crate::pipeline::RestoreOptions {
                playlist: Vec::new(),
                playlist_pos: -1,
                time_pos: None,
                volume: payload.volume,
                muted: payload.muted,
                rate: payload.speed,
            });
            deferred_restore = Some(payload.clone());
        } else {
            state.empty = false;
            state.path = payload.path.clone();
            state.enter_mode(MediaWindowMode::Transport);
            state.zoom = payload.zoom.to_zoom();
            let (playlist, pos) = restored_transport_playlist(payload, &payload.path);
            pipeline.restore_deferred(crate::pipeline::RestoreOptions {
                playlist,
                playlist_pos: pos,
                time_pos: payload.time_pos,
                volume: payload.volume,
                muted: payload.muted,
                rate: payload.speed,
            });
            state.time_pos = payload
                .time_pos
                .filter(|value| value.is_finite())
                .map(|value| value.max(0.0));
            state.duration = None;
            state.begin_loading();
            deferred_restore = Some(payload.clone());
        }
        let gif_cap = state
            .still_cap()
            .map_or(u32::MAX, |(width, height)| width.max(height));
        let window = MediaWindow {
            id: plan.id,
            state,
            pipeline,
            events,
            still_surface: None,
            restore_payload: deferred_restore.clone(),
        };
        let id = window.id;
        self.windows.push(window);
        self.placement
            .track_window(&plan.key, plan.title, Some(plan.geometry), now_ms);
        if let Some(payload) = deferred_restore {
            match PendingMediaLoad::spawn_restore(id, payload, gif_cap, self.warm_backend_on_worker)
            {
                Ok(load) => {
                    self.loads.push(load);
                    let deadline = now_ms.saturating_add(tinshell_ui::loading::FRAME_MS);
                    self.load_frame_ms = Some(match self.load_frame_ms {
                        Some(current) => current.min(deadline),
                        None => deadline,
                    });
                }
                Err(_) => {
                    if let Some(window) = self.window_mut(id) {
                        window.state.end_loading();
                        window.restore_payload = None;
                    }
                }
            }
        }
        self.refresh_preload_schedule(id);
    }
}
