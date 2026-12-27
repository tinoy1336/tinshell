use super::*;

fn owner() -> HistoryOwner {
    HistoryOwner {
        instance: "probe".into(),
        pid: 4242,
    }
}

#[test]
fn path_key_is_twelve_hex_digits() {
    let _ = owner();
    let key = path_key("/tmp/tester/notes/ideas.md");
    assert_eq!(key.len(), 12);
    assert!(key.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_eq!(key, path_key("/tmp/tester/notes/ideas.md"));
    assert_ne!(key, path_key("/tmp/tester/notes/other.md"));
}

#[test]
fn history_file_name_uses_the_path_key() {
    let name = history_file_name("/tmp/note.md");
    assert!(name.starts_with("history-"));
    assert!(name.ends_with(".json"));
    assert_eq!(name.len(), "history-".len() + 12 + ".json".len());
}

#[test]
fn history_model_round_trips_json_field_names() {
    let history = NoteHistory {
        v: HISTORY_VERSION,
        path: "/tmp/note.md".into(),
        base: "base".into(),
        steps: vec![HistoryStep {
            o: 1,
            d: "x".into(),
            i: "y".into(),
            cb: 1,
            ca: 2,
            t: 5,
        }],
        at: 1,
        folded: 0,
        cursor: 2,
        owner: HistoryOwner {
            instance: "shell".into(),
            pid: 7,
        },
        updated: 9,
    };
    let value = serde_json::to_value(&history).unwrap();
    assert_eq!(value["v"], 1);
    assert_eq!(value["steps"][0]["o"], 1);
    assert_eq!(value["steps"][0]["d"], "x");
    assert_eq!(value["steps"][0]["i"], "y");
    assert_eq!(value["owner"]["instance"], "shell");
    let decoded: NoteHistory = serde_json::from_value(value).unwrap();
    assert_eq!(decoded, history);
}

fn rng(seed: u32) -> impl FnMut() -> f64 {
    let mut state = seed;
    move || {
        state = state.wrapping_add(0x6d2b_79f5);
        let mut t = state;
        t = t.wrapping_mul(t ^ (t >> 15) | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        (((t ^ (t >> 14)) as f64) / 4_294_967_296.0).fract()
    }
}

const ALPHABET: &[char] = &['a', 'b', 'c', 'd', 'e', 'f', 'g', ' ', '\n'];

fn random_edit(text: &str, random: &mut impl FnMut() -> f64) -> (String, usize, usize) {
    let units: Vec<char> = text.chars().collect();
    let pick = units
        .len()
        .min((random() * (units.len() + 1) as f64) as usize);
    if units.len() > 8 && random() < 0.45 {
        let at = pick.min(units.len() - 1);
        let len = 1 + ((random() * units.len().saturating_sub(at).min(6) as f64) as usize);
        let mut next: String = units[..at].iter().collect();
        next.extend(units[at + len..].iter());
        return (next, (at + len).min(units.len()), at);
    }
    let len = 1 + (random() * 5.0) as usize;
    let mut chunk = String::new();
    for _ in 0..len {
        chunk.push(ALPHABET[(random() * ALPHABET.len() as f64) as usize % ALPHABET.len()]);
    }
    let mut next: String = units[..pick].iter().collect();
    next.push_str(&chunk);
    next.extend(units[pick..].iter());
    (next, pick, pick + len)
}

fn user(instance: &str) -> HistoryOwner {
    HistoryOwner {
        instance: instance.to_string(),
        pid: 4242,
    }
}

#[test]
fn fuzz_uncoalesced_undo_redo_identity_holds() {
    let mut random = rng(7);
    let mut reference = String::new();
    let mut states = vec![reference.clone()];
    let mut history = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
    let mut clock = 0u64;
    for _ in 0..120 {
        let (next, before, after) = random_edit(&reference, &mut random);
        clock += 100_000;
        history = record(
            &history,
            &reference,
            &next,
            before,
            after,
            clock,
            HistoryOrigin::User,
        );
        reference = next;
        states.push(reference.clone());
        assert_eq!(reconstruct(&history), reference);
    }
    assert_eq!(history.at, states.len() - 1);
    let mut text = reference.clone();
    let mut walk = history.clone();
    for depth in (1..states.len()).rev() {
        let replay = undo(&walk, &text).expect("undo must walk back");
        walk = replay.history;
        text = replay.text;
        assert_eq!(text, states[depth - 1]);
    }
    assert!(undo(&walk, &text).is_none());
    for expected in states.iter().skip(1) {
        let replay = redo(&walk, &text).expect("redo must walk forward");
        walk = replay.history;
        text = replay.text;
        assert_eq!(&text, expected);
    }
    assert!(redo(&walk, &text).is_none());
}

#[test]
fn fuzz_coalesced_chain_stays_reconstructible_and_undo_is_identity() {
    let mut random = rng(11);
    let mut reference = String::new();
    let mut history = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
    let mut clock = 0u64;
    for _ in 0..300 {
        let (next, before, after) = random_edit(&reference, &mut random);
        clock += (random() * 400.0) as u64;
        history = record(
            &history,
            &reference,
            &next,
            before,
            after,
            clock,
            HistoryOrigin::User,
        );
        reference = next;
        assert_eq!(reconstruct(&history), reference);
        if let Some(replay) = undo(&history, &reference)
            && let Some(redone) = redo(&replay.history, &replay.text)
        {
            assert_eq!(redone.text, reference);
        }
    }
}

#[test]
fn diff_splice_and_replay_guards_match_old_rules() {
    let insert = diff_step("hello world", "hello brave world").unwrap();
    assert_eq!(insert.o, 6);
    assert_eq!(insert.d, "");
    assert_eq!(insert.i, "brave ");
    let delete = diff_step("abcXYZdef", "abcdef").unwrap();
    assert_eq!(delete.o, 3);
    assert_eq!(delete.d, "XYZ");
    assert_eq!(delete.i, "");
    assert!(diff_step("same", "same").is_none());
    let step = HistoryStep {
        o: 2,
        d: "XY".into(),
        i: "Z".into(),
        cb: 2,
        ca: 3,
        t: 0,
    };
    assert_eq!(apply_forward("abXYc", &step), "abZc");
    assert_eq!(apply_backward("abZc", &step), "abXYc");
    let mut history = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
    history = record(&history, "abc", "abcd", 3, 4, 1000, HistoryOrigin::User);
    let replayed = record(&history, "abcd", "abc", 4, 3, 1001, HistoryOrigin::Replay);
    assert_eq!(replayed, history, "a replay records no step");
    assert!(agrees(&history, "abcd"));
    let undone = undo(&history, "abcd").unwrap();
    assert_eq!(undone.text, "abc");
    assert_eq!(redo(&undone.history, &undone.text).unwrap().text, "abcd");
    let stale = undo(&history, "stale").and_then(|r| redo(&r.history, &r.text));
    assert!(stale.is_none());
}

#[test]
fn folding_enforces_step_and_payload_caps_without_changing_text() {
    let mut reference = String::new();
    let mut history = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
    let mut clock = 0u64;
    for index in 0..900 {
        let chunk: String =
            std::iter::repeat_n(char::from(b'a' + (index % 26) as u8), 400).collect();
        let next = format!("{reference}{chunk}");
        clock += 100_000;
        history = record(
            &history,
            &reference,
            &next,
            reference.chars().count(),
            next.chars().count(),
            clock,
            HistoryOrigin::User,
        );
        reference = next;
    }
    let bytes: usize = history
        .steps
        .iter()
        .map(|step| utf16_len(&step.d) + utf16_len(&step.i))
        .sum();
    assert!(history.steps.len() <= MAX_STEPS);
    assert!(bytes <= MAX_LOG_BYTES);
    assert!(history.folded > 0);
    assert_eq!(reconstruct(&history), reference);
    assert!(history.at <= history.steps.len());
    let mut text = reference.clone();
    let mut walk = history.clone();
    let mut guard = 0;
    while let Some(replay) = undo(&walk, &text) {
        walk = replay.history;
        text = replay.text;
        guard += 1;
        assert!(guard <= MAX_STEPS + 10);
    }
    assert_eq!(walk.at, 0);
    assert_eq!(reanchor(&walk, &text).base, text);
    let before = history.folded;
    let folded = fold(&history, 5);
    if history.at >= 5 {
        assert_eq!(folded.folded, before + 5);
    } else {
        assert_eq!(folded.folded, before);
    }
    assert_eq!(reconstruct(&folded), reference);
    assert_eq!(fold(&history, 0), history);
}

#[test]
fn coalescing_boundaries_match_typing_backspace_and_newline_rules() {
    fn typing(delay_ms: u64, texts: &[&str]) -> NoteHistory {
        let mut history = empty_history(
            "/tmp/note.md",
            texts[0],
            texts[0].chars().count(),
            user("probe"),
            0,
        );
        let mut reference = texts[0].to_string();
        for (index, next) in texts.iter().enumerate().skip(1) {
            history = record(
                &history,
                &reference,
                next,
                reference.chars().count(),
                next.chars().count(),
                index as u64 * delay_ms,
                HistoryOrigin::User,
            );
            reference = next.to_string();
        }
        history
    }
    assert_eq!(typing(799, &["", "a", "ab"]).steps.len(), 1);
    assert_eq!(typing(800, &["", "a", "ab"]).steps.len(), 1);
    assert_eq!(typing(801, &["", "a", "ab"]).steps.len(), 2);
    assert_eq!(typing(100, &["", "a", "a\n"]).steps.len(), 2);

    let mut caret = empty_history("/tmp/note.md", "x", 1, user("probe"), 0);
    caret = record(&caret, "x", "xz", 1, 2, 1000, HistoryOrigin::User);
    caret = record(&caret, "xz", "xzq", 1, 2, 1100, HistoryOrigin::User);
    assert_eq!(caret.steps.len(), 2);

    let long = "z".repeat(MAX_STEP_CHARS);
    let mut ceiling = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
    ceiling = record(
        &ceiling,
        "",
        &long,
        0,
        MAX_STEP_CHARS,
        1000,
        HistoryOrigin::User,
    );
    ceiling = record(
        &ceiling,
        &long,
        &format!("{long}z"),
        MAX_STEP_CHARS,
        MAX_STEP_CHARS + 1,
        1100,
        HistoryOrigin::User,
    );
    assert_eq!(ceiling.steps.len(), 2);

    let mut backspaces = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
    backspaces = record(&backspaces, "abc", "ab", 3, 2, 1000, HistoryOrigin::User);
    backspaces = record(&backspaces, "ab", "a", 2, 1, 1100, HistoryOrigin::User);
    assert_eq!(backspaces.steps.len(), 1);
    assert_eq!(undo(&backspaces, "a").unwrap().text, "abc");

    let mut mixed = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
    mixed = record(&mixed, "abc", "abcX", 3, 4, 1000, HistoryOrigin::User);
    mixed = record(&mixed, "abcX", "abc", 3, 4, 1050, HistoryOrigin::User);
    assert_eq!(mixed.steps.len(), 2);

    let big = "y".repeat(MAX_TEXT_CHARS + 10);
    let mut oversized = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
    oversized = record(
        &oversized,
        "",
        &big,
        0,
        big.len(),
        1000,
        HistoryOrigin::User,
    );
    assert!(oversized.steps.is_empty());
    assert_eq!(oversized.base, big);
    assert!(agrees(&oversized, &big));
}

#[test]
fn hydrate_and_parse_reject_bad_files_and_foreign_paths() {
    let mut history = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
    history = record(&history, "abc", "abcd", 3, 4, 1000, HistoryOrigin::User);
    let good = hydrate(
        Some(history.clone()),
        "/tmp/note.md",
        "abcd",
        4,
        user("me"),
        2000,
    );
    assert_eq!(good.status, HistoryStatus::Loaded);
    let changed = hydrate(
        Some(history.clone()),
        "/tmp/note.md",
        "edited elsewhere",
        4,
        user("me"),
        2000,
    );
    assert_eq!(changed.status, HistoryStatus::Reanchored);
    assert_eq!(changed.history.base, "edited elsewhere");
    assert_eq!(changed.history.folded, 1);
    assert!(undo(&changed.history, "edited elsewhere").is_none());
    let foreign = hydrate(
        Some(history.clone()),
        "/tmp/other.md",
        "abcd",
        4,
        user("me"),
        2000,
    );
    assert_eq!(foreign.status, HistoryStatus::None);
    assert!(foreign.history.steps.is_empty());
    assert_eq!(foreign.history.base, "abcd");

    let serialized = serialize(&history);
    assert_eq!(parse_history(&serialized), Some(history.clone()));
    let bad = [
        "",
        "{",
        "[]",
        "null",
        "nonsense",
        r#"{"v":2,"path":"/tmp/note.md","base":"abc","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
        r#"{"v":"1","path":"/tmp/note.md","base":"abc","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
        r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[],"at":5,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
        r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[],"at":-1,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
        r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[{"o":"x","d":"","i":"","cb":0,"ca":0,"t":0}],"at":1,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
        r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":null}"#,
        r#"{"v":1,"path":7,"base":"a","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
    ];
    for raw in bad {
        assert_eq!(parse_history(raw), None, "malformed input: {raw}");
    }
    assert_eq!(
        hydrate(
            parse_history("{"),
            "/tmp/note.md",
            "on disk",
            0,
            user("me"),
            1
        )
        .status,
        HistoryStatus::None
    );
}

#[test]
fn owner_guard_read_only_rules_match_old_matrix() {
    let mine = HistoryOwner {
        instance: "shell".into(),
        pid: 100,
    };
    let alive = |pid: i32| pid == 200 || pid == 100;
    assert!(owner_read_only(
        Some(&HistoryOwner {
            instance: "notes".into(),
            pid: 200
        }),
        &mine,
        alive
    ));
    assert!(!owner_read_only(Some(&mine), &mine, alive));
    assert!(!owner_read_only(
        Some(&HistoryOwner {
            instance: "notes".into(),
            pid: 200
        }),
        &mine,
        |_| false
    ));
    assert!(!owner_read_only(
        Some(&HistoryOwner {
            instance: "notes".into(),
            pid: -1
        }),
        &mine,
        alive
    ));
    assert!(!owner_read_only(None, &mine, alive));
    assert!(owner_read_only(
        Some(&HistoryOwner {
            instance: "other".into(),
            pid: 100
        }),
        &mine,
        alive
    ));
}

#[test]
fn path_keys_and_hash_use_utf16_units() {
    assert_eq!(hash_text("abc"), "1a47e90b");
    let emoji_key = path_key("/tmp/\u{1f600}.md");
    assert_eq!(emoji_key.len(), 12);
    assert!(emoji_key.chars().all(|ch| ch.is_ascii_hexdigit()));
    assert_ne!(emoji_key, path_key("/tmp/a.md"));
}
