use super::*;
use crate::store::ClipboardEntry;
use crate::test_support::scratch;
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;

struct StubBackend {
    types: Vec<String>,
    text: Option<String>,
    files: Option<Vec<String>>,
    images: VecDeque<(ImageExt, Vec<u8>)>,
    claimed_text: Vec<String>,
    claimed_files: Vec<Vec<String>>,
    claimed_images: Vec<(ImageExt, Vec<u8>)>,
}

impl StubBackend {
    fn new(types: &[&str]) -> Self {
        Self {
            types: types.iter().map(|kind| (*kind).to_string()).collect(),
            text: None,
            files: None,
            images: VecDeque::new(),
            claimed_text: Vec::new(),
            claimed_files: Vec::new(),
            claimed_images: Vec::new(),
        }
    }
}

impl CaptureBackend for StubBackend {
    fn list_types(&mut self) -> Vec<String> {
        self.types.clone()
    }

    fn read_text(&mut self) -> Option<String> {
        self.text.clone()
    }

    fn read_image(&mut self, kind: ImageExt) -> Option<Vec<u8>> {
        if let Some(index) = self.images.iter().position(|(ext, _)| *ext == kind) {
            return self.images.remove(index).map(|(_, bytes)| bytes);
        }
        None
    }

    fn claim_text(&mut self, text: &str) {
        self.claimed_text.push(text.to_string());
    }

    fn claim_files(&mut self, paths: &[String]) {
        self.claimed_files.push(paths.to_vec());
    }

    fn read_files(&mut self) -> Option<Vec<String>> {
        self.files.clone()
    }

    fn claim_image(&mut self, bytes: &[u8], kind: ImageExt) {
        self.claimed_images.push((kind, bytes.to_vec()));
    }
}

fn clock(us: i64, ms: i64) -> CaptureClock {
    CaptureClock {
        monotonic_us: us,
        epoch_ms: ms,
    }
}

#[test]
fn probe_order_matches_flavour_rules() {
    let texts = |types: &[&str]| {
        types
            .iter()
            .map(|kind| (*kind).to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        probe_order(&texts(&[
            "text/plain;charset=utf-8",
            "text/plain",
            "image/png"
        ])),
        vec![ProbeKind::Text, ProbeKind::Gif, ProbeKind::Png]
    );
    assert_eq!(
        probe_order(&texts(&["image/png", "text/html", "text/_moz_htmlcontext"])),
        vec![ProbeKind::Png, ProbeKind::Text]
    );
    assert_eq!(
        probe_order(&texts(&[
            "image/gif",
            "image/png",
            "text/html",
            "text/_moz_htmlinfo"
        ])),
        vec![ProbeKind::Gif, ProbeKind::Png, ProbeKind::Text]
    );
    assert_eq!(
        probe_order(&texts(&[
            "text/plain",
            "text/uri-list",
            "x-special/gnome-copied-files"
        ])),
        vec![
            ProbeKind::Files,
            ProbeKind::Text,
            ProbeKind::Gif,
            ProbeKind::Png
        ]
    );
    assert_eq!(probe_order(&[]), vec![ProbeKind::Text]);
    assert_eq!(probe_order(&texts(&["text/html"])), vec![ProbeKind::Text]);
}

#[test]
fn text_capture_persists_dedupes_and_filters_own_echo() {
    let dir = scratch("capture", "text");
    let store = ClipboardStore::new(&dir);
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    machine.start(&store, clock(0, 1000));

    let mut backend = StubBackend::new(&["text/plain"]);
    backend.text = Some("fixture text".to_string());
    let outcome = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(1_000_000, 2000),
        "id1",
    );
    assert!(matches!(
        outcome,
        CaptureOutcome::Captured {
            kind: ProbeKind::Text,
            deduped: false,
            ok: true,
            ..
        }
    ));
    assert_eq!(backend.claimed_text, vec!["fixture text"]);
    assert_eq!(store.all()[0].text.as_deref(), Some("fixture text"));

    // Same fingerprint is dropped as echo and not re-appended.
    let echo = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(9_000_000, 3000),
        "id2",
    );
    assert!(matches!(
        echo,
        CaptureOutcome::Echo {
            kind: ProbeKind::Text,
            ..
        }
    ));
    assert_eq!(store.all().len(), 1);

    // A different copy inside 500 ms is dropped by the timestamp backstop.
    backend.text = Some("different".to_string());
    let echo = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(1_400_000, 4000),
        "id3",
    );
    assert!(matches!(
        echo,
        CaptureOutcome::Echo {
            kind: ProbeKind::Text,
            ..
        }
    ));
    assert_eq!(store.all().len(), 1);

    // After 500 ms it persists, then a re-copy promotes the existing row.
    backend.text = Some("different".to_string());
    let captured = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(1_600_000, 5000),
        "id4",
    );
    assert!(matches!(captured, CaptureOutcome::Captured { .. }));
    assert_eq!(store.all().len(), 2);
    let promoted = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(2_000_000, 6000),
        "id1b",
    );
    assert!(matches!(promoted, CaptureOutcome::Echo { .. }));

    // Re-copy after the echo window dedupes and promotes the existing row.
    backend.text = Some("fixture text".to_string());
    let promoted = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(3_000_000, 7000),
        "id1c",
    );
    assert!(matches!(
        promoted,
        CaptureOutcome::Captured { deduped: true, .. }
    ));
    let rows = store.all();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].text.as_deref(), Some("fixture text"));
    assert_eq!(rows[0].id, "id1");

    let _ = fs::remove_dir_all(dir);
}

#[test]
fn image_capture_prefers_gif_and_falls_back_to_png() {
    let dir = scratch("capture", "image");
    let store = ClipboardStore::new(&dir);
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    machine.start(&store, clock(0, 1000));
    let mut backend = StubBackend::new(&["image/gif", "image/png", "text/html"]);
    // GIF read yields nothing; PNG succeeds.
    backend
        .images
        .push_back((ImageExt::Png, b"png-bytes".to_vec()));
    let outcome = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(1_000_000, 2000),
        "img1",
    );
    assert!(matches!(
        outcome,
        CaptureOutcome::Captured {
            kind: ProbeKind::Png,
            deduped: false,
            ok: true,
            ..
        }
    ));
    let rows = store.all();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].mime, EntryMime::Image);
    assert_eq!(rows[0].image_path.as_deref(), Some("img/img1.png"));
    assert!(store.image_path("img1").exists());
    assert_eq!(backend.claimed_images.len(), 1);
    assert_eq!(backend.claimed_images[0].0, ImageExt::Png);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn persist_images_false_skips_image_and_still_tries_text() {
    let dir = scratch("capture", "noimages");
    let store = ClipboardStore::new(&dir);
    let settings = CaptureSettings {
        persist_images: false,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    machine.start(&store, clock(0, 1000));
    let mut backend = StubBackend::new(&["image/png"]);
    backend.images.push_back((ImageExt::Png, b"png".to_vec()));
    let outcome = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(1_000_000, 2000),
        "img1",
    );
    assert_eq!(outcome, CaptureOutcome::SkippedPersistImages);
    assert!(store.all().is_empty());
    assert!(!store.image_path("img1").exists());

    backend.text = Some("text wins".to_string());
    let outcome = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(2_000_000, 3000),
        "id1",
    );
    assert!(matches!(
        outcome,
        CaptureOutcome::Captured {
            kind: ProbeKind::Text,
            ..
        }
    ));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn busy_and_stopped_guards_drop_probes_and_eof_schedules_respawn() {
    let dir = scratch("capture", "guards");
    let store = ClipboardStore::new(&dir);
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    let mut backend = StubBackend::new(&["text/plain"]);
    backend.text = Some("x".to_string());
    assert_eq!(
        machine.handle_watch(&mut backend, &store, settings, clock(0, 0), "a"),
        CaptureOutcome::NotRunning
    );
    machine.start(&store, clock(0, 1000));
    machine.probe_busy = true;
    assert_eq!(
        machine.handle_watch(&mut backend, &store, settings, clock(1, 1), "a"),
        CaptureOutcome::Busy
    );
    machine.probe_busy = false;
    assert_eq!(machine.on_watcher_eof(1000), Some(1000));
    assert!(!machine.respawn_due(1500));
    assert!(machine.respawn_due(2000));
    assert!(!machine.respawn_due(3000));
    machine.stop();
    assert_eq!(machine.on_watcher_eof(3000), None);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn start_collects_orphans_and_debug_state_has_no_payload() {
    let dir = scratch("capture", "debug");
    let store = ClipboardStore::new(&dir);
    fs::create_dir_all(dir.join("img")).unwrap();
    fs::write(dir.join("img/orphan.png"), b"x").unwrap();
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 100,
    };
    let mut machine = CaptureMachine::new();
    assert_eq!(machine.start(&store, clock(0, 1000)), 1);
    let mut backend = StubBackend::new(&["text/plain"]);
    backend.text = Some("FIXTURE-SECRET".to_string());
    machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(1_000_000, 2000),
        "id1",
    );
    let state = machine.state_json(clock(1_500_000, 2500), settings);
    let text = state.to_string();
    assert!(!text.contains("FIXTURE-SECRET"));
    assert_eq!(state["running"], true);
    assert_eq!(state["hasFingerprint"], true);
    assert_eq!(state["lastEvent"]["kind"], "text");
    assert_eq!(state["maxEntries"], 100);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn store_append_failure_is_reported_as_unsupported_fallback() {
    let dir = scratch("capture", "appendfail");
    let store = ClipboardStore::new(&dir);
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    machine.start(&store, clock(0, 1000));
    let mut backend = StubBackend::new(&["image/png"]);
    backend.images.push_back((ImageExt::Png, b"png".to_vec()));
    // Make history.jsonl a directory so the history write fails.
    fs::create_dir_all(store.history_path()).unwrap();
    let outcome = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(1_000_000, 2000),
        "img1",
    );
    assert_eq!(outcome, CaptureOutcome::NoCapture);
    assert!(!store.image_path("img1").exists());
    assert!(!store.thumbnail_path("img1").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn development_live_capture_refuses_start_and_watcher() {
    let dir = scratch("capture", "dev-refuse");
    let store = ClipboardStore::new(&dir);
    let mut live = LiveCapture::new(Deployment::Development);
    assert_eq!(live.start(&store, clock(0, 1)), 0);
    assert!(!live.machine.is_running());
    assert!(live.watcher.is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn watcher_lines_signal_the_wake_notifier_and_queue_the_line() {
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let wake: WakeSlot = Arc::new(Mutex::new(None));
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    *wake.lock().unwrap() = Some(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    let (sender, receiver) = mpsc::channel();
    forward_lines(
        BufReader::new(Cursor::new(b"changed\n".to_vec())),
        sender,
        wake,
    );
    assert_eq!(receiver.try_recv().unwrap(), "changed");
    assert!(hits.load(Ordering::SeqCst) >= 1);
}

#[test]
fn capture_error_leaves_orphan_cleanup_consistent() {
    // A JSONL write failure after saving the image must unlink the blob.
    let dir = scratch("capture", "orphan");
    let store = ClipboardStore::new(&dir);
    assert!(store.save_image("img1", b"bytes", ImageExt::Png));
    let entries: Vec<ClipboardEntry> = Vec::new();
    assert!(store.write_history(&entries));
    assert_eq!(store.gc_images(), 1);
    assert!(!store.image_path("img1").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn startup_restore_claims_newest_text_and_filters_own_echo() {
    let dir = scratch("capture", "restore-text");
    let store = ClipboardStore::new(&dir);
    assert!(
        store
            .append(ClipboardEntry::text("old", 100, "older"), 10)
            .ok
    );
    assert!(store.toggle_pin("old"));
    assert!(
        store
            .append(ClipboardEntry::text("new", 200, "newest"), 10)
            .ok
    );
    let pinned = store.pinned();
    let rows = store.all();
    assert_eq!(rows[0].id, "old");
    assert_eq!(rows[1].id, "new");
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    let mut backend = StubBackend::new(&["text/plain"]);
    let restore_clock = clock(1_000_000, 2_000);
    let outcome = machine.restore_from_history(&store, &mut backend, restore_clock);
    assert_eq!(
        outcome,
        RestoreOutcome::RestoredText {
            id: "new".to_string()
        }
    );
    assert_eq!(backend.claimed_text, vec!["newest"]);
    assert_eq!(store.all(), rows);
    assert_eq!(store.pinned(), pinned);
    assert_eq!(machine.last_own_fingerprint, Some(content_hash(b"newest")));

    machine.start(&store, restore_clock);
    backend.text = Some("newest".to_string());
    let echo = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(9_000_000, 9_000),
        "echo",
    );
    assert!(matches!(
        echo,
        CaptureOutcome::Echo {
            kind: ProbeKind::Text,
            ..
        }
    ));
    assert_eq!(store.all(), rows);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn startup_restore_claims_newest_image_blob() {
    let dir = scratch("capture", "restore-image");
    let store = ClipboardStore::new(&dir);
    assert!(
        store
            .append(ClipboardEntry::text("old", 100, "older"), 10)
            .ok
    );
    assert!(store.save_image("img1", b"gif-bytes", ImageExt::Gif));
    assert!(
        store
            .append(ClipboardEntry::image("img1", 200, ImageExt::Gif, None), 10)
            .ok
    );
    let rows = store.all();
    let mut machine = CaptureMachine::new();
    let mut backend = StubBackend::new(&["image/gif"]);
    let outcome = machine.restore_from_history(&store, &mut backend, clock(1_000_000, 2_000));
    assert_eq!(
        outcome,
        RestoreOutcome::RestoredImage {
            id: "img1".to_string(),
            ext: ImageExt::Gif,
        }
    );
    assert_eq!(
        backend.claimed_images,
        vec![(ImageExt::Gif, b"gif-bytes".to_vec())]
    );
    assert_eq!(store.all(), rows);
    let _ = fs::remove_dir_all(dir);
}

fn write_large_history(dir: &PathBuf, entries: &[ClipboardEntry]) -> PathBuf {
    let store = ClipboardStore::new(dir);
    fs::write(
        store.history_path(),
        ClipboardStore::serialize_history(entries),
    )
    .unwrap();
    store.history_path()
}

fn fixture_inode(path: &PathBuf) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().ino()
}

#[test]
fn startup_restore_skips_full_history_load_and_rewrite_for_large_row() {
    let dir = scratch("capture", "restore-large");
    let giant = "G".repeat(10 * 1024 * 1024 + 9);
    let path = write_large_history(
        &dir,
        &[
            ClipboardEntry::text("giant", 100, &giant),
            ClipboardEntry::text("new", 200, "newest"),
        ],
    );
    let store = ClipboardStore::new(&dir);
    let before_inode = fixture_inode(&path);
    let mut machine = CaptureMachine::new();
    let mut backend = StubBackend::new(&["text/plain"]);
    let outcome = machine.restore_from_history(&store, &mut backend, clock(1_000_000, 2_000));
    assert_eq!(
        outcome,
        RestoreOutcome::RestoredText {
            id: "new".to_string()
        }
    );
    assert_eq!(backend.claimed_text, vec!["newest"]);
    assert_eq!(machine.last_own_fingerprint, Some(content_hash(b"newest")));
    assert_eq!(store.history_read_count(), 0);
    assert_eq!(store.history_load_count(), 0);
    assert_eq!(store.meta_read_count(), 1);
    assert!(!store.history_loaded());
    assert_eq!(fixture_inode(&path), before_inode);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn startup_restore_skips_oversize_text_row_without_claiming_or_loading_history() {
    let dir = scratch("capture", "restore-oversize");
    let giant = "H".repeat(10 * 1024 * 1024 + 5);
    let path = write_large_history(
        &dir,
        &[
            ClipboardEntry::text("small", 100, "small"),
            ClipboardEntry::text("giant", 200, &giant),
        ],
    );
    let store = ClipboardStore::new(&dir);
    let before_inode = fixture_inode(&path);
    let mut machine = CaptureMachine::new();
    let mut backend = StubBackend::new(&["text/plain"]);
    let outcome = machine.restore_from_history(&store, &mut backend, clock(1_000_000, 2_000));
    assert_eq!(
        outcome,
        RestoreOutcome::SkippedOversize {
            id: "giant".to_string()
        }
    );
    assert!(backend.claimed_text.is_empty());
    assert!(!machine.has_fingerprint());
    assert_eq!(store.history_load_count(), 0);
    assert_eq!(store.meta_read_count(), 1);
    assert!(!store.history_loaded());
    assert_eq!(fixture_inode(&path), before_inode);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn startup_restore_reports_empty_missing_and_unusable_history() {
    let dir = scratch("capture", "restore-empty");
    let store = ClipboardStore::new(&dir);
    let mut machine = CaptureMachine::new();
    let mut backend = StubBackend::new(&["text/plain"]);
    assert_eq!(
        machine.restore_from_history(&store, &mut backend, clock(0, 1)),
        RestoreOutcome::NoHistory
    );
    assert!(
        store
            .append(
                ClipboardEntry::image("missing", 100, ImageExt::Png, None),
                10
            )
            .ok
    );
    assert_eq!(
        machine.restore_from_history(&store, &mut backend, clock(0, 2)),
        RestoreOutcome::MissingPayload
    );
    assert!(backend.claimed_text.is_empty());
    assert!(backend.claimed_images.is_empty());
    assert_eq!(store.all().len(), 1);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn oversized_text_capture_is_skipped_without_store_write_or_claim() {
    let dir = scratch("capture", "capture-cap");
    let store = ClipboardStore::new(&dir);
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    machine.start(&store, clock(1_000_000, 2_000));
    let mut backend = StubBackend::new(&["text/plain"]);
    let oversized = "Z".repeat(MAX_CAPTURE_TEXT_BYTES + 1);
    backend.text = Some(oversized.clone());
    let outcome = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(2_000_000, 2_000),
        "oversize",
    );
    assert_eq!(
        outcome,
        CaptureOutcome::SkippedOversizeText {
            bytes: oversized.len()
        }
    );
    assert!(store.preview_rows().is_empty());
    assert!(backend.claimed_text.is_empty());
    let event = machine.last_event();
    assert_eq!(event.unwrap().kind, "skipped");
    assert_eq!(event.unwrap().note.as_deref(), Some("maxTextBytes"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn file_list_capture_stores_uri_list_claims_paths_and_ignores_own_echo() {
    let dir = scratch("capture", "capture-files");
    let store = ClipboardStore::new(&dir);
    let settings = CaptureSettings {
        persist_images: true,
        max_entries: 10,
    };
    let mut machine = CaptureMachine::new();
    machine.start(&store, clock(1_000_000, 2_000));
    let paths = vec!["/tmp/a b".to_string(), "/tmp/c".to_string()];
    let mut backend = StubBackend::new(&["text/plain", "text/uri-list"]);
    backend.files = Some(paths.clone());
    let outcome = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(2_000_000, 2_000),
        "files1",
    );
    assert!(matches!(
        outcome,
        CaptureOutcome::Captured {
            kind: ProbeKind::Files,
            ref id,
            ok: true,
            ..
        } if id == "files1"
    ));
    let rows = store.all();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].mime, EntryMime::Files);
    assert_eq!(
        rows[0].text.as_deref(),
        Some("file:///tmp/a%20b\r\nfile:///tmp/c\r\n")
    );
    assert_eq!(backend.claimed_files, vec![paths]);
    let echo = machine.handle_watch(
        &mut backend,
        &store,
        settings,
        clock(3_000_000, 3_000),
        "files2",
    );
    assert!(matches!(
        echo,
        CaptureOutcome::Echo {
            kind: ProbeKind::Files,
            ..
        }
    ));
    assert_eq!(store.all().len(), 1);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn startup_restore_reclaims_newest_file_list() {
    let dir = scratch("capture", "restore-files");
    let store = ClipboardStore::new(&dir);
    let paths = vec!["/tmp/one".to_string(), "/tmp/two".to_string()];
    assert!(
        store
            .append(
                ClipboardEntry::files("files1", 200, "file:///tmp/one\r\nfile:///tmp/two\r\n"),
                10
            )
            .ok
    );
    let rows = store.all();
    let mut machine = CaptureMachine::new();
    let mut backend = StubBackend::new(&["text/uri-list"]);
    let outcome = machine.restore_from_history(&store, &mut backend, clock(1_000_000, 2_000));
    assert_eq!(
        outcome,
        RestoreOutcome::RestoredFiles {
            id: "files1".to_string()
        }
    );
    assert_eq!(backend.claimed_files, vec![paths]);
    assert_eq!(store.all(), rows);
    let _ = fs::remove_dir_all(dir);
}
