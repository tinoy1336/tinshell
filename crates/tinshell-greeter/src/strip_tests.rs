use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tinshell_app::{AppEnv, AppIdentity};
use tinshell_applets::domains::Domain;
use tinshell_applets::{Backend, BackendUpdate};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::*;
use tinshell_test_support::ShortTempDir;

fn test_env() -> (AppEnv, ShortTempDir) {
    let dir = ShortTempDir::new("gstrip");
    let map = tinshell_paths::MapEnv::new()
        .with("HOME", dir.join("home").to_string_lossy())
        .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
        .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
        .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
        .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
        .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
        .with("TINSHELL_DEV", "1")
        .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
        .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
        .with("TINSHELL_GREETER_DIR", dir.join("greeter").to_string_lossy())
        .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
        .with("TINSHELL_CRASH_LOG", dir.join("crash.log").to_string_lossy())
        .with(
            "TINSHELL_APPLETS_SOCKET",
            dir.join("applets.sock").to_string_lossy(),
        );
    let paths = tinshell_paths::Paths::resolve(&map).unwrap();
    let env = AppEnv {
        identity: AppIdentity::development("greeter", "greeter"),
        paths,
    };
    (env, dir)
}

fn default_applets() -> Vec<String> {
    DEFAULT_GREETER_APPLETS
        .iter()
        .map(|name| (*name).to_string())
        .collect()
}

struct FakeBattery {
    percentage: f64,
    threshold: Option<f64>,
}
impl Domain for FakeBattery {
    fn name(&self) -> &'static str {
        "battery"
    }
    fn members(&self) -> &'static [&'static str] {
        &[
            "batteryState",
            "chargeThresholdStore.reload",
            "chargeThresholdStore.get",
            "chargeThresholdStore.set",
        ]
    }
    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        Ok(match member {
            "batteryState" => json!({
                "percentage": self.percentage,
                "status": "Discharging",
                "wattage": 4.5
            }),
            "chargeThresholdStore.reload" => Value::Null,
            "chargeThresholdStore.get" => self.threshold.map(Value::from).unwrap_or(Value::Null),
            "chargeThresholdStore.set" => {
                self.threshold = args.get(1).and_then(Value::as_f64);
                Value::Bool(true)
            }
            _ => Value::Null,
        })
    }
}

struct FakeFs {
    threshold: Option<String>,
    write_ok: bool,
}
impl Domain for FakeFs {
    fn name(&self) -> &'static str {
        "fs"
    }
    fn members(&self) -> &'static [&'static str] {
        &[
            "readFileAsync",
            "writeFileAsync",
            "readUserFileAsync",
            "writeUserFileAsync",
        ]
    }
    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        Ok(match member {
            "readFileAsync" => Value::String(self.threshold.clone().unwrap_or_default()),
            "writeFileAsync" => Value::Bool(self.write_ok),
            "readUserFileAsync" => json!({"ok": false, "contents": ""}),
            "writeUserFileAsync" => Value::Bool(false),
            _ => Value::Null,
        })
    }
}

struct FakeBrightness {
    screen: f64,
    write_error: Option<String>,
    writes: Arc<Mutex<Vec<f64>>>,
}
impl Domain for FakeBrightness {
    fn name(&self) -> &'static str {
        "brightness"
    }
    fn members(&self) -> &'static [&'static str] {
        &["brightnessState", "setScreenBrightness"]
    }
    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "brightnessState" => Ok(json!({"screen": self.screen})),
            "setScreenBrightness" => {
                let value = args.first().and_then(Value::as_f64).unwrap_or(0.0);
                self.writes.lock().unwrap().push(value);
                if let Some(message) = &self.write_error {
                    Err(AppletError {
                        kind: AppletErrorKind::CallFailed,
                        message: message.clone(),
                    })
                } else {
                    self.screen = value;
                    Ok(Value::Null)
                }
            }
            other => Err(AppletError {
                kind: AppletErrorKind::UnknownPath,
                message: format!("unknown {other}"),
            }),
        }
    }
}

struct FakeCpu;
impl Domain for FakeCpu {
    fn name(&self) -> &'static str {
        "cpu"
    }
    fn members(&self) -> &'static [&'static str] {
        &["cpuUtilization", "ramUtilization", "cpuTemperature"]
    }
    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        Ok(match member {
            "cpuUtilization" => json!(25),
            "ramUtilization" => json!(40),
            "cpuTemperature" => json!(55),
            _ => Value::Null,
        })
    }
}

struct FakeSystem;
impl Domain for FakeSystem {
    fn name(&self) -> &'static str {
        "system"
    }
    fn members(&self) -> &'static [&'static str] {
        &["systemTick", "systemUptime", "gpuColour", "gpuTelemetry"]
    }
    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        Ok(match member {
            "systemTick" => json!({"gpuStatus": null}),
            "systemUptime" => json!(3600),
            "gpuColour" => json!("none"),
            "gpuTelemetry" => {
                json!({"status": null, "usagePct": null, "vramPct": null})
            }
            _ => Value::Null,
        })
    }
}

struct FakeVolume {
    available: bool,
    calls: Arc<AtomicUsize>,
}
impl Domain for FakeVolume {
    fn name(&self) -> &'static str {
        "volume"
    }
    fn members(&self) -> &'static [&'static str] {
        &["volumeState", "sinkReady", "setVolume", "setMuted"]
    }
    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(match member {
            "volumeState" => json!({
                "available": self.available,
                "volume": 42,
                "muted": false,
                "kind": "speaker"
            }),
            "sinkReady" => json!(self.available),
            "setVolume" | "setMuted" => Value::Null,
            _ => Value::Null,
        })
    }
}

struct FakeMpris {
    player: Arc<Mutex<Option<Value>>>,
    action_error: Option<String>,
}
impl Domain for FakeMpris {
    fn name(&self) -> &'static str {
        "mpris"
    }
    fn members(&self) -> &'static [&'static str] {
        &["mprisState", "playPause", "next", "previous"]
    }
    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        if member == "mprisState" {
            let state = self.player.lock().unwrap().clone();
            return match state {
                Some(value) => Ok(json!({"event": [value]})),
                None => Ok(json!({"event": [{
                    "noPlayer": true,
                    "playing": false,
                    "player": "",
                    "title": "",
                    "artist": "",
                    "positionUs": 0,
                    "lengthUs": 0,
                    "sampledAtUs": 1
                }]})),
            };
        }
        if let Some(message) = &self.action_error {
            return Err(AppletError {
                kind: AppletErrorKind::Denied,
                message: message.clone(),
            });
        }
        Ok(Value::Null)
    }
}

struct FakePower {
    error: Option<String>,
    actions: Arc<Mutex<Vec<String>>>,
}
impl Domain for FakePower {
    fn name(&self) -> &'static str {
        "power"
    }
    fn members(&self) -> &'static [&'static str] {
        &["executePowerAction", "isInhibitActive", "restoreInhibitState"]
    }
    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "executePowerAction" => {
                if let Some(action) = args.first().and_then(Value::as_str) {
                    self.actions.lock().unwrap().push(action.to_string());
                }
                match &self.error {
                    Some(message) => Err(AppletError {
                        kind: AppletErrorKind::CallFailed,
                        message: message.clone(),
                    }),
                    None => Ok(Value::Null),
                }
            }
            "isInhibitActive" => Ok(json!(false)),
            _ => Ok(Value::Null),
        }
    }
}

struct FakePowerProfile {
    profile: String,
    write_error: Option<String>,
}
impl Domain for FakePowerProfile {
    fn name(&self) -> &'static str {
        "power-profile"
    }
    fn members(&self) -> &'static [&'static str] {
        &[
            "profileStore.path",
            "profileStore.get",
            "profileStore.ready",
            "profileStore.set",
            "profileStore.reload",
            "profileStore.dump",
            "readProfile",
            "writeProfile",
            "onProfileChanged",
        ]
    }
    fn call(&mut self, member: &str, _args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "readProfile" => Ok(json!(self.profile)),
            "profileStore.get" => Ok(json!(false)),
            "profileStore.set" | "profileStore.reload" | "profileStore.ready" => Ok(Value::Null),
            "writeProfile" => match &self.write_error {
                Some(message) => Err(AppletError {
                    kind: AppletErrorKind::CallFailed,
                    message: message.clone(),
                }),
                None => Ok(Value::Null),
            },
            _ => Ok(Value::Null),
        }
    }
}

fn install_fakes(
    backend: &mut Backend,
    brightness_writes: Arc<Mutex<Vec<f64>>>,
    power_actions: Arc<Mutex<Vec<String>>>,
) {
    backend.register_domain(Box::new(FakeBattery {
        percentage: 46.0,
        threshold: Some(60.0),
    }));
    backend.register_domain(Box::new(FakeFs {
        threshold: Some("50\n".to_string()),
        write_ok: true,
    }));
    backend.register_domain(Box::new(FakeBrightness {
        screen: 70.0,
        write_error: None,
        writes: brightness_writes,
    }));
    backend.register_domain(Box::new(FakeCpu));
    backend.register_domain(Box::new(FakeSystem));
    backend.register_domain(Box::new(FakeVolume {
        available: true,
        calls: Arc::new(AtomicUsize::new(0)),
    }));
    backend.register_domain(Box::new(FakeMpris {
        player: Arc::new(Mutex::new(None)),
        action_error: None,
    }));
    backend.register_domain(Box::new(FakePower {
        error: None,
        actions: power_actions,
    }));
    backend.register_domain(Box::new(FakePowerProfile {
        profile: "balanced".to_string(),
        write_error: None,
    }));
}

fn fake_strip(env: &AppEnv, writes: Arc<Mutex<Vec<f64>>>, actions: Arc<Mutex<Vec<String>>>) -> StripHost {
    let mut strip = StripHost::new(
        env,
        RunMode::Login,
        DockConfig::default(),
        &default_applets(),
        8.0,
        (1440.0, 900.0),
    );
    install_fakes(&mut strip.engine.backend, writes, actions);
    strip.tick(1_000);
    strip
}

#[test]
fn greeter_applet_subset_filters_unknown_and_reorders_from_config() {
    let defaults = greeter_applets(&[]);
    assert_eq!(
        defaults,
        vec!["battery", "performance", "media", "volume", "brightness", "power"]
    );
    let custom: Vec<String> = ["power", "wifi", "volume", "clock", "battery"]
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    assert_eq!(
        greeter_applets(&custom),
        vec!["power", "volume", "battery"]
    );
    assert_eq!(MOUNTED_APPLETS.len(), 6);
}

#[test]
fn login_backend_denies_session_audio_and_owner_files() {
    let (env, _dir) = test_env();
    let mut backend = greeter_backend(&env, RunMode::Login);
    let volume = backend.call("volume", "volumeState", &[]);
    match volume {
        tinshell_ipc::applets::AppletEnvelope::Ok(value) => {
            assert_eq!(value["available"], json!(false));
        }
        other => panic!("expected no-sink state, got {other:?}"),
    }
    let denied = backend.call("volume", "setVolume", &[json!(50)]);
    match denied {
        tinshell_ipc::applets::AppletEnvelope::Error(error) => {
            assert_eq!(error.kind, AppletErrorKind::Denied);
        }
        other => panic!("expected denied setVolume, got {other:?}"),
    }
    let user_file = backend.call("fs", "readUserFileAsync", &[json!("/etc/passwd")]);
    match user_file {
        tinshell_ipc::applets::AppletEnvelope::Ok(value) => {
            assert_eq!(value, json!({"ok": false, "contents": ""}));
        }
        other => panic!("expected refusal, got {other:?}"),
    }
}

#[test]
fn strip_visibility_gates_samples_and_follows_media_with_power_kept() {
    let (env, _dir) = test_env();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let actions = Arc::new(Mutex::new(Vec::new()));
    let mut strip = fake_strip(&env, writes, actions);
    let visible = strip.visible_names();
    assert_eq!(
        visible,
        vec!["battery", "performance", "brightness", "power"]
    );
    assert!(!visible.iter().any(|name| name == "media"));
    assert!(!visible.iter().any(|name| name == "volume"));

    let player = json!({
        "noPlayer": false,
        "playing": true,
        "player": "mpv",
        "title": "Track",
        "artist": "Artist",
        "positionUs": 10_000_000,
        "lengthUs": 40_000_000,
        "sampledAtUs": 1
    });
    strip.engine.backend.register_domain(Box::new(FakeMpris {
        player: Arc::new(Mutex::new(Some(player))),
        action_error: None,
    }));
    strip.poll(2_000);
    for step in 1..=60u64 {
        strip.tick(2_000 + step * 16);
    }
    let visible = strip.visible_names();
    assert!(visible.contains(&"media".to_string()));
    assert!(visible.contains(&"volume".to_string()));
    let media_pos = visible.iter().position(|n| n == "media").unwrap();
    let volume_pos = visible.iter().position(|n| n == "volume").unwrap();
    assert_eq!(volume_pos, media_pos + 1);

    strip.engine.backend.register_domain(Box::new(FakeMpris {
        player: Arc::new(Mutex::new(None)),
        action_error: None,
    }));
    strip.poll(3_000);
    for step in 1..=120u64 {
        strip.tick(3_000 + step * 16);
    }
    let visible = strip.visible_names();
    assert!(!visible.contains(&"media".to_string()));
    assert!(!visible.contains(&"volume".to_string()));
    assert!(visible.contains(&"power".to_string()));
}

#[test]
fn strip_media_stays_visible_across_skip_gap_and_hides_after_grace() {
    let (env, _dir) = test_env();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let actions = Arc::new(Mutex::new(Vec::new()));
    let mut strip = fake_strip(&env, writes, actions);
    let track = |title: &str| {
        json!({
            "noPlayer": false,
            "playing": true,
            "player": "mpv",
            "title": title,
            "artist": "Artist",
            "positionUs": 10_000_000,
            "lengthUs": 40_000_000,
            "sampledAtUs": 1
        })
    };
    strip.engine.backend.register_domain(Box::new(FakeMpris {
        player: Arc::new(Mutex::new(Some(track("Track")))),
        action_error: None,
    }));
    strip.poll(2_000);
    strip.tick(2_500);
    assert!(strip.visible_names().contains(&"media".to_string()));

    strip.engine.backend.register_domain(Box::new(FakeMpris {
        player: Arc::new(Mutex::new(None)),
        action_error: None,
    }));
    strip.poll(3_000);
    strip.tick(3_500);
    assert!(strip.visible_names().contains(&"media".to_string()));

    strip.engine.backend.register_domain(Box::new(FakeMpris {
        player: Arc::new(Mutex::new(Some(track("Next")))),
        action_error: None,
    }));
    strip.poll(4_000);
    assert!(strip.engine.models.media.hide_deadline_ms.is_none());
    assert!(strip.visible_names().contains(&"media".to_string()));

    strip.engine.backend.register_domain(Box::new(FakeMpris {
        player: Arc::new(Mutex::new(None)),
        action_error: None,
    }));
    strip.poll(5_000);
    strip.tick(5_999);
    assert!(strip.visible_names().contains(&"media".to_string()));
    strip.tick(6_000);
    assert!(strip.engine.models.media.hidden);
    assert!(strip.engine.models.media.no_player);
    for step in 1..=40u64 {
        strip.tick(6_000 + step * 16);
    }
    let visible = strip.visible_names();
    assert!(!visible.contains(&"media".to_string()));
    assert!(!visible.contains(&"volume".to_string()));
}

#[test]
fn strip_panel_animates_and_pointer_opens_brightness_drag() {
    let (env, _dir) = test_env();
    let writes = Arc::new(Mutex::new(Vec::new()));
    let actions = Arc::new(Mutex::new(Vec::new()));
    let mut strip = fake_strip(&env, Arc::clone(&writes), actions);
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let (ox, oy) = strip.engine.origin();
    let entry = strip.engine.row.entry("brightness").unwrap().clone();
    let slot = entry.slot - strip.engine.router.band_start;
    let x = ox + slot + icon / 2.0;
    let y = oy + pill - icon + icon / 2.0;
    assert!(strip.pointer_press(x, y, false, 1_000));
    assert_eq!(strip.panel_name(), Some("brightness"));
    assert!(strip.pointer_release(x, y, 1_016));
    for _ in 0..25 {
        strip.tick(strip.now_ms() + 16);
    }
    assert!(strip.engine.live.panel.growth > 0.9);
    let geometry = tinshell_dock::layout::dock_geometry("bottom-middle", &config.layout);
    let start_y =
        oy + tinshell_dock::panels::value_to_icon_centre_y(&config, &geometry, 70.0, 0.0, 100.0);
    let target_y =
        oy + tinshell_dock::panels::value_to_icon_centre_y(&config, &geometry, 40.0, 0.0, 100.0);
    let now = strip.now_ms();
    assert!(strip.pointer_press(x, start_y, false, now));
    strip.pointer_move(x, target_y - 50.0, now + 16);
    strip.pointer_move(x, target_y, now + 32);
    assert!(strip.pointer_release(x, target_y, now + 48));
    assert!(!writes.lock().unwrap().is_empty());
    let target = *writes.lock().unwrap().last().unwrap();
    assert!(target < 70.0, "dragged brightness target {target}");
}

#[test]
fn brightness_error_rolls_back_instead_of_lying() {
    let (env, _dir) = test_env();
    let mut strip = StripHost::new(
        &env,
        RunMode::Login,
        DockConfig::default(),
        &default_applets(),
        8.0,
        (1440.0, 900.0),
    );
    let writes = Arc::new(Mutex::new(Vec::new()));
    install_fakes(&mut strip.engine.backend, writes, Arc::new(Mutex::new(Vec::new())));
    strip.engine.backend.register_domain(Box::new(FakeBrightness {
        screen: 70.0,
        write_error: Some("Permission denied".to_string()),
        writes: Arc::new(Mutex::new(Vec::new())),
    }));
    strip.tick(1_000);
    let before = strip.engine.live.applet("brightness").unwrap().reading;
    strip.engine.commit_live_continuous("brightness", 25.0, 1_000);
    let after = strip.engine.live.applet("brightness").unwrap().reading;
    assert_eq!(after, before);
    assert!(
        strip
            .last_error()
            .is_some_and(|message| message.contains("Permission denied"))
    );
}

#[test]
fn power_action_error_is_reported() {
    let (env, _dir) = test_env();
    let actions = Arc::new(Mutex::new(Vec::new()));
    let mut strip = StripHost::new(
        &env,
        RunMode::Login,
        DockConfig::default(),
        &default_applets(),
        8.0,
        (1440.0, 900.0),
    );
    install_fakes(
        &mut strip.engine.backend,
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
    );
    strip.engine.backend.register_domain(Box::new(FakePower {
        error: Some("Access denied".to_string()),
        actions: Arc::clone(&actions),
    }));
    strip.tick(1_000);
    let config = DockConfig::default();
    let icon = config.layout.icon_size;
    let pill = config.layout.pill_height;
    let geometry = tinshell_dock::layout::dock_geometry("bottom-middle", &config.layout);
    let (ox, oy) = strip.engine.origin();
    let entry = strip.engine.row.entry("power").unwrap().clone();
    let slot = entry.slot - strip.engine.router.band_start;
    let x = ox + slot + icon / 2.0;
    let y = oy + pill - icon + icon / 2.0;
    assert!(strip.pointer_press(x, y, false, 1_000));
    assert_eq!(strip.panel_name(), Some("power"));
    let shutdown_y =
        oy + tinshell_dock::panels::value_to_icon_centre_y(&config, &geometry, 3.0, 0.0, 3.0);
    strip.pointer_press(x, shutdown_y, false, 1_016);
    strip.pointer_release(x, shutdown_y, 1_032);
    for step in 1..=15 {
        strip.tick(1_032 + step * 16);
    }
    assert_eq!(actions.lock().unwrap().as_slice(), ["shutdown"]);
    assert!(
        strip
            .last_error()
            .is_some_and(|message| message.contains("Access denied"))
    );
}

#[test]
fn engine_applies_backend_update_values() {
    let (env, _dir) = test_env();
    let mut strip = fake_strip(
        &env,
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
    );
    let update = BackendUpdate::new(
        "battery",
        "batteryState",
        json!({"percentage": 33, "status": "Discharging", "wattage": null}),
    );
    assert!(strip.engine.apply_backend_update(&update, 1_000));
    let sample = strip
        .engine
        .samples
        .get("battery")
        .and_then(|sample| sample.visual.as_ref())
        .expect("battery sample");
    match sample {
        tinshell_dock::render::LiveVisual::Battery(battery) => {
            assert_eq!(battery.percentage, 33.0);
        }
        _ => panic!("expected battery sample"),
    }
}

#[test]
fn scoped_brightness_reports_writer_results() {
    use std::sync::atomic::AtomicBool;
    use tinshell_applets::domains::brightness::ScopedBrightnessDomain;

    let dir = ShortTempDir::new("bright-scope");
    let root = dir.join("backlight");
    let device = root.join("amdgpu_bl1");
    std::fs::create_dir_all(&device).unwrap();
    std::fs::write(device.join("max_brightness"), "100").unwrap();
    std::fs::write(device.join("brightness"), "70").unwrap();
    let root_text = root.to_string_lossy().to_string();
    let root_for_domain = root_text.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_writer = Arc::clone(&calls);
    let mut denied = ScopedBrightnessDomain::with_root_writer(&root_for_domain, move |_, _| {
        calls_for_writer.fetch_add(1, Ordering::SeqCst);
        Err("not permitted".to_string())
    });
    let state = denied.call("brightnessState", &[]).unwrap();
    assert_eq!(state["screen"], json!(70));
    let error = denied
        .call("setScreenBrightness", &[json!(40)])
        .unwrap_err();
    assert_eq!(error.kind, AppletErrorKind::CallFailed);
    assert!(error.message.contains("not permitted"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    let wrote = Arc::new(AtomicBool::new(false));
    let wrote_for_writer = Arc::clone(&wrote);
    let mut allowed = ScopedBrightnessDomain::with_root_writer(&root_text, move |_, _| {
        wrote_for_writer.store(true, Ordering::SeqCst);
        Ok(())
    });
    allowed.call("setScreenBrightness", &[json!(40)]).unwrap();
    assert!(wrote.load(Ordering::SeqCst));
}

struct FailingPower;
impl tinshell_applets::domains::power::PowerProvider for FailingPower {
    fn acquire_inhibit(&mut self) -> Result<u32, String> {
        Err("no session".to_string())
    }
    fn release_inhibit(&mut self, _handle: u32) {}
    fn run_session_command(
        &mut self,
        _action: tinshell_applets::domains::power::PowerAction,
    ) -> Result<(), String> {
        Err("no session".to_string())
    }
    fn spawn_action(&mut self, _action: tinshell_applets::domains::power::PowerAction) {}
    fn run_action(
        &mut self,
        _action: tinshell_applets::domains::power::PowerAction,
    ) -> Result<(), String> {
        Err("polkit denied".to_string())
    }
}

#[test]
fn step_action_result_surfaces_power_and_profile_refusals() {
    use tinshell_dock::applet_live::{LiveModels, execute_step_action_result};
    use tinshell_dock::runner::SystemRunner;

    let dir = ShortTempDir::new("step-err");
    let external: Arc<dyn tinshell_dock::runner::ExternalRunner> = Arc::new(SystemRunner);
    let mut backend = Backend::empty();
    backend.register_domain(Box::new(tinshell_applets::domains::power::PowerDomain::with_provider(
        Box::new(FailingPower),
        dir.join("power.json"),
    )));
    backend.register_domain(Box::new(FakePowerProfile {
        profile: "balanced".to_string(),
        write_error: Some("daemon refused".to_string()),
    }));
    let mut models = LiveModels::new();
    let config = DockConfig::default();
    let power = execute_step_action_result(&mut StepActionCtx {
        backend: &mut backend,
        models: &mut models,
        config: &config,
        key: "power",
        step: 2,
        now_ms: 1_000,
        external: &external,
        home: &dir.path,
    })
    .unwrap_err();
    assert!(power.contains("polkit denied"), "{power}");
    let profile = execute_step_action_result(&mut StepActionCtx {
        backend: &mut backend,
        models: &mut models,
        config: &config,
        key: "performance",
        step: 2,
        now_ms: 1_000,
        external: &external,
        home: &dir.path,
    })
    .unwrap_err();
    assert!(profile.contains("daemon refused"), "{profile}");
    assert_eq!(models.performance.profile, "balanced");
}
