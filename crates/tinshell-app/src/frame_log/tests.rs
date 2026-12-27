use super::*;
use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};

use tinshell_paths::MapEnv;
use tinshell_window::{Layer, LayerSurfaceSpec};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn scratch_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "tinshell-frame-log-{}-{n}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn dev_paths(dir: &Path) -> Paths {
    Paths::resolve(
        &MapEnv::new()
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
            ),
    )
    .unwrap()
}

#[test]
fn parses_default_floor_cap_and_prefix_arguments() {
    let default = parse_frame_request(&[]).unwrap();
    assert_eq!(default.seconds, DEFAULT_SECONDS);
    assert_eq!(default.prefix, "");
    let decimal = parse_frame_request(&["2.9".into(), "dock".into()]).unwrap();
    assert_eq!(decimal.seconds, 2);
    assert_eq!(decimal.prefix, "dock");
    let capped = parse_frame_request(&["999".into()]).unwrap();
    assert_eq!(capped.seconds, MAX_SECONDS);
    for bad in ["0", "-1", "nan", "inf", "x", ""] {
        assert!(
            parse_frame_request(&[bad.into()]).is_err(),
            "should reject {bad}"
        );
    }
}

#[test]
fn window_labels_follow_namespace_app_id_then_title() {
    let layer = WindowSpec::layer(LayerSurfaceSpec::new("dock-pill", Layer::Top));
    assert_eq!(window_label(&layer), "dock-pill");
    let xdg = WindowSpec::xdg(
        "io.Astal.notes",
        "note",
        tinshell_window::WindowSizeRules::pinned(100, 100),
    );
    assert_eq!(window_label(&xdg), "io.Astal.notes");
    let titled = WindowSpec::xdg(
        "",
        "Untitled",
        tinshell_window::WindowSizeRules::pinned(100, 100),
    );
    assert_eq!(window_label(&titled), "Untitled");
}

#[test]
fn stats_compute_percentiles_fps_and_missed_deadlines() {
    let stats = compute_stats(&[10_000, 20_000, 30_000], Duration::from_millis(1_000)).unwrap();
    assert_eq!(stats.frames, 3);
    assert!((stats.fps - 3.0).abs() < f64::EPSILON);
    assert!((stats.mean_ms - 20.0).abs() < f64::EPSILON);
    assert!((stats.p50_ms - 20.0).abs() < f64::EPSILON);
    assert!((stats.p95_ms - 30.0).abs() < f64::EPSILON);
    assert!((stats.worst_ms - 30.0).abs() < f64::EPSILON);
    assert!((stats.best_ms - 10.0).abs() < f64::EPSILON);
    assert_eq!(stats.missed_60hz, 1);
    assert_eq!(stats.missed_30hz, 0);
    assert!(compute_stats(&[], Duration::from_secs(1)).is_none());

    let boundary =
        compute_stats(&[25_050, 25_051, 50_100, 50_101], Duration::from_secs(1)).unwrap();
    assert_eq!(boundary.missed_60hz, 3);
    assert_eq!(boundary.missed_30hz, 1);

    let ten: Vec<u64> = (1..=10).map(|value| value * 1_000).collect();
    let stats = compute_stats(&ten, Duration::from_secs(1)).unwrap();
    assert!((stats.p50_ms - 6.0).abs() < f64::EPSILON);
    assert!((stats.p95_ms - 10.0).abs() < f64::EPSILON);
}

#[test]
fn recorder_ignores_first_frame_and_flags_stalled_interval() {
    let mut recorder = FrameRecorder::default();
    let start = Instant::now();
    assert_eq!(recorder.record(start), FrameRecord::First);
    assert_eq!(
        recorder.record(start + Duration::from_millis(20)),
        FrameRecord::Interval(20_000)
    );
    assert_eq!(
        recorder.record(start + Duration::from_millis(20)),
        FrameRecord::Skipped
    );
    assert_eq!(
        recorder.record(start + Duration::from_millis(2_000)),
        FrameRecord::Stalled(1_980_000)
    );
    assert_eq!(recorder.intervals_us(), &[20_000, 1_980_000]);
}

#[test]
fn timestamp_uses_local_offset_and_utc_shape() {
    assert_eq!(
        format_iso_local(1_700_000_000, 0),
        "2023-11-14T22:13:20+0000"
    );
    assert_eq!(
        format_iso_local(1_700_000_000, -18_000),
        "2023-11-14T17:13:20-0500"
    );
    assert_eq!(
        format_iso_local(1_700_000_000, 19_800),
        "2023-11-15T03:43:20+0530"
    );
}

#[test]
fn tsv_appends_header_then_rows_atomically() {
    let dir = scratch_dir("tsv");
    let path = dir.join("nested/frame-runs.tsv");
    let stats = compute_stats(&[20_000], Duration::from_secs(1)).unwrap();
    let row = format_row("2023-11-14T22:13:20+0000", "dock-pill", 5, &stats);
    append_tsv(&path, &row).unwrap();
    append_tsv(&path, "row-two").unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text, format!("{RESULTS_HEADER}\n{row}\nrow-two\n"));
    assert_eq!(
        text.lines().next().unwrap().split('\t').count(),
        11,
        "header columns"
    );
    let entries: Vec<String> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["frame-runs.tsv".to_string()]);
    fs::write(&path, "  \n").unwrap();
    append_tsv(&path, "fresh-row").unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{RESULTS_HEADER}\nfresh-row\n")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn results_path_follows_production_and_isolated_dev_state_dirs() {
    let dir = scratch_dir("paths");
    let production = Paths::resolve(
        &MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy()),
    )
    .unwrap();
    assert_eq!(
        results_path(&production),
        dir.join("home/.local/state/tinshell/frame-runs.tsv")
    );
    let dev = dev_paths(&dir);
    assert_eq!(
        results_path(&dev),
        dir.join("state/tinshell/frame-runs.tsv")
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reports_include_v1_fields_and_write_failure_note() {
    let stats = compute_stats(&[20_000, 30_000], Duration::from_secs(2)).unwrap();
    let report = report_with_stats(
        "dock-pill",
        Duration::from_secs(2),
        &stats,
        None,
        Path::new("/state/frame-runs.tsv"),
        true,
    );
    assert!(report.contains("window: dock-pill"));
    assert!(report.contains("frames: 2 over 2.0s  →  1.0 fps sustained"));
    assert!(
        report.contains("intervals (ms): mean 25.0  p50 30.0  p95 30.0  worst 30.0  best 20.0")
    );
    assert!(report.contains("missed deadlines: 1 past 1.5x60Hz, 0 past 1.5x30Hz"));
    assert!(report.contains("logged to /state/frame-runs.tsv"));
    let failed = report_with_stats(
        "dock-pill",
        Duration::from_secs(2),
        &stats,
        Some("stopped early: a frame took 1600.0 ms"),
        Path::new("/state/frame-runs.tsv"),
        false,
    );
    assert!(failed.contains("note: stopped early: a frame took 1600.0 ms"));
    assert!(failed.contains("note: could not write /state/frame-runs.tsv"));
    assert!(
        report_no_frames("dock-pill", Duration::from_millis(500), NO_FRAME_NOTE)
            .contains("frames: none in 0.5s")
    );
}

#[test]
fn frame_period_follows_output_refresh_and_defaults_to_60hz() {
    assert_eq!(frame_period(&[]), Duration::from_nanos(16_666_666));
    let output = OutputInfo {
        refresh_mhz: 120_000,
        ..OutputInfo::default()
    };
    assert_eq!(frame_period(&[output]), Duration::from_nanos(8_333_333));
}
