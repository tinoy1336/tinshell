use super::test_support::Fixture;
use super::*;

#[test]
fn emoji_colon_enters_mode_and_suppresses_other_sources() {
    let fixture = Fixture::new("combiner-emoji");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let batch = combiner.query_did_change(":cat:", &ctx);
    assert!(batch.emoji_mode);
    assert!(combiner.is_emoji_mode());
    assert!(
        batch
            .results
            .iter()
            .all(|row| row.category == RowCategory::Emoji)
    );
    assert!(combiner.pending_work().is_none());
}

#[test]
fn unit_rows_and_shapes_gate_calc_and_order() {
    let fixture = Fixture::new("combiner-units");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let batch = combiner.query_did_change("1 cup to ml", &ctx);
    assert_eq!(batch.results.len(), 1);
    assert_eq!(batch.results[0].title, "1 cup = 250 mL");
    assert!(combiner.pending_work().is_none());
    let shapes = combiner.query_did_change("#ff0000", &ctx);
    assert_eq!(shapes.results[0].title, "#FF0000 — rgb(255, 0, 0)");
    assert_eq!(shapes.results[0].action, crate::types::RowAction::Preview);
    assert!(combiner.pending_work().is_none());
    let math = combiner.query_did_change("15% of 200", &ctx);
    assert!(math.results.is_empty());
    assert!(combiner.pending_work().is_some());
    assert_eq!(combiner.pending_work().unwrap().debounce_ms, 175);
}

#[test]
fn path_and_url_queries_run_only_their_source() {
    let fixture = Fixture::new("combiner-path");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let path_batch = combiner.query_did_change("~/", &ctx);
    assert!(
        path_batch
            .results
            .iter()
            .any(|row| row.category == RowCategory::Path)
    );
    assert!(
        path_batch
            .results
            .iter()
            .all(|row| row.category == RowCategory::Path)
    );
    let url_batch = combiner.query_did_change("https://example.com", &ctx);
    assert_eq!(url_batch.results.len(), 1);
    assert_eq!(url_batch.results[0].category, RowCategory::Url);
    assert!(combiner.pending_work().is_none());
}

#[test]
fn query_change_cancels_pending_kickoff_before_early_return() {
    let fixture = Fixture::new("combiner-cancel");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    combiner.query_did_change("2+2", &ctx);
    assert!(combiner.pending_work().is_some());
    let old_seq = combiner.pending_work().unwrap().sequence;
    let batch = combiner.query_did_change("/", &ctx);
    assert!(combiner.pending_work().is_none());
    assert!(!combiner.accepts_sequence(old_seq));
    assert!(
        batch
            .results
            .iter()
            .all(|row| row.category == RowCategory::Path)
    );
    combiner.query_did_change("2+2", &ctx);
    combiner.cancel();
    assert!(combiner.pending_work().is_none());
}

#[test]
fn bang_query_suppresses_time_units_shapes_and_emoji() {
    let fixture = Fixture::new("combiner-bang");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let batch = combiner.query_did_change("!b64 hello", &ctx);
    assert_eq!(batch.results.len(), 1);
    assert_eq!(batch.results[0].title, "aGVsbG8=");
    assert_eq!(batch.results[0].category, RowCategory::Bang);
    let hints = combiner.query_did_change("!", &ctx);
    assert_eq!(hints.results.len(), 39);
    let narrowed = combiner.query_did_change("!co", &ctx);
    assert_eq!(narrowed.results.len(), 1);
    assert_eq!(narrowed.results[0].title, "!code <path>");
    assert_eq!(
        narrowed.results[0].action,
        crate::types::RowAction::ApplyBang("!code ".into())
    );
}

#[test]
fn path_source_opens_existing_paths_and_offers_create_rows() {
    let fixture = Fixture::new("combiner-path-rows");
    let home = fixture.dir.join("home");
    std::fs::write(home.join("notes.txt"), "hello").unwrap();
    std::fs::create_dir_all(home.join("folder")).unwrap();
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let file = combiner.query_did_change("~/notes.txt", &ctx);
    assert!(
        file.results
            .iter()
            .any(|row| row.title.starts_with("Open — "))
    );
    assert!(
        file.results[0]
            .description
            .as_deref()
            .unwrap()
            .contains("text/plain")
    );
    let dir = combiner.query_did_change("~/folder", &ctx);
    assert_eq!(dir.results.len(), 1);
    assert_eq!(
        dir.results[0].title,
        format!("Open — {}", home.join("folder").display())
    );
    assert!(
        dir.results[0]
            .description
            .as_deref()
            .unwrap()
            .contains("directories")
    );
    let create = combiner.query_did_change("~/newdir/", &ctx);
    assert_eq!(create.results.len(), 2);
    assert!(create.results[0].title.starts_with("Create directory — "));
    assert!(create.results[1].title.starts_with("Create file — "));
    let create_file = combiner.query_did_change("~/new.txt", &ctx);
    assert!(create_file.results[0].title.starts_with("Create file — "));
    assert!(
        create_file.results[1]
            .title
            .starts_with("Create directory — ")
    );
    let glob_missing = combiner.query_did_change("~/new*.txt", &ctx);
    assert!(glob_missing.results.is_empty());
}

#[test]
fn url_source_rewrites_shortcuts_and_opens_plain_urls() {
    let fixture = Fixture::new("combiner-url-rows");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let wiki = combiner.query_did_change("wiki:hyprland", &ctx);
    assert_eq!(wiki.results.len(), 1);
    assert_eq!(
        wiki.results[0].action,
        crate::types::RowAction::Open(
            "https://en.wikipedia.org/w/index.php?search=hyprland".into()
        )
    );
    assert!(
        wiki.results[0]
            .description
            .as_deref()
            .unwrap()
            .contains("https")
    );
    let plain = combiner.query_did_change("https://example.com/a b", &ctx);
    assert_eq!(
        plain.results[0].action,
        crate::types::RowAction::Open("https://example.com/a b".into())
    );
    let label = combiner.query_did_change("note: buy milk", &ctx);
    assert!(
        label
            .results
            .iter()
            .all(|row| row.category != RowCategory::Url)
    );
}

#[test]
fn time_source_answers_through_the_combiner() {
    let fixture = Fixture::new("combiner-time-rows");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let batch = combiner.query_did_change("9pm utc to est", &ctx);
    let row = batch
        .results
        .iter()
        .find(|row| row.category == RowCategory::Time)
        .unwrap();
    assert!(row.title.contains("→"));
    assert!(row.title.contains("EST"));
    assert!(combiner.pending_work().is_none());
}

#[test]
fn emoji_recents_rank_and_show_in_emoji_mode() {
    let mut fixture = Fixture::new("combiner-emoji-recents");
    fixture.emoji.record_glyph("😀", 50, 1000);
    fixture.emoji.record_glyph("🚀", 50, 2000);
    fixture.emoji.record_glyph("🚀", 50, 3000);
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let batch = combiner.set_emoji_mode(true, &ctx).unwrap();
    assert!(batch.emoji_mode);
    let row = &batch.results[0];
    assert_eq!(row.category, RowCategory::Emoji);
    assert_eq!(row.title, "Emoji - 2 recents");
    assert_eq!(row.emoji_entries[0].glyph, "🚀");
    assert_eq!(row.emoji_entries[1].glyph, "😀");
    let matches = combiner.query_did_change(":cat:", &ctx);
    assert_eq!(matches.results[0].category, RowCategory::Emoji);
    assert!(matches.results[0].title.starts_with("Emoji: cat - "));
}

#[test]
fn history_source_matches_past_queries() {
    let fixture = Fixture::new("combiner-history");
    let history = vec!["firefox".to_string(), "1 cup to ml".to_string()];
    let ctx = fixture.context(&history);
    let mut combiner = Combiner::new();
    let batch = combiner.query_did_change("fire", &ctx);
    let row = batch
        .results
        .iter()
        .find(|row| row.category == RowCategory::History)
        .unwrap();
    assert_eq!(row.title, "firefox");
    assert_eq!(
        row.action,
        crate::types::RowAction::CommitQuery("firefox".into())
    );
}

#[test]
fn history_app_row_does_not_duplicate_the_app_result() {
    let mut fixture = Fixture::new("combiner-history-app");
    std::fs::write(
        fixture.dir.join("apps/annotate.desktop"),
        "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
    )
    .unwrap();
    fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));
    let history = vec!["annotate".to_string(), "annotate".to_string()];
    let ctx = fixture.context(&history);
    let mut combiner = Combiner::new();
    let batch = combiner.query_did_change("annotate", &ctx);
    let identical = batch
        .results
        .iter()
        .filter(|row| row.id == "app:annotate.desktop")
        .count();
    assert_eq!(identical, 1);
    assert!(
        batch
            .results
            .iter()
            .all(|row| row.category != RowCategory::History)
    );
    let partial = combiner.query_did_change("ann", &ctx);
    let partial_rows = partial
        .results
        .iter()
        .filter(|row| row.title == "Annotate")
        .count();
    assert_eq!(partial_rows, 1);
}

#[test]
fn bang_catalogue_dispatch_covers_text_data_and_path_rows() {
    let fixture = Fixture::new("combiner-bangs");
    let home = fixture.dir.join("home");
    std::fs::write(home.join("shot.png"), "png").unwrap();
    std::fs::write(home.join("notes.txt"), "text").unwrap();
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    let wiki = combiner.query_did_change("!wiki hyprland", &ctx);
    assert_eq!(wiki.results[0].title, "Wikipedia: hyprland");
    let rgb = combiner.query_did_change("!rgb #ff0000", &ctx);
    assert_eq!(rgb.results[0].title, "#FF0000 — rgb(255, 0, 0)");
    let sha = combiner.query_did_change("!sha abc", &ctx);
    assert_eq!(
        sha.results[0].title,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let bad = combiner.query_did_change("!b64d @@@", &ctx);
    assert_eq!(bad.results[0].title, "Not base64");
    assert_eq!(bad.results[0].action, crate::types::RowAction::Refuse);
    let json = combiner.query_did_change("!json [1,2]", &ctx);
    assert_eq!(json.results[0].title, "Valid JSON — 2 items");
    let cron = combiner.query_did_change("!cron @daily", &ctx);
    assert_eq!(cron.results[0].title, "At 00:00");
    let port = combiner.query_did_change("!port 22", &ctx);
    assert_eq!(port.results[0].title, "Port 22 — ssh/tcp");
    assert_eq!(
        port.results[0].description.as_deref(),
        Some("1 /etc/services entry")
    );
    let wc = combiner.query_did_change("!wc one two", &ctx);
    assert_eq!(wc.results[0].title, "2 words");
    let cc = combiner.query_did_change("!cc héllo", &ctx);
    assert_eq!(cc.results[0].title, "5 chars");
    let code = combiner.query_did_change("!code ~/x", &ctx);
    assert_eq!(code.results[0].title, "VS Code: ~/x");
    let url = combiner.query_did_change("!p https://example.com/a.mp4", &ctx);
    assert_eq!(url.results[0].title, "Play: https://example.com/a.mp4");
    let missing = combiner.query_did_change("!p ~/missing.mp4", &ctx);
    assert!(missing.results[0].title.starts_with("Nothing to play:"));
    let not_image = combiner.query_did_change("!a ~/notes.txt", &ctx);
    assert!(
        not_image.results[0]
            .title
            .starts_with("Nothing to annotate:")
    );
    let image = combiner.query_did_change("!a ~/shot.png", &ctx);
    assert!(image.results[0].title.starts_with("Annotate: "));
    let py = combiner.query_did_change("!py 2+2", &ctx);
    assert!(py.results.is_empty());
    assert_eq!(
        combiner.pending_work().unwrap().py_query.as_deref(),
        Some("2+2")
    );
    let q = combiner.query_did_change("!q 2+2", &ctx);
    assert!(q.results.is_empty());
    assert_eq!(
        combiner.pending_work().unwrap().q_query.as_deref(),
        Some("2+2")
    );
}

#[test]
fn async_merge_keeps_incremental_and_drops_stale_query() {
    let fixture = Fixture::new("combiner-async");
    let ctx = fixture.context(&[]);
    let mut combiner = Combiner::new();
    combiner.query_did_change("2+2", &ctx);
    assert!(
        combiner
            .apply_async("other", AsyncOutcome::Calculated(None))
            .is_none()
    );
    let row = LauncherRow::new("calc", "4", RowCategory::Calc);
    let batch = combiner
        .apply_async("2+2", AsyncOutcome::Calculated(Some(row.clone())))
        .unwrap();
    assert!(batch.incremental);
    assert!(batch.results.contains(&row));
}
