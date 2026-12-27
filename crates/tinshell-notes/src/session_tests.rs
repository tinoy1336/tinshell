use super::*;
use crate::state::{NoteGeometry, STATE_APP};
use tinshell_paths::{MapEnv, Paths};

struct FakeHypr {
    clients: Vec<HyprClient>,
    eval: Vec<String>,
    dispatches: Vec<String>,
    fail_clients: bool,
    workspaces: Vec<shared::PlacementWorkspace>,
    active_workspace: Option<f64>,
    monitors: Vec<shared::PlacementOutput>,
}

impl FakeHypr {
    fn new(clients: Vec<HyprClient>) -> Self {
        Self {
            clients,
            eval: Vec::new(),
            dispatches: Vec::new(),
            fail_clients: false,
            workspaces: Vec::new(),
            active_workspace: None,
            monitors: Vec::new(),
        }
    }
}

impl HyprlandBridge for FakeHypr {
    fn eval(&mut self, code: &str) -> Result<(), String> {
        self.eval.push(code.to_string());
        Ok(())
    }

    fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
        if self.fail_clients {
            Err("unavailable".to_string())
        } else {
            Ok(self.clients.clone())
        }
    }

    fn dispatch(&mut self, lua: &str) -> Result<(), String> {
        self.dispatches.push(lua.to_string());
        Ok(())
    }

    fn workspaces(&mut self) -> Result<Vec<shared::PlacementWorkspace>, String> {
        Ok(self.workspaces.clone())
    }

    fn active_workspace(&mut self) -> Result<Option<f64>, String> {
        Ok(self.active_workspace)
    }

    fn monitors(&mut self) -> Result<Vec<shared::PlacementOutput>, String> {
        Ok(self.monitors.clone())
    }
}

fn output(name: &str, x: f64, y: f64, w: f64, h: f64, primary: bool) -> shared::PlacementOutput {
    shared::PlacementOutput {
        name: Some(name.to_string()),
        description: Some(name.to_string()),
        x,
        y,
        w,
        h,
        primary,
    }
}

fn workspace(id: f64, name: &str) -> shared::PlacementWorkspace {
    shared::PlacementWorkspace {
        id,
        name: Some(name.to_string()),
    }
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tinshell-notes-session-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn state_at(dir: &Path) -> NotesState {
    let env = MapEnv::new()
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
    let paths: Paths = Paths::resolve(&env).unwrap();
    NotesState::for_paths(&paths)
}

fn client(address: &str, title: &str, floating: bool) -> HyprClient {
    HyprClient {
        address: address.to_string(),
        class: STATE_APP.to_string(),
        title: title.to_string(),
        at: vec![10.0, 20.0],
        size: vec![250.0, 250.0],
        workspace: Some(HyprWorkspace {
            id: Some(2.0),
            name: None,
        }),
        floating,
    }
}

#[test]
fn map_title_uses_basename_without_markdown_suffix() {
    assert_eq!(map_title("/tmp/tester/notes/ideas.md"), "ideas");
    assert_eq!(map_title("/tmp/tester/notes/plain"), "plain");
}

#[test]
fn tracker_keeps_entries_keyed_by_path() {
    let mut tracker = SessionTracker::new();
    let entry = OpenNoteEntry {
        path: "/tmp/note.md".into(),
        ws: 1.0,
        x: 0.0,
        y: 0.0,
        w: 250.0,
        h: 250.0,
        ..OpenNoteEntry::default()
    };
    tracker.track(entry.clone());
    assert_eq!(tracker.get("/tmp/note.md"), Some(&entry));
    assert_eq!(tracker.entries().len(), 1);
    assert_eq!(tracker.untrack("/tmp/note.md"), Some(entry));
    assert!(tracker.is_empty());
}

#[test]
fn map_rule_escapes_title_and_places_workspace_only_when_given() {
    let placement = MapPlacement {
        path: "/tmp/a.b (note).md".into(),
        x: 10.0,
        y: 20.0,
        w: 250.0,
        h: 250.0,
        ws: None,
    };
    let code = map_rule_code(0, &placement);
    assert_eq!(
        code,
        "hl.window_rule({ name = \"notes-restore-0\", match = { class = \"^io\\\\.Astal\\\\.notes$\", title = \"^a\\\\.b \\\\(note\\\\)$\" }, float = true, move = { 10, 20 }, size = { 250, 250 } })"
    );
    let with_ws = map_rule_code(
        7,
        &MapPlacement {
            ws: Some(3.0),
            ..placement
        },
    );
    assert!(with_ws.contains("workspace = \"3 silent\", move = { 10, 20 }"));
    assert!(with_ws.contains("notes-restore-7"));
}

#[test]
fn track_untrack_and_poll_assign_geometry_and_debounce_state_write() {
    let dir = scratch("poll");
    let mut state = state_at(&dir);
    let mut tracker = SessionTracker::new();
    let note = dir.join("ideas.md");
    std::fs::write(&note, "hi").unwrap();
    let path = note.to_string_lossy().into_owned();
    tracker.track_window(&path, "ideas".into(), &mut state, 0);
    assert_eq!(tracker.poll_deadline(), Some(250));
    assert!(tracker.get(&path).is_none());
    let mut hypr = FakeHypr::new(vec![client("0x1", "ideas", true)]);
    let revealed = tracker.poll_once(&mut state, &mut hypr, 250, "notes");
    assert_eq!(revealed, vec![path.clone()]);
    assert_eq!(tracker.address_for(&path), Some("0x1"));
    assert_eq!(tracker.write_deadline(), Some(450));
    assert!(state.notes().is_empty(), "state write is debounced");
    let tick = tracker.tick(450, &mut state, &mut hypr, "notes", 2000);
    assert!(tick.revealed.is_empty());
    let notes = state.notes();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].path, path);
    assert_eq!(notes[0].ws, 2.0);
    assert_eq!(hypr.dispatches, geometry_dispatches(&notes[0], "0x1"));
    assert_eq!(hypr.dispatches.len(), 3);
    assert!(tracker.is_applied(&path));
    let removed = tracker
        .untrack_window(&path, &mut state, &mut hypr, 500)
        .unwrap();
    assert_eq!(removed.path, path);
    assert!(state.notes().is_empty());
    assert!(tracker.poll_deadline().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn just_restored_note_is_not_sampled_before_geometry_applies() {
    let dir = scratch("restore-guard");
    let mut state = state_at(&dir);
    let note = dir.join("saved.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    state.set_notes(&[OpenNoteEntry {
        path: path.clone(),
        ws: 4.0,
        x: 100.0,
        y: 110.0,
        w: 300.0,
        h: 280.0,
        ..OpenNoteEntry::default()
    }]);
    let mut tracker = SessionTracker::new();
    tracker.track_window(&path, "saved".into(), &mut state, 0);
    assert_eq!(tracker.poll_deadline(), Some(250));
    let mut hypr = FakeHypr::new(vec![client("0x9", "saved", true)]);
    let revealed = tracker.poll_once(&mut state, &mut hypr, 250, "notes");
    assert_eq!(revealed, vec![path.clone()]);
    assert_eq!(tracker.get(&path).unwrap().x, 100.0);
    assert_eq!(
        hypr.dispatches[0],
        "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x9' })"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closed_stack_round_trips_geometry_dedupes_and_skips_missing_files() {
    let dir = scratch("closed");
    let mut state = state_at(&dir);
    let mut tracker = SessionTracker::new();
    let a = dir.join("a.md");
    let b = dir.join("b.md");
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    let a_path = a.to_string_lossy().into_owned();
    let b_path = b.to_string_lossy().into_owned();
    let entry = OpenNoteEntry {
        path: a_path.clone(),
        ws: 1.0,
        x: 1.0,
        y: 2.0,
        w: 3.0,
        h: 4.0,
        ..OpenNoteEntry::default()
    };
    assert!(tracker.record_closed(&a_path, Some(&entry), &mut state));
    assert!(tracker.record_closed(&b_path, None, &mut state));
    let stack = SessionTracker::closed_stack(&state);
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].path(), b_path);
    assert_eq!(
        stack[1].geometry(),
        Some(NoteGeometry {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
            ws: Some(1.0),
            workspace_name: Some("1".into()),
            ..NoteGeometry::default()
        })
    );
    let mut hypr = FakeHypr::new(Vec::new());
    let reopened = tracker.reopen_last_closed(&mut state, &mut hypr);
    assert_eq!(reopened.as_deref(), Some(b_path.as_str()));
    assert!(hypr.eval.is_empty());
    assert!(hypr.dispatches.is_empty());
    assert_eq!(SessionTracker::closed_stack(&state).len(), 1);
    let reopened = tracker.reopen_last_closed(&mut state, &mut hypr);
    assert_eq!(reopened.as_deref(), Some(a_path.as_str()));
    assert_eq!(hypr.eval.len(), 1);
    assert!(hypr.eval[0].contains("workspace = \"1 silent\", move = { 1, 2 }, size = { 3, 4 }"));
    assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 1 })"]);
    std::fs::remove_file(&a).unwrap();
    std::fs::remove_file(&b).unwrap();
    assert!(tracker.record_closed(&a_path, None, &mut state));
    assert!(tracker.record_closed(&b_path, None, &mut state));
    assert_eq!(tracker.reopen_last_closed(&mut state, &mut hypr), None);
    assert!(SessionTracker::closed_stack(&state).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_closed_note_places_on_saved_workspace_and_focuses_it() {
    let dir = scratch("reopen-workspace");
    let mut state = state_at(&dir);
    let note = dir.join("saved.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    let mut tracker = SessionTracker::new();
    let entry = OpenNoteEntry {
        path: path.clone(),
        ws: 4.0,
        x: 200.0,
        y: 100.0,
        w: 300.0,
        h: 200.0,
        workspace_name: Some("4".into()),
        output_name: Some("eDP-1".into()),
        ..OpenNoteEntry::default()
    };
    assert!(tracker.record_closed(&path, Some(&entry), &mut state));
    let mut hypr = FakeHypr::new(Vec::new());
    hypr.workspaces = vec![workspace(1.0, "1"), workspace(4.0, "4")];
    hypr.active_workspace = Some(1.0);
    hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
    assert_eq!(
        tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
        Some(path.as_str())
    );
    assert_eq!(hypr.eval.len(), 1);
    assert!(
        hypr.eval[0].contains("workspace = \"4 silent\", move = { 200, 100 }, size = { 300, 200 }")
    );
    assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 4 })"]);
    let mut client = client("0xc", "saved", true);
    client.workspace = Some(HyprWorkspace {
        id: Some(4.0),
        name: Some("4".into()),
    });
    hypr.clients.push(client);
    hypr.dispatches.clear();
    tracker.track_window(&path, "saved".into(), &mut state, 0);
    assert_eq!(
        tracker.poll_once(&mut state, &mut hypr, 250, "notes"),
        vec![path.clone()]
    );
    assert!(
        hypr.dispatches.contains(
            &"hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0xc' })"
                .to_string()
        )
    );
    assert!(
        !hypr
            .dispatches
            .iter()
            .any(|statement| statement.contains("workspace = 1"))
    );
    assert_eq!(tracker.get(&path).unwrap().ws, 4.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_closed_note_keeps_missing_named_workspace_and_clamps_output() {
    let dir = scratch("reopen-missing-named");
    let mut state = state_at(&dir);
    let note = dir.join("clamped.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    let mut tracker = SessionTracker::new();
    let entry = OpenNoteEntry {
        path: path.clone(),
        ws: 9.0,
        x: 3000.0,
        y: 100.0,
        w: 300.0,
        h: 200.0,
        workspace_name: Some("gone".into()),
        output_name: Some("HDMI-A-9".into()),
        ..OpenNoteEntry::default()
    };
    assert!(tracker.record_closed(&path, Some(&entry), &mut state));
    let mut hypr = FakeHypr::new(Vec::new());
    hypr.workspaces = vec![workspace(1.0, "1")];
    hypr.active_workspace = Some(1.0);
    hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
    assert_eq!(
        tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
        Some(path.as_str())
    );
    assert_eq!(hypr.eval.len(), 1);
    assert!(
        hypr.eval[0].contains("workspace = \"9 silent\", move = { 700, 100 }, size = { 300, 200 }")
    );
    assert!(
        !hypr.eval[0].contains("workspace = \"1 silent\""),
        "a missing named workspace must not move the note to the active workspace"
    );
    assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 9 })"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_keeps_existing_notes_on_their_own_workspaces() {
    let dir = scratch("reopen-existing");
    let mut state = state_at(&dir);
    let a = dir.join("a.md");
    let b = dir.join("b.md");
    let c = dir.join("c.md");
    for note in [&a, &b, &c] {
        std::fs::write(note, "x").unwrap();
    }
    let a_path = a.to_string_lossy().into_owned();
    let b_path = b.to_string_lossy().into_owned();
    let c_path = c.to_string_lossy().into_owned();
    let mut a_entry = OpenNoteEntry::new(a_path.clone(), 2.0, 40.0, 60.0, 300.0, 200.0);
    a_entry.workspace_name = Some("2".into());
    a_entry.output_name = Some("eDP-1".into());
    let mut b_entry = OpenNoteEntry::new(b_path.clone(), 5.0, 400.0, 300.0, 300.0, 200.0);
    b_entry.workspace_name = Some("5".into());
    b_entry.output_name = Some("eDP-1".into());
    state.set_notes(&[a_entry, b_entry]);
    let mut tracker = SessionTracker::new();
    let mut client_a = client("0xa", "a", true);
    client_a.workspace = Some(HyprWorkspace {
        id: Some(2.0),
        name: Some("2".into()),
    });
    let mut client_b = client("0xb", "b", true);
    client_b.workspace = Some(HyprWorkspace {
        id: Some(5.0),
        name: Some("5".into()),
    });
    let mut hypr = FakeHypr::new(vec![client_a, client_b]);
    hypr.workspaces = vec![workspace(2.0, "2"), workspace(5.0, "5")];
    hypr.active_workspace = Some(1.0);
    hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
    tracker.track_window(&a_path, "a".into(), &mut state, 0);
    tracker.track_window(&b_path, "b".into(), &mut state, 0);
    assert_eq!(
        tracker.poll_once(&mut state, &mut hypr, 250, "notes"),
        vec![a_path.clone(), b_path.clone()]
    );
    hypr.dispatches.clear();
    hypr.eval.clear();
    let mut c_entry = OpenNoteEntry::new(c_path.clone(), 4.0, 40.0, 420.0, 300.0, 200.0);
    c_entry.workspace_name = Some("4".into());
    c_entry.output_name = Some("eDP-1".into());
    assert!(tracker.record_closed(&c_path, Some(&c_entry), &mut state));
    let mut client_c = client("0xc", "c", true);
    client_c.workspace = Some(HyprWorkspace {
        id: Some(4.0),
        name: Some("4".into()),
    });
    hypr.clients.push(client_c);
    assert_eq!(
        tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
        Some(c_path.as_str())
    );
    assert_eq!(hypr.eval.len(), 1);
    assert!(hypr.eval[0].contains("workspace = \"4 silent\""));
    assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 4 })"]);
    hypr.dispatches.clear();
    tracker.track_window(&c_path, "c".into(), &mut state, 0);
    assert_eq!(
        tracker.poll_once(&mut state, &mut hypr, 500, "notes"),
        vec![c_path.clone()]
    );
    assert!(
        hypr.dispatches.contains(
            &"hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0xc' })"
                .to_string()
        )
    );
    assert!(
        !hypr.dispatches.iter().any(|statement| {
            statement.contains("workspace = 1")
                || statement.contains("address:0xa")
                || statement.contains("address:0xb")
        }),
        "reopening must not move existing notes or clamp the reopened note to the active workspace"
    );
    assert_eq!(tracker.get(&a_path).unwrap().ws, 2.0);
    assert_eq!(tracker.get(&b_path).unwrap().ws, 5.0);
    assert_eq!(tracker.get(&c_path).unwrap().ws, 4.0);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closed_note_records_sampled_output_identity() {
    let dir = scratch("closed-output");
    let mut state = state_at(&dir);
    let note = dir.join("output.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    let mut tracker = SessionTracker::new();
    tracker.set_context(PlacementContext {
        outputs: vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)],
        ..PlacementContext::default()
    });
    tracker.track_window(&path, "output".into(), &mut state, 0);
    let mut hypr = FakeHypr::new(vec![client("0xd", "output", true)]);
    assert_eq!(
        tracker.poll_once(&mut state, &mut hypr, 250, "notes"),
        vec![path.clone()]
    );
    let removed = tracker
        .untrack_window(&path, &mut state, &mut hypr, 500)
        .unwrap();
    assert_eq!(removed.output_name.as_deref(), Some("eDP-1"));
    assert_eq!(removed.output_description.as_deref(), Some("eDP-1"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn reopen_closed_note_keeps_empty_numeric_workspace_and_focuses_it() {
    let dir = scratch("reopen-empty-numeric");
    let mut state = state_at(&dir);
    let note = dir.join("numeric.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    let mut tracker = SessionTracker::new();
    let entry = OpenNoteEntry {
        path: path.clone(),
        ws: 4.0,
        x: 40.0,
        y: 60.0,
        w: 300.0,
        h: 200.0,
        workspace_name: Some("4".into()),
        ..OpenNoteEntry::default()
    };
    assert!(tracker.record_closed(&path, Some(&entry), &mut state));
    let mut hypr = FakeHypr::new(Vec::new());
    hypr.workspaces = vec![workspace(1.0, "1")];
    hypr.active_workspace = Some(1.0);
    hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
    assert_eq!(
        tracker.reopen_last_closed(&mut state, &mut hypr).as_deref(),
        Some(path.as_str())
    );
    assert!(
        hypr.eval[0].contains("workspace = \"4 silent\", move = { 40, 60 }, size = { 300, 200 }")
    );
    assert_eq!(hypr.dispatches, vec!["hl.dsp.focus({ workspace = 4 })"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn named_targets_keep_file_order_and_cap_oldest() {
    let dir = scratch("named");
    let mut state = state_at(&dir);
    let tracker = SessionTracker::new();
    for index in 0..(NAMED_TARGET_MAX + 2) {
        assert!(SessionTracker::set_named_target(
            &mut state,
            &format!("/note/{index}.md"),
            &format!("/out/{index}.md")
        ));
    }
    let pairs = state.named_pairs();
    assert_eq!(pairs.len(), NAMED_TARGET_MAX);
    assert_eq!(pairs[0].0, "/note/2.md");
    assert_eq!(
        SessionTracker::named_target_for(&state, "/note/2.md").as_deref(),
        Some("/out/2.md")
    );
    assert_eq!(SessionTracker::named_target_for(&state, "/note/1.md"), None);
    assert!(SessionTracker::set_named_target(
        &mut state,
        "/note/2.md",
        "/new.md"
    ));
    let pairs = state.named_pairs();
    assert_eq!(
        pairs.last().unwrap(),
        &("/note/2.md".to_string(), "/new.md".to_string())
    );
    assert!(tracker.debug_state() == "[]");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clients_json_parses_hyprctl_shape_and_rejects_garbage() {
    let raw = r#"[{"address":"0xabc","class":"io.Astal.notes","title":"ideas","at":[10,20],"size":[250,250],"workspace":{"id":3},"floating":true}]"#;
    let clients = parse_clients_json(raw).unwrap();
    assert_eq!(clients.len(), 1);
    assert_eq!(clients[0].address, "0xabc");
    assert_eq!(clients[0].workspace.as_ref().unwrap().id, Some(3.0));
    assert!(clients[0].floating);
    assert!(parse_clients_json("not json").is_none());
    let minimal = parse_clients_json(r#"[{"address":"0x1"}]"#).unwrap();
    assert_eq!(minimal[0].title, "");
    assert!(minimal[0].workspace.is_none());
}

#[test]
fn geometry_dispatch_strings_and_retry_after_float_rule() {
    let entry = OpenNoteEntry {
        path: "/tmp/a.md".into(),
        ws: 4.0,
        x: 1.0,
        y: 2.0,
        w: 250.0,
        h: 250.0,
        ..OpenNoteEntry::default()
    };
    assert_eq!(
        geometry_dispatches(&entry, "0x9"),
        [
            "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x9' })",
            "hl.dsp.window.resize({ x = 250, y = 250, window = 'address:0x9' })",
            "hl.dsp.window.move({ x = 1, y = 2, window = 'address:0x9' })",
        ]
    );
    let dir = scratch("retry");
    let mut state = state_at(&dir);
    let note = dir.join("retry.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    state.set_notes(&[OpenNoteEntry {
        path: path.clone(),
        ws: 1.0,
        x: 5.0,
        y: 6.0,
        w: 250.0,
        h: 250.0,
        ..OpenNoteEntry::default()
    }]);
    let mut tracker = SessionTracker::new();
    tracker.track_window(&path, "retry".into(), &mut state, 0);
    let mut hypr = FakeHypr::new(vec![client("0x1", "retry", false)]);
    for _ in 0..10 {
        assert!(
            tracker
                .poll_once(&mut state, &mut hypr, 250, "notes")
                .is_empty()
        );
    }
    assert!(hypr.dispatches.is_empty());
    let revealed = tracker.poll_once(&mut state, &mut hypr, 250, "notes");
    assert_eq!(revealed, vec![path.clone()]);
    assert_eq!(hypr.dispatches.len(), 3);
    assert!(tracker.is_applied(&path));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn address_matching_uses_exact_title_then_truncated_prefix_and_drops_vanished() {
    let dir = scratch("match");
    let mut state = state_at(&dir);
    let note = dir.join("match.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    let mut tracker = SessionTracker::new();
    tracker.track_window(&path, "short".into(), &mut state, 0);
    let mut hypr = FakeHypr::new(vec![HyprClient {
        address: "0x2".into(),
        class: "notes".into(),
        title: "other".into(),
        at: vec![1.0, 2.0],
        size: vec![250.0, 250.0],
        workspace: Some(HyprWorkspace {
            id: Some(1.0),
            name: None,
        }),
        floating: true,
    }]);
    tracker.poll_once(&mut state, &mut hypr, 250, "notes");
    assert_eq!(
        tracker.address_for(&path),
        None,
        "short titles skip prefix matching"
    );

    let other = dir.join("other.md");
    std::fs::write(&other, "x").unwrap();
    let other_path = other.to_string_lossy().into_owned();
    tracker.track_window(&other_path, "exact".into(), &mut state, 0);
    hypr.clients[0].title = "exact".into();
    tracker.poll_once(&mut state, &mut hypr, 500, "notes");
    assert_eq!(tracker.address_for(&other_path), Some("0x2"));
    let debug = tracker.debug_state();
    assert!(debug.contains("\"path\":\""));
    assert!(debug.contains("\"addr\":\"0x2\""));
    assert!(debug.contains("\"applied\":true"));

    let long = dir.join("long.md");
    std::fs::write(&long, "x").unwrap();
    let long_path = long.to_string_lossy().into_owned();
    tracker.track_window(
        &long_path,
        "long title truncated over sixteen".into(),
        &mut state,
        0,
    );
    hypr.clients.push(HyprClient {
        address: "0x3".into(),
        class: "notes".into(),
        title: "long title trunc".into(),
        at: vec![1.0, 2.0],
        size: vec![250.0, 250.0],
        workspace: Some(HyprWorkspace {
            id: Some(2.0),
            name: None,
        }),
        floating: true,
    });
    tracker.poll_once(&mut state, &mut hypr, 750, "notes");
    assert_eq!(tracker.address_for(&long_path), Some("0x3"));
    hypr.clients.clear();
    tracker.poll_once(&mut state, &mut hypr, 1000, "notes");
    assert_eq!(tracker.address_for(&long_path), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn legacy_closed_entries_load_as_objects_and_skip_missing_files() {
    let dir = scratch("legacy");
    let mut state = state_at(&dir);
    let path = state.path().to_path_buf();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{"version":1,"closed":["/tmp/gone.md",{"path":"/tmp/also-gone.md","geometry":{"x":1,"y":2,"w":3,"h":4}}]}"#,
    )
    .unwrap();
    state.reload();
    let stack = SessionTracker::closed_stack(&state);
    assert_eq!(stack.len(), 2);
    assert_eq!(stack[0].path(), "/tmp/gone.md");
    assert!(stack[0].geometry().is_none());
    let mut tracker = SessionTracker::new();
    let mut hypr = FakeHypr::new(Vec::new());
    assert_eq!(tracker.reopen_last_closed(&mut state, &mut hypr), None);
    assert!(state.closed().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_filters_missing_notes_registers_rules_and_drops_stale_entries() {
    let dir = scratch("restore");
    let mut state = state_at(&dir);
    let note = dir.join("note.md");
    std::fs::write(&note, "x").unwrap();
    let path = note.to_string_lossy().into_owned();
    state.set_notes(&[OpenNoteEntry {
        path: path.clone(),
        ws: 3.0,
        x: 1.0,
        y: 2.0,
        w: 3.0,
        h: 4.0,
        ..OpenNoteEntry::default()
    }]);
    let mut tracker = SessionTracker::new();
    let mut hypr = FakeHypr::new(Vec::new());
    let plan = tracker.restore_begin(&mut state, &mut hypr, true);
    assert_eq!(plan.entries.len(), 1);
    assert_eq!(hypr.eval.len(), 1);
    assert!(hypr.eval[0].contains("workspace = \"3 silent\""));
    assert!(tracker.is_restored());
    let again = tracker.restore_begin(&mut state, &mut hypr, true);
    assert!(again.entries.is_empty());
    let mut disabled = SessionTracker::new();
    assert!(
        disabled
            .restore_begin(&mut state, &mut hypr, false)
            .entries
            .is_empty()
    );
    assert!(disabled.is_restored());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_places_two_notes_on_different_workspaces_with_unique_rules() {
    let dir = scratch("restore-two-workspaces");
    let mut state = state_at(&dir);
    let first = dir.join("first.md");
    let second = dir.join("second.md");
    std::fs::write(&first, "a").unwrap();
    std::fs::write(&second, "b").unwrap();
    let first_path = first.to_string_lossy().into_owned();
    let second_path = second.to_string_lossy().into_owned();
    let mut entry_a = OpenNoteEntry::new(first_path.clone(), 2.0, 40.0, 60.0, 300.0, 200.0);
    entry_a.cursor = Some(3);
    let mut entry_b = OpenNoteEntry::new(second_path.clone(), 5.0, 700.0, 420.0, 400.0, 250.0);
    entry_b.scroll_offset = Some(24.0);
    state.set_notes(&[entry_a, entry_b]);
    let mut tracker = SessionTracker::new();
    let mut hypr = FakeHypr::new(Vec::new());
    let plan = tracker.restore_begin(&mut state, &mut hypr, true);
    assert_eq!(plan.entries.len(), 2);
    assert_eq!(hypr.eval.len(), 2);
    assert_ne!(hypr.eval[0], hypr.eval[1]);
    assert!(hypr.eval[0].contains("name = \"notes-restore-0-"));
    assert!(hypr.eval[1].contains("name = \"notes-restore-1-"));
    assert!(
        hypr.eval[0]
            .contains("match = { class = \"^io\\\\.Astal\\\\.notes$\", title = \"^first$\" }")
    );
    assert!(
        hypr.eval[0].contains("workspace = \"2 silent\", move = { 40, 60 }, size = { 300, 200 }")
    );
    assert!(hypr.eval[1].contains("title = \"^second$\""));
    assert!(
        hypr.eval[1].contains("workspace = \"5 silent\", move = { 700, 420 }, size = { 400, 250 }")
    );

    tracker.track_window(&first_path, "first".into(), &mut state, 0);
    tracker.track_window(&second_path, "second".into(), &mut state, 0);
    let mut clients = vec![client("0x1", "first", true), client("0x2", "second", true)];
    clients[0].workspace = Some(HyprWorkspace {
        id: Some(2.0),
        name: Some("2".into()),
    });
    clients[1].workspace = Some(HyprWorkspace {
        id: Some(5.0),
        name: Some("5".into()),
    });
    let mut live = FakeHypr::new(clients);
    let revealed = tracker.poll_once(&mut state, &mut live, 250, "notes");
    assert_eq!(revealed, vec![first_path.clone(), second_path.clone()]);
    assert_eq!(tracker.address_for(&first_path), Some("0x1"));
    assert_eq!(tracker.address_for(&second_path), Some("0x2"));
    assert_eq!(live.dispatches.len(), 6);
    assert!(
        !live
            .dispatches
            .iter()
            .any(|statement| statement.contains("focus"))
    );
    assert!(
        live.dispatches.contains(
            &"hl.dsp.window.move({ workspace = 2, follow = false, window = 'address:0x1' })"
                .to_string()
        )
    );
    assert!(live.dispatches.contains(
        &"hl.dsp.window.resize({ x = 300, y = 200, window = 'address:0x1' })".to_string()
    ));
    assert!(
        live.dispatches.contains(
            &"hl.dsp.window.move({ x = 40, y = 60, window = 'address:0x1' })".to_string()
        )
    );
    assert!(
        live.dispatches.contains(
            &"hl.dsp.window.move({ workspace = 5, follow = false, window = 'address:0x2' })"
                .to_string()
        )
    );
    assert!(live.dispatches.contains(
        &"hl.dsp.window.resize({ x = 400, y = 250, window = 'address:0x2' })".to_string()
    ));
    assert!(
        live.dispatches.contains(
            &"hl.dsp.window.move({ x = 700, y = 420, window = 'address:0x2' })".to_string()
        )
    );
    assert_eq!(tracker.get(&first_path).unwrap().cursor, Some(3));
    assert_eq!(tracker.get(&second_path).unwrap().scroll_offset, Some(24.0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn restore_keeps_missing_named_workspaces_on_their_own_workspaces_without_focus() {
    let dir = scratch("restore-missing-named");
    let mut state = state_at(&dir);
    let alpha = dir.join("alpha.md");
    let beta = dir.join("beta.md");
    std::fs::write(&alpha, "a").unwrap();
    std::fs::write(&beta, "b").unwrap();
    let alpha_path = alpha.to_string_lossy().into_owned();
    let beta_path = beta.to_string_lossy().into_owned();
    let mut entry_a = OpenNoteEntry::new(alpha_path.clone(), 7.0, 40.0, 60.0, 300.0, 200.0);
    entry_a.workspace_name = Some("alpha".into());
    let mut entry_b = OpenNoteEntry::new(beta_path.clone(), 8.0, 400.0, 300.0, 300.0, 200.0);
    entry_b.workspace_name = Some("beta".into());
    state.set_notes(&[entry_a, entry_b]);
    let mut tracker = SessionTracker::new();
    let mut hypr = FakeHypr::new(Vec::new());
    hypr.workspaces = vec![workspace(1.0, "1")];
    hypr.active_workspace = Some(1.0);
    hypr.monitors = vec![output("eDP-1", 0.0, 0.0, 1000.0, 800.0, true)];
    let plan = tracker.restore_begin(&mut state, &mut hypr, true);
    assert_eq!(plan.entries.len(), 2);
    assert_eq!(hypr.eval.len(), 2);
    assert!(hypr.eval[0].contains("workspace = \"7 silent\""));
    assert!(hypr.eval[1].contains("workspace = \"8 silent\""));
    assert!(
        !hypr
            .eval
            .iter()
            .any(|code| code.contains("workspace = \"1 silent\"")),
        "restored notes with missing named workspaces must not all clamp to the active workspace"
    );
    assert!(
        hypr.dispatches.is_empty(),
        "session restore must not switch workspace focus"
    );
    let _ = std::fs::remove_dir_all(dir);
}
