//! GStreamer playback pipeline model and backend contract.
//!
//! One fresh `playbin3` pipeline is built per media load. Reusing one through
//! `set_uri` leaves stale duration and position values after an end-of-stream
//! auto-advance. Decoder feature ranks keep video decode on the integrated
//! GPU: NVIDIA's `nvcodec` decoders otherwise outrank VA-API.
//!
//! GStreamer initializes on the first play request, never at process start.
//! [`crate::gstreamer::GStreamerBackend`] implements the backend; tests use
//! [`SimulatedBackend`].

use std::collections::VecDeque;

use crate::types::{MediaStatus, MediaTransport, PlaylistEntry};

/// Feature-rank override applied before `Gst.init`.
pub const GST_DECODER_RANK: &str = "nvh264dec:0,nvh265dec:0,nvvp8dec:0,nvvp9dec:0,nvav1dec:0,nvjpegdec:0,nvmpeg2videodec:0,nvmpeg4videodec:0,nvmpegvideodec:0";
/// Element factory for the player pipeline.
pub const PIPELINE_FACTORY: &str = "playbin3";
/// Element factory for the headless video sink.
pub const VIDEO_SINK_FACTORY: &str = "appsink";
/// Minimum accepted position poll period.
pub const MIN_POLL_MS: f64 = 250.0;
/// Default position poll period.
pub const DEFAULT_POLL_MS: f64 = 1000.0;
/// Nanoseconds in one second.
pub const NS_PER_SEC: f64 = 1_000_000_000.0;
/// Stale positions more than this many seconds past a known duration read as
/// unknown after a media change.
pub const STALE_POSITION_SLACK_S: f64 = 0.5;

/// Pipeline poll configuration with the minimum clamp applied.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PipelineConfig {
    pub poll_interval_ms: f64,
}

impl PipelineConfig {
    pub fn new(poll_interval_ms: f64) -> Self {
        let poll = if poll_interval_ms.is_finite() {
            poll_interval_ms.max(MIN_POLL_MS)
        } else {
            DEFAULT_POLL_MS
        };
        Self {
            poll_interval_ms: poll,
        }
    }
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self::new(DEFAULT_POLL_MS)
    }
}

impl PipelineConfig {
    pub fn from_store(store: &tinshell_config::ConfigStore) -> Self {
        let poll = store
            .get("timing.pollIntervalMs")
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(DEFAULT_POLL_MS);
        Self::new(poll)
    }
}

/// One decoded video or album-art frame handed to the renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Straight RGBA pixels in row order.
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn solid(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            pixels.extend_from_slice(&rgba);
        }
        Self {
            width,
            height,
            rgba: pixels,
        }
    }
}

/// Stream tags reported by the pipeline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub art: Option<Frame>,
}

/// Events a backend reports from its bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendEvent {
    EndOfStream,
    AsyncDone,
    Tags(StreamTags),
    Error(String),
    StateChanged { playing: bool },
    VideoFrame(Frame),
    Art(Frame),
}

/// Events pushed to window subscribers.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaEvent {
    State {
        playing: bool,
    },
    Position {
        time_pos: Option<f64>,
        duration: Option<f64>,
    },
    Title(String),
    Volume {
        volume: f64,
        muted: bool,
    },
    Playlist {
        playlist: Vec<PlaylistEntry>,
        pos: isize,
    },
    Ended,
    Error(String),
    VideoFrame(Option<Frame>),
    Art(Option<Frame>),
}

/// Transport operations one playback backend performs. Positions and
/// durations are nanoseconds.
pub trait PlaybackBackend {
    /// Replace the stream and start a fresh pipeline on `uri`.
    fn load(&mut self, uri: &str) -> Result<(), String>;
    /// Replace the stream without starting playback, for paused restore.
    fn load_paused(&mut self, uri: &str) -> Result<(), String> {
        self.load(uri)?;
        self.set_playing(false);
        Ok(())
    }
    fn set_playing(&mut self, playing: bool);
    fn stop(&mut self);
    fn seek(&mut self, position_ns: u64, rate: f64);
    fn set_volume(&mut self, volume: f64);
    fn set_mute(&mut self, muted: bool);
    fn query_position_ns(&self) -> Option<u64>;
    fn query_duration_ns(&self) -> Option<u64>;
    fn poll(&mut self) -> Vec<BackendEvent>;
    fn shutdown(&mut self);
}

impl<T: PlaybackBackend + ?Sized> PlaybackBackend for Box<T> {
    fn load(&mut self, uri: &str) -> Result<(), String> {
        (**self).load(uri)
    }
    fn load_paused(&mut self, uri: &str) -> Result<(), String> {
        (**self).load_paused(uri)
    }
    fn set_playing(&mut self, playing: bool) {
        (**self).set_playing(playing)
    }
    fn stop(&mut self) {
        (**self).stop()
    }
    fn seek(&mut self, position_ns: u64, rate: f64) {
        (**self).seek(position_ns, rate)
    }
    fn set_volume(&mut self, volume: f64) {
        (**self).set_volume(volume)
    }
    fn set_mute(&mut self, muted: bool) {
        (**self).set_mute(muted)
    }
    fn query_position_ns(&self) -> Option<u64> {
        (**self).query_position_ns()
    }
    fn query_duration_ns(&self) -> Option<u64> {
        (**self).query_duration_ns()
    }
    fn poll(&mut self) -> Vec<BackendEvent> {
        (**self).poll()
    }
    fn shutdown(&mut self) {
        (**self).shutdown()
    }
}

/// Backend used when no GStreamer binding is attached. Loads fail with a
/// transport error instead of silently pretending to play.
#[derive(Debug, Default)]
pub struct UnavailableBackend;

impl PlaybackBackend for UnavailableBackend {
    fn load(&mut self, _uri: &str) -> Result<(), String> {
        Err("GStreamer playbin3 backend unavailable".to_string())
    }
    fn set_playing(&mut self, _playing: bool) {}
    fn stop(&mut self) {}
    fn seek(&mut self, _position_ns: u64, _rate: f64) {}
    fn set_volume(&mut self, _volume: f64) {}
    fn set_mute(&mut self, _muted: bool) {}
    fn query_position_ns(&self) -> Option<u64> {
        None
    }
    fn query_duration_ns(&self) -> Option<u64> {
        None
    }
    fn poll(&mut self) -> Vec<BackendEvent> {
        Vec::new()
    }
    fn shutdown(&mut self) {}
}

/// Deterministic backend for tests and headless interaction. Stores the
/// requested state and emits bus events through [`SimulatedBackend::poll`].
#[derive(Debug)]
pub struct SimulatedBackend {
    pub uri: Option<String>,
    pub playing: bool,
    pub rate: f64,
    pub volume: f64,
    pub muted: bool,
    pub position_ns: u64,
    pub duration_ns: Option<u64>,
    pub loads: Vec<String>,
    pub shutdowns: usize,
    events: VecDeque<BackendEvent>,
}

impl SimulatedBackend {
    pub fn new(duration_ns: Option<u64>) -> Self {
        Self {
            uri: None,
            playing: false,
            rate: 1.0,
            volume: 1.0,
            muted: false,
            position_ns: 0,
            duration_ns,
            loads: Vec::new(),
            shutdowns: 0,
            events: VecDeque::new(),
        }
    }

    pub fn push(&mut self, event: BackendEvent) {
        self.events.push_back(event);
    }

    /// Advance the simulated playhead by `milliseconds` at the current rate.
    pub fn advance_ms(&mut self, milliseconds: u64) {
        if !self.playing {
            return;
        }
        let delta = (milliseconds as f64 * self.rate * 1_000_000.0).round() as u64;
        self.position_ns += delta;
        if let Some(duration) = self.duration_ns
            && self.position_ns > duration
        {
            self.position_ns = duration;
        }
    }

    pub fn finish(&mut self) {
        self.events.push_back(BackendEvent::EndOfStream);
    }

    pub fn async_done(&mut self) {
        self.events.push_back(BackendEvent::AsyncDone);
    }

    pub fn video(&mut self, frame: Frame) {
        self.events.push_back(BackendEvent::VideoFrame(frame));
    }
}

impl SimulatedBackend {
    fn load_inner(&mut self, uri: &str, playing: bool) -> Result<(), String> {
        self.uri = Some(uri.to_string());
        self.loads.push(uri.to_string());
        self.position_ns = 0;
        self.playing = playing;
        self.events.push_back(BackendEvent::AsyncDone);
        self.events
            .push_back(BackendEvent::StateChanged { playing });
        Ok(())
    }
}

impl PlaybackBackend for SimulatedBackend {
    fn load(&mut self, uri: &str) -> Result<(), String> {
        self.load_inner(uri, true)
    }
    fn load_paused(&mut self, uri: &str) -> Result<(), String> {
        self.load_inner(uri, false)
    }
    fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        self.events
            .push_back(BackendEvent::StateChanged { playing });
    }
    fn stop(&mut self) {
        self.playing = false;
        self.position_ns = 0;
        self.events
            .push_back(BackendEvent::StateChanged { playing: false });
    }
    fn seek(&mut self, position_ns: u64, rate: f64) {
        self.position_ns = position_ns;
        self.rate = rate;
    }
    fn set_volume(&mut self, volume: f64) {
        self.volume = volume;
    }
    fn set_mute(&mut self, muted: bool) {
        self.muted = muted;
    }
    fn query_position_ns(&self) -> Option<u64> {
        self.uri.as_ref().map(|_| self.position_ns)
    }
    fn query_duration_ns(&self) -> Option<u64> {
        self.duration_ns
    }
    fn poll(&mut self) -> Vec<BackendEvent> {
        self.events.drain(..).collect()
    }
    fn shutdown(&mut self) {
        self.shutdowns += 1;
        self.playing = false;
        self.events.clear();
    }
}

/// Playback state machine over one backend.
type EventCallback = Box<dyn FnMut(&MediaEvent)>;

pub struct Pipeline {
    backend: Box<dyn PlaybackBackend>,
    home: String,
    playlist: Vec<PlaylistEntry>,
    playlist_pos: isize,
    playing: bool,
    ended: bool,
    volume: f64,
    muted: bool,
    rate: f64,
    title: String,
    artist: String,
    album: String,
    has_pipeline: bool,
    restore_pending: bool,
    restore_time_pos: Option<f64>,
    restore_target_sec: Option<f64>,
    shutting_down: bool,
    last_art: Option<Frame>,
    frame: Option<Frame>,
    subscribers: Vec<EventCallback>,
}

impl Pipeline {
    pub fn new(backend: Box<dyn PlaybackBackend>, home: impl Into<String>) -> Self {
        Self {
            backend,
            home: home.into(),
            playlist: Vec::new(),
            playlist_pos: -1,
            playing: false,
            ended: false,
            volume: 100.0,
            muted: false,
            rate: 1.0,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            has_pipeline: false,
            restore_pending: false,
            restore_time_pos: None,
            restore_target_sec: None,
            shutting_down: false,
            last_art: None,
            frame: None,
            subscribers: Vec::new(),
        }
    }

    pub fn on_event(&mut self, callback: impl FnMut(&MediaEvent) + 'static) -> usize {
        self.subscribers.push(Box::new(callback));
        self.subscribers.len() - 1
    }

    pub fn unsubscribe(&mut self, index: usize) {
        if index < self.subscribers.len() {
            let _ = self.subscribers.remove(index);
        }
    }

    fn emit(&mut self, event: MediaEvent) {
        for callback in &mut self.subscribers {
            callback(&event);
        }
    }

    fn teardown(&mut self) {
        self.restore_target_sec = None;
        if self.has_pipeline {
            self.backend.stop();
            self.has_pipeline = false;
        }
        self.artist.clear();
        self.album.clear();
        self.last_art = None;
        self.frame = None;
        self.emit(MediaEvent::VideoFrame(None));
        self.emit(MediaEvent::Art(None));
    }

    fn load_uri(&mut self, path_or_url: &str) {
        self.teardown();
        self.has_pipeline = false;
        self.ended = false;
        self.emit(MediaEvent::Position {
            time_pos: Some(0.0),
            duration: None,
        });
        let uri = to_uri_with_home(path_or_url, &self.home);
        match self.backend.load(&uri) {
            Ok(()) => {
                self.has_pipeline = true;
                self.backend.set_volume(self.volume / 100.0);
                self.backend.set_mute(self.muted);
            }
            Err(message) => {
                self.playing = false;
                self.emit(MediaEvent::Error(message));
            }
        }
    }

    fn stamped_playlist(&self) -> Vec<PlaylistEntry> {
        self.playlist
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut stamped = entry.clone();
                stamped.current = index as isize == self.playlist_pos;
                stamped
            })
            .collect()
    }

    fn current_position_sec(&self) -> Option<f64> {
        if !self.has_pipeline {
            return None;
        }
        let position = self.backend.query_position_ns()?;
        let seconds = position as f64 / NS_PER_SEC;
        if let Some(duration) = self.duration_sec()
            && seconds > duration + STALE_POSITION_SLACK_S
        {
            return None;
        }
        Some(seconds)
    }

    fn duration_sec(&self) -> Option<f64> {
        if !self.has_pipeline {
            return None;
        }
        self.backend
            .query_duration_ns()
            .map(|duration| duration as f64 / NS_PER_SEC)
    }

    fn advance_or_stop(&mut self) {
        if self.playlist_pos < self.playlist.len() as isize - 1 {
            self.play_index((self.playlist_pos + 1) as usize);
            return;
        }
        if self.has_pipeline {
            self.backend.seek(0, self.rate);
            self.backend.set_playing(false);
        }
        self.playing = false;
        self.ended = true;
        self.emit(MediaEvent::State { playing: false });
        let duration = self.duration_sec();
        self.emit(MediaEvent::Position {
            time_pos: Some(0.0),
            duration,
        });
    }

    /// Handle backend events and emit window events. Call once per loop tick.
    pub fn pump(&mut self) {
        if self.shutting_down {
            return;
        }
        let events: Vec<BackendEvent> = if self.has_pipeline {
            self.backend.poll()
        } else {
            Vec::new()
        };
        for event in events {
            self.handle_backend_event(event);
        }
    }

    /// Apply one backend event. The live backend delivers these from bus
    /// messages; tests inject them directly.
    pub fn dispatch_backend_event(&mut self, event: BackendEvent) {
        self.handle_backend_event(event);
    }

    fn handle_backend_event(&mut self, event: BackendEvent) {
        match event {
            BackendEvent::EndOfStream => {
                self.emit(MediaEvent::Ended);
                self.advance_or_stop();
            }
            BackendEvent::AsyncDone => {
                let position = self.current_position_sec();
                let duration = self.duration_sec();
                let time_pos = if let Some(target) = self.restore_target_sec {
                    if position.is_some_and(|value| (value - target).abs() <= 0.5) {
                        self.restore_target_sec = None;
                        position
                    } else {
                        Some(target)
                    }
                } else {
                    position
                };
                self.emit(MediaEvent::Position { time_pos, duration });
            }
            BackendEvent::Tags(tags) => {
                if let Some(artist) = tags.artist.filter(|value| !value.is_empty()) {
                    self.artist = artist;
                }
                if let Some(album) = tags.album.filter(|value| !value.is_empty()) {
                    self.album = album;
                }
                if let Some(title) = tags.title
                    && !title.is_empty()
                    && title != self.title
                {
                    self.title = title.clone();
                    self.emit(MediaEvent::Title(title));
                }
                if let Some(frame) = tags.art
                    && self.last_art.is_none()
                {
                    self.last_art = Some(frame.clone());
                    self.emit(MediaEvent::Art(Some(frame)));
                }
            }
            BackendEvent::Art(frame) => {
                if self.last_art.is_none() {
                    self.last_art = Some(frame.clone());
                    self.emit(MediaEvent::Art(Some(frame)));
                }
            }
            BackendEvent::Error(message) => {
                self.playing = false;
                self.emit(MediaEvent::Error(message));
                self.emit(MediaEvent::State { playing: false });
            }
            BackendEvent::StateChanged { playing } => {
                if playing != self.playing {
                    self.playing = playing;
                    self.emit(MediaEvent::State { playing });
                }
            }
            BackendEvent::VideoFrame(frame) => {
                if frame.width == 0 || frame.height == 0 {
                    return;
                }
                self.frame = Some(frame.clone());
                self.emit(MediaEvent::VideoFrame(Some(frame)));
            }
        }
    }

    /// Emit the periodic position reading.
    pub fn poll_position(&mut self) {
        if self.shutting_down || !self.has_pipeline {
            return;
        }
        let time_pos = if self.ended {
            Some(0.0)
        } else {
            self.current_position_sec()
        };
        let duration = self.duration_sec();
        self.emit(MediaEvent::Position { time_pos, duration });
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn playlist_position(&self) -> isize {
        self.playlist_pos
    }

    /// Current playlist entry path, if any.
    pub fn current_path(&self) -> Option<&str> {
        let index = usize::try_from(self.playlist_pos).ok()?;
        self.playlist
            .get(index)
            .map(|entry| entry.filename.as_str())
    }

    /// Restore saved transport metadata without touching the playback backend,
    /// so host startup stays non-blocking until [`Pipeline::finish_restore`]
    /// runs after the restore worker completes.
    #[allow(clippy::too_many_arguments)]
    pub fn restore_deferred(
        &mut self,
        playlist: Vec<PlaylistEntry>,
        playlist_pos: isize,
        time_pos: Option<f64>,
        volume: f64,
        muted: bool,
        rate: f64,
    ) {
        self.teardown();
        self.has_pipeline = false;
        self.playing = false;
        self.ended = false;
        self.title.clear();
        self.artist.clear();
        self.album.clear();
        self.last_art = None;
        self.frame = None;
        self.volume = if volume.is_finite() {
            volume.clamp(0.0, 100.0)
        } else {
            100.0
        };
        self.muted = muted;
        self.rate = if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            1.0
        };
        self.playlist = playlist;
        let wanted = time_pos
            .filter(|value| value.is_finite())
            .map(|value| value.max(0.0));
        self.restore_time_pos = wanted;
        self.restore_target_sec = wanted;
        self.restore_pending = !self.playlist.is_empty();
        if self.playlist.is_empty() {
            self.playlist_pos = -1;
            self.emit(MediaEvent::Playlist {
                playlist: Vec::new(),
                pos: -1,
            });
            self.emit(MediaEvent::Title(String::new()));
            let event = MediaEvent::Volume {
                volume: self.volume,
                muted: self.muted,
            };
            self.emit(event);
            self.emit(MediaEvent::Position {
                time_pos: wanted,
                duration: None,
            });
            return;
        }
        let pos = playlist_pos.clamp(0, self.playlist.len() as isize - 1);
        self.playlist_pos = pos;
        let stamped = self.stamped_playlist();
        self.emit(MediaEvent::Playlist {
            playlist: stamped,
            pos,
        });
        self.title = self.playlist[pos as usize]
            .title
            .clone()
            .unwrap_or_default();
        let title = self.title.clone();
        self.emit(MediaEvent::Title(title));
        let volume_event = MediaEvent::Volume {
            volume: self.volume,
            muted: self.muted,
        };
        self.emit(volume_event);
    }

    /// Load the restored paused pipeline after deferred restore preparation.
    pub fn finish_restore(&mut self) {
        if !self.restore_pending {
            return;
        }
        self.restore_pending = false;
        let wanted = self.restore_time_pos.take();
        let target = self
            .playlist
            .get(self.playlist_pos.max(0) as usize)
            .map(|entry| entry.filename.clone());
        let Some(target) = target else {
            self.emit(MediaEvent::Position {
                time_pos: wanted,
                duration: None,
            });
            return;
        };
        let uri = to_uri_with_home(&target, &self.home);
        match self.backend.load_paused(&uri) {
            Ok(()) => {
                self.has_pipeline = true;
                self.playing = false;
                self.backend.set_volume(self.volume / 100.0);
                self.backend.set_mute(self.muted);
                let duration = self.duration_sec();
                let clamped = match (wanted, duration) {
                    (Some(value), Some(duration)) if duration > 0.0 => value.min(duration),
                    (Some(value), _) => value,
                    _ => 0.0,
                };
                self.restore_target_sec = wanted.map(|_| clamped);
                if wanted.is_some() {
                    let target_ns = (clamped * NS_PER_SEC).round() as u64;
                    self.backend.seek(target_ns, self.rate);
                }
                self.emit(MediaEvent::Position {
                    time_pos: wanted.map(|_| clamped),
                    duration,
                });
            }
            Err(message) => {
                self.playing = false;
                self.restore_target_sec = wanted;
                self.emit(MediaEvent::Error(message));
                self.emit(MediaEvent::State { playing: false });
                self.emit(MediaEvent::Position {
                    time_pos: wanted,
                    duration: None,
                });
            }
        }
    }

    /// True while saved transport metadata waits for its paused backend load.
    pub fn restore_pending(&self) -> bool {
        self.restore_pending
    }

    /// Restore a saved transport paused at its saved position and rate.
    #[allow(clippy::too_many_arguments)]
    pub fn restore(
        &mut self,
        playlist: Vec<PlaylistEntry>,
        playlist_pos: isize,
        time_pos: Option<f64>,
        volume: f64,
        muted: bool,
        rate: f64,
    ) {
        self.restore_deferred(playlist, playlist_pos, time_pos, volume, muted, rate);
        self.finish_restore();
    }

    pub fn is_ended(&self) -> bool {
        self.ended
    }

    pub fn frame(&self) -> Option<&Frame> {
        self.frame.as_ref()
    }

    pub fn art(&self) -> Option<&Frame> {
        self.last_art.as_ref()
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn rate(&self) -> f64 {
        self.rate
    }

    pub fn volume(&self) -> f64 {
        self.volume
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn shuffle_with_seed(&mut self, mut seed: u64) {
        fn next(state: &mut u64) -> u64 {
            let mut x = *state;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *state = x;
            x
        }
        for index in (1..self.playlist.len()).rev() {
            let pick = (next(&mut seed) % (index as u64 + 1)) as usize;
            self.playlist.swap(index, pick);
        }
        let playlist = self.stamped_playlist();
        let pos = self.playlist_pos;
        self.emit(MediaEvent::Playlist { playlist, pos });
    }
}

impl MediaTransport for Pipeline {
    fn open(&mut self, target: &str) {
        let entry = PlaylistEntry {
            filename: target.to_string(),
            title: Some(title_from_path(target)),
            current: false,
            playing: false,
        };
        self.playlist = vec![entry];
        self.playlist_pos = 0;
        let playlist = self.stamped_playlist();
        let pos = self.playlist_pos;
        self.emit(MediaEvent::Playlist { playlist, pos });
        self.title = title_from_path(target);
        let title = self.title.clone();
        self.emit(MediaEvent::Title(title));
        self.load_uri(target);
    }

    fn append(&mut self, target: &str) {
        let entry = PlaylistEntry {
            filename: target.to_string(),
            title: Some(title_from_path(target)),
            current: false,
            playing: false,
        };
        self.playlist.push(entry);
        self.playlist_pos = self.playlist.len() as isize - 1;
        let playlist = self.stamped_playlist();
        let pos = self.playlist_pos;
        self.emit(MediaEvent::Playlist { playlist, pos });
        self.title = title_from_path(target);
        let title = self.title.clone();
        self.emit(MediaEvent::Title(title));
        self.load_uri(target);
    }

    fn toggle(&mut self) {
        if self.ended {
            self.play();
        } else if self.playing {
            self.pause();
        } else {
            self.play();
        }
    }

    fn play(&mut self) {
        self.ended = false;
        if self.has_pipeline {
            self.backend.set_playing(true);
        }
    }

    fn pause(&mut self) {
        if self.has_pipeline {
            self.backend.set_playing(false);
        }
    }

    fn seek_seconds(&mut self, seconds: f64) {
        if !self.has_pipeline || seconds.is_nan() {
            return;
        }
        self.ended = false;
        self.restore_target_sec = None;
        let target = (seconds.max(0.0) * NS_PER_SEC).round() as u64;
        self.backend.seek(target, self.rate);
    }

    fn set_volume(&mut self, volume: f64) {
        self.volume = volume.clamp(0.0, 100.0);
        if self.has_pipeline {
            self.backend.set_volume(self.volume / 100.0);
        }
        let event = MediaEvent::Volume {
            volume: self.volume,
            muted: self.muted,
        };
        self.emit(event);
    }

    fn volume(&self) -> f64 {
        self.volume
    }

    fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if self.has_pipeline {
            self.backend.set_mute(self.muted);
        }
        let event = MediaEvent::Volume {
            volume: self.volume,
            muted: self.muted,
        };
        self.emit(event);
    }

    fn set_speed(&mut self, speed: f64) {
        if speed <= 0.0 {
            return;
        }
        self.rate = speed;
        if !self.has_pipeline {
            return;
        }
        let target = self.backend.query_position_ns().unwrap_or(0);
        self.backend.seek(target, self.rate);
    }

    fn next(&mut self) {
        if self.playlist_pos < self.playlist.len() as isize - 1 {
            self.play_index((self.playlist_pos + 1) as usize);
        }
    }

    fn prev(&mut self) {
        if self.playlist_pos > 0 {
            self.play_index((self.playlist_pos - 1) as usize);
        }
    }

    fn play_index(&mut self, index: usize) {
        let Some(entry) = self.playlist.get(index).cloned() else {
            return;
        };
        self.playlist_pos = index as isize;
        let playlist = self.stamped_playlist();
        let pos = self.playlist_pos;
        self.emit(MediaEvent::Playlist { playlist, pos });
        self.title = entry.title.clone().unwrap_or_default();
        let title = self.title.clone();
        self.emit(MediaEvent::Title(title));
        self.load_uri(&entry.filename);
    }

    fn remove_index(&mut self, index: usize) {
        if index >= self.playlist.len() {
            return;
        }
        self.playlist.remove(index);
        if self.playlist_pos == index as isize {
            self.playlist_pos = -1;
        } else if self.playlist_pos > index as isize {
            self.playlist_pos -= 1;
        }
        let playlist = self.stamped_playlist();
        let pos = self.playlist_pos;
        self.emit(MediaEvent::Playlist { playlist, pos });
    }

    fn clear_playlist(&mut self) {
        self.playlist.clear();
        self.playlist_pos = -1;
        self.restore_pending = false;
        self.restore_time_pos = None;
        self.restore_target_sec = None;
        self.ended = false;
        self.playing = false;
        if self.has_pipeline {
            self.backend.stop();
        }
        self.title.clear();
        self.emit(MediaEvent::Playlist {
            playlist: Vec::new(),
            pos: -1,
        });
        self.emit(MediaEvent::Title(String::new()));
        self.emit(MediaEvent::Position {
            time_pos: Some(0.0),
            duration: None,
        });
    }

    fn shuffle(&mut self) {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0x9e37_79b9_7f4a_7c15);
        self.shuffle_with_seed(seed);
    }

    fn playlist(&self) -> Vec<PlaylistEntry> {
        self.stamped_playlist()
    }

    fn status(&self) -> MediaStatus {
        let mut status = MediaStatus::empty();
        let duration = if self.has_pipeline {
            self.backend
                .query_duration_ns()
                .map(|value| value as f64 / NS_PER_SEC)
        } else {
            None
        };
        let position = if self.ended {
            Some(0.0)
        } else if let Some(target) = self.restore_target_sec {
            Some(target)
        } else if self.has_pipeline {
            self.backend.query_position_ns().and_then(|value| {
                let seconds = value as f64 / NS_PER_SEC;
                if let Some(duration) = duration
                    && seconds > duration + STALE_POSITION_SLACK_S
                {
                    return None;
                }
                Some(seconds)
            })
        } else if self.restore_pending {
            self.restore_time_pos
        } else {
            None
        };
        status.time_pos = position;
        status.duration = duration;
        status.title = self.title.clone();
        status.artist = self.artist.clone();
        status.album = self.album.clone();
        status.pause = self.ended || !self.playing;
        status.volume = self.volume;
        status.mute = self.muted;
        status.speed = self.rate;
        status.playlist = self.stamped_playlist();
        status
    }

    fn shutdown(&mut self) {
        self.shutting_down = true;
        if self.has_pipeline {
            self.backend.shutdown();
        }
        self.has_pipeline = false;
        self.restore_pending = false;
        self.restore_time_pos = None;
        self.restore_target_sec = None;
        self.playlist.clear();
        self.playlist_pos = -1;
        self.playing = false;
        self.ended = false;
        self.subscribers.clear();
    }
}

/// Expand a leading `~` and convert a local path to a `file://` URI. URL
/// schemes that the pipeline plays pass through unchanged.
pub fn to_uri_with_home(path_or_url: &str, home: &str) -> String {
    let expanded = if let Some(rest) = path_or_url.strip_prefix('~')
        && (rest.is_empty() || rest.starts_with('/'))
    {
        format!("{home}{rest}")
    } else {
        path_or_url.to_string()
    };
    if is_stream_url(&expanded) {
        return expanded;
    }
    file_uri(&expanded)
}

/// True when the text is a URI scheme the pipeline plays directly.
pub fn is_stream_url(text: &str) -> bool {
    let colon = match text.find("://") {
        Some(index) => index,
        None => return false,
    };
    matches!(
        text[..colon].to_ascii_lowercase().as_str(),
        "http" | "https" | "rtsp" | "rtmp" | "mms" | "srt" | "ftp" | "udp" | "tcp"
    )
}

/// Percent-encode one local path into a `file://` URI.
pub fn file_uri(path: &str) -> String {
    let mut out = String::from("file://");
    for byte in path.bytes() {
        let keep =
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~' | b':');
        if keep {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// Playlist title for a path or URL: the basename without its last extension.
pub fn title_from_path(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rfind('.') {
        Some(index) if index > 0 => base[..index].to_string(),
        _ => base.to_string(),
    }
}

/// Whole seconds for a media timeline readout: `m:ss`, never negative.
pub fn format_time(seconds: Option<f64>) -> String {
    let value = match seconds {
        Some(value) if value.is_finite() => value.max(0.0).floor(),
        _ => 0.0,
    };
    let total = value as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn pipeline(duration_ns: Option<u64>) -> (Pipeline, Rc<RefCell<SimulatedBackend>>) {
        let backend = Rc::new(RefCell::new(SimulatedBackend::new(duration_ns)));
        let shared = Rc::clone(&backend);
        let proxy = Box::new(SharedBackend(backend));
        (Pipeline::new(proxy, "/home/user"), shared)
    }

    struct SharedBackend(Rc<RefCell<SimulatedBackend>>);

    impl PlaybackBackend for SharedBackend {
        fn load(&mut self, uri: &str) -> Result<(), String> {
            self.0.borrow_mut().load(uri)
        }
        fn set_playing(&mut self, playing: bool) {
            self.0.borrow_mut().set_playing(playing);
        }
        fn stop(&mut self) {
            self.0.borrow_mut().stop();
        }
        fn seek(&mut self, position_ns: u64, rate: f64) {
            self.0.borrow_mut().seek(position_ns, rate);
        }
        fn set_volume(&mut self, volume: f64) {
            self.0.borrow_mut().set_volume(volume);
        }
        fn set_mute(&mut self, muted: bool) {
            self.0.borrow_mut().set_mute(muted);
        }
        fn query_position_ns(&self) -> Option<u64> {
            self.0.borrow().query_position_ns()
        }
        fn query_duration_ns(&self) -> Option<u64> {
            self.0.borrow().query_duration_ns()
        }
        fn poll(&mut self) -> Vec<BackendEvent> {
            self.0.borrow_mut().poll()
        }
        fn shutdown(&mut self) {
            self.0.borrow_mut().shutdown();
        }
    }

    #[test]
    fn poll_period_clamps_to_the_minimum_and_reads_config() {
        let store = tinshell_config::ConfigStore::new(
            "/nonexistent/media.json",
            crate::config::schema(),
            crate::config::defaults(),
        );
        assert_eq!(PipelineConfig::from_store(&store).poll_interval_ms, 1000.0);
        assert_eq!(PipelineConfig::new(100.0).poll_interval_ms, 250.0);
        assert_eq!(
            PipelineConfig::new(f64::NAN).poll_interval_ms,
            DEFAULT_POLL_MS
        );
        assert!(GST_DECODER_RANK.contains("nvh264dec:0"));
        assert_eq!(PIPELINE_FACTORY, "playbin3");
        assert_eq!(VIDEO_SINK_FACTORY, "appsink");
    }

    #[test]
    fn open_loads_file_uri_sets_playlist_and_reports_status() {
        let (mut pipeline, backend) = pipeline(Some(60_000_000_000));
        let events = Rc::new(RefCell::new(Vec::new()));
        let queue = Rc::clone(&events);
        pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
        pipeline.open("/tmp/user/clip.mp4");
        assert_eq!(
            backend.borrow().loads,
            vec!["file:///tmp/user/clip.mp4".to_string()]
        );
        pipeline.pump();
        let status = pipeline.status();
        assert_eq!(status.title, "clip");
        assert_eq!(status.duration, Some(60.0));
        assert_eq!(status.time_pos, Some(0.0));
        assert!(!status.pause);
        assert_eq!(status.playlist.len(), 1);
        assert!(status.playlist[0].current);
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, MediaEvent::Playlist { .. }))
        );
        assert!(pipeline.is_playing());
    }

    #[test]
    fn open_applies_current_volume_and_mute_to_the_fresh_pipeline() {
        let (mut pipeline, backend) = pipeline(Some(60_000_000_000));
        pipeline.set_volume(40.0);
        pipeline.toggle_mute();
        pipeline.open("/tmp/a.mp3");
        pipeline.pump();
        assert!((backend.borrow().volume - 0.4).abs() < 1e-9);
        assert!(backend.borrow().muted);
    }

    #[test]
    fn deferred_restore_keeps_paused_metadata_without_loading_the_backend() {
        let (mut pipeline, backend) = pipeline(Some(60_000_000_000));
        let entry = |filename: &str| PlaylistEntry {
            filename: filename.to_string(),
            title: Some(title_from_path(filename)),
            current: false,
            playing: false,
        };
        pipeline.restore_deferred(
            vec![entry("/tmp/user/a.mp3"), entry("/tmp/user/b.mp3")],
            1,
            Some(7.5),
            42.0,
            true,
            1.5,
        );
        assert!(pipeline.restore_pending());
        assert!(
            backend.borrow().loads.is_empty(),
            "deferred restore must not load the backend on the host loop"
        );
        let status = pipeline.status();
        assert!(status.pause);
        assert!(!pipeline.is_playing());
        assert!((status.time_pos.unwrap() - 7.5).abs() < 1e-6);
        assert!((status.volume - 42.0).abs() < 1e-6);
        assert!(status.mute);
        assert!((status.speed - 1.5).abs() < 1e-6);
        assert_eq!(pipeline.playlist_position(), 1);
        assert!(pipeline.playlist()[1].current);

        pipeline.finish_restore();
        assert!(!pipeline.restore_pending());
        assert_eq!(
            backend.borrow().loads,
            vec!["file:///tmp/user/b.mp3".to_string()]
        );
        assert!(!backend.borrow().playing);
        assert_eq!(backend.borrow().position_ns, 7_500_000_000);
        assert_eq!(backend.borrow().rate, 1.5);
        assert!((backend.borrow().volume - 0.42).abs() < 1e-9);
        assert!(backend.borrow().muted);
        let status = pipeline.status();
        assert!(!pipeline.is_playing());
        assert!(status.pause);
        assert!((status.time_pos.unwrap() - 7.5).abs() < 1e-6);
    }

    #[test]
    fn toggle_pause_seek_volume_mute_and_speed_reach_the_backend() {
        let (mut pipeline, backend) = pipeline(Some(100_000_000_000));
        pipeline.open("https://example.com/live.mp4");
        pipeline.pump();
        assert_eq!(
            backend.borrow().uri.as_deref(),
            Some("https://example.com/live.mp4")
        );
        pipeline.toggle();
        pipeline.pump();
        assert!(!pipeline.is_playing());
        assert!(pipeline.status().pause);
        pipeline.toggle();
        pipeline.pump();
        assert!(pipeline.is_playing());

        pipeline.seek_seconds(12.5);
        assert_eq!(backend.borrow().position_ns, 12_500_000_000);
        pipeline.set_volume(150.0);
        assert_eq!(pipeline.volume(), 100.0);
        pipeline.set_volume(-5.0);
        assert_eq!(pipeline.volume(), 0.0);
        pipeline.toggle_mute();
        assert!(pipeline.muted());
        pipeline.set_speed(1.5);
        assert_eq!(pipeline.rate(), 1.5);
        assert_eq!(backend.borrow().rate, 1.5);

        pipeline.pause();
        pipeline.pump();
        assert!(!pipeline.is_playing());
        pipeline.play();
        pipeline.pump();
        assert!(pipeline.is_playing());
    }

    #[test]
    fn playlist_edits_and_queue_navigation_stamp_current_entry() {
        let (mut pipeline, _backend) = pipeline(Some(10_000_000_000));
        pipeline.open("/tmp/a.mp3");
        pipeline.pump();
        pipeline.append("/tmp/b.mp3");
        pipeline.pump();
        let playlist = pipeline.playlist();
        assert_eq!(playlist.len(), 2);
        assert!(playlist[1].current);
        assert_eq!(pipeline.title(), "b");

        pipeline.prev();
        pipeline.pump();
        assert!(pipeline.playlist()[0].current);
        pipeline.next();
        pipeline.pump();
        assert!(pipeline.playlist()[1].current);

        pipeline.play_index(0);
        pipeline.pump();
        pipeline.remove_index(1);
        assert_eq!(pipeline.playlist().len(), 1);
        assert_eq!(pipeline.playlist()[0].filename, "/tmp/a.mp3");

        pipeline.append("/tmp/c.mp3");
        pipeline.append("/tmp/d.mp3");
        let mut before: Vec<String> = pipeline
            .playlist()
            .into_iter()
            .map(|entry| entry.filename)
            .collect();
        before.sort();
        pipeline.shuffle_with_seed(7);
        let mut after: Vec<String> = pipeline
            .playlist()
            .into_iter()
            .map(|entry| entry.filename)
            .collect();
        after.sort();
        assert_eq!(before, after);
        assert_eq!(pipeline.playlist().len(), 3);

        pipeline.clear_playlist();
        assert!(pipeline.playlist().is_empty());
        assert_eq!(pipeline.title(), "");
        assert!(pipeline.status().pause);
        assert_eq!(pipeline.status().time_pos, Some(0.0));
    }

    #[test]
    fn end_of_stream_advances_or_stops_at_the_queue_end() {
        let (mut pipeline, _backend) = pipeline(Some(10_000_000_000));
        pipeline.open("/tmp/a.mp3");
        pipeline.append("/tmp/b.mp3");
        pipeline.pump();
        pipeline.play_index(0);
        pipeline.pump();
        pipeline.dispatch_backend_event(BackendEvent::EndOfStream);
        pipeline.pump();
        assert!(pipeline.playlist()[1].current);
        pipeline.dispatch_backend_event(BackendEvent::EndOfStream);
        pipeline.pump();
        assert!(pipeline.is_ended());
        assert!(!pipeline.is_playing());
        assert_eq!(pipeline.status().time_pos, Some(0.0));
        pipeline.toggle();
        pipeline.pump();
        assert!(!pipeline.is_ended());
        assert!(pipeline.is_playing());
    }

    #[test]
    fn tags_frames_and_errors_update_status_and_dedupe_art() {
        let (mut pipeline, _backend) = pipeline(Some(10_000_000_000));
        let events = Rc::new(RefCell::new(Vec::new()));
        let queue = Rc::clone(&events);
        pipeline.on_event(move |event| queue.borrow_mut().push(event.clone()));
        pipeline.open("/tmp/a.flac");
        pipeline.pump();
        pipeline.dispatch_backend_event(BackendEvent::Tags(StreamTags {
            title: Some("Real Title".into()),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            art: Some(Frame::solid(2, 2, [0, 255, 0, 255])),
        }));
        let status = pipeline.status();
        assert_eq!(status.title, "Real Title");
        assert_eq!(status.artist, "Artist");
        assert_eq!(status.album, "Album");
        let art_count = events
            .borrow()
            .iter()
            .filter(|event| matches!(event, MediaEvent::Art(Some(_))))
            .count();
        assert_eq!(art_count, 1);
        pipeline.dispatch_backend_event(BackendEvent::Tags(StreamTags {
            art: Some(Frame::solid(2, 2, [0, 0, 255, 255])),
            ..Default::default()
        }));
        let art_count = events
            .borrow()
            .iter()
            .filter(|event| matches!(event, MediaEvent::Art(Some(_))))
            .count();
        assert_eq!(art_count, 1);

        pipeline.dispatch_backend_event(BackendEvent::VideoFrame(Frame::solid(
            4,
            2,
            [1, 2, 3, 255],
        )));
        assert_eq!(
            pipeline.frame().map(|frame| (frame.width, frame.height)),
            Some((4, 2))
        );
        pipeline.dispatch_backend_event(BackendEvent::VideoFrame(Frame::solid(0, 2, [0, 0, 0, 0])));
        assert_eq!(pipeline.frame().map(|frame| frame.width), Some(4));

        pipeline.dispatch_backend_event(BackendEvent::Error("boom".into()));
        assert!(!pipeline.is_playing());
        assert!(
            events
                .borrow()
                .iter()
                .any(|event| matches!(event, MediaEvent::Error(message) if message == "boom"))
        );
    }

    #[test]
    fn stale_positions_past_a_known_duration_read_as_unknown() {
        let (mut pipeline, backend) = pipeline(Some(10_000_000_000));
        pipeline.open("/tmp/a.mp3");
        pipeline.pump();
        backend.borrow_mut().position_ns = 15_000_000_000;
        assert_eq!(pipeline.status().time_pos, None);
        assert_eq!(pipeline.status().duration, Some(10.0));
    }

    #[test]
    fn uri_conversion_title_and_time_formatting_match_the_old_helpers() {
        assert_eq!(
            to_uri_with_home("~/Music/a b.mp3", "/tmp/user"),
            "file:///tmp/user/Music/a%20b.mp3"
        );
        assert_eq!(
            to_uri_with_home("https://example.com/a.mp4", "/tmp/user"),
            "https://example.com/a.mp4"
        );
        assert_eq!(title_from_path("/tmp/a.b.mp3"), "a.b");
        assert_eq!(title_from_path("/tmp/.hidden"), ".hidden");
        assert_eq!(format_time(None), "0:00");
        assert_eq!(format_time(Some(125.9)), "2:05");
        assert_eq!(format_time(Some(-4.0)), "0:00");
        assert!(is_stream_url("RTSP://host/stream"));
        assert!(!is_stream_url("/tmp/a.mp4"));
    }
}
