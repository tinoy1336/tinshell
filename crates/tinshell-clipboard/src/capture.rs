//! Resident clipboard capture loop: flavour ordering, echo filtering and store
//! writes. Process access sits behind [`CaptureBackend`] so tests use stubs.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};
use tinshell_app::clipboard::{
    GNOME_COPIED_FILES_MIME, KDE_CUT_SELECTION_MIME, SystemClipboardTransport, URI_LIST_MIME,
    parse_file_list, read_files_with, uri_list_payload,
};
use tinshell_paths::Deployment;

use crate::store::{
    ClipboardEntry, ClipboardStore, EntryMime, ImageExt, RestoreTextRead, content_hash, fresh_id,
};
use crate::thumbs::build_thumbnail;
use crate::time::{format_iso, now_ms};

/// Echo backstop window in monotonic microseconds.
pub const OWN_ECHO_WINDOW_US: i64 = 500_000;
/// Watcher respawn delay after EOF.
pub const WATCHER_RESPAWN_MS: i64 = 1000;
/// New text captures above this UTF-8 byte size are skipped.
pub const MAX_CAPTURE_TEXT_BYTES: usize = 1024 * 1024;

/// Notifier callback that wakes the host event loop.
pub type WakeNotifier = Arc<dyn Fn() + Send + Sync>;

/// Shared slot for a host wake notifier attached after mount.
pub type WakeSlot = Arc<Mutex<Option<WakeNotifier>>>;

/// One clipboard flavour read attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    Text,
    Files,
    Png,
    Gif,
}

impl ProbeKind {
    pub fn mime(self) -> &'static str {
        match self {
            ProbeKind::Text => "text/plain",
            ProbeKind::Files => URI_LIST_MIME,
            ProbeKind::Png => "image/png",
            ProbeKind::Gif => "image/gif",
        }
    }
}

/// Flavour order implied by the selection's offered types. File lists win
/// over plain text, then text, then image with GIF before PNG.
pub fn probe_order(types: &[String]) -> Vec<ProbeKind> {
    let has = |mime: &str| types.iter().any(|kind| kind == mime);
    let has_prefix = |prefix: &str| types.iter().any(|kind| kind.starts_with(prefix));
    if has(GNOME_COPIED_FILES_MIME) || has(URI_LIST_MIME) || has(KDE_CUT_SELECTION_MIME) {
        return vec![
            ProbeKind::Files,
            ProbeKind::Text,
            ProbeKind::Gif,
            ProbeKind::Png,
        ];
    }
    if has_prefix("text/plain") {
        return vec![ProbeKind::Text, ProbeKind::Gif, ProbeKind::Png];
    }
    if has("image/gif") {
        return vec![ProbeKind::Gif, ProbeKind::Png, ProbeKind::Text];
    }
    if has_prefix("image/") {
        return vec![ProbeKind::Png, ProbeKind::Text];
    }
    vec![ProbeKind::Text]
}

/// Process-side clipboard access used by the capture machine.
pub trait CaptureBackend {
    /// Offered selection types. Failing to list reads as no flavours.
    fn list_types(&mut self) -> Vec<String>;
    /// Plain text payload, or None when empty or unavailable.
    fn read_text(&mut self) -> Option<String>;
    /// Image payload for `kind`, or None when missing or empty.
    fn read_image(&mut self, kind: ImageExt) -> Option<Vec<u8>>;
    /// Re-claim captured text as the current selection.
    fn claim_text(&mut self, text: &str);
    /// Re-claim captured image bytes as the current selection.
    fn claim_image(&mut self, bytes: &[u8], kind: ImageExt);
    /// File paths offered as a selection, or None when not a valid file list.
    fn read_files(&mut self) -> Option<Vec<String>> {
        None
    }
    /// Re-claim captured file paths as the current selection.
    fn claim_files(&mut self, _paths: &[String]) {}
}

/// Live `wl-paste` / `wl-copy` backend. Every probe is bounded by `timeout 1`.
/// Non-production deployments refuse both reads and writes.
#[derive(Debug, Clone, Copy)]
pub struct LiveBackend {
    deployment: Deployment,
}

impl LiveBackend {
    pub fn new(deployment: Deployment) -> Self {
        Self { deployment }
    }

    fn live_allowed(&self) -> bool {
        self.deployment == Deployment::Production
    }

    fn run_timeout_paste(&self, args: &[&str]) -> Option<Vec<u8>> {
        self.run_timeout_paste_limited(args, usize::MAX)
    }

    fn run_timeout_paste_limited(&self, args: &[&str], max_bytes: usize) -> Option<Vec<u8>> {
        if !self.live_allowed() {
            return None;
        }
        let mut child = Command::new("timeout")
            .arg("1")
            .arg("wl-paste")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut stdout = child.stdout.take()?;
        let mut bytes = Vec::new();
        let read = (&mut stdout)
            .take(max_bytes.saturating_add(1) as u64)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() > max_bytes {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let status = child.wait().ok()?;
        if !status.success() || bytes.is_empty() {
            return None;
        }
        Some(bytes)
    }

    fn wl_copy(&self, mime: Option<&str>, bytes: &[u8]) {
        if !self.live_allowed() {
            return;
        }
        let mut command = Command::new("wl-copy");
        if let Some(mime) = mime {
            command.arg("--type").arg(mime);
        }
        let Ok(mut child) = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(bytes);
        }
        let _ = child.wait();
    }
}

impl CaptureBackend for LiveBackend {
    fn list_types(&mut self) -> Vec<String> {
        let Some(bytes) = self.run_timeout_paste(&["--list-types"]) else {
            return Vec::new();
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return Vec::new();
        };
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToString::to_string)
            .collect()
    }

    fn read_text(&mut self) -> Option<String> {
        let bytes = self.run_timeout_paste_limited(&[], MAX_CAPTURE_TEXT_BYTES)?;
        let text = String::from_utf8(bytes).ok()?;
        let trimmed_end = text.strip_suffix('\n').unwrap_or(&text);
        if trimmed_end.trim().is_empty() {
            return None;
        }
        Some(trimmed_end.to_string())
    }

    fn read_image(&mut self, kind: ImageExt) -> Option<Vec<u8>> {
        let mime = format!("image/{}", kind.as_str());
        self.run_timeout_paste(&["--type", &mime])
    }

    fn claim_text(&mut self, text: &str) {
        self.wl_copy(None, text.as_bytes());
    }

    fn claim_image(&mut self, bytes: &[u8], kind: ImageExt) {
        let mime = format!("image/{}", kind.as_str());
        self.wl_copy(Some(&mime), bytes);
    }

    fn read_files(&mut self) -> Option<Vec<String>> {
        let mut transport = SystemClipboardTransport::new(self.deployment);
        read_files_with(&mut transport).ok().flatten()
    }

    fn claim_files(&mut self, paths: &[String]) {
        if !self.live_allowed() || paths.is_empty() {
            return;
        }
        let payload = uri_list_payload(paths);
        self.wl_copy(Some(URI_LIST_MIME), payload.as_bytes());
    }
}

/// Settings read from live config at capture time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureSettings {
    pub persist_images: bool,
    pub max_entries: usize,
}

/// Clock pair for deterministic capture transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureClock {
    pub monotonic_us: i64,
    pub epoch_ms: i64,
}

impl CaptureClock {
    pub fn now() -> Self {
        let monotonic_us = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_micros() as i64)
            .unwrap_or(0);
        Self {
            monotonic_us,
            epoch_ms: now_ms(),
        }
    }
}

/// Last capture-loop event, reported by `clipboard debug`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureEvent {
    pub at_ms: i64,
    pub kind: String,
    pub note: Option<String>,
}

/// Result of restoring the active selection from history at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    Disabled,
    AlreadyDone,
    NoHistory,
    MissingPayload,
    RestoredText { id: String },
    RestoredFiles { id: String },
    RestoredImage { id: String, ext: ImageExt },
    SkippedOversize { id: String },
}

/// Result of one watch-triggered probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    NotRunning,
    Busy,
    NoCapture,
    Echo {
        kind: ProbeKind,
        note: String,
    },
    Captured {
        kind: ProbeKind,
        id: String,
        deduped: bool,
        ok: bool,
    },
    SkippedPersistImages,
    SkippedOversizeText {
        bytes: usize,
    },
}

/// Capture-loop state transitions. No process or file access beyond the store
/// methods the caller hands in.
#[derive(Debug, Default, Clone)]
pub struct CaptureMachine {
    running: bool,
    probe_busy: bool,
    last_own_at_us: Option<i64>,
    last_own_fingerprint: Option<String>,
    last_event: Option<CaptureEvent>,
    watcher_dead_since_ms: Option<i64>,
}

impl CaptureMachine {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn is_probe_busy(&self) -> bool {
        self.probe_busy
    }

    pub fn last_event(&self) -> Option<&CaptureEvent> {
        self.last_event.as_ref()
    }

    pub fn has_fingerprint(&self) -> bool {
        self.last_own_fingerprint.is_some()
    }

    /// Start the loop and collect orphan image files. Idempotent.
    pub fn start(&mut self, store: &ClipboardStore, clock: CaptureClock) -> usize {
        if self.running {
            return 0;
        }
        let removed = store.gc_images();
        self.running = true;
        self.probe_busy = false;
        self.watcher_dead_since_ms = None;
        self.last_event = Some(CaptureEvent {
            at_ms: clock.epoch_ms,
            kind: "started".to_string(),
            note: None,
        });
        removed
    }

    pub fn stop(&mut self) {
        self.running = false;
        self.probe_busy = false;
        self.watcher_dead_since_ms = None;
    }

    /// Record watcher EOF and return the respawn delay in milliseconds.
    pub fn on_watcher_eof(&mut self, epoch_ms: i64) -> Option<i64> {
        if !self.running {
            return None;
        }
        if self.watcher_dead_since_ms.is_none() {
            self.watcher_dead_since_ms = Some(epoch_ms);
        }
        Some(WATCHER_RESPAWN_MS)
    }

    /// Wall-clock deadline for the pending watcher respawn, if any.
    pub fn watcher_respawn_due_ms(&self) -> Option<i64> {
        if !self.running {
            return None;
        }
        self.watcher_dead_since_ms
            .map(|since| since.saturating_add(WATCHER_RESPAWN_MS))
    }

    /// True once the respawn delay elapsed; clears the pending respawn.
    pub fn respawn_due(&mut self, epoch_ms: i64) -> bool {
        if !self.running {
            return false;
        }
        let Some(since) = self.watcher_dead_since_ms else {
            return false;
        };
        if epoch_ms - since >= WATCHER_RESPAWN_MS {
            self.watcher_dead_since_ms = None;
            true
        } else {
            false
        }
    }

    /// Re-claim the newest history entry as the active selection. Records the
    /// claim fingerprint so the watcher treats its echo as ours. History and
    /// pins are left untouched.
    pub fn restore_from_history(
        &mut self,
        store: &ClipboardStore,
        backend: &mut dyn CaptureBackend,
        clock: CaptureClock,
    ) -> RestoreOutcome {
        let Some(entry) = store.newest_restore_entry() else {
            return RestoreOutcome::NoHistory;
        };
        match entry.mime {
            EntryMime::Text => match store.read_restore_text(&entry) {
                RestoreTextRead::Text(text) => {
                    backend.claim_text(&text);
                    self.last_own_at_us = Some(clock.monotonic_us);
                    self.last_own_fingerprint = Some(content_hash(text.as_bytes()));
                    RestoreOutcome::RestoredText { id: entry.id }
                }
                RestoreTextRead::Oversize => RestoreOutcome::SkippedOversize { id: entry.id },
                RestoreTextRead::Missing => RestoreOutcome::MissingPayload,
            },
            EntryMime::Files => match store.read_restore_text(&entry) {
                RestoreTextRead::Text(payload) => {
                    let paths = parse_file_list(&payload);
                    if paths.is_empty() {
                        return RestoreOutcome::MissingPayload;
                    }
                    backend.claim_files(&paths);
                    let canonical = uri_list_payload(&paths);
                    self.last_own_at_us = Some(clock.monotonic_us);
                    self.last_own_fingerprint = Some(content_hash(canonical.as_bytes()));
                    RestoreOutcome::RestoredFiles { id: entry.id }
                }
                RestoreTextRead::Oversize => RestoreOutcome::SkippedOversize { id: entry.id },
                RestoreTextRead::Missing => RestoreOutcome::MissingPayload,
            },
            EntryMime::Image => {
                let ext = entry.image_ext.unwrap_or(ImageExt::Png);
                let Some(image_path) = entry.image_path.as_deref() else {
                    return RestoreOutcome::MissingPayload;
                };
                let Ok(bytes) = std::fs::read(store.dir().join(image_path)) else {
                    return RestoreOutcome::MissingPayload;
                };
                if bytes.is_empty() {
                    return RestoreOutcome::MissingPayload;
                }
                backend.claim_image(&bytes, ext);
                self.last_own_at_us = Some(clock.monotonic_us);
                self.last_own_fingerprint = Some(content_hash(&bytes));
                RestoreOutcome::RestoredImage { id: entry.id, ext }
            }
        }
    }

    fn is_own_echo(&self, hash: &str, clock: CaptureClock, image: bool) -> Option<&'static str> {
        if self.last_own_fingerprint.as_deref() == Some(hash) {
            return Some(if image {
                "own re-claim (image)"
            } else {
                "own re-claim"
            });
        }
        if let Some(last) = self.last_own_at_us
            && clock.monotonic_us - last < OWN_ECHO_WINDOW_US
        {
            return Some(if image {
                "timestamp backstop (image)"
            } else {
                "timestamp backstop"
            });
        }
        None
    }

    /// Run one selection-changed probe using the offered flavours and fallback
    /// order.
    pub fn handle_watch(
        &mut self,
        backend: &mut dyn CaptureBackend,
        store: &ClipboardStore,
        settings: CaptureSettings,
        clock: CaptureClock,
        id: &str,
    ) -> CaptureOutcome {
        if !self.running {
            return CaptureOutcome::NotRunning;
        }
        if self.probe_busy {
            return CaptureOutcome::Busy;
        }
        self.probe_busy = true;
        let outcome = self.probe_inner(backend, store, settings, clock, id);
        self.probe_busy = false;
        outcome
    }

    fn probe_inner(
        &mut self,
        backend: &mut dyn CaptureBackend,
        store: &ClipboardStore,
        settings: CaptureSettings,
        clock: CaptureClock,
        id: &str,
    ) -> CaptureOutcome {
        let types = backend.list_types();
        let order = probe_order(&types);
        for kind in order {
            match kind {
                ProbeKind::Text => {
                    let Some(text) = backend.read_text() else {
                        continue;
                    };
                    if text.len() > MAX_CAPTURE_TEXT_BYTES {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "skipped".to_string(),
                            note: Some("maxTextBytes".to_string()),
                        });
                        return CaptureOutcome::SkippedOversizeText { bytes: text.len() };
                    }
                    let hash = content_hash(text.as_bytes());
                    if let Some(note) = self.is_own_echo(&hash, clock, false) {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "echo".to_string(),
                            note: Some(note.to_string()),
                        });
                        return CaptureOutcome::Echo {
                            kind,
                            note: note.to_string(),
                        };
                    }
                    self.last_own_at_us = Some(clock.monotonic_us);
                    self.last_own_fingerprint = Some(hash.clone());
                    let entry = ClipboardEntry {
                        id: id.to_string(),
                        ts: clock.epoch_ms,
                        mime: EntryMime::Text,
                        text: Some(text.clone()),
                        image_path: None,
                        image_ext: None,
                        hash: Some(hash),
                        text_bytes: None,
                        text_truncated: false,
                    };
                    let stored = store.append(entry, settings.max_entries);
                    backend.claim_text(&text);
                    let kind_name = if stored.deduped { "text-dup" } else { "text" };
                    self.last_event = Some(CaptureEvent {
                        at_ms: clock.epoch_ms,
                        kind: kind_name.to_string(),
                        note: None,
                    });
                    return CaptureOutcome::Captured {
                        kind,
                        id: stored.id,
                        deduped: stored.deduped,
                        ok: stored.ok,
                    };
                }
                ProbeKind::Files => {
                    let Some(paths) = backend.read_files() else {
                        continue;
                    };
                    if paths.is_empty() {
                        continue;
                    }
                    let payload = uri_list_payload(&paths);
                    if payload.len() > MAX_CAPTURE_TEXT_BYTES {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "skipped".to_string(),
                            note: Some("maxTextBytes".to_string()),
                        });
                        return CaptureOutcome::SkippedOversizeText {
                            bytes: payload.len(),
                        };
                    }
                    let hash = content_hash(payload.as_bytes());
                    if let Some(note) = self.is_own_echo(&hash, clock, false) {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "echo".to_string(),
                            note: Some(note.to_string()),
                        });
                        return CaptureOutcome::Echo {
                            kind,
                            note: note.to_string(),
                        };
                    }
                    self.last_own_at_us = Some(clock.monotonic_us);
                    self.last_own_fingerprint = Some(hash.clone());
                    let entry = ClipboardEntry::files(id.to_string(), clock.epoch_ms, payload);
                    let stored = store.append(entry, settings.max_entries);
                    backend.claim_files(&paths);
                    let kind_name = if stored.deduped { "files-dup" } else { "files" };
                    self.last_event = Some(CaptureEvent {
                        at_ms: clock.epoch_ms,
                        kind: kind_name.to_string(),
                        note: None,
                    });
                    return CaptureOutcome::Captured {
                        kind,
                        id: stored.id,
                        deduped: stored.deduped,
                        ok: stored.ok,
                    };
                }
                ProbeKind::Png | ProbeKind::Gif => {
                    if !settings.persist_images {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "skipped".to_string(),
                            note: Some("persistImages=false".to_string()),
                        });
                        continue;
                    }
                    let image_ext = if kind == ProbeKind::Gif {
                        ImageExt::Gif
                    } else {
                        ImageExt::Png
                    };
                    let Some(bytes) = backend.read_image(image_ext) else {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "skipped".to_string(),
                            note: Some("unsupported mime".to_string()),
                        });
                        continue;
                    };
                    if bytes.is_empty() {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "skipped".to_string(),
                            note: Some("unsupported mime".to_string()),
                        });
                        continue;
                    }
                    let hash = content_hash(&bytes);
                    if let Some(note) = self.is_own_echo(&hash, clock, true) {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "echo".to_string(),
                            note: Some(note.to_string()),
                        });
                        return CaptureOutcome::Echo {
                            kind,
                            note: note.to_string(),
                        };
                    }
                    self.last_own_at_us = Some(clock.monotonic_us);
                    self.last_own_fingerprint = Some(hash.clone());
                    if !store.save_image(id, &bytes, image_ext) {
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "error".to_string(),
                            note: Some("saveImage".to_string()),
                        });
                        continue;
                    }
                    let entry = ClipboardEntry {
                        id: id.to_string(),
                        ts: clock.epoch_ms,
                        mime: EntryMime::Image,
                        text: None,
                        image_path: Some(format!("img/{id}.{}", image_ext.as_str())),
                        image_ext: Some(image_ext),
                        hash: Some(hash),
                        text_bytes: None,
                        text_truncated: false,
                    };
                    let stored = store.append(entry, settings.max_entries);
                    if !stored.ok {
                        store.delete_image(id);
                        self.last_event = Some(CaptureEvent {
                            at_ms: clock.epoch_ms,
                            kind: "error".to_string(),
                            note: Some("store append failed".to_string()),
                        });
                        continue;
                    }
                    let source = store.image_path_for(&stored.id, image_ext);
                    let out = store.thumbnail_path(&stored.id);
                    if !out.is_file() {
                        let _ = build_thumbnail(&source, &out);
                    }
                    backend.claim_image(&bytes, image_ext);
                    let kind_name = if stored.deduped { "image-dup" } else { "image" };
                    self.last_event = Some(CaptureEvent {
                        at_ms: clock.epoch_ms,
                        kind: kind_name.to_string(),
                        note: None,
                    });
                    return CaptureOutcome::Captured {
                        kind,
                        id: stored.id,
                        deduped: stored.deduped,
                        ok: stored.ok,
                    };
                }
            }
        }
        if !settings.persist_images
            && self
                .last_event
                .as_ref()
                .is_some_and(|event| event.note.as_deref() == Some("persistImages=false"))
        {
            return CaptureOutcome::SkippedPersistImages;
        }
        CaptureOutcome::NoCapture
    }

    /// Capture-loop state JSON for `clipboard debug`. Carries no payload.
    pub fn state_json(&self, clock: CaptureClock, settings: CaptureSettings) -> Value {
        let last_event = match &self.last_event {
            Some(event) => {
                let mut value = json!({
                    "at": format_iso(event.at_ms),
                    "kind": event.kind,
                });
                if let Some(note) = &event.note {
                    value["note"] = json!(note);
                }
                value
            }
            None => Value::Null,
        };
        let last_own_ago_ms = self
            .last_own_at_us
            .map(|at| ((clock.monotonic_us - at) as f64 / 1000.0).round() as i64);
        json!({
            "running": self.running,
            "lastEvent": last_event,
            "lastOwnAgoMs": last_own_ago_ms,
            "hasFingerprint": self.last_own_fingerprint.is_some(),
            "persistImages": settings.persist_images,
            "maxEntries": settings.max_entries,
        })
    }
}

/// Running `wl-paste --watch` process with stdout lines forwarded over a
/// channel so the app loop never blocks on the pipe.
pub struct WatchProcess {
    child: Child,
    lines: Receiver<String>,
}

impl WatchProcess {
    #[cfg(test)]
    pub(crate) fn with_lines(lines: Vec<String>) -> Self {
        let child = Command::new("true").spawn().expect("true spawns");
        let (sender, receiver) = mpsc::channel();
        for line in lines {
            let _ = sender.send(line);
        }
        drop(sender);
        Self {
            child,
            lines: receiver,
        }
    }

    pub fn spawn() -> Result<Self, std::io::Error> {
        Self::spawn_with_wake(Arc::new(Mutex::new(None)))
    }

    pub fn spawn_with_wake(wake: WakeSlot) -> Result<Self, std::io::Error> {
        let mut child = Command::new("wl-paste")
            .args(["--watch", "sh", "-c", "echo changed"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("watcher has no stdout pipe"));
        };
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            forward_lines(BufReader::new(stdout), sender, wake);
        });
        Ok(Self {
            child,
            lines: receiver,
        })
    }

    pub fn try_next_line(&self) -> Result<String, TryRecvError> {
        self.lines.try_recv()
    }
}

impl Drop for WatchProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn notify_wake(wake: &WakeSlot) {
    let notifier = wake.lock().expect("wake notifier lock").clone();
    if let Some(notifier) = notifier {
        notifier();
    }
}

fn forward_lines(reader: impl BufRead, sender: mpsc::Sender<String>, wake: WakeSlot) {
    for line in reader.lines() {
        match line {
            Ok(line) => {
                let sent = sender.send(line).is_ok();
                notify_wake(&wake);
                if !sent {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    notify_wake(&wake);
}

/// Capture machine plus the live watcher process for an app instance.
pub struct LiveCapture {
    pub machine: CaptureMachine,
    pub backend: Box<dyn CaptureBackend>,
    pub watcher: Option<WatchProcess>,
    wake: WakeSlot,
    live_allowed: bool,
}

impl LiveCapture {
    /// Development deployments never spawn a live watcher or run probes.
    pub fn new(deployment: Deployment) -> Self {
        Self {
            machine: CaptureMachine::new(),
            backend: Box::new(LiveBackend::new(deployment)),
            watcher: None,
            wake: Arc::new(Mutex::new(None)),
            live_allowed: deployment == Deployment::Production,
        }
    }

    /// Install the host wake notifier used by watcher lines and EOF.
    pub fn attach_wake_notifier(&self, notifier: WakeNotifier) {
        *self.wake.lock().expect("wake notifier lock") = Some(notifier);
    }

    /// Share the app's wake slot so later attachments reach the reader thread.
    pub fn share_wake_slot(&mut self, wake: WakeSlot) {
        self.wake = wake;
    }

    /// Start capture and spawn the first watcher. Returns the orphan count.
    pub fn start(&mut self, store: &ClipboardStore, clock: CaptureClock) -> usize {
        if !self.live_allowed {
            return 0;
        }
        let removed = self.machine.start(store, clock);
        if self.machine.is_running() && self.watcher.is_none() {
            self.spawn_watcher();
        }
        removed
    }

    fn spawn_watcher(&mut self) {
        if !self.live_allowed {
            return;
        }
        self.watcher = WatchProcess::spawn_with_wake(Arc::clone(&self.wake)).ok();
        if self.watcher.is_none() {
            // A failed spawn schedules another attempt through the same path as
            // an EOF.
            let _ = self.machine.on_watcher_eof(now_ms());
        }
    }

    /// Drain pending watcher lines and respawn a dead watcher after its delay.
    /// Returns true when a probe changed the stored history.
    pub fn poll(
        &mut self,
        store: &ClipboardStore,
        settings: CaptureSettings,
        clock: CaptureClock,
    ) -> bool {
        if !self.machine.is_running() {
            return false;
        }
        let mut changed = false;
        let mut eof = false;
        if let Some(watcher) = &self.watcher {
            loop {
                match watcher.try_next_line() {
                    Ok(_line) => {
                        let id = fresh_id();
                        let outcome = self.machine.handle_watch(
                            &mut *self.backend,
                            store,
                            settings,
                            clock,
                            &id,
                        );
                        changed |= matches!(outcome, CaptureOutcome::Captured { ok: true, .. });
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        eof = true;
                        break;
                    }
                }
            }
        }
        if eof {
            self.watcher = None;
            let _ = self.machine.on_watcher_eof(clock.epoch_ms);
        }
        if self.machine.respawn_due(clock.epoch_ms) {
            self.spawn_watcher();
        }
        changed
    }
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
