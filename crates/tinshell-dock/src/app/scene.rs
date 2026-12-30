use super::*;
use crate::config::{APPLET_BRIGHTNESS, APPLET_OVERFLOW, APPLET_SCREENGRAB, APPLET_VOLUME};

impl DockApp {
    /// Hash the fields that determine layer specs and input regions.
    pub(super) fn bindings_signature(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.config_generation.hash(&mut hasher);
        let geometry = self.row.geometry();
        geometry.position.hash(&mut hasher);
        geometry.rotation.hash(&mut hasher);
        geometry.grow_dir.hash(&mut hasher);
        hash_axis(&mut hasher, geometry.row_axis);
        hash_axis(&mut hasher, geometry.grow_axis);
        hash_row_align(&mut hasher, geometry.row_align);
        for value in [
            geometry.margin.top,
            geometry.margin.bottom,
            geometry.margin.left,
            geometry.margin.right,
        ] {
            hash_f64(&mut hasher, value);
        }
        for value in [
            self.router.band_start,
            self.router.band_len,
            self.router.band_applied_start,
            self.router.band_applied_len,
        ] {
            hash_f64(&mut hasher, value);
        }
        self.router.ghosted.hash(&mut hasher);
        self.row.is_move_mode().hash(&mut hasher);
        self.row.is_revealed().hash(&mut hasher);
        self.row.blocks_interaction().hash(&mut hasher);
        if let Some((start, end)) = self.row.transition_pill_span() {
            hash_f64(&mut hasher, start);
            hash_f64(&mut hasher, end);
        }
        let (x_margin, y_margin) = self.row.free_margins();
        hash_f64(&mut hasher, x_margin);
        hash_f64(&mut hasher, y_margin);
        let (x_key, y_key) = self.row.free_margin_keys();
        x_key.hash(&mut hasher);
        y_key.hash(&mut hasher);
        for name in self.row.panel_open_set() {
            name.hash(&mut hasher);
        }
        for entry in self.row.entries() {
            entry.name.hash(&mut hasher);
            hash_f64(&mut hasher, entry.slot);
            entry.hidden.hash(&mut hasher);
            entry.suppressed.hash(&mut hasher);
            entry.panel_open.hash(&mut hasher);
            hash_f64(&mut hasher, entry.panel_oh);
            hash_f64(&mut hasher, entry.region_oh);
        }
        self.menus.open.map(MenuKind::label).hash(&mut hasher);
        self.menus.capture_video.hash(&mut hasher);
        match self.menus.panel_rect {
            Some(rect) => {
                1u8.hash(&mut hasher);
                hash_f64(&mut hasher, rect.x);
                hash_f64(&mut hasher, rect.y);
                hash_f64(&mut hasher, rect.width);
                hash_f64(&mut hasher, rect.height);
            }
            None => 0u8.hash(&mut hasher),
        }
        hash_f64(&mut hasher, self.screen_size.0);
        hash_f64(&mut hasher, self.screen_size.1);
        hasher.finish()
    }
    /// Bump the bindings revision only when binding inputs actually change.
    pub(crate) fn refresh_bindings_revision(&mut self) {
        let signature = self.bindings_signature();
        if self.binding_signature != Some(signature) {
            self.binding_signature = Some(signature);
            self.bindings_revision = self.bindings_revision.wrapping_add(1);
        }
    }
    /// Mark painted state stale so the next tick refreshes samples and fingerprints.
    pub fn mark_scene_dirty(&mut self) {
        self.scene_dirty = true;
        self.deadline_cache = Some(0);
    }
    /// Stable hash of the painted clock state for change detection.
    pub fn clock_hash(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        hash_clock_state(&mut hasher, &self.clock);
        hasher.finish()
    }
    /// Recompute the per-window fingerprints from currently painted state.
    pub fn refresh_scene_fingerprints(&mut self) {
        let pill = self.pill_fingerprint();
        let menu = self.menu_fingerprint();
        if menu != self.menu_fingerprint {
            self.menu_content_generation = self.menu_content_generation.wrapping_add(1);
        }
        let corner = CORNER_FINGERPRINT;
        self.pill_fingerprint = pill;
        self.menu_fingerprint = menu;
        self.corner_fingerprint = corner;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        pill.hash(&mut hasher);
        menu.hash(&mut hasher);
        corner.hash(&mut hasher);
        self.scene_fingerprint = hasher.finish();
    }
    /// Fingerprints for the pill, menu and corner windows.
    pub fn scene_window_fingerprints(&self) -> Vec<(&'static str, u64)> {
        vec![
            ("pill", self.pill_fingerprint),
            ("menu", self.menu_fingerprint),
            ("corner", self.corner_fingerprint),
        ]
    }
    pub(super) fn pill_fingerprint(&self) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.config_generation.hash(&mut hasher);
        let geometry = self.row.geometry();
        geometry.position.hash(&mut hasher);
        geometry.rotation.hash(&mut hasher);
        geometry.grow_dir.hash(&mut hasher);
        hash_axis(&mut hasher, geometry.row_axis);
        hash_axis(&mut hasher, geometry.grow_axis);
        hash_row_align(&mut hasher, geometry.row_align);
        for value in [
            geometry.margin.top,
            geometry.margin.bottom,
            geometry.margin.left,
            geometry.margin.right,
            self.router.band_start,
            self.router.band_len,
            self.row.overflow_caret_rot(),
            self.opacity(self.host_now_ms as f64),
        ] {
            hash_f64(&mut hasher, value);
        }
        self.row.is_move_mode().hash(&mut hasher);
        self.row.is_revealed().hash(&mut hasher);
        self.row.blocks_interaction().hash(&mut hasher);
        if let Some((start, end)) = self.row.transition_pill_span() {
            hash_f64(&mut hasher, start);
            hash_f64(&mut hasher, end);
        }
        self.live.panel.closing.hash(&mut hasher);
        for (name, growth) in self.live.panel_growths() {
            name.hash(&mut hasher);
            hash_f64(&mut hasher, growth);
        }
        hash_clock_state(&mut hasher, &self.clock);
        for entry in self.row.entries() {
            if entry.hidden {
                continue;
            }
            entry.name.hash(&mut hasher);
            hash_f64(&mut hasher, entry.slot);
            entry.suppressed.hash(&mut hasher);
            entry.panel_open.hash(&mut hasher);
            hash_f64(&mut hasher, entry.panel_oh);
            match self.samples.get(&entry.name) {
                Some(sample) => {
                    1u8.hash(&mut hasher);
                    hash_applet_sample(&mut hasher, sample);
                }
                None => 0u8.hash(&mut hasher),
            }
        }
        hasher.finish()
    }
    pub(super) fn menu_fingerprint(&self) -> u64 {
        let Some(kind) = self.menus.active_kind() else {
            return MENU_CLOSED_FINGERPRINT;
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        "open".hash(&mut hasher);
        kind.label().hash(&mut hasher);
        self.config_generation.hash(&mut hasher);
        hash_f64(&mut hasher, self.menus.opacity(self.host_now_ms as f64));
        if kind != MenuKind::ScreengrabCapture {
            hash_f64(&mut hasher, self.menus.scroll);
            hash_f64(&mut hasher, self.menus.scrollbar.factor());
            hash_f64(&mut hasher, self.menus.scrollbar.opacity());
            if let Some(model) = self.menu_model_for(kind) {
                model.painted_fingerprint().hash(&mut hasher);
            }
        }
        hasher.finish()
    }
    pub(super) fn overflow_sample(
        &self,
        growth: f64,
        panel_open: bool,
    ) -> crate::render::StepSample {
        let config = &self.typed_config;
        let icons = &config.appearance.icons;
        let steps = vec![
            icons.overflow_hide_all.clone(),
            icons.overflow_show_all.clone(),
            icons.overflow_auto.clone(),
            icons.overflow_move.clone(),
        ];
        let row_active = self.row.is_move_mode() || self.row.is_revealed();
        let clock_fade = if config.appearance.clock.enabled && !row_active {
            self.clock.fade
        } else {
            0.0
        };
        let caret_angle = self.row.overflow_caret_rot();
        let screengrab_parked = self.row.is_move_mode()
            || !self.row.is_dock_visible()
            || self
                .row
                .entry(APPLET_SCREENGRAB)
                .is_none_or(|entry| entry.hidden || entry.suppressed);
        let recording_pulse = if self.models.screengrab.attention && screengrab_parked {
            let period = config.timing.recording_blink.max(1.0);
            let elapsed = self
                .models
                .screengrab
                .start_ms
                .map(|start| self.current_host_now_ms() as f64 - start)
                .unwrap_or(0.0)
                .max(0.0);
            Some(0.5 + 0.5 * (std::f64::consts::TAU * elapsed / period).sin())
        } else {
            None
        };
        let move_glyph_fade = self.overflow_move_glyph_weight();
        let icon = crate::live::StepIcon::Overflow {
            clock_fade,
            caret_angle,
            clock: self.clock.clone(),
            recording_pulse,
            move_glyph_fade,
        };
        crate::render::StepSample {
            key: APPLET_OVERFLOW.to_string(),
            steps,
            display: self.models.overflow.display,
            growth,
            ring_fill: if panel_open { 1.0 - growth } else { 1.0 },
            skip_step0: false,
            spin_index: None,
            spin_angle: 0.0,
            icon,
            glyph_reveal: crate::render::StepGlyphReveal::Curved,
        }
    }
    fn overflow_move_glyph_weight(&self) -> f64 {
        let Some(incoming) = self.overflow_move_glyph.incoming() else {
            return 0.0;
        };
        let progress = self.overflow_move_glyph.progress();
        if *incoming { progress } else { 1.0 - progress }
    }
    /// Seed the clock readout lanes from the current readings.
    pub fn seed_clock_lanes(&mut self) {
        self.clock_lanes.volume_baseline = None;
        self.clock_lanes.volume_device = None;
        self.clock_lanes.volume_seen = false;
        if let Some(applet) = self.live.applet(APPLET_VOLUME)
            && applet.available
        {
            self.clock_lanes.volume_baseline = Some(applet.reading);
            self.clock_lanes.volume_device = Some(applet.kind.clone());
            self.clock_lanes.volume_seen = true;
        }
        self.clock_lanes.brightness_baseline = None;
        self.clock_lanes.last_ac =
            tinshell_applets::domains::battery::battery_ac_state(&self.models.battery.status)
                .map(str::to_string);
    }
    pub(super) fn arm_clock_transient(
        &mut self,
        source: ReadoutSource,
        value: f64,
        colour: crate::config::ConfigColour,
        now_ms: u64,
    ) {
        let same_source = self
            .clock_lanes
            .transient
            .as_ref()
            .is_some_and(|transient| transient.source == source);
        if !same_source {
            self.clock_lanes.transient_smoother.adopt(value);
        }
        self.clock_lanes.transient = Some(ClockTransient {
            source,
            value,
            colour,
            until_ms: now_ms as f64
                + self
                    .typed_config
                    .appearance
                    .clock
                    .transient_hold_ms
                    .max(0.0),
        });
    }
    /// Advance the dial's eased values for one frame timestamp.
    pub fn advance_clock_notch_values(&mut self, now_ms: u64) {
        let config = &self.typed_config;
        let readout_mode = self.row.mode() != OverflowMode::Show;
        if !readout_mode {
            return;
        }
        if config.appearance.clock.mode != ClockMode::Clean {
            let reading = self.models.battery.percentage;
            self.clock_lanes.battery_smoother.advance(reading);
        }
        let transient = self.clock_lanes.transient.clone();
        if let Some(transient) = transient
            && now_ms as f64 <= transient.until_ms
        {
            if !self.clock_lanes.transient_smoother.seeded() {
                self.clock_lanes.transient_smoother.adopt(transient.value);
            } else {
                self.clock_lanes.transient_smoother.advance(transient.value);
            }
        }
    }
    /// True while the dial's frame loop must keep stepping and repainting.
    pub fn clock_smooth_active(&self, _now_ms: u64) -> bool {
        let config = &self.typed_config;
        if !config.appearance.clock.enabled || self.clock.fade <= 0.001 {
            return false;
        }
        if self.row.mode() == OverflowMode::Show {
            return false;
        }
        self.clock_lanes.battery_smoother.moving()
            || self.clock_lanes.transient_smoother.moving()
            || self.clock_notch_fade.is_animating()
            || self.clock_text_fade.is_animating()
    }
    /// Cache rendered applet visibility for live easing deadlines and models.
    pub fn sync_applet_visibility(&mut self) {
        self.live.sync_activity_visibility(&self.row);
        self.models.sync_activity_visibility(&self.row);
    }
    /// Compare readings against the dial lanes and arm transient readouts.
    pub fn update_clock_readouts(&mut self, now_ms: u64) {
        let now = now_ms as f64;
        let readout_mode = self.row.mode() != OverflowMode::Show;
        let mut changed = readout_mode && self.update_clock_readout_sources(now, now_ms);
        self.advance_clock_notch_values(now_ms);
        if let Some(transient) = &self.clock_lanes.transient
            && now >= transient.until_ms
        {
            self.clock_lanes.transient = None;
            changed = true;
        }
        if let Some(source) = self.clock_timeline.readout_source() {
            match source {
                ReadoutSource::Battery => {
                    self.clock_timeline
                        .set_readout_value(self.clock_lanes.battery_smoother.value());
                }
                ReadoutSource::Volume | ReadoutSource::Brightness => {
                    if self.clock_lanes.transient.is_some() {
                        self.clock_timeline
                            .set_readout_value(self.clock_lanes.transient_smoother.value());
                    }
                }
            }
        }
        let _ = changed;
        let mut state = self.clock_timeline.sample();
        state.panel_toggled = self.clock.panel_toggled;
        state.cursor_in_overflow = self.clock.cursor_in_overflow;
        state.notch = self.clock.notch.take();
        state.notch_layers = self.clock.notch_layers.take();
        state.text_layers = self.clock.text_layers.take();
        state.recording_pulse = self.clock.recording_pulse;
        let rebuild_text = self.apply_clock_text_fade(&state, now);
        self.clock = state;
        self.update_clock_dial(now);
        if rebuild_text {
            self.clock.text_layers = Some(
                self.clock_text_fade
                    .layers()
                    .into_iter()
                    .map(|(state, alpha)| TextLayer {
                        lines: state.lines,
                        alpha,
                    })
                    .collect(),
            );
        }
    }
    fn update_clock_readout_sources(&mut self, now: f64, now_ms: u64) -> bool {
        let mut changed = false;
        let volume = self
            .live
            .applet(APPLET_VOLUME)
            .map(|applet| (applet.available, applet.reading, applet.kind.clone()));
        if let Some((available, reading, kind)) = volume {
            let device = available.then_some(kind.as_str());
            let swapped =
                self.clock_lanes.volume_seen && device != self.clock_lanes.volume_device.as_deref();
            if available {
                if self.clock_lanes.volume_device.as_deref() != Some(kind.as_str()) {
                    self.clock_lanes.volume_device = Some(kind.clone());
                }
                self.clock_lanes.volume_seen = true;
                let colour = {
                    let kind = SpeakerKind::parse(&kind).unwrap_or(SpeakerKind::Speaker);
                    let colours = &self.typed_config.appearance.ring_colours;
                    colours
                        .volume_by_type
                        .get(kind.as_str())
                        .copied()
                        .unwrap_or(colours.volume)
                };
                if swapped {
                    self.clock_timeline.show_readout(
                        reading,
                        ReadoutSource::Volume,
                        now,
                        &self.typed_config,
                    );
                    self.clock_lanes.volume_baseline = Some(reading);
                    self.arm_clock_transient(ReadoutSource::Volume, reading, colour, now_ms);
                    changed = true;
                } else if self.clock_lanes.volume_baseline != Some(reading) {
                    let first = self.clock_lanes.volume_baseline.is_none();
                    self.clock_lanes.volume_baseline = Some(reading);
                    if !first {
                        self.clock_timeline.show_readout(
                            reading,
                            ReadoutSource::Volume,
                            now,
                            &self.typed_config,
                        );
                        self.arm_clock_transient(ReadoutSource::Volume, reading, colour, now_ms);
                        changed = true;
                    }
                }
            } else if self.clock_lanes.volume_device.is_some() {
                self.clock_lanes.volume_device = None;
            }
        }
        if let Some(applet) = self.live.applet(APPLET_BRIGHTNESS) {
            let reading = applet.reading;
            match self.clock_lanes.brightness_baseline {
                None => self.clock_lanes.brightness_baseline = Some(reading),
                Some(previous) if (previous - reading).abs() < 0.001 => {}
                Some(_) => {
                    self.clock_lanes.brightness_baseline = Some(reading);
                    self.clock_timeline.show_readout(
                        reading,
                        ReadoutSource::Brightness,
                        now,
                        &self.typed_config,
                    );
                    let colour = self.typed_config.appearance.ring_colours.brightness;
                    self.arm_clock_transient(ReadoutSource::Brightness, reading, colour, now_ms);
                    changed = true;
                }
            }
        }
        let charged =
            tinshell_applets::domains::battery::battery_ac_state(&self.models.battery.status);
        if let Some(previous) = self.clock_lanes.last_ac.as_deref()
            && let Some(current) = charged
            && current != previous
        {
            self.clock_timeline.show_readout(
                self.models.battery.percentage,
                ReadoutSource::Battery,
                now,
                &self.typed_config,
            );
            changed = true;
        }
        if let Some(current) = charged
            && self.clock_lanes.last_ac.as_deref() != Some(current)
        {
            self.clock_lanes.last_ac = Some(current.to_string());
        }
        changed
    }
    fn apply_clock_text_fade(&mut self, state: &ClockState, now: f64) -> bool {
        let identity = match self.clock_timeline.readout_source() {
            Some(source) => DialTextIdentity::Readout(source),
            None => DialTextIdentity::Time,
        };
        let layout = self.typed_config.appearance.clock.digital_layout;
        let same_identity = self
            .clock_text_fade
            .incoming()
            .is_some_and(|current| current.identity == identity);
        let same_lines = same_identity
            && self.clock_text_fade.incoming().is_some_and(|current| {
                match state.readout.as_deref() {
                    Some(readout) => current.lines.len() == 1 && current.lines[0] == readout,
                    None => match layout {
                        crate::config::ClockLayout::OneLine => {
                            current.lines.len() == 1
                                && one_line_matches(
                                    &current.lines[0],
                                    &state.time.hh,
                                    &state.time.mm,
                                )
                        }
                        crate::config::ClockLayout::Stacked => {
                            current.lines.len() == 2
                                && current.lines[0] == state.time.hh
                                && current.lines[1] == state.time.mm
                        }
                    },
                }
            });
        let build_lines = |state: &ClockState| -> Vec<String> {
            match state.readout.as_deref() {
                Some(readout) => vec![readout.to_string()],
                None => match layout {
                    crate::config::ClockLayout::OneLine => {
                        vec![format!("{}:{}", state.time.hh, state.time.mm)]
                    }
                    crate::config::ClockLayout::Stacked => {
                        vec![state.time.hh.clone(), state.time.mm.clone()]
                    }
                },
            }
        };
        let fade_anim = self.typed_config.timing.fade_anim;
        let fade_easing = self.typed_config.timing.fade_easing;
        let mut rebuild_text = state.text_layers.is_none() || self.clock_text_fade.is_animating();
        if same_identity {
            if !same_lines {
                let lines = build_lines(state);
                self.clock_text_fade
                    .replace_state(DialTextState { lines, identity });
                rebuild_text = true;
            }
        } else {
            let lines = build_lines(state);
            self.clock_text_fade.set_state(
                DialTextState { lines, identity },
                now,
                fade_anim,
                fade_easing,
            );
            rebuild_text = true;
        }
        if self.clock_text_fade.is_animating() {
            self.clock_text_fade.advance(now);
            rebuild_text = true;
        }
        rebuild_text
    }
    /// Publish the dial rim bands for the current mode and transient lane.
    pub fn update_clock_dial(&mut self, now_ms: f64) {
        let readout_mode = self.row.mode() != OverflowMode::Show;
        if !readout_mode {
            if self.clock.notch.is_some() || self.clock.notch_layers.is_some() {
                self.clock.notch = None;
                self.clock.notch_layers = None;
            }
            return;
        }
        let transient = self
            .clock_lanes
            .transient
            .as_ref()
            .filter(|transient| now_ms <= transient.until_ms);
        let (value, bands) = if let Some(transient) = transient {
            let value = if self.clock_lanes.transient_smoother.seeded() {
                self.clock_lanes.transient_smoother.value()
            } else {
                transient.value
            };
            (
                value,
                vec![NotchBand {
                    start: 0.0,
                    end: 100.0,
                    colour: transient.colour,
                }],
            )
        } else {
            let percentage = self.models.battery.percentage;
            let value = if self.clock_lanes.battery_smoother.seeded() {
                self.clock_lanes.battery_smoother.value()
            } else {
                percentage
            };
            let cap = if self.models.battery.cap_verified {
                self.models.battery.cap
            } else {
                None
            };
            let bands = crate::live_draw::battery_bands(
                &self.typed_config,
                percentage,
                &self.models.battery.status,
                cap,
            )
            .into_iter()
            .map(|(start, end, colour)| NotchBand { start, end, colour })
            .collect();
            (value, bands)
        };
        let incoming = self.clock_notch_fade.incoming();
        let bands_same = incoming.is_some_and(|current| current.bands == bands);
        let value_same = incoming.is_some_and(|current| current.value.to_bits() == value.to_bits());
        let fade_anim = self.typed_config.timing.fade_anim;
        let fade_easing = self.typed_config.timing.fade_easing;
        let mut rebuild = self.clock.notch_layers.is_none() || self.clock_notch_fade.is_animating();
        if bands_same {
            if !value_same {
                self.clock_notch_fade.replace_state(NotchRunState {
                    value,
                    bands: bands.clone(),
                });
                rebuild = true;
            }
        } else {
            self.clock_notch_fade.set_state(
                NotchRunState {
                    value,
                    bands: bands.clone(),
                },
                now_ms,
                fade_anim,
                fade_easing,
            );
            rebuild = true;
        }
        if self.clock_notch_fade.is_animating() {
            self.clock_notch_fade.advance(now_ms);
            rebuild = true;
        }
        if rebuild {
            self.clock.notch_layers = Some(
                self.clock_notch_fade
                    .layers()
                    .into_iter()
                    .map(|(run, alpha)| NotchLayer {
                        value: run.value,
                        bands: run.bands,
                        alpha,
                    })
                    .collect(),
            );
        }
        self.clock.notch = Some((value, bands));
    }
}

pub(crate) const MENU_CLOSED_FINGERPRINT: u64 = 0x6d65_6e75_2d63_6c6f;

const CORNER_FINGERPRINT: u64 = 0x636f_726e_6572_0001;

pub(super) fn hash_f64<H: Hasher>(hasher: &mut H, value: f64) {
    let bits = if value == 0.0 {
        0.0_f64.to_bits()
    } else {
        value.to_bits()
    };
    bits.hash(hasher);
}

pub(super) fn hash_option_f64<H: Hasher>(hasher: &mut H, value: Option<f64>) {
    match value {
        Some(value) => {
            1u8.hash(hasher);
            hash_f64(hasher, value);
        }
        None => 0u8.hash(hasher),
    }
}

pub(super) fn hash_colour<H: Hasher>(hasher: &mut H, colour: crate::config::ConfigColour) {
    for channel in colour.rgb {
        hash_f64(hasher, channel);
    }
    hash_f64(hasher, colour.alpha);
}

pub(super) fn hash_paint<H: Hasher>(hasher: &mut H, paint: tinshell_draw::Paint) {
    hash_f64(hasher, paint.r);
    hash_f64(hasher, paint.g);
    hash_f64(hasher, paint.b);
    hash_f64(hasher, paint.a);
}

pub(super) fn hash_axis<H: Hasher>(hasher: &mut H, axis: crate::layout::Axis) {
    let tag = match axis {
        crate::layout::Axis::X => 0u8,
        crate::layout::Axis::Y => 1u8,
    };
    tag.hash(hasher);
}

pub(super) fn one_line_matches(existing: &str, hh: &str, mm: &str) -> bool {
    let bytes = existing.as_bytes();
    bytes.len() == hh.len() + 1 + mm.len()
        && bytes.starts_with(hh.as_bytes())
        && bytes.get(hh.len()) == Some(&b':')
        && &bytes[hh.len() + 1..] == mm.as_bytes()
}

pub(super) fn hash_row_align<H: Hasher>(hasher: &mut H, align: crate::layout::RowAlign) {
    let tag = match align {
        crate::layout::RowAlign::Center => 0u8,
        crate::layout::RowAlign::Start => 1u8,
        crate::layout::RowAlign::End => 2u8,
    };
    tag.hash(hasher);
}

pub(super) fn hash_clock_state<H: Hasher>(hasher: &mut H, clock: &ClockState) {
    clock.time.second.hash(hasher);
    hash_f64(hasher, clock.time.minute);
    hash_f64(hasher, clock.time.hour);
    clock.time.hh.hash(hasher);
    clock.time.mm.hash(hasher);
    hash_f64(hasher, clock.fade);
    clock.cursor_in_overflow.hash(hasher);
    clock.panel_toggled.hash(hasher);
    clock.readout.hash(hasher);
    match &clock.notch {
        Some((value, bands)) => {
            1u8.hash(hasher);
            hash_f64(hasher, *value);
            bands.len().hash(hasher);
            for band in bands {
                hash_f64(hasher, band.start);
                hash_f64(hasher, band.end);
                hash_colour(hasher, band.colour);
            }
        }
        None => 0u8.hash(hasher),
    }
    match &clock.notch_layers {
        Some(layers) => {
            1u8.hash(hasher);
            layers.len().hash(hasher);
            for layer in layers {
                hash_f64(hasher, layer.value);
                hash_f64(hasher, layer.alpha);
                for band in &layer.bands {
                    hash_f64(hasher, band.start);
                    hash_f64(hasher, band.end);
                    hash_colour(hasher, band.colour);
                }
            }
        }
        None => 0u8.hash(hasher),
    }
    match &clock.text_layers {
        Some(layers) => {
            1u8.hash(hasher);
            layers.len().hash(hasher);
            for layer in layers {
                layer.lines.hash(hasher);
                hash_f64(hasher, layer.alpha);
            }
        }
        None => 0u8.hash(hasher),
    }
    hash_option_f64(hasher, clock.recording_pulse);
}

pub(super) fn hash_step_icon<H: Hasher>(hasher: &mut H, icon: &crate::live::StepIcon) {
    use crate::live::StepIcon;
    match icon {
        StepIcon::Performance {
            cpu,
            ram,
            gpu_usage,
            vram_usage,
            gpu_spinner,
            temp,
            gpu_colour,
        } => {
            0u8.hash(hasher);
            hash_f64(hasher, *cpu);
            hash_f64(hasher, *ram);
            hash_option_f64(hasher, *gpu_usage);
            hash_option_f64(hasher, *vram_usage);
            match gpu_spinner {
                Some(frame) => {
                    1u8.hash(hasher);
                    hash_f64(hasher, frame.value);
                    hash_f64(hasher, frame.base_angle);
                    frame.phase.tag().hash(hasher);
                }
                None => 0u8.hash(hasher),
            }
            hash_option_f64(hasher, *temp);
            gpu_colour.hash(hasher);
        }
        StepIcon::Media {
            progress,
            player,
            playing,
        } => {
            1u8.hash(hasher);
            hash_f64(hasher, *progress);
            player.hash(hasher);
            playing.hash(hasher);
        }
        StepIcon::Wifi {
            glyph,
            down_ring,
            up_ring,
        } => {
            2u8.hash(hasher);
            glyph.hash(hasher);
            hash_f64(hasher, *down_ring);
            hash_f64(hasher, *up_ring);
        }
        StepIcon::Bluetooth {
            glyph,
            down_ring,
            up_ring,
        } => {
            3u8.hash(hasher);
            glyph.hash(hasher);
            hash_f64(hasher, *down_ring);
            hash_f64(hasher, *up_ring);
        }
        StepIcon::Screengrab {
            recording,
            blink_ms,
            elapsed,
        } => {
            4u8.hash(hasher);
            recording.hash(hasher);
            hash_f64(hasher, *blink_ms);
            elapsed.hash(hasher);
        }
        StepIcon::Keyboard => 5u8.hash(hasher),
        StepIcon::LockSession {
            inhibit,
            dnd_enabled,
        } => {
            6u8.hash(hasher);
            inhibit.hash(hasher);
            dnd_enabled.hash(hasher);
        }
        StepIcon::Power { uptime } => {
            7u8.hash(hasher);
            uptime.hash(hasher);
        }
        StepIcon::Overflow {
            clock_fade,
            caret_angle,
            clock,
            recording_pulse,
            move_glyph_fade,
        } => {
            8u8.hash(hasher);
            hash_f64(hasher, *clock_fade);
            hash_f64(hasher, *caret_angle);
            hash_clock_state(hasher, clock);
            hash_option_f64(hasher, *recording_pulse);
            hash_f64(hasher, *move_glyph_fade);
        }
        StepIcon::None => 9u8.hash(hasher),
    }
}

pub(super) fn hash_step_sample<H: Hasher>(hasher: &mut H, sample: &crate::render::StepSample) {
    sample.key.hash(hasher);
    sample.steps.hash(hasher);
    hash_f64(hasher, sample.display);
    hash_f64(hasher, sample.growth);
    hash_f64(hasher, sample.ring_fill);
    sample.skip_step0.hash(hasher);
    sample.spin_index.hash(hasher);
    hash_f64(hasher, sample.spin_angle);
    hash_step_icon(hasher, &sample.icon);
}

pub(super) fn hash_live_sample<H: Hasher>(hasher: &mut H, sample: &crate::live::LiveSample) {
    hash_f64(hasher, sample.value);
    hash_f64(hasher, sample.ring_fill);
    hash_f64(hasher, sample.growth);
    sample.available.hash(hasher);
    sample.muted.hash(hasher);
    sample.ring_layers.len().hash(hasher);
    for (paint, alpha) in &sample.ring_layers {
        hash_paint(hasher, *paint);
        hash_f64(hasher, *alpha);
    }
    sample.glyph_layers.len().hash(hasher);
    for (glyph, alpha) in &sample.glyph_layers {
        glyph.hash(hasher);
        hash_f64(hasher, *alpha);
    }
    hash_f64(hasher, sample.glyph_face_alpha);
    hash_f64(hasher, sample.readout_face_alpha);
}

pub(super) fn hash_visual<H: Hasher>(hasher: &mut H, visual: &crate::render::LiveVisual) {
    use crate::render::LiveVisual;
    match visual {
        LiveVisual::Battery(sample) => {
            0u8.hash(hasher);
            hash_f64(hasher, sample.value);
            hash_f64(hasher, sample.text_value);
            hash_f64(hasher, sample.percentage);
            sample.status.hash(hasher);
            sample.ac_online.hash(hasher);
            hash_option_f64(hasher, sample.wattage);
            hash_option_f64(hasher, sample.cap);
            sample.counter.hash(hasher);
            sample.watt_colour.hash(hasher);
            hash_f64(hasher, sample.growth);
            hash_f64(hasher, sample.ring_fill);
            sample.level_fade.len().hash(hasher);
            for (colour, alpha) in &sample.level_fade {
                hash_colour(hasher, *colour);
                hash_f64(hasher, *alpha);
            }
        }
        LiveVisual::Workspaces(sample) => {
            1u8.hash(hasher);
            hash_f64(hasher, sample.value);
            hash_f64(hasher, sample.text_value);
            sample.workspace.hash(hasher);
            hash_f64(hasher, sample.growth);
            hash_f64(hasher, sample.ring_fill);
        }
        LiveVisual::Step(sample) => {
            2u8.hash(hasher);
            hash_step_sample(hasher, sample);
        }
    }
}

pub(super) fn hash_applet_sample<H: Hasher>(hasher: &mut H, sample: &AppletSample) {
    hash_option_f64(hasher, sample.percent);
    sample.label.hash(hasher);
    match &sample.live {
        Some(live) => {
            1u8.hash(hasher);
            hash_live_sample(hasher, live);
        }
        None => 0u8.hash(hasher),
    }
    match &sample.visual {
        Some(visual) => {
            1u8.hash(hasher);
            hash_visual(hasher, visual);
        }
        None => 0u8.hash(hasher),
    }
}
