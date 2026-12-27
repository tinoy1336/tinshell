use super::*;
use crate::test_support::scratch;
use std::path::PathBuf;

#[test]
fn storage_paths_match_switchover_layout() {
    let store = ClipboardStore::new("/data/clipboard");
    assert_eq!(
        store.history_path(),
        PathBuf::from("/data/clipboard/history.jsonl")
    );
    assert_eq!(
        store.pinned_path(),
        PathBuf::from("/data/clipboard/pinned.json")
    );
    assert_eq!(
        store.image_path("abc"),
        PathBuf::from("/data/clipboard/img/abc.png")
    );
    assert_eq!(
        store.image_path_for("abc", ImageExt::Gif),
        PathBuf::from("/data/clipboard/img/abc.gif")
    );
    assert_eq!(
        store.thumbnail_path("abc"),
        PathBuf::from("/data/clipboard/thumbs/abc.png")
    );
}

#[test]
fn metadata_line_carries_no_payload() {
    let meta = ClipboardEntryMeta {
        timestamp: "2026-01-01T00:00:00.000Z".into(),
        id: "42".into(),
        mime: "text".into(),
        payload_bytes: 7,
        pinned: true,
    };
    assert_eq!(
        meta.metadata_line(),
        "2026-01-01T00:00:00.000Z 42 text 7 true"
    );
}

#[test]
fn parse_history_loads_legacy_rows_and_skips_malformed() {
    let legacy_text = r#"{"id":"old1","ts":1700000000000,"mime":"text","text":"hello world"}"#;
    let legacy_image =
        r#"{"id":"imgOld","ts":1700000002000,"mime":"image","imagePath":"img/imgOld.png"}"#;
    let text = format!("{legacy_text}\n\nnot-json\n{{\"id\":\"bad\"}}\n{legacy_image}\n");
    let entries = ClipboardStore::parse_history(&text);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, "old1");
    assert_eq!(entries[0].text.as_deref(), Some("hello world"));
    assert_eq!(entries[0].hash, None);
    assert_eq!(entries[1].id, "imgOld");
    assert_eq!(entries[1].mime, EntryMime::Image);
    assert_eq!(entries[1].image_path.as_deref(), Some("img/imgOld.png"));
    assert_eq!(entries[1].image_ext, None);
}

#[test]
fn serialize_history_round_trips_newest_first_without_payload_loss() {
    let entries = vec![
        ClipboardEntry::text("a", 1000, "first"),
        ClipboardEntry::image("b", 900, ImageExt::Gif, Some(content_hash(b"gifbytes"))),
    ];
    let text = ClipboardStore::serialize_history(&entries);
    assert_eq!(text.lines().count(), 2);
    assert!(text.ends_with('\n'));
    let parsed = ClipboardStore::parse_history(&text);
    assert_eq!(parsed, entries);
    let row: serde_json::Value = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(row["id"], "b");
    assert_eq!(row["mime"], "image");
    assert_eq!(row["imagePath"], "img/b.gif");
    assert_eq!(row["imageExt"], "gif");
    assert!(row.get("text").is_none());
}

#[test]
fn duplicate_rule_matches_exact_hash_and_promotes_existing_row() {
    let legacy = ClipboardStore::parse_history(
        r#"{"id":"old1","ts":1700000000000,"mime":"text","text":"hello world"}"#,
    );
    assert_eq!(entry_hash(&legacy[0]), Some(content_hash(b"hello world")));
    let history = vec![
        ClipboardEntry::text("new1", 1700000001000, "second"),
        legacy[0].clone(),
    ];
    assert_eq!(
        find_duplicate(&history, &content_hash(b"hello world")),
        Some(1)
    );
    assert_eq!(find_duplicate(&history, "nope"), None);
    let recopied = ClipboardEntry::text("fresh-id", 1700000009000, "hello world");
    let popped = promoted_order(&history, recopied);
    assert_eq!(popped.len(), history.len());
    assert_eq!(popped[0].id, "old1");
    assert_eq!(popped[0].ts, 1_700_000_000_000);
    assert_eq!(popped[1].id, "new1");
    let again = promoted_order(
        &popped,
        ClipboardEntry::text("fresh-id-2", 1, "hello world"),
    );
    assert_eq!(again[0].id, "old1");
    let padded = promoted_order(&history, ClipboardEntry::text("padded", 1, "hello world "));
    assert_eq!(padded[0].id, "padded");
}

#[test]
fn hashless_image_row_is_not_a_duplicate_candidate() {
    let rows = ClipboardStore::parse_history(
        r#"{"id":"imgOld","ts":1700000002000,"mime":"image","imagePath":"img/imgOld.png"}"#,
    );
    assert_eq!(entry_hash(&rows[0]), None);
    assert_eq!(find_duplicate(&rows, &content_hash(b"image bytes")), None);
}

#[test]
fn without_entry_and_without_pin_are_noops_on_misses() {
    let history = vec![ClipboardEntry::text("a", 1, "one")];
    let remaining = without_entry(&history, "a").unwrap();
    assert!(remaining.is_empty());
    assert!(without_entry(&history, "missing").is_none());
    let ids: BTreeSet<String> = ["a", "b"].into_iter().map(ToString::to_string).collect();
    let next = without_pin(&ids, "a").unwrap();
    assert!(!next.contains("a"));
    assert!(next.contains("b"));
    assert!(without_pin(&ids, "missing").is_none());
    assert!(ids.contains("a"));
}

#[test]
fn append_promotes_duplicates_and_trims_unpinned_images() {
    let dir = scratch("store", "append");
    let store = ClipboardStore::new(&dir);
    let first = ClipboardEntry::text("one", 100, "alpha");
    assert!(store.append(first.clone(), 2).ok);
    let old_image = ClipboardEntry::image("img1", 90, ImageExt::Png, Some("h1".into()));
    assert!(store.save_image("img1", b"pngbytes", ImageExt::Png));
    assert!(store.append(old_image, 2).ok);
    let dup = store.append(ClipboardEntry::text("fresh", 110, "alpha"), 2);
    assert!(dup.ok);
    assert!(dup.deduped);
    assert_eq!(dup.id, "one");
    let rows = store.all();
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["one", "img1"]
    );
    // New third row trims the oldest unpinned image and removes its blob.
    assert!(
        store
            .append(ClipboardEntry::text("three", 120, "gamma"), 2)
            .ok
    );
    let ids: Vec<String> = store.all().into_iter().map(|row| row.id).collect();
    assert_eq!(ids, vec!["three", "one"]);
    assert!(!store.image_path("img1").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn append_keeps_pins_and_drops_duplicate_image_blob() {
    let dir = scratch("store", "pins");
    let store = ClipboardStore::new(&dir);
    assert!(
        store
            .append(ClipboardEntry::text("pin", 100, "pinned"), 2)
            .ok
    );
    store.toggle_pin("pin");
    assert!(store.append(ClipboardEntry::text("a", 90, "a"), 2).ok);
    assert!(store.append(ClipboardEntry::text("b", 80, "b"), 2).ok);
    let rows = store.all();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].id, "pin");
    assert_eq!(rows[1].id, "b");

    assert!(store.save_image("imgA", b"samebytes", ImageExt::Png));
    assert!(
        store
            .append(
                ClipboardEntry::image("imgA", 70, ImageExt::Png, Some("hash-img".into())),
                10
            )
            .ok
    );
    assert!(store.save_image("imgB", b"samebytes", ImageExt::Png));
    let dup = store.append(
        ClipboardEntry::image("imgB", 60, ImageExt::Png, Some("hash-img".into())),
        10,
    );
    assert!(dup.deduped);
    assert_eq!(dup.id, "imgA");
    assert!(!store.image_path("imgB").exists());
    assert!(store.image_path("imgA").exists());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn remove_clear_pin_and_gc_follow_store_rules() {
    let dir = scratch("store", "lifecycle");
    let store = ClipboardStore::new(&dir);
    assert!(store.append(ClipboardEntry::text("a", 1, "one"), 10).ok);
    assert!(store.append(ClipboardEntry::text("b", 2, "two"), 10).ok);
    assert!(store.save_image("a", b"blob", ImageExt::Png));
    assert!(store.toggle_pin("a"));
    assert!(store.remove("a"));
    assert!(!store.pinned().contains("a"));
    assert!(!store.image_path("a").exists());
    assert!(!store.remove("missing"));
    assert!(store.pinned().is_empty());

    fs::create_dir_all(dir.join("img")).unwrap();
    fs::write(dir.join("img/orphan.png"), b"x").unwrap();
    fs::write(dir.join("img/b.gif"), b"x").unwrap();
    fs::write(dir.join("img/note.txt"), b"x").unwrap();
    assert_eq!(store.gc_images(), 1);
    assert!(dir.join("img/note.txt").exists());
    assert!(dir.join("img/b.gif").exists());

    store.clear();
    assert!(store.all().is_empty());
    assert_eq!(fs::read_to_string(store.history_path()).unwrap(), "\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn ids_are_base36_timestamp_with_suffix() {
    assert_eq!(base36(0), "0");
    assert_eq!(base36(35), "z");
    assert_eq!(new_id_with(1_700_000_000_000, 255), "loyw3v28-73");
    let generated = new_id(1_700_000_000_000);
    assert!(generated.starts_with("loyw3v28-"));
    assert!(generated.len() <= 13 + 1 + 4);
}

fn write_generated_history(dir: &Path, entries: &[ClipboardEntry]) -> PathBuf {
    let store = ClipboardStore::new(dir);
    fs::create_dir_all(dir).unwrap();
    let path = store.history_path();
    fs::write(&path, ClipboardStore::serialize_history(entries)).unwrap();
    path
}

fn file_inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().ino()
}

#[test]
fn large_history_row_metadata_restore_and_noop_append_avoid_full_load() {
    let dir = scratch("store", "large-meta");
    let giant = format!(
        "{}tail-\"quoted\"-\\slash\nline",
        "A".repeat(10 * 1024 * 1024)
    );
    let old = ClipboardEntry::text("old", 100, "older");
    let newest = ClipboardEntry::text("new", 300, "newest small");
    let giant_entry = ClipboardEntry::text("giant", 200, &giant);
    let path = write_generated_history(&dir, &[old, newest, giant_entry]);
    let store = ClipboardStore::new(&dir);
    fs::write(store.pinned_path(), "[\"old\"]").unwrap();
    let before = fs::read(&path).unwrap();
    let before_inode = file_inode(&path);

    let restored = store.newest_restore_entry().unwrap();
    assert_eq!(restored.id, "new");
    assert_eq!(
        store.read_restore_text(&restored),
        RestoreTextRead::Text("newest small".to_string())
    );
    assert_eq!(store.history_load_count(), 0);
    assert_eq!(store.meta_read_count(), 1);
    assert!(!store.history_loaded());

    let duplicate = store.append(ClipboardEntry::text("incoming", 400, "newest small"), 100);
    assert!(duplicate.ok);
    assert!(duplicate.deduped);
    assert_eq!(duplicate.id, "new");
    assert_eq!(store.history_load_count(), 0);
    assert_eq!(store.meta_read_count(), 1);
    assert_eq!(file_inode(&path), before_inode);
    assert_eq!(fs::read(&path).unwrap(), before);

    let rows = scan_history_meta(&path);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        meta_duplicate(&rows, &content_hash(giant.as_bytes())).unwrap(),
        Some(2)
    );

    let added = store.append(ClipboardEntry::text("added", 500, "added text"), 100);
    assert!(added.ok);
    assert!(!added.deduped);
    assert_eq!(store.history_load_count(), 0);
    assert!(!store.history_loaded());
    assert_ne!(file_inode(&path), before_inode);
    let rows = store.all();
    assert_eq!(store.history_load_count(), 1);
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["old", "added", "new", "giant"]
    );
    assert_eq!(rows[3].text.as_deref(), Some(giant.as_str()));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        ClipboardStore::serialize_history(&rows)
    );
    let temps = fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|item| {
            item.file_name()
                .to_string_lossy()
                .starts_with(".history.jsonl.tmp-")
        })
        .count();
    assert_eq!(temps, 0);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn restore_text_refuses_generated_oversize_row_without_loading_history() {
    let dir = scratch("store", "restore-oversize");
    let giant = "B".repeat(10 * 1024 * 1024 + 17);
    let entries = [
        ClipboardEntry::text("small", 100, "small text"),
        ClipboardEntry::text("huge", 200, &giant),
    ];
    let path = write_generated_history(&dir, &entries);
    let store = ClipboardStore::new(&dir);
    let before_inode = file_inode(&path);
    let newest = store.newest_restore_entry().unwrap();
    assert_eq!(newest.id, "huge");
    assert_eq!(store.read_restore_text(&newest), RestoreTextRead::Oversize);
    assert_eq!(store.history_load_count(), 0);
    assert_eq!(store.meta_read_count(), 1);
    assert!(!store.history_loaded());
    assert_eq!(file_inode(&path), before_inode);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn preview_text_bounds_chars_lines_and_bytes() {
    let giant = "x".repeat(10 * 1024 * 1024);
    let (preview, truncated) = preview_text(&giant);
    assert!(truncated);
    assert!(preview.chars().count() <= TEXT_PREVIEW_MAX_CHARS);
    assert!(preview.len() <= TEXT_PREVIEW_MAX_BYTES);
    assert!(preview.ends_with('…'));

    let (multi, truncated) = preview_text("a\nb\nc\nd\ne\nf");
    assert!(truncated);
    assert!(multi.lines().count() <= TEXT_PREVIEW_MAX_LINES);
    assert!(multi.ends_with('…'));

    assert_eq!(preview_text("short"), ("short".to_string(), false));
}

#[test]
fn giant_history_preview_rows_and_remove_stream_without_full_load() {
    let dir = scratch("store", "giant-preview-stream");
    let giant = format!(
        "first line\nsecond line\nthird line\nfourth line\nfifth line\n{}",
        "C".repeat(12 * 1024 * 1024)
    );
    let entries = [
        ClipboardEntry::text("giant", 200, &giant),
        ClipboardEntry::text("small", 100, "small visible"),
    ];
    let path = write_generated_history(&dir, &entries);
    let store = ClipboardStore::new(&dir);
    fs::write(store.pinned_path(), "[\"giant\"]").unwrap();

    let rows = store.preview_rows();
    assert_eq!(store.history_load_count(), 0);
    assert_eq!(store.meta_read_count(), 1);
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["giant", "small"]
    );
    let giant_row = &rows[0];
    assert!(giant_row.text_truncated);
    let preview = giant_row.text.as_deref().unwrap();
    assert!(preview.starts_with("first line"));
    assert!(preview.chars().count() <= TEXT_PREVIEW_MAX_CHARS);
    assert!(preview.lines().count() <= TEXT_PREVIEW_MAX_LINES);
    assert_eq!(store.payload_size(giant_row), giant.len() as u64);
    assert_eq!(giant_row.text_byte_len(), giant.len() as u64);
    assert_eq!(rows[1].text.as_deref(), Some("small visible"));
    assert!(!rows[1].text_truncated);

    assert_eq!(
        store.bounded_entry_text("giant", RESTORE_TEXT_MAX_BYTES),
        None
    );
    assert_eq!(
        store.bounded_entry_text("small", 1024),
        Some("small visible".to_string())
    );
    assert_eq!(store.entry_count(), 2);
    assert_eq!(store.history_load_count(), 0);

    let before_inode = file_inode(&path);
    assert!(store.remove("giant"));
    assert_eq!(store.history_load_count(), 0);
    assert_eq!(store.meta_read_count(), 1);
    assert_ne!(file_inode(&path), before_inode);
    assert!(!store.pinned().contains("giant"));
    let rows = store.preview_rows();
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["small"]
    );
    let on_disk = ClipboardStore::parse_history(&fs::read_to_string(&path).unwrap());
    assert_eq!(
        on_disk
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        vec!["small"]
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn streaming_append_preserves_pins_dedup_and_blob_cleanup() {
    let dir = scratch("store", "stream-append");
    let giant = format!("{}tail", "D".repeat(128 * 1024));
    let entries = [
        ClipboardEntry::text("old", 300, "old pinned"),
        ClipboardEntry::text("giant", 200, &giant),
        ClipboardEntry::image("img1", 100, ImageExt::Png, Some(content_hash(b"pngbytes"))),
    ];
    let path = write_generated_history(&dir, &entries);
    let store = ClipboardStore::new(&dir);
    assert!(store.save_image("img1", b"pngbytes", ImageExt::Png));
    fs::write(store.pinned_path(), "[\"old\"]").unwrap();

    let duplicate = store.append(ClipboardEntry::text("incoming", 400, &giant), 2);
    assert!(duplicate.ok);
    assert!(duplicate.deduped);
    assert_eq!(duplicate.id, "giant");
    assert_eq!(store.history_load_count(), 0);
    let rows = store.preview_rows();
    assert_eq!(
        rows.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        vec!["old", "giant"]
    );
    assert!(!store.image_path("img1").exists());
    assert!(store.pinned().contains("old"));

    let loaded = store.all();
    assert_eq!(loaded[1].text.as_deref(), Some(giant.as_str()));
    let on_disk = ClipboardStore::parse_history(&fs::read_to_string(&path).unwrap());
    assert_eq!(on_disk[1].text.as_deref(), Some(giant.as_str()));
    let _ = fs::remove_dir_all(dir);
}
