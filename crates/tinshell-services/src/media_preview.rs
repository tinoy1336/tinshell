//! Shared preview preference store and pane helpers.
//!
//! Every host that mounts the media pane reads the same state file. Nothing
//! stored means off, pane mode and a 260 px side slot.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tinshell_paths::Paths;

/// Safety poll interval while event delivery is unavailable or missed.
const WATCH_SAFETY_POLL: Duration = Duration::from_secs(5);
/// Wait slice for re-checking whether the store still exists between events.
const WATCH_WAIT_SLICE: Duration = Duration::from_secs(1);
/// Bounded fallback poll while the parent directory cannot be watched yet.
const WATCH_FALLBACK_POLL: Duration = Duration::from_millis(200);

/// State store app id.
pub const STATE_APP: &str = "media-preview";
/// State store file name.
pub const STATE_FILE: &str = "state.json";
/// State format version.
pub const VERSION: u32 = 1;
/// Minimum pane width in px.
pub const PREVIEW_MIN_WIDTH: i64 = 200;
/// Width a drag must fall below before the pane folds shut.
pub const PREVIEW_SNAP_SHUT_WIDTH: f64 = PREVIEW_MIN_WIDTH as f64 / 2.0;
/// Default side-slot width in px.
pub const DEFAULT_WIDTH: i64 = 260;

/// Pane shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewMode {
    Pane,
    Full,
}

impl PreviewMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviewMode::Pane => "pane",
            PreviewMode::Full => "full",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "pane" => Some(PreviewMode::Pane),
            "full" => Some(PreviewMode::Full),
            _ => None,
        }
    }
}

/// Effective preference read by every host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSettings {
    pub enabled: bool,
    pub mode: PreviewMode,
    pub width: i64,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: PreviewMode::Pane,
            width: DEFAULT_WIDTH,
        }
    }
}

impl PreviewSettings {
    pub fn to_json(self) -> Value {
        json!({
            "enabled": self.enabled,
            "mode": self.mode.as_str(),
            "width": self.width,
        })
    }
}

type PreviewListener = Arc<Mutex<dyn FnMut(PreviewSettings) + Send + 'static>>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct StoredPreview {
    enabled: Option<bool>,
    mode: Option<PreviewMode>,
    width: Option<i64>,
}

impl StoredPreview {
    fn settings(self) -> PreviewSettings {
        PreviewSettings {
            enabled: self.enabled.unwrap_or(false),
            mode: self.mode.unwrap_or(PreviewMode::Pane),
            width: self.width.unwrap_or(DEFAULT_WIDTH),
        }
    }

    fn read(path: &Path) -> Self {
        Self::try_read(path).unwrap_or_default()
    }

    /// Read the file, skipping a partial write that is not valid JSON yet.
    /// A missing file reads as the defaults.
    fn try_read(path: &Path) -> Option<Self> {
        let Ok(raw) = fs::read_to_string(path) else {
            return Some(Self::default());
        };
        if raw.trim().is_empty() {
            return None;
        }
        let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(&raw) else {
            return None;
        };
        Some(Self {
            enabled: parsed.get("enabled").and_then(Value::as_bool),
            mode: parsed
                .get("mode")
                .and_then(Value::as_str)
                .and_then(PreviewMode::parse),
            width: parsed
                .get("width")
                .and_then(Value::as_i64)
                .filter(|width| *width >= PREVIEW_MIN_WIDTH),
        })
    }

    fn write(self, path: &Path) -> bool {
        let mut object = Map::new();
        object.insert("version".to_string(), Value::from(VERSION));
        if let Some(enabled) = self.enabled {
            object.insert("enabled".to_string(), Value::Bool(enabled));
        }
        if let Some(mode) = self.mode {
            object.insert("mode".to_string(), Value::String(mode.as_str().to_string()));
        }
        if let Some(width) = self.width {
            object.insert("width".to_string(), Value::from(width));
        }
        let Ok(mut text) = serde_json::to_string_pretty(&Value::Object(object)) else {
            return false;
        };
        text.push('\n');
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_err()
        {
            return false;
        }
        let temp = path.with_extension("json.tmp");
        if fs::write(&temp, text.as_bytes()).is_err() {
            return false;
        }
        fs::rename(&temp, path).is_ok()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileSignature {
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
    dev: u64,
    ino: u64,
}

fn file_signature(path: &Path) -> Option<FileSignature> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::metadata(path).ok()?;
    Some(FileSignature {
        len: metadata.len(),
        mtime: metadata.mtime(),
        mtime_nsec: metadata.mtime_nsec(),
        ctime: metadata.ctime(),
        ctime_nsec: metadata.ctime_nsec(),
        dev: metadata.dev(),
        ino: metadata.ino(),
    })
}

#[derive(Default)]
struct WatchState {
    initialized: bool,
    signature: Option<FileSignature>,
}

struct PreviewInner {
    path: PathBuf,
    stored: Mutex<StoredPreview>,
    current: Mutex<PreviewSettings>,
    listeners: Mutex<Vec<(u64, PreviewListener)>>,
    next_listener: AtomicU64,
    revision: AtomicU64,
    watch: Mutex<WatchState>,
    #[cfg(test)]
    file_reads: AtomicU64,
}

impl PreviewInner {
    fn emit(&self, next: PreviewSettings) {
        {
            let mut current = self.current.lock().unwrap();
            if *current == next {
                return;
            }
            *current = next;
        }
        self.revision.fetch_add(1, Ordering::SeqCst);
        let listeners: Vec<PreviewListener> = self
            .listeners
            .lock()
            .unwrap()
            .iter()
            .map(|(_, listener)| Arc::clone(listener))
            .collect();
        for listener in listeners {
            let mut callback = listener.lock().unwrap();
            callback(next);
        }
    }

    fn poll_file(&self) {
        let signature = file_signature(&self.path);
        {
            let watch = self.watch.lock().unwrap();
            if watch.initialized && watch.signature == signature {
                return;
            }
        }
        let mut stored = self.stored.lock().unwrap();
        let signature = file_signature(&self.path);
        {
            let watch = self.watch.lock().unwrap();
            if watch.initialized && watch.signature == signature {
                return;
            }
        }
        #[cfg(test)]
        self.file_reads.fetch_add(1, Ordering::SeqCst);
        let Some(disk) = StoredPreview::try_read(&self.path) else {
            return;
        };
        {
            let mut watch = self.watch.lock().unwrap();
            watch.signature = signature;
            watch.initialized = true;
        }
        if *stored != disk {
            *stored = disk;
        }
        let next = stored.settings();
        drop(stored);
        self.emit(next);
    }
}

/// Stored preview preference. Invalid values in the file are dropped on load.
///
/// A bounded watcher thread checks the shared file so a write from another
/// process reaches subscribers without an explicit reload. Own writes emit
/// once and leave the watcher with nothing new to report.
#[derive(Clone)]
pub struct PreviewStore {
    inner: Arc<PreviewInner>,
}

impl std::fmt::Debug for PreviewStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewStore")
            .field("path", &self.inner.path)
            .field("settings", &self.settings())
            .finish()
    }
}

impl PreviewStore {
    pub fn for_paths(paths: &Paths) -> Self {
        Self::new(paths.state_file(STATE_APP, STATE_FILE))
    }

    pub fn new(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let stored = StoredPreview::read(&path);
        let initial_watch = crate::fs_watch::PathWatch::new(&path);
        let inner = Arc::new(PreviewInner {
            path,
            stored: Mutex::new(stored),
            current: Mutex::new(stored.settings()),
            listeners: Mutex::new(Vec::new()),
            next_listener: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            watch: Mutex::new(WatchState::default()),
            #[cfg(test)]
            file_reads: AtomicU64::new(0),
        });
        // Attach the initial watch before returning so a write that lands
        // before the watcher thread runs still has a baseline to compare.
        inner.poll_file();
        let weak = Arc::downgrade(&inner);
        let _ = thread::Builder::new()
            .name("tinshell-preview-watch".to_string())
            .spawn(move || {
                let mut watch = initial_watch;
                let mut next_safety = std::time::Instant::now() + WATCH_SAFETY_POLL;
                let mut next_retry = std::time::Instant::now() + WATCH_FALLBACK_POLL;
                loop {
                    let Some(inner) = weak.upgrade() else {
                        break;
                    };
                    let now = std::time::Instant::now();
                    if watch.is_none() && now >= next_retry {
                        watch = crate::fs_watch::PathWatch::new(&inner.path);
                        next_retry = now + WATCH_FALLBACK_POLL;
                        if watch.is_some() {
                            inner.poll_file();
                            next_safety = std::time::Instant::now() + WATCH_SAFETY_POLL;
                        }
                    }
                    let until_safety = next_safety.saturating_duration_since(now);
                    let changed = if let Some(path_watch) = &watch {
                        path_watch.wait(Some(WATCH_WAIT_SLICE.min(until_safety)))
                    } else {
                        thread::sleep(WATCH_FALLBACK_POLL.min(until_safety));
                        false
                    };
                    if changed || std::time::Instant::now() >= next_safety {
                        inner.poll_file();
                        next_safety = std::time::Instant::now() + WATCH_SAFETY_POLL;
                    }
                }
            });
        Self { inner }
    }

    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    pub fn settings(&self) -> PreviewSettings {
        self.inner.stored.lock().unwrap().settings()
    }

    /// Register a listener for effective setting changes, local and foreign.
    /// Returns the subscription id for [`PreviewStore::unsubscribe`].
    pub fn subscribe(&self, listener: impl FnMut(PreviewSettings) + Send + 'static) -> u64 {
        let id = self.inner.next_listener.fetch_add(1, Ordering::SeqCst) + 1;
        self.inner
            .listeners
            .lock()
            .unwrap()
            .push((id, Arc::new(Mutex::new(listener))));
        id
    }

    pub fn unsubscribe(&self, id: u64) -> bool {
        let mut listeners = self.inner.listeners.lock().unwrap();
        let before = listeners.len();
        listeners.retain(|(candidate, _)| *candidate != id);
        listeners.len() != before
    }

    /// Monotonic count of emitted setting changes.
    pub fn revision(&self) -> u64 {
        self.inner.revision.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn file_reads(&self) -> u64 {
        self.inner.file_reads.load(Ordering::SeqCst)
    }

    pub fn reload(&mut self) {
        let settings = {
            let mut stored = self.inner.stored.lock().unwrap();
            *stored = StoredPreview::read(&self.inner.path);
            stored.settings()
        };
        self.inner.emit(settings);
    }

    pub fn set_enabled(&mut self, enabled: bool) -> PreviewSettings {
        let settings = {
            let mut stored = self.inner.stored.lock().unwrap();
            stored.enabled = Some(enabled);
            let settings = stored.settings();
            let _ = stored.write(&self.inner.path);
            settings
        };
        self.inner.emit(settings);
        settings
    }

    pub fn toggle(&mut self) -> PreviewSettings {
        self.set_enabled(!self.settings().enabled)
    }

    pub fn set_mode(&mut self, mode: PreviewMode) -> PreviewSettings {
        let settings = {
            let mut stored = self.inner.stored.lock().unwrap();
            stored.mode = Some(mode);
            let settings = stored.settings();
            let _ = stored.write(&self.inner.path);
            settings
        };
        self.inner.emit(settings);
        settings
    }

    pub fn set_width(&mut self, width: i64) -> PreviewSettings {
        if width >= PREVIEW_MIN_WIDTH {
            let settings = {
                let mut stored = self.inner.stored.lock().unwrap();
                stored.width = Some(width);
                let settings = stored.settings();
                let _ = stored.write(&self.inner.path);
                settings
            };
            self.inner.emit(settings);
            return settings;
        }
        self.settings()
    }
}

/// One window's show/hide switch, seeded from the stored value.
///
/// A flip writes the stored value as the default for the next window; it does
/// not change another open window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewSession {
    pub enabled: bool,
}

impl PreviewSession {
    pub fn new() -> Self {
        Self { enabled: false }
    }

    pub fn seeded(settings: PreviewSettings) -> Self {
        Self {
            enabled: settings.enabled,
        }
    }

    pub fn toggle(&mut self, store: &mut PreviewStore) {
        self.enabled = !self.enabled;
        store.set_enabled(self.enabled);
    }

    pub fn set_enabled(&mut self, enabled: bool, store: &mut PreviewStore, remember: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if remember {
            store.set_enabled(enabled);
        }
    }
}

impl Default for PreviewSession {
    fn default() -> Self {
        Self::new()
    }
}

/// Result of one divider drag step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DividerOutcome {
    pub width: f64,
    pub folded: bool,
}

/// Hold a drag at the pane floor; fold only below half the floor.
pub fn divider_drag(
    asked_width: f64,
    session: &mut PreviewSession,
    store: &mut PreviewStore,
) -> DividerOutcome {
    if asked_width < PREVIEW_SNAP_SHUT_WIDTH {
        session.set_enabled(false, store, false);
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH as f64,
            folded: true,
        };
    }
    if asked_width < PREVIEW_MIN_WIDTH as f64 {
        return DividerOutcome {
            width: PREVIEW_MIN_WIDTH as f64,
            folded: false,
        };
    }
    let width = asked_width.round();
    store.set_width(width as i64);
    DividerOutcome {
        width,
        folded: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-services-media-preview-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn wait_until(mut check: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if check() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        check()
    }

    #[test]
    fn defaults_are_off_pane_260_and_file_round_trips() {
        let path = scratch("defaults").join("state.json");
        let mut store = PreviewStore::new(&path);
        assert_eq!(store.settings(), PreviewSettings::default());
        assert!(!path.exists());

        let settings = store.set_enabled(true);
        assert!(settings.enabled);
        assert_eq!(settings.to_json()["mode"], "pane");
        assert_eq!(settings.to_json()["width"], 260);
        let loaded = PreviewStore::new(&path);
        assert!(loaded.settings().enabled);

        assert_eq!(store.set_width(199).width, 260);
        assert_eq!(store.set_width(320).width, 320);
        assert_eq!(store.set_mode(PreviewMode::Full).mode, PreviewMode::Full);
        let toggled = store.toggle();
        assert!(!toggled.enabled);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invalid_stored_values_are_dropped() {
        let path = scratch("invalid").join("state.json");
        fs::write(
            &path,
            r#"{"version":1,"enabled":"yes","mode":"side","width":100}"#,
        )
        .unwrap();
        let store = PreviewStore::new(&path);
        assert_eq!(store.settings(), PreviewSettings::default());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn store_path_is_the_shared_media_preview_state_file() {
        let dir = scratch("paths");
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
        let paths = Paths::resolve(&env).unwrap();
        let mut store = PreviewStore::for_paths(&paths);
        assert_eq!(
            store.path(),
            paths.state_file(STATE_APP, STATE_FILE).as_path()
        );
        store.set_enabled(true);
        let raw = fs::read_to_string(store.path()).unwrap();
        assert!(raw.contains("\"version\": 1"));
        assert!(raw.contains("\"enabled\": true"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_toggle_persists_and_divider_folds_without_storing_width() {
        let path = scratch("session").join("state.json");
        let mut store = PreviewStore::new(&path);
        let mut session = PreviewSession::seeded(store.settings());
        session.toggle(&mut store);
        assert!(session.enabled);
        assert!(store.settings().enabled);

        let mut other = PreviewSession::seeded(store.settings());
        other.set_enabled(false, &mut store, false);
        assert!(!other.enabled);
        assert!(store.settings().enabled);
        assert_eq!(divider_drag(150.0, &mut other, &mut store).width, 200.0);
        assert_eq!(divider_drag(90.0, &mut other, &mut store).width, 200.0);
        assert!(!other.enabled);
        assert_eq!(store.settings().width, 260);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn two_stores_on_one_file_emit_foreign_and_own_changes_once() {
        let dir = scratch("sync");
        let path = dir.join("state.json");
        let mut writer = PreviewStore::new(&path);
        let reader = PreviewStore::new(&path);
        let writer_events = Arc::new(Mutex::new(Vec::new()));
        let reader_events = Arc::new(Mutex::new(Vec::new()));
        let writer_sink = Arc::clone(&writer_events);
        let reader_sink = Arc::clone(&reader_events);
        writer.subscribe(move |settings| writer_sink.lock().unwrap().push(settings));
        reader.subscribe(move |settings| reader_sink.lock().unwrap().push(settings));

        writer.set_enabled(true);
        writer.set_mode(PreviewMode::Full);
        writer.set_width(340);
        let expected = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Full,
            width: 340,
        };
        assert!(wait_until(|| {
            reader_events.lock().unwrap().last() == Some(&expected)
        }));
        assert_eq!(reader.settings(), expected);
        assert_eq!(writer_events.lock().unwrap().last(), Some(&expected));
        let reader_count = reader_events.lock().unwrap().len();
        assert!(reader_count >= 1);
        thread::sleep(Duration::from_millis(120));
        assert_eq!(writer_events.lock().unwrap().len(), 3);
        assert_eq!(reader_events.lock().unwrap().len(), reader_count);

        fs::write(
            &path,
            r#"{"version":1,"enabled":true,"mode":"pane","width":420}"#,
        )
        .unwrap();
        let external = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Pane,
            width: 420,
        };
        assert!(wait_until(|| {
            reader_events.lock().unwrap().last() == Some(&external)
        }));
        assert_eq!(reader.settings(), external);
        assert!(wait_until(|| {
            writer_events.lock().unwrap().last() == Some(&external)
        }));
        drop(writer);
        drop(reader);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reload_emits_external_file_change() {
        let dir = scratch("reload");
        let path = dir.join("state.json");
        let mut store = PreviewStore::new(&path);
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        store.subscribe(move |settings| sink.lock().unwrap().push(settings));
        fs::write(
            &path,
            r#"{"version":1,"enabled":true,"mode":"full","width":300}"#,
        )
        .unwrap();
        store.reload();
        let expected = PreviewSettings {
            enabled: true,
            mode: PreviewMode::Full,
            width: 300,
        };
        assert_eq!(store.settings(), expected);
        assert_eq!(*events.lock().unwrap().last().unwrap(), expected);
        thread::sleep(Duration::from_millis(80));
        assert_eq!(events.lock().unwrap().len(), 1);
        drop(store);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn idle_watch_skips_reading_unchanged_file() {
        let dir = scratch("idle-watch");
        let path = dir.join("state.json");
        let mut store = PreviewStore::new(&path);
        store.set_enabled(true);
        thread::sleep(Duration::from_millis(80));
        let reads = store.file_reads();
        thread::sleep(Duration::from_millis(120));
        assert_eq!(
            store.file_reads(),
            reads,
            "unchanged file is not reread on every watcher poll"
        );
        fs::write(
            &path,
            r#"{"version":1,"enabled":false,"mode":"pane","width":320}"#,
        )
        .unwrap();
        assert!(wait_until(|| store.settings().width == 320));
        assert!(store.file_reads() > reads);
        let _ = fs::remove_dir_all(&dir);
    }
}
