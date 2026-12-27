use super::*;

fn geometry(x: f64, y: f64, w: f64, h: f64) -> WindowGeometry {
    WindowGeometry::new(x, y, w, h)
}

fn session_with_two() -> WindowSession {
    WindowSession {
        windows: vec![
            WindowRecord::new("a", "first", geometry(10.0, 20.0, 300.0, 200.0)),
            WindowRecord::new("b", "second", geometry(40.0, 50.0, 320.0, 220.0)),
        ],
        active: Some("b".into()),
    }
}

#[test]
fn session_records_serialize_and_validate() {
    let session = session_with_two();
    let value = serde_json::to_value(&session).unwrap();
    assert_eq!(WindowSession::from_value(&value), Some(session.clone()));
    assert!(valid_window_session_value(&value));
    let path = std::env::temp_dir().join(format!(
        "tinshell-app-session-state-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut store = tinshell_state::StateStore::new(&path, 1, vec![window_session_state_key()]);
    assert!(store.set("windows", value.clone()));
    assert!(store.get("windows").is_some());
    let mut bad = session.clone();
    bad.windows[0].geometry.w = 0.0;
    assert!(!store.set("windows", bad.to_value()));
    let _ = std::fs::remove_file(&path);

    let mut duplicate = session.clone();
    duplicate.windows[1].key = "a".into();
    duplicate.active = None;
    assert!(duplicate.validate().is_err());
    assert!(!valid_window_session_value(&duplicate.to_value()));

    let mut dangling_active = session.clone();
    dangling_active.active = Some("missing".into());
    assert!(dangling_active.validate().is_err());

    let value = serde_json::to_value(&session.windows[0]).unwrap();
    let invalid = value.as_object().unwrap().clone();
    let mut object = invalid;
    object.insert(
        "geometry".into(),
        serde_json::json!({"x": 0, "y": 0, "w": 0, "h": 10}),
    );
    assert!(!valid_window_session_value(&Value::Object(object)));
}

#[test]
fn close_mode_removes_on_user_and_preserves_on_unmount_or_restart() {
    for mode in [CloseMode::Unmount, CloseMode::Restart] {
        let mut session = session_with_two();
        assert_eq!(session.close_window("b", mode), None);
        assert_eq!(session.windows.len(), 2);
        assert_eq!(session.active.as_deref(), Some("b"));
    }
    let mut session = session_with_two();
    assert_eq!(session.close_window("b", CloseMode::User).unwrap().key, "b");
    assert_eq!(session.windows.len(), 1);
    assert_eq!(session.active, None);
    assert!(session.is_valid());
}

#[test]
fn placement_clamps_missing_output_and_workspace_to_fallback() {
    let mut saved = geometry(3000.0, 100.0, 400.0, 300.0);
    saved.workspace_name = Some("gone-workspace".into());
    saved.output_name = Some("HDMI-A-9".into());
    let context = PlacementContext {
        outputs: vec![
            PlacementOutput {
                name: Some("eDP-1".into()),
                description: Some("BOE panel".into()),
                x: 0.0,
                y: 0.0,
                w: 1000.0,
                h: 800.0,
                primary: true,
            },
            PlacementOutput {
                name: Some("DP-2".into()),
                description: Some("external".into()),
                x: 1000.0,
                y: 0.0,
                w: 1200.0,
                h: 900.0,
                primary: false,
            },
        ],
        workspaces: vec![
            PlacementWorkspace {
                id: 1.0,
                name: Some("one".into()),
            },
            PlacementWorkspace {
                id: 2.0,
                name: Some("two".into()),
            },
        ],
        current_workspace: Some(2.0),
    };
    let resolved = resolve_placement(&saved, &context);
    assert!(resolved.clamped_output);
    assert!(resolved.clamped_workspace);
    assert_eq!(resolved.geometry.output_name.as_deref(), Some("eDP-1"));
    assert_eq!(resolved.geometry.x, 600.0);
    assert_eq!(resolved.geometry.w, 400.0);
    assert_eq!(resolved.geometry.workspace_id, Some(2.0));

    let mut matched = geometry(1100.0, 20.0, 400.0, 300.0);
    matched.output_name = Some("DP-2".into());
    matched.workspace_name = Some("two".into());
    let resolved = resolve_placement(&matched, &context);
    assert!(!resolved.clamped_output);
    assert!(!resolved.clamped_workspace);
    assert_eq!(resolved.geometry.workspace_id, Some(2.0));

    let unchanged = geometry(10.0, 20.0, 300.0, 200.0);
    assert_eq!(
        resolve_placement(&unchanged, &PlacementContext::default()).geometry,
        unchanged
    );
}

#[test]
fn map_rule_matches_class_and_title_and_dispatches_geometry() {
    let mut saved = geometry(10.0, 20.0, 300.0, 200.0);
    saved.workspace_id = Some(4.0);
    let window = PlacementWindow::new("note-key", "ideas (draft)", saved.clone());
    let rule = map_rule_code(
        3,
        &window,
        &PlacementConfig::new("io.Astal.notes", "notes-restore"),
    );
    assert!(rule.contains("name = \"notes-restore-3\""));
    assert!(rule.contains("class = \"^io\\\\.Astal\\\\.notes$\""));
    assert!(rule.contains("title = \"^ideas \\\\(draft\\\\)$\""));
    assert!(rule.contains("workspace = \"4 silent\", move = { 10, 20 }, size = { 300, 200 }"));
    assert_eq!(
        geometry_dispatches(&saved, "0x2"),
        [
            "hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x2' })",
            "hl.dsp.window.resize({ x = 300, y = 200, window = 'address:0x2' })",
            "hl.dsp.window.move({ x = 10, y = 20, window = 'address:0x2' })",
        ]
    );
}

struct FakeHypr {
    clients: Result<Vec<HyprClient>, String>,
    eval: Vec<String>,
    dispatches: Vec<String>,
    active: Option<f64>,
}

impl HyprlandBridge for FakeHypr {
    fn eval(&mut self, code: &str) -> Result<(), String> {
        self.eval.push(code.to_string());
        Ok(())
    }

    fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
        self.clients.clone()
    }

    fn dispatch(&mut self, lua: &str) -> Result<(), String> {
        self.dispatches.push(lua.to_string());
        Ok(())
    }

    fn active_workspace(&mut self) -> Result<Option<f64>, String> {
        Ok(self.active)
    }
}

fn corner_client(
    address: &str,
    class: &str,
    title: &str,
    workspace: Option<(f64, &str)>,
    floating: bool,
) -> HyprClient {
    HyprClient {
        address: address.into(),
        class: class.into(),
        title: title.into(),
        at: vec![0.0, 0.0],
        size: vec![400.0, 300.0],
        workspace: workspace.map(|(id, name)| HyprWorkspace {
            id: Some(id),
            name: Some(name.into()),
        }),
        floating,
    }
}

#[test]
fn sole_tiled_client_decision_counts_tiled_workspace_peers_only() {
    let own = corner_client("0x1", "io.Astal.files", "files-1", Some((1.0, "1")), false);
    let other_workspace = corner_client("0x2", "app", "other", Some((2.0, "2")), false);
    assert!(client_is_sole_tiled(
        &own,
        &[own.clone(), other_workspace.clone()]
    ));
    let same_workspace = corner_client("0x3", "app", "peer", Some((1.0, "1")), false);
    assert!(!client_is_sole_tiled(
        &own,
        &[own.clone(), same_workspace.clone()]
    ));
    let floating_peer = corner_client("0x4", "app", "float", Some((1.0, "1")), true);
    assert!(client_is_sole_tiled(
        &own,
        &[own.clone(), floating_peer.clone()]
    ));
    let floating_own = corner_client("0x1", "io.Astal.files", "files-1", Some((1.0, "1")), true);
    assert!(!client_is_sole_tiled(
        &floating_own,
        &[floating_own.clone(), floating_peer]
    ));
    let no_workspace = corner_client("0x5", "io.Astal.files", "files-1", None, false);
    assert!(!client_is_sole_tiled(
        &no_workspace,
        std::slice::from_ref(&no_workspace)
    ));
}

#[test]
fn placement_tracker_updates_sole_tiled_state_with_client_changes() {
    let config = PlacementConfig::new("io.Astal.files", "files-restore");
    let mut tracker = PlacementTracker::new(config);
    tracker.track_window("files-1", "files-1".into(), None, 0);
    let own = corner_client("0x1", "io.Astal.files", "files-1", Some((1.0, "1")), false);
    let mut hypr = FakeHypr {
        clients: Ok(vec![own.clone()]),
        eval: Vec::new(),
        dispatches: Vec::new(),
        active: None,
    };
    tracker.poll_once(&mut hypr, 100, &PlacementContext::default());
    assert!(tracker.is_sole_tiled("files-1"));

    hypr.clients = Ok(vec![
        own.clone(),
        corner_client("0x2", "app", "peer", Some((1.0, "1")), false),
    ]);
    tracker.poll_once(&mut hypr, 200, &PlacementContext::default());
    assert!(!tracker.is_sole_tiled("files-1"));

    hypr.clients = Ok(vec![
        own.clone(),
        corner_client("0x2", "app", "float", Some((1.0, "1")), true),
        corner_client("0x3", "app", "other", Some((2.0, "2")), false),
    ]);
    tracker.poll_once(&mut hypr, 300, &PlacementContext::default());
    assert!(tracker.is_sole_tiled("files-1"));

    hypr.clients = Ok(vec![corner_client(
        "0x1",
        "io.Astal.files",
        "files-1",
        Some((1.0, "1")),
        true,
    )]);
    tracker.poll_once(&mut hypr, 400, &PlacementContext::default());
    assert!(!tracker.is_sole_tiled("files-1"));

    tracker.untrack_window_without_sampling("files-1");
    assert!(!tracker.is_sole_tiled("files-1"));
}

#[test]
fn placement_tracker_matches_app_id_and_degrades_without_hyprland() {
    let config = PlacementConfig::new("io.Astal.files", "files-restore");
    let mut tracker = PlacementTracker::new(config);
    tracker.track_window("files-1", "files-1".into(), None, 0);
    assert_eq!(tracker.poll_deadline(), Some(TRACK_POLL_MS));
    let mut failing = FakeHypr {
        clients: Err("no hyprland".into()),
        eval: Vec::new(),
        dispatches: Vec::new(),
        active: None,
    };
    assert!(
        tracker
            .poll_once(&mut failing, 250, &PlacementContext::default())
            .is_empty()
    );
    assert!(
        tracker
            .tick(3000, &mut failing, 2000, &PlacementContext::default())
            .revealed
            .is_empty()
    );

    let mut client = HyprClient {
        address: "0x9".into(),
        class: "io.Astal.notes".into(),
        title: "files-1".into(),
        at: vec![10.0, 20.0],
        size: vec![400.0, 300.0],
        workspace: Some(HyprWorkspace {
            id: Some(2.0),
            name: Some("two".into()),
        }),
        floating: true,
    };
    let mut hypr = FakeHypr {
        clients: Ok(vec![client.clone()]),
        eval: Vec::new(),
        dispatches: Vec::new(),
        active: None,
    };
    assert!(
        tracker
            .poll_once(&mut hypr, 500, &PlacementContext::default())
            .is_empty()
    );
    assert_eq!(tracker.address_for("files-1"), None);
    client.class = "io.Astal.files".into();
    hypr.clients = Ok(vec![client]);
    assert_eq!(
        tracker.poll_once(&mut hypr, 750, &PlacementContext::default()),
        vec!["files-1".to_string()]
    );
    assert_eq!(tracker.address_for("files-1"), Some("0x9"));
    assert_eq!(hypr.dispatches.len(), 3);
    assert_eq!(
        tracker.write_deadline(),
        Some(750 + STATE_WRITE_DEBOUNCE_MS)
    );
    assert_eq!(
        tracker
            .geometry("files-1")
            .unwrap()
            .workspace_name
            .as_deref(),
        Some("two")
    );
}

struct ContextHypr {
    workspaces: Vec<PlacementWorkspace>,
    active: Option<f64>,
    monitors: Vec<PlacementOutput>,
    clients_calls: usize,
    eval: Vec<String>,
}

impl HyprlandBridge for ContextHypr {
    fn eval(&mut self, code: &str) -> Result<(), String> {
        self.eval.push(code.to_string());
        Ok(())
    }

    fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
        self.clients_calls += 1;
        Err("unexpected client query".into())
    }

    fn dispatch(&mut self, _lua: &str) -> Result<(), String> {
        Ok(())
    }

    fn workspaces(&mut self) -> Result<Vec<PlacementWorkspace>, String> {
        Ok(self.workspaces.clone())
    }

    fn active_workspace(&mut self) -> Result<Option<f64>, String> {
        Ok(self.active)
    }

    fn monitors(&mut self) -> Result<Vec<PlacementOutput>, String> {
        Ok(self.monitors.clone())
    }
}

#[test]
fn placement_context_populates_hyprland_workspaces_monitors_and_current() {
    let workspaces =
        parse_placement_workspaces_json(r#"[{"id":1,"name":"one"},{"id":2,"name":"two"}]"#);
    assert_eq!(workspaces.len(), 2);
    assert_eq!(workspaces[1].name.as_deref(), Some("two"));
    assert_eq!(
        parse_active_workspace_json(r#"{"id":2,"name":"two"}"#),
        Some(2.0)
    );
    let monitors = parse_placement_monitors_json(
        r#"[{"name":"eDP-1","description":"BOE panel","x":0,"y":0,"width":1000,"height":800,"scale":1,"transform":0,"focused":true}]"#,
    );
    assert_eq!(monitors.len(), 1);
    assert_eq!(monitors[0].name.as_deref(), Some("eDP-1"));
    assert!(monitors[0].primary);

    let outputs = vec![OutputInfo {
        id: crate::OutputId(1),
        name: Some("runtime-eDP-1".into()),
        x: 0,
        y: 0,
        mode_width: 1000,
        mode_height: 800,
        scale: 1,
        ..OutputInfo::default()
    }];
    let from_outputs = PlacementContext::from_outputs(&outputs);
    assert_eq!(
        from_outputs.outputs[0].name.as_deref(),
        Some("runtime-eDP-1")
    );
    let mut hypr = ContextHypr {
        workspaces: workspaces.clone(),
        active: Some(2.0),
        monitors: monitors.clone(),
        clients_calls: 0,
        eval: Vec::new(),
    };
    let context = PlacementContext::from_outputs_and_hypr(&outputs, &mut hypr);
    assert_eq!(context.outputs[0].name.as_deref(), Some("runtime-eDP-1"));
    assert_eq!(context.workspaces.len(), 2);
    assert_eq!(context.current_workspace, Some(2.0));
}

#[test]
fn tracker_exposes_resolved_placement_and_untracks_without_sampling() {
    let mut hypr = ContextHypr {
        workspaces: vec![
            PlacementWorkspace {
                id: 2.0,
                name: Some("two".into()),
            },
            PlacementWorkspace {
                id: 5.0,
                name: Some("five".into()),
            },
        ],
        active: Some(2.0),
        monitors: vec![PlacementOutput {
            name: Some("eDP-1".into()),
            description: Some("BOE panel".into()),
            x: 0.0,
            y: 0.0,
            w: 1000.0,
            h: 800.0,
            primary: true,
        }],
        clients_calls: 0,
        eval: Vec::new(),
    };
    let mut saved = geometry(3000.0, 100.0, 400.0, 300.0);
    saved.output_name = Some("HDMI-A-9".into());
    saved.workspace_id = Some(9.0);
    saved.workspace_name = Some("9".into());
    let mut tracker =
        PlacementTracker::new(PlacementConfig::new("io.Astal.files", "files-restore"));
    let plan = tracker.restore_begin(
        vec![PlacementWindow::new("files-1", "files-1", saved.clone())],
        true,
        &mut hypr,
        &PlacementContext::default(),
    );
    assert_eq!(plan[0].geometry, saved);
    let resolved = tracker.resolved_placement("files-1").unwrap();
    assert!(resolved.clamped_output);
    assert!(
        !resolved.clamped_workspace,
        "numeric workspaces remain restorable after becoming empty"
    );
    assert_eq!(resolved.geometry.x, 600.0);
    assert_eq!(resolved.geometry.workspace_id, Some(9.0));
    assert_eq!(
        tracker
            .resolved_geometry("files-1")
            .unwrap()
            .output_name
            .as_deref(),
        Some("eDP-1")
    );
    assert!(hypr.eval[0].contains("class = \"^io\\\\.Astal\\\\.files$\""));
    assert!(hypr.eval[0].contains("title = \"^files-1$\""));
    assert!(hypr.eval[0].contains("workspace = \"9 silent\""));
    assert!(hypr.eval[0].contains("move = { 600, 100 }, size = { 400, 300 }"));
    assert_eq!(hypr.clients_calls, 0);
    tracker.set_geometry("files-1", geometry(3000.0, 100.0, 400.0, 300.0));
    assert_eq!(
        tracker.resolved_geometry("files-1").unwrap().x,
        600.0,
        "app geometry refreshes keep the resolved restore clamp"
    );

    tracker.track_window("files-1", "files-1".into(), Some(saved), 0);
    let removed = tracker.untrack_window_without_sampling("files-1");
    assert!(removed.is_some());
    assert!(tracker.resolved_placement("files-1").is_none());
    assert_eq!(hypr.clients_calls, 0);

    tracker.track_window("files-2", "files-2".into(), None, 0);
    let removed = tracker.untrack_window("files-2", &mut hypr);
    assert!(removed.is_none());
    assert_eq!(
        hypr.clients_calls, 0,
        "unassigned windows sample without clients"
    );
}

#[test]
fn zero_origin_fallback_geometry_is_sampled_instead_of_forced() {
    let config = PlacementConfig::new("io.Astal.media", "media-restore");
    let mut tracker = PlacementTracker::new(config);
    tracker.track_window(
        "media-1",
        "media".into(),
        Some(geometry(0.0, 0.0, 400.0, 300.0)),
        0,
    );
    let mut hypr = FakeHypr {
        clients: Ok(vec![HyprClient {
            address: "0x7".into(),
            class: "io.Astal.media".into(),
            title: "media".into(),
            at: vec![120.0, 80.0],
            size: vec![400.0, 300.0],
            workspace: Some(HyprWorkspace {
                id: Some(2.0),
                name: Some("2".into()),
            }),
            floating: true,
        }]),
        eval: Vec::new(),
        dispatches: Vec::new(),
        active: None,
    };
    assert_eq!(
        tracker.poll_once(&mut hypr, 250, &PlacementContext::default()),
        vec!["media-1".to_string()]
    );
    let sampled = tracker.geometry("media-1").unwrap();
    assert_eq!(sampled.x, 120.0);
    assert_eq!(sampled.y, 80.0);
    assert_eq!(sampled.workspace_id, Some(2.0));
    assert!(
        hypr.dispatches.contains(
            &"hl.dsp.window.move({ x = 120, y = 80, window = 'address:0x7' })".to_string()
        )
    );
}

#[test]
fn fresh_window_targets_live_active_workspace_while_restore_keeps_saved_workspace() {
    let client = |title: &str| HyprClient {
        address: "0x9".into(),
        class: "io.Astal.files".into(),
        title: title.into(),
        at: vec![10.0, 20.0],
        size: vec![400.0, 300.0],
        workspace: Some(HyprWorkspace {
            id: Some(2.0),
            name: Some("2".into()),
        }),
        floating: true,
    };
    let mut fresh_hypr = FakeHypr {
        clients: Ok(vec![client("files-1")]),
        eval: Vec::new(),
        dispatches: Vec::new(),
        active: Some(4.0),
    };
    let mut fresh = PlacementTracker::new(PlacementConfig::new("io.Astal.files", "files-restore"));
    fresh.track_window("files-1", "files-1".into(), None, 0);
    assert_eq!(
        fresh.poll_once(&mut fresh_hypr, 250, &PlacementContext::default()),
        vec!["files-1".to_string()]
    );
    assert!(
        fresh_hypr.dispatches.contains(
            &"hl.dsp.window.move({ workspace = 4, follow = false, window = 'address:0x9' })"
                .to_string()
        )
    );
    assert_eq!(fresh.geometry("files-1").unwrap().workspace_id, Some(4.0));

    let mut saved = geometry(10.0, 20.0, 400.0, 300.0);
    saved.workspace_id = Some(2.0);
    saved.workspace_name = Some("2".into());
    let mut restored_hypr = FakeHypr {
        clients: Ok(vec![client("files-1")]),
        eval: Vec::new(),
        dispatches: Vec::new(),
        active: Some(4.0),
    };
    let mut restored =
        PlacementTracker::new(PlacementConfig::new("io.Astal.files", "files-restore"));
    restored.restore_begin(
        vec![PlacementWindow::new("files-1", "files-1", saved.clone())],
        true,
        &mut restored_hypr,
        &PlacementContext::default(),
    );
    restored.track_window("files-1", "files-1".into(), Some(saved), 0);
    assert_eq!(
        restored.poll_once(&mut restored_hypr, 250, &PlacementContext::default()),
        vec!["files-1".to_string()]
    );
    assert!(
        restored_hypr.dispatches.contains(
            &"hl.dsp.window.move({ workspace = 2, follow = false, window = 'address:0x9' })"
                .to_string()
        )
    );
    assert!(
        !restored_hypr
            .dispatches
            .iter()
            .any(|statement| statement.contains("workspace = 4"))
    );
}

#[test]
fn restore_registers_unique_rules_for_two_windows_on_different_workspaces() {
    let mut hypr = ContextHypr {
        workspaces: vec![PlacementWorkspace {
            id: 3.0,
            name: Some("3".into()),
        }],
        active: Some(3.0),
        monitors: vec![PlacementOutput {
            name: Some("eDP-1".into()),
            description: Some("BOE panel".into()),
            x: 0.0,
            y: 0.0,
            w: 1440.0,
            h: 900.0,
            primary: true,
        }],
        clients_calls: 0,
        eval: Vec::new(),
    };
    let mut first = geometry(40.0, 60.0, 500.0, 300.0);
    first.workspace_id = Some(2.0);
    first.workspace_name = Some("2".into());
    let mut second = geometry(700.0, 420.0, 420.0, 260.0);
    second.workspace_id = Some(5.0);
    second.workspace_name = Some("5".into());
    let saved = vec![
        PlacementWindow::new("files-1", "files-1", first),
        PlacementWindow::new("files-2", "files-2", second),
    ];
    let config = PlacementConfig::new("io.Astal.files", "files-restore");
    let mut tracker = PlacementTracker::new(config.clone());
    let context = PlacementContext::from_outputs_and_hypr(&[], &mut hypr);
    let plan = tracker.restore_begin(saved.clone(), true, &mut hypr, &context);
    assert_eq!(plan, saved);
    assert_eq!(hypr.eval.len(), 2);
    assert_ne!(hypr.eval[0], hypr.eval[1]);
    let first_rule = hypr.eval[0].clone();
    assert!(
        first_rule
            .contains("match = { class = \"^io\\\\.Astal\\\\.files$\", title = \"^files-1$\" }")
    );
    assert!(
        first_rule.contains("workspace = \"2 silent\", move = { 40, 60 }, size = { 500, 300 }")
    );
    assert!(!first_rule.contains("name = \"files-restore-0\""));
    let second_rule = hypr.eval[1].clone();
    assert!(second_rule.contains("title = \"^files-2$\""));
    assert!(
        second_rule.contains("workspace = \"5 silent\", move = { 700, 420 }, size = { 420, 260 }")
    );
    assert_eq!(
        tracker
            .resolved_placement("files-1")
            .unwrap()
            .geometry
            .workspace_id,
        Some(2.0)
    );
    assert_eq!(
        tracker
            .resolved_placement("files-2")
            .unwrap()
            .geometry
            .workspace_id,
        Some(5.0)
    );
    assert!(
        !tracker
            .resolved_placement("files-1")
            .unwrap()
            .clamped_workspace
    );
    assert!(
        !tracker
            .resolved_placement("files-2")
            .unwrap()
            .clamped_workspace
    );

    let mut second_tracker = PlacementTracker::new(config);
    let _ = second_tracker.restore_begin(saved, true, &mut hypr, &context);
    assert_eq!(hypr.eval.len(), 4);
    assert_ne!(
        hypr.eval[2], first_rule,
        "a later restore registers fresh unique rule names"
    );
    assert_ne!(hypr.eval[2], hypr.eval[0]);
}

#[test]
fn unnamed_runtime_outputs_keep_a_fitting_saved_output_rect() {
    let mut saved = geometry(100.0, 120.0, 300.0, 200.0);
    saved.output_name = Some("eDP-1".into());
    let context = PlacementContext {
        outputs: vec![PlacementOutput {
            name: None,
            description: None,
            x: 0.0,
            y: 0.0,
            w: 1440.0,
            h: 900.0,
            primary: true,
        }],
        workspaces: Vec::new(),
        current_workspace: None,
    };
    let resolved = resolve_placement(&saved, &context);
    assert!(!resolved.clamped_output);
    assert_eq!(resolved.geometry.x, 100.0);
    assert_eq!(resolved.geometry.y, 120.0);
}
