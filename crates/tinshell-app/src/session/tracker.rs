use super::*;

#[derive(Debug, Clone)]
pub(super) struct TrackedWindow {
    pub(super) key: String,
    pub(super) title: String,
}

/// Events produced by one placement tracker tick.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlacementTick {
    pub revealed: Vec<String>,
    pub dirty: bool,
}

/// Shared compositor placement and geometry sampling tracker.
#[derive(Debug, Clone, Default)]
pub struct PlacementTracker {
    config: PlacementConfig,
    tracked: Vec<TrackedWindow>,
    addr: BTreeMap<String, String>,
    applied: BTreeSet<String>,
    apply_tries: BTreeMap<String, u32>,
    entries: BTreeMap<String, WindowGeometry>,
    order: Vec<String>,
    poll_deadline: Option<u64>,
    poll_initial_ms: Option<u64>,
    write_deadline: Option<u64>,
    failsafe_deadline: Option<u64>,
    restored: bool,
    rule_seq: u64,
    poll_in_flight: bool,
    resolved: BTreeMap<String, ResolvedPlacement>,
    new_windows: BTreeSet<String>,
    sole_tiled: BTreeMap<String, bool>,
    hypr_context: PlacementContext,
    hypr_context_loaded: bool,
    rule_token: String,
}

impl PlacementTracker {
    pub fn new(config: PlacementConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn config(&self) -> &PlacementConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: PlacementConfig) {
        self.config = config;
    }

    pub fn geometry(&self, key: &str) -> Option<&WindowGeometry> {
        self.entries.get(key)
    }

    /// Clamped placement resolved when the window was restored.
    pub fn resolved_placement(&self, key: &str) -> Option<&ResolvedPlacement> {
        self.resolved.get(key)
    }

    /// Clamped geometry resolved when the window was restored.
    pub fn resolved_geometry(&self, key: &str) -> Option<&WindowGeometry> {
        self.resolved.get(key).map(|resolved| &resolved.geometry)
    }

    pub(super) fn effective_context(
        &mut self,
        context: &PlacementContext,
        hypr: &mut dyn HyprlandBridge,
    ) -> PlacementContext {
        if !self.hypr_context_loaded {
            let mut populated = PlacementContext::default();
            populated.populate_from_hypr(hypr);
            self.hypr_context = populated;
            self.hypr_context_loaded = true;
        }
        effective_context(context, &self.hypr_context)
    }

    /// Known entries in restore order.
    pub fn entries(&self) -> Vec<(String, WindowGeometry)> {
        self.order
            .iter()
            .filter_map(|key| {
                self.entries
                    .get(key)
                    .map(|geometry| (key.clone(), geometry.clone()))
            })
            .collect()
    }

    /// Record or replace one entry's geometry without side effects.
    pub fn set_geometry(&mut self, key: impl Into<String>, geometry: WindowGeometry) {
        let key = key.into();
        if !self.entries.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.new_windows.remove(&key);
        self.entries.insert(key, geometry);
    }

    pub fn untrack_entry(&mut self, key: &str) -> Option<WindowGeometry> {
        self.order.retain(|candidate| candidate != key);
        self.resolved.remove(key);
        self.new_windows.remove(key);
        self.entries.remove(key)
    }

    pub fn is_tracked(&self, key: &str) -> bool {
        self.tracked.iter().any(|window| window.key == key)
    }

    pub fn tracked_keys(&self) -> Vec<String> {
        self.tracked
            .iter()
            .map(|window| window.key.clone())
            .collect()
    }

    pub fn address_for(&self, key: &str) -> Option<&str> {
        self.addr.get(key).map(String::as_str)
    }

    pub fn is_applied(&self, key: &str) -> bool {
        self.applied.contains(key)
    }

    /// True when the tracked window matched to `key` is tiled and is the only
    /// tiled window in its workspace, so its card corners square off.
    pub fn is_sole_tiled(&self, key: &str) -> bool {
        self.sole_tiled.get(key).copied().unwrap_or(false)
    }

    pub(super) fn refresh_sole_tiled(&mut self, clients: &[HyprClient]) {
        self.sole_tiled.clear();
        for (key, address) in &self.addr {
            let sole = clients
                .iter()
                .find(|client| &client.address == address)
                .is_some_and(|client| client_is_sole_tiled(client, clients));
            self.sole_tiled.insert(key.clone(), sole);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tracked.is_empty() && self.entries.is_empty()
    }

    pub fn poll_deadline(&self) -> Option<u64> {
        self.poll_deadline
    }

    pub fn write_deadline(&self) -> Option<u64> {
        self.write_deadline
    }

    pub fn failsafe_deadline(&self) -> Option<u64> {
        self.failsafe_deadline
    }

    pub fn is_restored(&self) -> bool {
        self.restored
    }

    pub fn rule_seq(&self) -> u64 {
        self.rule_seq
    }

    /// Consume the next rule sequence number for an ad-hoc rule.
    pub fn next_rule_seq(&mut self) -> u64 {
        let seq = self.rule_seq;
        self.rule_seq += 1;
        seq
    }

    /// Track one live window, adopting a saved geometry when present.
    pub fn track_window(
        &mut self,
        key: &str,
        title: String,
        saved: Option<WindowGeometry>,
        now_ms: u64,
    ) {
        if let Some(existing) = self.tracked.iter_mut().find(|window| window.key == key) {
            existing.title = title;
        } else {
            self.tracked.push(TrackedWindow {
                key: key.to_string(),
                title,
            });
        }
        if let Some(geometry) = saved
            && !self.entries.contains_key(key)
            && saved_geometry_is_placement(&geometry)
        {
            self.order.push(key.to_string());
            self.entries.insert(key.to_string(), geometry);
        }
        if self.entries.contains_key(key) {
            self.new_windows.remove(key);
        } else {
            self.new_windows.insert(key.to_string());
        }
        self.ensure_poll(Some(TRACK_POLL_MS), now_ms, 2000);
    }

    /// Update the tracked compositor title for one key.
    pub fn update_title(&mut self, key: &str, title: &str) {
        if let Some(existing) = self.tracked.iter_mut().find(|window| window.key == key) {
            existing.title = title.to_string();
        }
    }

    pub(super) fn forget_key(&mut self, key: &str) {
        self.tracked.retain(|window| window.key != key);
        self.addr.remove(key);
        self.applied.remove(key);
        self.apply_tries.remove(key);
        self.order.retain(|candidate| candidate != key);
        self.entries.remove(key);
        self.resolved.remove(key);
        self.new_windows.remove(key);
        self.sole_tiled.remove(key);
        if self.tracked.is_empty() {
            self.stop_poll();
        }
    }

    /// Sample final geometry and drop one tracked key.
    pub fn untrack_window(
        &mut self,
        key: &str,
        hypr: &mut dyn HyprlandBridge,
    ) -> Option<WindowGeometry> {
        let sampled = if self.addr.contains_key(key) {
            self.sample_geometry_sync(hypr);
            self.entries.get(key).cloned()
        } else {
            self.entries.get(key).cloned()
        };
        self.forget_key(key);
        sampled
    }

    /// Drop one tracked key without asking the compositor for a geometry sample.
    pub fn untrack_window_without_sampling(&mut self, key: &str) -> Option<WindowGeometry> {
        let existing = self.entries.get(key).cloned();
        self.forget_key(key);
        existing
    }

    /// Stop polling, sample final geometry and clear the pending write deadline.
    pub fn flush(&mut self, hypr: &mut dyn HyprlandBridge) {
        self.stop_poll();
        self.write_deadline = None;
        self.sample_geometry_sync(hypr);
    }

    /// Clear all in-memory tracking state.
    pub fn reset(&mut self) {
        self.tracked.clear();
        self.addr.clear();
        self.applied.clear();
        self.apply_tries.clear();
        self.entries.clear();
        self.order.clear();
        self.resolved.clear();
        self.new_windows.clear();
        self.sole_tiled.clear();
        self.rule_token.clear();
        self.hypr_context = PlacementContext::default();
        self.hypr_context_loaded = false;
        self.poll_deadline = None;
        self.poll_initial_ms = None;
        self.write_deadline = None;
        self.failsafe_deadline = None;
        self.restored = false;
    }

    /// Register map-time rules for saved windows and return the clamped plan.
    pub fn restore_begin(
        &mut self,
        saved: Vec<PlacementWindow>,
        enabled: bool,
        hypr: &mut dyn HyprlandBridge,
        context: &PlacementContext,
    ) -> Vec<PlacementWindow> {
        if self.restored {
            return Vec::new();
        }
        self.restored = true;
        if !enabled {
            return Vec::new();
        }
        if saved.is_empty() {
            return Vec::new();
        }
        let effective = self.effective_context(context, hypr);
        if self.rule_token.is_empty() {
            self.rule_token = unique_rule_token();
        }
        let rule_token = self.rule_token.clone();
        let mut plan = Vec::new();
        for window in saved {
            let resolved = resolve_placement(&window.geometry, &effective);
            let placement = PlacementWindow {
                key: window.key.clone(),
                title: window.title.clone(),
                geometry: window.geometry.clone(),
            };
            if !self.entries.contains_key(&window.key) {
                self.order.push(window.key.clone());
            }
            self.new_windows.remove(&window.key);
            self.entries.insert(window.key.clone(), window.geometry);
            self.resolved.insert(window.key.clone(), resolved.clone());
            let seq = self.rule_seq;
            self.rule_seq += 1;
            let resolved_window = PlacementWindow {
                key: window.key,
                title: window.title,
                geometry: resolved.geometry,
            };
            let rule_name = format!("{}-{seq}-{}", self.config.rule_prefix, rule_token);
            let code = map_rule_code_named(&rule_name, &resolved_window, &self.config);
            let _ = hypr.eval(&code);
            plan.push(placement);
        }
        plan
    }

    /// Arm the post-restore poll cadence and failsafe reveal deadline.
    pub fn restore_started(&mut self, now_ms: u64, poll_ms: u64) {
        self.ensure_poll(Some(150), now_ms, poll_ms);
        self.failsafe_deadline = Some(now_ms.saturating_add(RESTORE_FAILSAFE_MS));
    }

    /// Drive due polls and the failsafe reveal. Returns revealed keys.
    pub fn tick(
        &mut self,
        now_ms: u64,
        hypr: &mut dyn HyprlandBridge,
        poll_ms: u64,
        context: &PlacementContext,
    ) -> PlacementTick {
        let mut out = PlacementTick::default();
        if self
            .write_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.write_deadline = None;
            out.dirty = true;
        }
        if self
            .failsafe_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.failsafe_deadline = None;
            for window in &self.tracked {
                if !self.applied.contains(&window.key) {
                    out.revealed.push(window.key.clone());
                }
            }
        }
        if self
            .poll_deadline
            .is_some_and(|deadline| deadline <= now_ms)
        {
            self.poll_deadline = None;
            if !self.tracked.is_empty() && !self.poll_in_flight {
                let pending = self.tracked.iter().any(|window| {
                    !self.applied.contains(&window.key)
                        && self.addr.contains_key(&window.key)
                        && self.entries.contains_key(&window.key)
                });
                self.poll_in_flight = true;
                let revealed = self.poll_once(hypr, now_ms, context);
                self.poll_in_flight = false;
                out.revealed.extend(revealed);
                let accel = self.poll_initial_ms.unwrap_or(150);
                let interval = if pending { accel } else { poll_ms };
                self.poll_deadline = Some(now_ms.saturating_add(interval.max(POLL_MIN_MS)));
            }
        }
        out
    }

    pub(super) fn ensure_poll(&mut self, initial_ms: Option<u64>, now_ms: u64, poll_ms: u64) {
        if self.poll_deadline.is_some() {
            return;
        }
        self.poll_initial_ms = initial_ms;
        let interval = initial_ms.unwrap_or(poll_ms).max(POLL_MIN_MS);
        self.poll_deadline = Some(now_ms.saturating_add(interval));
    }

    pub(super) fn stop_poll(&mut self) {
        self.poll_deadline = None;
        self.poll_initial_ms = None;
    }

    pub(super) fn write_state_debounced(&mut self, now_ms: u64) {
        self.write_deadline = Some(now_ms.saturating_add(STATE_WRITE_DEBOUNCE_MS));
    }

    /// Sample current geometry for every assigned address synchronously.
    pub fn sample_geometry_sync(&mut self, hypr: &mut dyn HyprlandBridge) {
        let Ok(clients) = hypr.clients() else {
            return;
        };
        self.refresh_sole_tiled(&clients);
        for (key, address) in &self.addr {
            let Some(client) = clients.iter().find(|client| &client.address == address) else {
                continue;
            };
            if client.at.len() < 2 || client.size.len() < 2 {
                continue;
            }
            let Some(entry) = self.entries.get_mut(key) else {
                continue;
            };
            if let Some(workspace) = client.workspace.as_ref() {
                if let Some(id) = workspace.id {
                    entry.workspace_id = Some(id);
                }
                if let Some(name) = &workspace.name {
                    entry.workspace_name = Some(name.clone());
                }
            }
            entry.x = client.at[0];
            entry.y = client.at[1];
            entry.w = client.size[0];
            entry.h = client.size[1];
        }
    }

    /// Sample addresses and geometry, then apply saved placement once per window.
    pub fn poll_once(
        &mut self,
        hypr: &mut dyn HyprlandBridge,
        now_ms: u64,
        context: &PlacementContext,
    ) -> Vec<String> {
        let effective = self.effective_context(context, hypr);
        let Ok(clients) = hypr.clients() else {
            return Vec::new();
        };
        let mine: Vec<HyprClient> = clients
            .iter()
            .filter(|client| client.class == self.config.app_id)
            .cloned()
            .collect();
        let claimed: BTreeSet<String> = mine
            .iter()
            .filter(|client| self.addr.values().any(|address| address == &client.address))
            .map(|client| client.address.clone())
            .collect();

        let tracked_set: BTreeSet<String> = self
            .tracked
            .iter()
            .map(|window| window.key.clone())
            .collect();
        self.entries.retain(|key, _| tracked_set.contains(key));
        self.resolved
            .retain(|key, _| self.entries.contains_key(key));
        self.order.retain(|key| self.entries.contains_key(key));

        self.bind_unclaimed_windows(&mine, &claimed);
        let live: BTreeSet<String> = mine.iter().map(|client| client.address.clone()).collect();
        self.addr.retain(|_, address| live.contains(address));
        self.refresh_sole_tiled(&clients);

        let addresses = self.tracked_addresses();
        if self.sample_tracked_geometry(&mine, &addresses) {
            self.write_state_debounced(now_ms);
        }
        self.apply_ready_windows(hypr, &effective, &mine, &addresses)
    }

    fn bind_unclaimed_windows(&mut self, mine: &[HyprClient], claimed: &BTreeSet<String>) {
        let mut free: Vec<HyprClient> = mine
            .iter()
            .filter(|client| !claimed.contains(&client.address) && !client.address.is_empty())
            .cloned()
            .collect();
        let unassigned: Vec<(String, String)> = self
            .tracked
            .iter()
            .filter(|window| !self.addr.contains_key(&window.key))
            .map(|window| (window.key.clone(), window.title.clone()))
            .collect();
        for (key, want) in unassigned {
            let hit_index = free
                .iter()
                .position(|client| client.title == want)
                .or_else(|| {
                    let want_units: Vec<u16> = want.encode_utf16().collect();
                    if want_units.len() < 8 {
                        return None;
                    }
                    let prefix_units = &want_units[..want_units.len().min(16)];
                    let prefix = String::from_utf16_lossy(prefix_units);
                    free.iter()
                        .position(|client| client.title.starts_with(&prefix))
                });
            if let Some(index) = hit_index {
                let hit = free.remove(index);
                self.addr.insert(key, hit.address);
            }
        }
    }

    fn tracked_addresses(&self) -> Vec<(String, String)> {
        self.tracked
            .iter()
            .filter_map(|window| {
                self.addr
                    .get(&window.key)
                    .map(|address| (window.key.clone(), address.clone()))
            })
            .collect()
    }

    fn sample_tracked_geometry(
        &mut self,
        mine: &[HyprClient],
        addresses: &[(String, String)],
    ) -> bool {
        let mut dirty = false;
        self.sample_tracked_geometry_inner(mine, addresses, &mut dirty);
        dirty
    }

    fn sample_tracked_geometry_inner(
        &mut self,
        mine: &[HyprClient],
        addresses: &[(String, String)],
        dirty: &mut bool,
    ) {
        for (key, address) in addresses {
            if !self.applied.contains(key) && self.entries.contains_key(key) {
                continue;
            }
            let Some(client) = mine.iter().find(|client| &client.address == address) else {
                continue;
            };
            if client.at.len() < 2 || client.size.len() < 2 {
                continue;
            }
            let ws_id = client.workspace.as_ref().and_then(|workspace| workspace.id);
            let ws_name = client
                .workspace
                .as_ref()
                .and_then(|workspace| workspace.name.clone());
            if !self.entries.contains_key(key) {
                self.order.push(key.clone());
                self.entries.insert(
                    key.clone(),
                    WindowGeometry {
                        x: client.at[0],
                        y: client.at[1],
                        w: client.size[0],
                        h: client.size[1],
                        workspace_id: Some(ws_id.unwrap_or(1.0)),
                        workspace_name: ws_name.clone(),
                        ..WindowGeometry::new(0.0, 0.0, 1.0, 1.0)
                    },
                );
            }
            if let Some(entry) = self.entries.get_mut(key) {
                if let Some(ws) = ws_id {
                    entry.workspace_id = Some(ws);
                }
                if ws_name.is_some() {
                    entry.workspace_name = ws_name;
                }
                entry.x = client.at[0];
                entry.y = client.at[1];
                entry.w = client.size[0];
                entry.h = client.size[1];
            }
            *dirty = true;
        }
    }

    fn apply_ready_windows(
        &mut self,
        hypr: &mut dyn HyprlandBridge,
        effective: &PlacementContext,
        mine: &[HyprClient],
        addresses: &[(String, String)],
    ) -> Vec<String> {
        let mut revealed = Vec::new();
        let mut active_for_new: Option<Option<f64>> = None;
        for (key, address) in addresses {
            if self.applied.contains(key) {
                continue;
            }
            let Some(mut entry) = self.entries.get(key).cloned() else {
                continue;
            };
            let client = mine.iter().find(|client| &client.address == address);
            let tries = self.apply_tries.get(key).copied().unwrap_or(0);
            if let Some(client) = client
                && !client.floating
                && tries < 10
            {
                self.apply_tries.insert(key.clone(), tries + 1);
                continue;
            }
            let is_new = self.new_windows.contains(key);
            let resolved = if is_new {
                let active =
                    *active_for_new.get_or_insert_with(|| hypr.active_workspace().ok().flatten());
                if let Some(active) = active {
                    let name = effective
                        .workspaces
                        .iter()
                        .find(|workspace| (workspace.id - active).abs() < f64::EPSILON)
                        .and_then(|workspace| workspace.name.clone())
                        .or_else(|| {
                            (entry.workspace_id == Some(active))
                                .then(|| entry.workspace_name.clone())
                                .flatten()
                        })
                        .or_else(|| {
                            (active.is_finite() && active.fract() == 0.0 && active >= 0.0)
                                .then(|| format!("{}", active as i64))
                        });
                    entry.workspace_id = Some(active);
                    entry.workspace_name = name.clone();
                    if let Some(stored) = self.entries.get_mut(key) {
                        stored.workspace_id = Some(active);
                        if name.is_some() {
                            stored.workspace_name = name.clone();
                        }
                    }
                    let mut resolved = resolve_placement(&entry, effective);
                    resolved.geometry.workspace_id = Some(active);
                    resolved.geometry.workspace_name = name;
                    resolved.clamped_workspace = false;
                    resolved
                } else {
                    resolve_placement(&entry, effective)
                }
            } else {
                resolve_placement(&entry, effective)
            };
            self.new_windows.remove(key);
            for statement in geometry_dispatches(&resolved.geometry, address) {
                let _ = hypr.dispatch(&statement);
            }
            self.resolved.insert(key.clone(), resolved);
            self.applied.insert(key.clone());
            self.apply_tries.remove(key);
            revealed.push(key.clone());
        }
        revealed
    }
}

/// Debug snapshot of tracker state as JSON.
pub fn placement_debug_json(tracker: &PlacementTracker) -> String {
    #[derive(Serialize)]
    struct DebugEntry<'a> {
        key: &'a str,
        addr: Option<&'a str>,
        applied: bool,
        geometry: Option<&'a WindowGeometry>,
    }
    let items: Vec<DebugEntry<'_>> = tracker
        .tracked
        .iter()
        .map(|window| DebugEntry {
            key: &window.key,
            addr: tracker.addr.get(&window.key).map(String::as_str),
            applied: tracker.applied.contains(&window.key),
            geometry: tracker.entries.get(&window.key),
        })
        .collect();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}
