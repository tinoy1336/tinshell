//! Media applet: MPRIS progress ring, transport steps and idle overflow.

use std::collections::BTreeMap;

use tinshell_draw::{Paint, RingSpec, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::domains::mpris::MprisState;

const RING_THICKNESS: f64 = 2.5;
const DISC_COLOUR: Paint = Paint::new(0.04, 0.05, 0.07, 0.10);
const ICON_SIZE: f64 = 15.0;
const SHADOW: Paint = Paint::new(0.0, 0.0, 0.0, 0.44);
const MEDIA_PLAYING_GLYPH: &str = "\u{f04b}";
const MEDIA_PAUSED_GLYPH: &str = "\u{f04c}";
const MEDIA_PAUSE_GLYPH: &str = "\u{f04c}";
const MEDIA_PREV_GLYPH: &str = "\u{f049}";
const MEDIA_NEXT_GLYPH: &str = "\u{f050}";
const MEDIA_OPEN_GLYPH: &str = "\u{f05b}";
const MEDIA_RETURN_GLYPH: &str = "\u{f0e2}";
pub const DEFAULT_MEDIA_IDLE_MS: u64 = 300_000;

/// Default ring colour for a player suffix when the map has no entry.
pub fn base_media_ring_colour() -> Paint {
    Paint::new(0.96, 0.55, 0.75, 1.0)
}

/// Per-player ring colours shipped with the dock defaults.
pub fn default_media_by_player() -> BTreeMap<String, Paint> {
    let mut map = BTreeMap::new();
    map.insert("spotify".to_string(), Paint::new(0.29, 0.82, 0.4, 1.0));
    map.insert("vlc".to_string(), Paint::new(0.98, 0.55, 0.2, 1.0));
    map.insert("firefox".to_string(), Paint::new(0.36, 0.62, 0.98, 1.0));
    map.insert("mpv".to_string(), Paint::new(0.9, 0.9, 0.9, 1.0));
    map
}

/// Ring colour for the active player.
pub fn media_ring_colour(player: &str, base: Paint, by_player: &BTreeMap<String, Paint>) -> Paint {
    by_player.get(player).copied().unwrap_or(base)
}

/// Panel step labels in order, with previous and next swapped on right-edge docks.
pub fn step_labels(swap: bool) -> [&'static str; 4] {
    if swap {
        ["Play/Pause", "Goto player", "Next", "Previous"]
    } else {
        ["Play/Pause", "Goto player", "Previous", "Next"]
    }
}

/// Panel step glyphs in order.
pub fn step_glyphs(playing: bool, goto_engaged: bool, swap: bool) -> [&'static str; 4] {
    let step0 = if playing {
        MEDIA_PAUSE_GLYPH
    } else {
        MEDIA_PLAYING_GLYPH
    };
    let step1 = if goto_engaged {
        MEDIA_RETURN_GLYPH
    } else {
        MEDIA_OPEN_GLYPH
    };
    if swap {
        [step0, step1, MEDIA_NEXT_GLYPH, MEDIA_PREV_GLYPH]
    } else {
        [step0, step1, MEDIA_PREV_GLYPH, MEDIA_NEXT_GLYPH]
    }
}

/// Shipped step colours in panel order.
pub fn step_colours(swap: bool) -> [Paint; 4] {
    let base = [
        Paint::new(0.92, 0.92, 0.92, 0.8),
        Paint::new(0.92, 0.92, 0.92, 0.8),
        Paint::new(0.3, 0.6, 0.95, 0.9),
        Paint::new(0.3, 0.6, 0.95, 0.9),
    ];
    if swap {
        [base[0], base[1], base[3], base[2]]
    } else {
        base
    }
}

/// Index of the Previous step.
pub fn previous_step_index(swap: bool) -> usize {
    if swap { 3 } else { 2 }
}

/// Index of the Next step.
pub fn next_step_index(swap: bool) -> usize {
    if swap { 2 } else { 3 }
}

/// Saved window and workspace for the goto-player toggle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GotoOrigin {
    pub addr: Option<String>,
    pub ws: i64,
}

/// Dispatch the goto-player leg.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GotoOutcome {
    FocusWindow(String),
    FocusWorkspace(i64),
    Noop,
}

/// Toggle the goto-player origin against the matching media window.
pub fn toggle_goto(
    origin: &mut Option<GotoOrigin>,
    window_addr: &str,
    window_ws: i64,
    active_addr: Option<&str>,
    clients_json: &str,
) -> GotoOutcome {
    if let Some(saved) = origin.take() {
        if let Some(addr) = saved.addr
            && clients_json.contains(&addr)
        {
            return GotoOutcome::FocusWindow(addr);
        }
        return GotoOutcome::FocusWorkspace(saved.ws);
    }
    if active_addr == Some(window_addr) {
        return GotoOutcome::Noop;
    }
    *origin = Some(GotoOrigin {
        addr: active_addr.map(str::to_string),
        ws: window_ws,
    });
    GotoOutcome::FocusWindow(window_addr.to_string())
}

/// Effects requesting host hook updates after a status change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaEffects {
    pub deactivated: Option<bool>,
    pub hidden: Option<bool>,
    pub redraw: bool,
    pub clear_idle_timer: bool,
    pub arm_idle_ms: Option<u64>,
}

/// Media applet state.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaState {
    pub local_playing: bool,
    pub local_no_player: bool,
    pub idle_overflowed: bool,
    pub despawned: bool,
    pub last_active_us: i64,
    pub play_pos_us: i64,
    pub play_length_us: i64,
    pub sampled_at_us: i64,
    pub active_player: String,
    pub active_title: String,
    pub active_artist: String,
    pub goto_origin: Option<GotoOrigin>,
    pub ring_colour: Paint,
}

impl Default for MediaState {
    fn default() -> Self {
        Self {
            local_playing: false,
            local_no_player: false,
            idle_overflowed: false,
            despawned: false,
            last_active_us: 0,
            play_pos_us: 0,
            play_length_us: 0,
            sampled_at_us: 0,
            active_player: String::new(),
            active_title: String::new(),
            active_artist: String::new(),
            goto_origin: None,
            ring_colour: base_media_ring_colour(),
        }
    }
}

impl MediaState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Playback progress 0..1 with wall-clock extrapolation while playing.
    pub fn current_progress(&self, now_us: i64) -> f64 {
        if self.play_length_us <= 0 {
            return 0.0;
        }
        let position = if self.local_playing {
            self.play_pos_us + (now_us - self.sampled_at_us)
        } else {
            self.play_pos_us
        };
        (position as f64 / self.play_length_us as f64).clamp(0.0, 1.0)
    }

    fn enter_overflow(&mut self, effects: &mut MediaEffects) {
        if self.local_playing || self.local_no_player || self.despawned {
            return;
        }
        self.idle_overflowed = true;
        effects.hidden = Some(true);
    }

    fn arm_idle(&mut self, now_us: i64, idle_ms: u64, effects: &mut MediaEffects) {
        effects.clear_idle_timer = true;
        let idle_us = idle_ms as i64 * 1000;
        let remain_us = idle_us - (now_us - self.last_active_us);
        if remain_us <= 0 {
            self.enter_overflow(effects);
        } else {
            effects.arm_idle_ms = Some(((remain_us + 999) / 1000) as u64);
        }
    }

    /// Apply one MPRIS snapshot to the icon and overflow lifecycle.
    pub fn apply_status(&mut self, status: &MprisState, now_us: i64, idle_ms: u64) -> MediaEffects {
        let mut effects = MediaEffects::default();
        if status.no_player {
            effects.clear_idle_timer = true;
            self.last_active_us = 0;
            self.idle_overflowed = false;
            if !self.local_no_player
                || self.local_playing
                || self.play_pos_us != 0
                || self.play_length_us != 0
            {
                self.local_no_player = true;
                self.local_playing = false;
                self.play_pos_us = 0;
                self.play_length_us = 0;
                effects.redraw = true;
            }
            if !self.despawned {
                self.despawned = true;
                effects.deactivated = Some(true);
                effects.hidden = Some(true);
            }
            return effects;
        }
        if self.despawned {
            self.despawned = false;
            effects.deactivated = Some(false);
        }
        if status.playing {
            self.last_active_us = now_us;
            self.idle_overflowed = false;
            effects.clear_idle_timer = true;
        } else if self.local_playing || self.last_active_us <= 0 {
            self.last_active_us = now_us;
            self.arm_idle(now_us, idle_ms, &mut effects);
        }
        let changed = status.playing != self.local_playing
            || status.no_player != self.local_no_player
            || status.player != self.active_player;
        self.local_playing = status.playing;
        self.local_no_player = false;
        self.active_player = status.player.clone();
        self.active_title = status.title.clone();
        self.active_artist = status.artist.clone();
        self.play_pos_us = status.position_us;
        self.play_length_us = status.length_us;
        self.sampled_at_us = status.sampled_at_us;
        if changed {
            effects.redraw = true;
        }
        if !self.idle_overflowed {
            effects.hidden = Some(false);
        }
        effects
    }

    /// Apply the idle grace timer expiry.
    pub fn on_idle_timer(&mut self) -> MediaEffects {
        let mut effects = MediaEffects::default();
        self.enter_overflow(&mut effects);
        effects
    }

    pub fn glyph(&self) -> &'static str {
        if self.local_playing {
            MEDIA_PAUSED_GLYPH
        } else {
            MEDIA_PLAYING_GLYPH
        }
    }
}

/// Draw one media icon from its state.
pub fn draw_media_icon(icon: &AppletIcon<'_>, state: &MediaState, ring_fill: f64, now_us: i64) {
    let fill = tinshell_draw::clamp01(ring_fill);
    let diameter = icon.size;
    let (cx, cy) = icon.center;
    icon.canvas.fill_circle(cx, cy, diameter / 2.0, DISC_COLOUR);
    if fill > 0.001 && state.play_length_us > 0 {
        let progress = state.current_progress(now_us);
        if progress > 0.001 {
            let radius = (diameter - RING_THICKNESS) / 2.0;
            icon.canvas.draw_rings(
                cx,
                cy,
                radius,
                RING_THICKNESS,
                &[RingSpec {
                    start: 0.0,
                    end: progress * 100.0,
                    colour: state.ring_colour,
                }],
                fill,
                tinshell_draw::LineCapStyle::Round,
            );
        }
    }
    let glyph = icon.glyph.unwrap_or(state.glyph());
    let colour = Paint::new(0.9, 0.9, 0.9, fill);
    let shadow = SHADOW.with_alpha(SHADOW.a * fill);
    let _ = icon.canvas.draw_glyph(
        cx,
        cy,
        glyph,
        &icon.style.font_family,
        ICON_SIZE,
        colour,
        TextStyleWeight::Normal,
        Some((shadow, 1.0)),
    );
}

pub struct MediaApplet {
    state: MediaState,
    ring_fill: f64,
    now_us: i64,
}

impl MediaApplet {
    pub fn new() -> Self {
        Self {
            state: MediaState::new(),
            ring_fill: 1.0,
            now_us: 0,
        }
    }

    pub fn with_state(state: MediaState) -> Self {
        Self {
            state,
            ring_fill: 1.0,
            now_us: 0,
        }
    }

    pub fn state(&self) -> &MediaState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut MediaState {
        &mut self.state
    }

    pub fn set_state(&mut self, state: MediaState) {
        self.state = state;
    }

    pub fn draw(&self, icon: &AppletIcon<'_>, ring_fill: f64, now_us: i64) {
        draw_media_icon(icon, &self.state, ring_fill, now_us);
    }
}

impl Default for MediaApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for MediaApplet {
    fn key(&self) -> &'static str {
        "media"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        draw_media_icon(icon, &self.state, self.ring_fill, self.now_us);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::{HeadlessSurface, RenderTarget, UiStyle};

    fn render(applet: &MediaApplet, now_us: i64) -> Vec<u8> {
        let style = UiStyle::builtin();
        HeadlessSurface::render_png(RenderTarget::new(34.0, 34.0, 2.0), |canvas| {
            let icon = AppletIcon {
                canvas,
                style: &style,
                center: (17.0, 17.0),
                size: 34.0,
                colour: Paint::new(0.94, 0.94, 0.94, 0.92),
                glyph: None,
            };
            applet.draw(&icon, 1.0, now_us);
        })
        .unwrap()
    }

    fn status(playing: bool, no_player: bool, player: &str) -> MprisState {
        MprisState {
            playing,
            no_player,
            position_us: 10,
            length_us: 100,
            player: player.to_string(),
            title: "Title".to_string(),
            artist: "Artist".to_string(),
            sampled_at_us: 1_000,
        }
    }

    #[test]
    fn progress_extrapolates_playing_and_holds_paused() {
        let mut state = MediaState::new();
        state.play_pos_us = 100;
        state.play_length_us = 2_000;
        state.sampled_at_us = 1_000;
        state.local_playing = false;
        assert!((state.current_progress(2_000) - 0.05).abs() < 1e-9);
        state.local_playing = true;
        assert!((state.current_progress(2_000) - 0.55).abs() < 1e-9);
        assert!((state.current_progress(9_000) - 1.0).abs() < 1e-9);
        state.play_length_us = 0;
        assert_eq!(state.current_progress(2_000), 0.0);
    }

    #[test]
    fn steps_swap_previous_and_next_on_right_docks() {
        let left = step_labels(false);
        assert_eq!(left[2], "Previous");
        assert_eq!(left[3], "Next");
        let right = step_labels(true);
        assert_eq!(right[2], "Next");
        assert_eq!(right[3], "Previous");
        assert_eq!(previous_step_index(false), 2);
        assert_eq!(previous_step_index(true), 3);
        assert_eq!(next_step_index(false), 3);
        assert_eq!(next_step_index(true), 2);
        let glyphs = step_glyphs(true, false, false);
        assert_eq!(glyphs[0], MEDIA_PAUSE_GLYPH);
        assert_eq!(glyphs[1], MEDIA_OPEN_GLYPH);
        assert_eq!(glyphs[2], MEDIA_PREV_GLYPH);
        assert_eq!(step_glyphs(false, true, false)[1], MEDIA_RETURN_GLYPH);
        assert_eq!(step_colours(true)[2], step_colours(false)[3]);
    }

    #[test]
    fn player_ring_colour_uses_map_or_base() {
        let map = default_media_by_player();
        assert_eq!(
            media_ring_colour("spotify", base_media_ring_colour(), &map),
            Paint::new(0.29, 0.82, 0.4, 1.0)
        );
        assert_eq!(
            media_ring_colour("unknown", base_media_ring_colour(), &map),
            base_media_ring_colour()
        );
    }

    #[test]
    fn lifecycle_hides_despawns_and_parks_after_idle_grace() {
        let mut state = MediaState::new();
        let idle = 1000;
        let no_player = status(false, true, "");
        let first = state.apply_status(&no_player, 0, idle);
        assert!(state.despawned);
        assert_eq!(first.deactivated, Some(true));
        assert_eq!(first.hidden, Some(true));

        let playing = status(true, false, "spotify");
        let spawned = state.apply_status(&playing, 5_000, idle);
        assert!(!state.despawned);
        assert_eq!(spawned.deactivated, Some(false));
        assert_eq!(spawned.hidden, Some(false));
        assert!(spawned.redraw);
        assert_eq!(state.active_player, "spotify");

        let paused = status(false, false, "spotify");
        let pause_effects = state.apply_status(&paused, 6_000, idle);
        assert_eq!(pause_effects.arm_idle_ms, Some(idle));
        let expired = state.on_idle_timer();
        assert_eq!(expired.hidden, Some(true));
        assert!(state.idle_overflowed);

        let poll_again = state.apply_status(&paused, 7_000, idle);
        assert_eq!(poll_again.hidden, None);
        let playing_again = state.apply_status(&status(true, false, "spotify"), 8_000, idle);
        assert_eq!(playing_again.hidden, Some(false));
        assert!(!state.idle_overflowed);
    }

    #[test]
    fn goto_toggle_remembers_origin_and_returns() {
        let mut origin = None;
        let clients = r#"[{"address":"0xorigin"}]"#;
        assert_eq!(
            toggle_goto(&mut origin, "0xmedia", 5, Some("0xmedia"), clients),
            GotoOutcome::Noop
        );
        assert_eq!(
            toggle_goto(&mut origin, "0xmedia", 5, Some("0xorigin"), clients),
            GotoOutcome::FocusWindow("0xmedia".to_string())
        );
        assert_eq!(origin.as_ref().unwrap().addr.as_deref(), Some("0xorigin"));
        assert_eq!(
            toggle_goto(&mut origin, "0xmedia", 5, Some("0xmedia"), clients),
            GotoOutcome::FocusWindow("0xorigin".to_string())
        );
        assert!(origin.is_none());
        let mut origin = None;
        toggle_goto(&mut origin, "0xmedia", 5, None, clients);
        assert_eq!(
            toggle_goto(&mut origin, "0xmedia", 5, None, "[]"),
            GotoOutcome::FocusWorkspace(5)
        );
    }

    #[test]
    fn render_is_deterministic_and_playing_state_changes_pixels() {
        let mut applet = MediaApplet::new();
        let mut playing = MediaState::new();
        playing.local_playing = true;
        playing.play_pos_us = 50;
        playing.play_length_us = 100;
        playing.sampled_at_us = 1_000;
        playing.ring_colour = Paint::new(0.29, 0.82, 0.4, 1.0);
        applet.set_state(playing.clone());
        let first = render(&applet, 1_500);
        assert_eq!(first, render(&applet, 1_500));
        playing.local_playing = false;
        playing.play_pos_us = 0;
        applet.set_state(playing);
        let paused = render(&applet, 1_500);
        assert_ne!(first, paused);
    }
}
