//! Media session state: persisted window records and per-window playback state.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_app::session::{WindowGeometry, WindowSession};
use tinshell_paths::Paths;
use tinshell_state::{StateKey, StateStore};

use crate::pipeline::is_stream_url;
use crate::window::MediaWindowMode;
use crate::zoom::{ZOOM_MAX, ZOOM_MIN, Zoom};

pub const STATE_APP: &str = "media";

fn default_ring_index() -> i64 {
    -1
}

fn default_playlist_pos() -> i64 {
    -1
}

fn default_volume() -> f64 {
    100.0
}

fn default_speed() -> f64 {
    1.0
}

fn default_paused() -> bool {
    true
}

/// Serialized zoom mode for one restored media window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MediaZoomPayload {
    Fit,
    Scaled { scale: f64 },
}

impl MediaZoomPayload {
    pub fn from_zoom(zoom: Zoom) -> Self {
        match zoom {
            Zoom::Fit => Self::Fit,
            Zoom::Scaled(scale) => Self::Scaled { scale },
        }
    }

    pub fn to_zoom(&self) -> Zoom {
        match self {
            Self::Fit => Zoom::Fit,
            Self::Scaled { scale } => Zoom::Scaled(*scale),
        }
    }
}

/// Per-window state stored inside a shared window record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaWindowPayload {
    pub mode: MediaWindowMode,
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ring_path: Option<String>,
    #[serde(default = "default_ring_index")]
    pub ring_index: i64,
    #[serde(default)]
    pub playlist: Vec<String>,
    #[serde(default = "default_playlist_pos")]
    pub playlist_pos: i64,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default)]
    pub muted: bool,
    #[serde(default = "default_speed")]
    pub speed: f64,
    pub zoom: MediaZoomPayload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation_frame: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_pos: Option<f64>,
    #[serde(default = "default_paused")]
    pub paused: bool,
    pub width: f64,
    pub height: f64,
}

fn validate_text(name: &str, text: &str) -> Result<(), String> {
    if text.len() > 4096 || text.chars().any(char::is_control) {
        return Err(format!("{name} is invalid"));
    }
    Ok(())
}

fn validate_ring(ring_path: Option<&str>, ring_index: i64) -> Result<(), String> {
    if let Some(ring_path) = ring_path {
        validate_text("ring path", ring_path)?;
        if ring_index < 0 {
            return Err("ring index is negative".to_string());
        }
    } else if ring_index != -1 {
        return Err("ring index without a ring path".to_string());
    }
    Ok(())
}

fn validate_playlist(playlist: &[String], playlist_pos: i64) -> Result<(), String> {
    if playlist.len() > 4096 {
        return Err("playlist is too long".to_string());
    }
    for entry in playlist {
        if entry.is_empty() {
            return Err("playlist entry is empty".to_string());
        }
        validate_text("playlist entry", entry)?;
    }
    if playlist.is_empty() {
        if playlist_pos != -1 {
            return Err("playlist position without entries".to_string());
        }
    } else if playlist_pos < 0 || playlist_pos >= playlist.len() as i64 {
        return Err("playlist position is out of range".to_string());
    }
    Ok(())
}

fn validate_playback(
    volume: f64,
    speed: f64,
    zoom: &MediaZoomPayload,
    time_pos: Option<f64>,
) -> Result<(), String> {
    if !volume.is_finite() || !(0.0..=100.0).contains(&volume) {
        return Err("volume is out of range".to_string());
    }
    if !speed.is_finite() || speed <= 0.0 {
        return Err("speed must be positive".to_string());
    }
    if let MediaZoomPayload::Scaled { scale } = zoom
        && (!scale.is_finite() || !(ZOOM_MIN..=ZOOM_MAX).contains(scale))
    {
        return Err("zoom is out of range".to_string());
    }
    if let Some(time_pos) = time_pos
        && (!time_pos.is_finite() || time_pos < 0.0)
    {
        return Err("time position is invalid".to_string());
    }
    Ok(())
}

fn validate_window_size(width: f64, height: f64) -> Result<(), String> {
    if !width.is_finite() || width <= 0.0 || !height.is_finite() || height <= 0.0 {
        return Err("window size must be positive".to_string());
    }
    Ok(())
}

impl MediaWindowPayload {
    pub fn validate(&self) -> Result<(), String> {
        validate_text("path", &self.path)?;
        validate_ring(self.ring_path.as_deref(), self.ring_index)?;
        validate_playlist(&self.playlist, self.playlist_pos)?;
        validate_playback(self.volume, self.speed, &self.zoom, self.time_pos)?;
        validate_window_size(self.width, self.height)
    }

    pub fn is_restorable(&self) -> bool {
        self.path.is_empty() || target_is_restorable(&self.path)
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        serde_json::from_value::<Self>(value.clone())
            .ok()
            .filter(|payload| payload.validate().is_ok())
    }

    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

/// One explicitly closed media window saved for `reopen-last`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedMediaWindow {
    pub geometry: WindowGeometry,
    pub payload: MediaWindowPayload,
}

impl ClosedMediaWindow {
    pub fn validate(&self) -> Result<(), String> {
        self.geometry.validate()?;
        self.payload.validate()
    }

    pub fn is_restorable(&self) -> bool {
        self.payload.is_restorable()
    }

    pub fn from_value(value: &Value) -> Option<Self> {
        serde_json::from_value::<Self>(value.clone())
            .ok()
            .filter(|entry| entry.validate().is_ok())
    }
}

/// True when a saved target is a URL, an existing local file or an empty path.
pub fn target_is_restorable(path: &str) -> bool {
    if path.is_empty() {
        return true;
    }
    if is_stream_url(path) {
        return true;
    }
    !path.chars().any(char::is_control) && Path::new(path).is_file()
}

/// True when a ring source path still exists as a file or directory.
pub fn ring_target_exists(path: &str) -> bool {
    !path.is_empty() && !path.chars().any(char::is_control) && Path::new(path).exists()
}

/// StateStore key for the validated media window session.
pub fn media_window_session_key() -> StateKey {
    StateKey::new("windows", |value| {
        let Some(session) = WindowSession::from_value(value) else {
            return false;
        };
        session
            .windows
            .iter()
            .all(|record| MediaWindowPayload::from_value(&record.state).is_some())
    })
}

/// StateStore key for the validated closed-window reopen stack.
pub fn media_closed_key() -> StateKey {
    StateKey::new("closed", |value| {
        value.as_array().is_some_and(|items| {
            items
                .iter()
                .all(|item| ClosedMediaWindow::from_value(item).is_some())
        })
    })
}

/// Versioned media session store.
pub struct MediaState {
    store: StateStore,
}

impl MediaState {
    pub fn for_paths(paths: &Paths) -> Self {
        Self {
            store: StateStore::for_app(
                paths,
                STATE_APP,
                "state.json",
                1,
                vec![media_window_session_key(), media_closed_key()],
            ),
        }
    }

    pub fn path(&self) -> &Path {
        self.store.path()
    }

    pub fn reload(&mut self) {
        self.store.reload();
    }

    pub fn session(&self) -> WindowSession {
        self.store
            .get("windows")
            .and_then(WindowSession::from_value)
            .unwrap_or_default()
    }

    pub fn set_session(&mut self, session: &WindowSession) -> bool {
        self.store.set("windows", session.to_value())
    }

    pub fn closed(&self) -> Vec<ClosedMediaWindow> {
        self.store
            .get("closed")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(ClosedMediaWindow::from_value)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_closed(&mut self, closed: &[ClosedMediaWindow]) -> bool {
        let value = serde_json::to_value(closed).unwrap_or_else(|_| serde_json::json!([]));
        self.store.set("closed", value)
    }

    /// True when the durable state file records at least one restorable window.
    /// Reads the file directly so the lazy restore predicate sees disk state
    /// before the app loads.
    pub fn restore_signal(&self) -> bool {
        let Ok(raw) = std::fs::read_to_string(self.store.path()) else {
            return false;
        };
        let Ok(parsed) = serde_json::from_str::<Value>(&raw) else {
            return false;
        };
        let Some(value) = parsed.get("windows") else {
            return false;
        };
        let Some(session) = WindowSession::from_value(value) else {
            return false;
        };
        session.windows.iter().any(|record| {
            MediaWindowPayload::from_value(&record.state)
                .is_some_and(|payload| payload.is_restorable())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::scratch;

    fn state_at(dir: &Path) -> MediaState {
        let env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        MediaState::for_paths(&Paths::resolve(&env).unwrap())
    }

    fn payload(path: &str) -> MediaWindowPayload {
        MediaWindowPayload {
            mode: MediaWindowMode::Viewer,
            path: path.to_string(),
            ring_path: None,
            ring_index: -1,
            playlist: Vec::new(),
            playlist_pos: -1,
            volume: 80.0,
            muted: false,
            speed: 1.0,
            zoom: MediaZoomPayload::Fit,
            animation_frame: None,
            time_pos: None,
            paused: true,
            width: 670.0,
            height: 380.0,
        }
    }

    fn record(key: &str, title: &str, payload: &MediaWindowPayload) -> tinshell_app::WindowRecord {
        use tinshell_app::WindowGeometry;
        tinshell_app::WindowRecord::new(key, title, WindowGeometry::new(10.0, 20.0, 670.0, 380.0))
            .with_state(payload.to_value())
    }

    #[test]
    fn state_validates_payloads_and_drops_invalid_records() {
        let dir = scratch("state", "validation");
        let mut state = state_at(&dir);
        let existing = dir.join("photo.png");
        std::fs::write(&existing, b"x").unwrap();
        let mut session = WindowSession::default();
        session.windows.push(record(
            "media-1",
            "media",
            &payload(&existing.to_string_lossy()),
        ));
        assert!(state.set_session(&session));
        let mut reloaded = state_at(&dir);
        reloaded.reload();
        assert_eq!(reloaded.session(), session);
        assert!(reloaded.restore_signal());

        let mut bad = session.clone();
        let mut invalid_volume = payload(&existing.to_string_lossy());
        invalid_volume.volume = 120.0;
        bad.windows[0].state = invalid_volume.to_value();
        assert!(!state.set_session(&bad));

        let mut invalid_geometry = session.clone();
        invalid_geometry.windows[0].geometry.w = 0.0;
        assert!(!state.set_session(&invalid_geometry));

        let mut invalid_playlist = payload("/tmp/song.mp3");
        invalid_playlist.mode = MediaWindowMode::Transport;
        invalid_playlist.playlist = vec!["/tmp/a.mp3".into()];
        invalid_playlist.playlist_pos = 4;
        assert!(invalid_playlist.validate().is_err());

        let mut invalid_zoom = payload(&existing.to_string_lossy());
        invalid_zoom.zoom = MediaZoomPayload::Scaled { scale: 99.0 };
        assert!(invalid_zoom.validate().is_err());

        let mut invalid_ring = payload(&existing.to_string_lossy());
        invalid_ring.ring_path = Some(dir.to_string_lossy().into_owned());
        invalid_ring.ring_index = -1;
        assert!(invalid_ring.validate().is_err());

        let path = state.path().to_path_buf();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"version":1,"windows":{"windows":[{"key":"media-1","title":"media","geometry":{"x":0,"y":0,"w":10,"h":10},"state":{"mode":"viewer","path":"/tmp/x","zoom":{"kind":"fit"},"width":0,"height":10}}]}}"#,
        )
        .unwrap();
        state.reload();
        assert!(state.session().windows.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_signal_checks_local_targets_urls_and_empty_windows() {
        let dir = scratch("state", "signal");
        let mut state = state_at(&dir);
        let mut session = WindowSession::default();
        session
            .windows
            .push(record("media-1", "media", &payload("/no/such/file.png")));
        assert!(!state.restore_signal());

        let stream = payload("https://example.invalid/live.m3u8");
        session.windows[0] = record("media-1", "media", &stream);
        assert!(state.set_session(&session));
        assert!(state.restore_signal());

        let file = dir.join("clip.mp4");
        std::fs::write(&file, b"x").unwrap();
        let mut transport = payload(&file.to_string_lossy());
        transport.mode = MediaWindowMode::Transport;
        transport.playlist = vec![file.to_string_lossy().into_owned()];
        transport.playlist_pos = 0;
        session.windows[0] = record("media-1", "media", &transport);
        assert!(state.set_session(&session));
        assert!(state.restore_signal());

        let blank = payload("");
        session.windows[0] = record("media-1", "media", &blank);
        assert!(state.set_session(&session));
        assert!(state.restore_signal());
        let _ = std::fs::remove_dir_all(dir);
    }
}
