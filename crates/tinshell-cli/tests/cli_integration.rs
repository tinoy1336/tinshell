use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use tinshell_ipc::protocol::{Call, Reply};
use tinshell_ipc::{Request, send_call, send_request};

static COUNTER: AtomicU32 = AtomicU32::new(0);

const HOST: &str = env!("CARGO_BIN_EXE_tinshell-host");
const MODE: &str = env!("CARGO_BIN_EXE_tinshell-mode");
const ROUTE: &str = env!("CARGO_BIN_EXE_tinshell-route");
const BOOT: &str = env!("CARGO_BIN_EXE_tinshell-boot");
const GREETER: &str = env!("CARGO_BIN_EXE_tinshell-greeter");
const RULES: &str = env!("CARGO_BIN_EXE_tinshell-rules");
const PALETTE: &str = env!("CARGO_BIN_EXE_tinshell-palette");
const EMOJI: &str = env!("CARGO_BIN_EXE_tinshell-emoji");

struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = PathBuf::from("/tmp/clare-scratch")
            .join(format!("it-{name}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(dir.join("run")).unwrap();
        fs::create_dir_all(dir.join("runroot")).unwrap();
        Self { dir }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.join(relative)
    }

    fn runtime_dir(&self) -> PathBuf {
        self.dir.join("run/tinshell")
    }

    fn socket(&self, instance: &str) -> PathBuf {
        self.runtime_dir()
            .join(format!("v2-instance-{instance}.sock"))
    }

    fn claim(&self, app: &str) -> PathBuf {
        self.runtime_dir().join(format!("v2-restore-claim-{app}"))
    }

    fn loaded_memory(&self, instance: &str) -> PathBuf {
        self.runtime_dir()
            .join(format!("v2-lazy-loaded-{instance}.json"))
    }

    fn env_pairs(&self) -> Vec<(String, String)> {
        let dir = &self.dir;
        [
            ("HOME", dir.join("home")),
            ("XDG_CONFIG_HOME", dir.join("config")),
            ("XDG_STATE_HOME", dir.join("state")),
            ("XDG_DATA_HOME", dir.join("data")),
            ("XDG_CACHE_HOME", dir.join("cache")),
            ("XDG_RUNTIME_DIR", dir.join("run")),
            ("TINSHELL_DEV", PathBuf::from("1")),
            ("TINSHELL_VAR_DIR", dir.join("var")),
            ("TINSHELL_RUN_DIR", dir.join("runroot")),
            ("TINSHELL_GREETER_DIR", dir.join("greeter")),
            ("TINSHELL_SPLASH_DIR", dir.join("splash")),
            ("TINSHELL_CRASH_LOG", dir.join("crash.log")),
            ("TINSHELL_ROUTE_LOCK_DIR", dir.join("locks")),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value.to_string_lossy().into_owned()))
        .collect()
    }

    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        for (key, value) in self.env_pairs() {
            command.env(key, value);
        }
        command
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        self.command(program)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

struct HostGuard {
    child: Child,
    socket: PathBuf,
}

impl HostGuard {
    fn stop(&mut self) {
        let _ = send_call(&self.socket, 99, Call::Quit);
        wait_child(&mut self.child, Duration::from_secs(3));
    }
}

impl Drop for HostGuard {
    fn drop(&mut self) {
        let _ = send_call(&self.socket, 98, Call::Quit);
        if wait_child(&mut self.child, Duration::from_millis(500)).is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn wait_child(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(Some(status)) = child.try_wait() {
            return Some(status);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

fn wait_live(socket: &Path) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline {
        if send_call(socket, 1, Call::ListNamespaces).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    panic!("socket did not become live: {}", socket.display());
}

fn spawn_internal(scratch: &Scratch, set: &str, name: &str) -> HostGuard {
    let mut command = scratch.command(HOST);
    command
        .args(["internal-serve", "--set", set, "--name", name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.spawn().unwrap();
    let socket = scratch.socket(name);
    wait_live(&socket);
    HostGuard { child, socket }
}

fn invoke(socket: &Path, argv: &[&str]) -> Reply {
    let request = Request::new(
        7,
        Call::Invoke {
            argv: argv.iter().map(|token| (*token).to_string()).collect(),
        },
    );
    send_request(socket, &request).unwrap().reply
}

fn namespace_list(socket: &Path) -> Vec<String> {
    let response = send_call(socket, 2, Call::ListNamespaces).unwrap();
    match response.reply {
        Reply::Json { value } => value
            .get("namespaces")
            .and_then(serde_json::Value::as_array)
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_string())
            .collect(),
        other => panic!("unexpected reply {other:?}"),
    }
}

fn loaded_list(socket: &Path) -> Vec<String> {
    let response = send_call(socket, 3, Call::LazyStatus).unwrap();
    match response.reply {
        Reply::Json { value } => value
            .get("loaded")
            .and_then(serde_json::Value::as_array)
            .unwrap()
            .iter()
            .map(|item| item.as_str().unwrap().to_string())
            .collect(),
        other => panic!("unexpected reply {other:?}"),
    }
}

fn write_executable(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).unwrap();
}

#[test]
fn host_env_prints_session_block_without_gtk_or_bundle_vars() {
    let scratch = Scratch::new("env");
    let output = scratch.run(HOST, &["env"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("WAYLAND_DISPLAY=wayland-1\n"));
    assert!(stdout.contains("DISPLAY=:0\n"));
    assert!(stdout.contains("XDG_CURRENT_DESKTOP=Hyprland\n"));
    assert!(stdout.contains("DESKTOP_SESSION=/usr/share/wayland-sessions/hyprland.desktop\n"));
    assert!(stdout.contains("__EGL_VENDOR_LIBRARY_FILENAMES="));
    assert!(stdout.contains("VK_ICD_FILENAMES="));
    assert!(!stdout.contains("GSK_RENDERER"));
    assert!(!stdout.contains("TINSHELL_HOST_ENTRY"));
    assert!(!stdout.contains("TINSHELL_BUNDLE"));
}

#[test]
fn route_forwards_tokens_and_maps_exit_codes() {
    let scratch = Scratch::new("route-live");
    let mut host = spawn_internal(&scratch, "notes", "notes");
    let map = scratch.path("map.conf");
    fs::write(&map, "notes=notes\ndock=shell,dock\n").unwrap();
    let map_arg = map.to_string_lossy().into_owned();

    let ping = scratch.run(ROUTE, &["--map", &map_arg, "--no-start", "notes", "ping"]);
    assert_eq!(ping.status.code(), Some(0), "{:?}", ping);
    assert_eq!(String::from_utf8_lossy(&ping.stdout), "pong\n");

    let config = scratch.run(
        ROUTE,
        &["--map", &map_arg, "--no-start", "notes", "config", "all"],
    );
    assert_eq!(config.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&config.stdout).starts_with('{'));

    let missing_command = scratch.run(ROUTE, &["--map", &map_arg, "notes"]);
    assert_eq!(missing_command.status.code(), Some(1));

    let error_reply = scratch.run(ROUTE, &["--map", &map_arg, "notes", "bogus"]);
    assert_eq!(error_reply.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&error_reply.stdout).starts_with("error:"));

    let no_start_miss = scratch.run(ROUTE, &["--map", &map_arg, "--no-start", "dock", "ping"]);
    assert_eq!(no_start_miss.status.code(), Some(2));

    let no_entry = scratch.run(ROUTE, &["--map", &map_arg, "bogus", "ping"]);
    assert_eq!(no_entry.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&no_entry.stderr).contains("no route-map entry"));

    host.stop();
}

#[test]
fn route_cold_starts_first_map_instance_through_host_binary() {
    let scratch = Scratch::new("route-cold");
    let bin_dir = scratch.path("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let script = "#!/bin/sh\nif [ \"$1\" = \"start\" ]; then\n  \"$REAL_HOST\" internal-serve --set notes --name notes >/dev/null 2>&1 < /dev/null &\n  exit 0\nfi\nexit 1\n";
    write_executable(&bin_dir.join("tinshell-host"), script);
    let map = scratch.path("map.conf");
    fs::write(&map, "notes=notes\n").unwrap();
    let map_arg = map.to_string_lossy().into_owned();
    let mut command = scratch.command(ROUTE);
    command
        .env("TINSHELL_BIN_DIR", &bin_dir)
        .env("REAL_HOST", HOST)
        .args(["--map", &map_arg, "notes", "ping"])
        .stdin(Stdio::null());
    let output = command.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "pong\n");
    let socket = scratch.socket("notes");
    let _ = send_call(&socket, 44, Call::Quit);
}

#[test]
fn host_lazy_apps_register_load_status_unload_and_quit() {
    let scratch = Scratch::new("lazy");
    let mut host = spawn_internal(&scratch, "promptd", "devhost");
    let namespaces = namespace_list(&host.socket);
    for expected in ["promptd", "notes", "files", "annotate", "media"] {
        assert!(namespaces.contains(&expected.to_string()), "{namespaces:?}");
    }
    assert!(loaded_list(&host.socket).is_empty());

    assert_eq!(
        invoke(&host.socket, &["notes", "ping"]),
        Reply::text("pong")
    );
    let loaded = loaded_list(&host.socket);
    assert_eq!(loaded, vec!["notes".to_string()]);
    let memory = scratch.loaded_memory("devhost");
    assert!(memory.exists());

    assert_eq!(
        invoke(&host.socket, &["notes", "quit"]),
        Reply::text("quitting")
    );
    assert!(loaded_list(&host.socket).is_empty());
    assert!(!scratch.claim("notes").exists());

    assert_eq!(invoke(&host.socket, &["lazy", "status"]), Reply::text(""));
    assert_eq!(
        invoke(&host.socket, &["promptd", "ping"]),
        Reply::text("pong")
    );

    assert_eq!(
        invoke(&host.socket, &["devhost", "quit"]),
        Reply::text("quitting")
    );
    let status = wait_child(&mut host.child, Duration::from_secs(3));
    assert!(status.is_some_and(|status| status.success()));
}

#[test]
fn lazy_restore_claim_arbitrates_between_instances() {
    let scratch = Scratch::new("claim");
    let note = scratch.path("note.md");
    fs::write(&note, b"hello\n").unwrap();
    let state_path = scratch.path("state/tinshell/apps/notes/state.json");
    fs::create_dir_all(state_path.parent().unwrap()).unwrap();
    let state = serde_json::json!({
        "version": 1,
        "notes": [{
            "path": note.to_string_lossy(),
            "ws": 1.0,
            "x": 0.0,
            "y": 0.0,
            "w": 250.0,
            "h": 250.0
        }]
    });
    fs::write(&state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    fs::create_dir_all(scratch.runtime_dir()).unwrap();
    let held = serde_json::json!({
        "instance": "other",
        "pid": std::process::id() as i32
    });
    fs::write(scratch.claim("notes"), serde_json::to_vec(&held).unwrap()).unwrap();

    let mut first = spawn_internal(&scratch, "promptd", "hostA");
    assert!(!loaded_list(&first.socket).contains(&"notes".to_string()));
    first.stop();

    fs::remove_file(scratch.claim("notes")).unwrap();
    let mut second = spawn_internal(&scratch, "promptd", "hostB");
    let loaded = loaded_list(&second.socket);
    assert!(loaded.contains(&"notes".to_string()), "{loaded:?}");
    let claim: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(scratch.claim("notes")).unwrap()).unwrap();
    assert_eq!(
        claim.get("instance").and_then(|v| v.as_str()),
        Some("hostB")
    );
    second.stop();
}

#[test]
fn duplicate_host_guard_refuses_and_if_absent_succeeds() {
    let scratch = Scratch::new("guard");
    let mut command = scratch.command(HOST);
    command
        .args(["start", "--set", "notes", "--name", "notes", "--foreground"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.spawn().unwrap();
    let socket = scratch.socket("notes");
    wait_live(&socket);
    let mut host = HostGuard { child, socket };

    let if_absent = scratch.run(HOST, &["start", "--set", "notes", "--if-absent"]);
    assert_eq!(if_absent.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&if_absent.stderr).contains("already hosted"));

    let refused = scratch.run(HOST, &["start", "--set", "notes"]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("refusing to double-claim"));

    let names = scratch.run(HOST, &["list", "--names"]);
    assert_eq!(names.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&names.stdout).trim(), "notes");
    let namespaces = scratch.run(HOST, &["namespaces", "notes"]);
    assert_eq!(namespaces.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&namespaces.stdout).contains("notes"));
    host.stop();
}

#[test]
fn mode_status_and_shell_up_probe_the_live_instance() {
    let scratch = Scratch::new("mode");
    let host = spawn_internal(&scratch, "dock", "shell");
    let status = scratch.run(MODE, &["status"]);
    assert_eq!(status.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("mode: shell"));
    assert!(stdout.contains("dock"));
    assert!(stdout.contains("journalctl --user -u tinshell-shell"));

    let bin_dir = scratch.path("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_executable(&bin_dir.join("systemctl"), "#!/bin/sh\nexit 0\n");
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut command = scratch.command(MODE);
    command
        .env("PATH", path)
        .arg("shell")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("tinshell-mode: shell up"));
    drop(host);
}

#[test]
fn rules_generator_produces_identical_content_to_the_script() {
    let scratch = Scratch::new("rules");
    let target = scratch.path("rules-rust");
    let target_arg = target.to_string_lossy().into_owned();
    let generated = scratch.run(RULES, &["generate", "--target", &target_arg]);
    assert_eq!(generated.status.code(), Some(0));
    let checked = scratch.run(RULES, &["check", "--target", &target_arg]);
    assert_eq!(
        checked.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert!(target.join("00-placeholder.lua").exists());
    assert!(target.join("010-dock.lua").exists());
    fs::write(target.join("099-old.lua"), b"-- stale\n").unwrap();
    let stale = scratch.run(RULES, &["check", "--target", &target_arg]);
    assert_eq!(stale.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stale.stderr).contains("099-old.lua"));
}

#[test]
fn palette_gate_maps_drift_and_render_failures_to_exit_codes() {
    let scratch = Scratch::new("palette");
    let palette = serde_json::json!({
        "version": 2,
        "groups": {
            "surface": {"base": {"hex": "#0a0c11"}},
            "text": {
                "strong": {"hex": "#ffffff"},
                "primary": {"hex": "#e6e6e6"},
                "muted": {"hex": "#a6a6a6"},
                "faint": {"hex": "#a6a6a6", "alpha": 0.55}
            },
            "accent": {"primary": {"hex": "#8ab5f7"}},
            "opacity": {"panel": {"alpha": 0.5}},
            "border": {"hairline": {"hex": "#ffffff", "alpha": 0.06}},
            "interaction": {
                "wash": {"hex": "#ffffff", "alpha": 0.1},
                "row-selected": {"hex": "#0a0c11", "alpha": 0.72},
                "scrollbar-thumb": {"hex": "#ffffff", "alpha": 0.22},
                "scrollbar-thumb-hover": {"hex": "#ffffff", "alpha": 0.3},
                "scrollbar-thumb-active": {"hex": "#ffffff", "alpha": 0.45}
            }
        }
    })
    .to_string();
    let palette_path = scratch.path("palette.json");
    fs::write(&palette_path, &palette).unwrap();
    let digest = tinshell_theme::sha256_hex(palette.as_bytes());
    let pin = serde_json::json!({
        "renderer": {"package": "@tinoy/colourway", "version": "0.1.0"},
        "palette": {
            "repository": "https://github.com/tinoy1336/dotfiles",
            "ref": "main",
            "path": ".config/colourway/palette.json",
            "revision": "2575377",
            "sha256": digest
        }
    });
    let pin_path = scratch.path("pin.json");
    fs::write(&pin_path, serde_json::to_vec(&pin).unwrap()).unwrap();
    let pin_arg = pin_path.to_string_lossy().into_owned();

    let mut command = scratch.command(PALETTE);
    command
        .env("COLOURWAY_PALETTE", &palette_path)
        .args(["check", "--pin", &pin_arg]);
    let current = command.output().unwrap();
    assert_eq!(current.status.code(), Some(0));

    let mut drifted = palette.replace("#8ab5f7", "#ff0000");
    drifted.push('\n');
    fs::write(&palette_path, &drifted).unwrap();
    let mut command = scratch.command(PALETTE);
    command
        .env("COLOURWAY_PALETTE", &palette_path)
        .args(["check", "--pin", &pin_arg]);
    let mismatch = command.output().unwrap();
    assert_eq!(mismatch.status.code(), Some(1));

    let broken_pin = scratch.path("broken-pin.json");
    fs::write(&broken_pin, "{bad").unwrap();
    let broken_arg = broken_pin.to_string_lossy().into_owned();
    let mut command = scratch.command(PALETTE);
    command
        .env("COLOURWAY_PALETTE", &palette_path)
        .args(["check", "--pin", &broken_arg]);
    let failed = command.output().unwrap();
    assert_eq!(failed.status.code(), Some(2));
}

#[test]
fn palette_write_renders_carriers_and_check_reads_them_back() {
    let scratch = Scratch::new("palette-write");
    let palette = serde_json::json!({
        "version": 2,
        "groups": {
            "surface": {"base": {"hex": "#0a0c11"}},
            "text": {
                "strong": {"hex": "#ffffff"},
                "primary": {"hex": "#e6e6e6"},
                "muted": {"hex": "#a6a6a6"},
                "faint": {"hex": "#a6a6a6", "alpha": 0.55}
            },
            "accent": {"primary": {"hex": "#ff0000"}},
            "opacity": {"panel": {"alpha": 0.5}},
            "border": {"hairline": {"hex": "#ffffff", "alpha": 0.06}},
            "interaction": {
                "wash": {"hex": "#ffffff", "alpha": 0.1},
                "row-selected": {"hex": "#0a0c11", "alpha": 0.72},
                "scrollbar-thumb": {"hex": "#ffffff", "alpha": 0.22},
                "scrollbar-thumb-hover": {"hex": "#ffffff", "alpha": 0.3},
                "scrollbar-thumb-active": {"hex": "#ffffff", "alpha": 0.45}
            }
        }
    })
    .to_string();
    let palette_path = scratch.path("palette.json");
    fs::write(&palette_path, &palette).unwrap();
    let digest = tinshell_theme::sha256_hex(palette.as_bytes());
    let pin_path = scratch.path("pin.json");
    fs::write(
        &pin_path,
        serde_json::to_vec(&serde_json::json!({
            "renderer": {"package": "@tinoy/colourway", "version": "0.1.0"},
            "palette": {
                "repository": "https://github.com/tinoy1336/dotfiles",
                "ref": "main",
                "path": ".config/colourway/palette.json",
                "revision": "2575377",
                "sha256": digest
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let carriers = scratch.path("carriers");
    let pin_arg = pin_path.to_string_lossy().into_owned();

    let mut command = scratch.command(PALETTE);
    command
        .env("COLOURWAY_PALETTE", &palette_path)
        .env("TINSHELL_PALETTE_CARRIER_DIR", &carriers)
        .args(["check", "--pin", &pin_arg]);
    let missing = command.output().unwrap();
    assert_eq!(missing.status.code(), Some(1));

    let mut command = scratch.command(PALETTE);
    command
        .env("COLOURWAY_PALETTE", &palette_path)
        .env("TINSHELL_PALETTE_CARRIER_DIR", &carriers)
        .args(["write", "--pin", &pin_arg]);
    let written = command.output().unwrap();
    assert_eq!(
        written.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&written.stderr)
    );
    let theme = fs::read_to_string(carriers.join("theme.css")).unwrap();
    assert!(theme.contains("#ff0000"));
    let tokens = fs::read_to_string(carriers.join("tokens.rs")).unwrap();
    assert!(tokens.contains("pub const ACCENT: &str = \"#ff0000\";"));
    assert!(carriers.join("theme.record.json").is_file());
    assert!(carriers.join("tokens.record.json").is_file());

    let mut command = scratch.command(PALETTE);
    command
        .env("COLOURWAY_PALETTE", &palette_path)
        .env("TINSHELL_PALETTE_CARRIER_DIR", &carriers)
        .args(["check", "--pin", &pin_arg]);
    let current = command.output().unwrap();
    assert_eq!(
        current.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&current.stderr)
    );

    let changed = palette.replace("#ff0000", "#00ff00");
    fs::write(&palette_path, &changed).unwrap();
    let changed_digest = tinshell_theme::sha256_hex(changed.as_bytes());
    let pin_text = fs::read_to_string(&pin_path).unwrap();
    fs::write(&pin_path, pin_text.replace(&digest, &changed_digest)).unwrap();
    let mut command = scratch.command(PALETTE);
    command
        .env("COLOURWAY_PALETTE", &palette_path)
        .env("TINSHELL_PALETTE_CARRIER_DIR", &carriers)
        .args(["check", "--pin", &pin_arg]);
    let stale = command.output().unwrap();
    assert_eq!(stale.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stale.stderr).contains("stale"));
}

#[test]
fn emoji_gate_detects_current_drift_and_missing_inputs() {
    let scratch = Scratch::new("emoji");
    let source = scratch.path("emoji-test.txt");
    let source_text = [
        "# Emoji test fixture",
        "# Version: 15.1",
        "",
        "# group: Smileys & Emotion",
        "# subgroup: face-smiling",
        "1F600 ; fully-qualified # 😀 E1.0 grinning face",
        "",
    ]
    .join("\n");
    fs::write(&source, &source_text).unwrap();
    let source_arg = source.to_string_lossy().into_owned();
    let fake_tree = scratch.path("tree");
    let asset = fake_tree.join("crates/tinshell-launcher/assets/emoji.json");
    fs::create_dir_all(asset.parent().unwrap()).unwrap();

    let missing = scratch.run(
        EMOJI,
        &["--source", &scratch.path("missing.txt").to_string_lossy()],
    );
    assert_eq!(missing.status.code(), Some(2));

    let mut command = scratch.command(EMOJI);
    command
        .env("TINSHELL_HOME", &fake_tree)
        .args(["--source", &source_arg]);
    let write = command.output().unwrap();
    assert_eq!(
        write.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(&asset).unwrap()).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].get("glyph").and_then(|v| v.as_str()), Some("😀"));

    let mut command = scratch.command(EMOJI);
    command
        .env("TINSHELL_HOME", &fake_tree)
        .args(["--source", &source_arg, "--check"]);
    let current = command.output().unwrap();
    assert_eq!(
        current.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&current.stderr)
    );

    let changed = source_text.replace("grinning face", "smiling face");
    fs::write(&source, changed).unwrap();
    let mut command = scratch.command(EMOJI);
    command
        .env("TINSHELL_HOME", &fake_tree)
        .args(["--source", &source_arg, "--check"]);
    let drift = command.output().unwrap();
    assert_eq!(drift.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&drift.stderr).contains("stale"));
}

#[test]
fn host_lists_dev_advertised_lazy_files_and_namespaces_under_v2_names() {
    let scratch = Scratch::new("names");
    let host = spawn_internal(&scratch, "promptd", "names");
    let namespaces = namespace_list(&host.socket);
    let mut expected = BTreeMap::new();
    for name in ["promptd", "notes", "files", "annotate", "media"] {
        expected.insert(name, namespaces.contains(&name.to_string()));
    }
    assert!(expected.values().all(|value| *value));
    let socket_name = scratch
        .socket("names")
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(socket_name, "v2-instance-names.sock");
    assert!(
        scratch
            .loaded_memory("names")
            .to_string_lossy()
            .contains("v2-lazy-loaded-")
    );
    assert!(
        scratch
            .claim("notes")
            .to_string_lossy()
            .contains("v2-restore-claim-")
    );
    drop(host);
}

#[test]
fn greeter_entry_serves_preview_status_and_quits() {
    let scratch = Scratch::new("greeter");
    let mut command = scratch.command(GREETER);
    command
        .env("TINSHELL_GREETER_PREVIEW", "lock")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.spawn().unwrap();
    let socket = scratch.socket("greeter");
    wait_live(&socket);
    assert_eq!(
        send_call(&socket, 1, Call::Ping).unwrap().reply,
        Reply::text("pong")
    );
    let status = invoke(&socket, &["greeter", "status"]);
    match status {
        Reply::Json { value } => {
            assert_eq!(
                value.get("product").and_then(|v| v.as_str()),
                Some("preview-lock")
            );
            assert_eq!(value.get("lockMode").and_then(|v| v.as_bool()), Some(true));
            assert_eq!(value.get("preview").and_then(|v| v.as_bool()), Some(true));
        }
        other => panic!("unexpected greeter status {other:?}"),
    }
    let _ = send_call(&socket, 5, Call::Quit);
    let mut child = child;
    let status = wait_child(&mut child, Duration::from_secs(3));
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("greeter did not quit");
    }
}

#[test]
fn boot_unhealthy_shell_engages_fleet_and_exits_zero() {
    let scratch = Scratch::new("boot");
    let bin_dir = scratch.path("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    write_executable(
        &bin_dir.join("tinshell-host"),
        "#!/bin/sh\ncase \"$1\" in\n  warm) exit 0 ;;\n  start)\n    case \"$*\" in\n      *--foreground*) exec sleep 30 ;;\n      *) exit 0 ;;\n    esac ;;\n  *) exit 0 ;;\nesac\n",
    );
    write_executable(&bin_dir.join("systemctl"), "#!/bin/sh\nexit 0\n");
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut command = scratch.command(BOOT);
    command
        .env("TINSHELL_BIN_DIR", &bin_dir)
        .env("TINSHELL_BOOT_PROBE_WINDOW_S", "1")
        .env("TINSHELL_BOOT_FLEET_PROBE_S", "1")
        .env("PATH", path)
        .arg("boot")
        .stdin(Stdio::null());
    let output = command.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("fallback fleet"));
    assert!(stdout.contains("boot exit 0"));
}

#[test]
fn applets_namespace_invokes_through_the_dock_service_over_ipc() {
    let scratch = Scratch::new("applets-route");
    let mut command = scratch.command(HOST);
    command
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
        .args(["internal-serve", "--set", "dock", "--name", "dock"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.spawn().unwrap();
    let socket = scratch.socket("dock");
    wait_live(&socket);
    let mut host = HostGuard { child, socket };

    let namespaces = namespace_list(&host.socket);
    assert!(
        namespaces.contains(&"applets".to_string()),
        "{namespaces:?}"
    );

    let direct = invoke(&host.socket, &["applets", "volume", "volumeState"]);
    match direct {
        Reply::Json { value } => assert_eq!(value["ok"], true, "{value}"),
        other => panic!("expected applets envelope, got {other:?}"),
    }

    let map = scratch.path("map.conf");
    fs::write(&map, "dock=shell,dock\n").unwrap();
    let map_arg = map.to_string_lossy().into_owned();
    let routed = scratch.run(
        ROUTE,
        &[
            "--map",
            &map_arg,
            "--no-start",
            "applets",
            "volume",
            "volumeState",
        ],
    );
    assert_eq!(
        routed.status.code(),
        Some(0),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&routed.stdout),
        String::from_utf8_lossy(&routed.stderr)
    );
    let body: serde_json::Value =
        serde_json::from_slice(&routed.stdout).expect("routed reply is a json envelope");
    assert_eq!(body["ok"], true, "{body}");
    host.stop();
}

#[test]
fn clipboard_island_forwards_media_preview_to_a_live_media_instance() {
    let scratch = Scratch::new("clipboard-media");
    let spawn = |set: &str, name: &str| {
        let mut command = scratch.command(HOST);
        command
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
            .args(["internal-serve", "--set", set, "--name", name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = command.spawn().unwrap();
        let socket = scratch.socket(name);
        wait_live(&socket);
        HostGuard { child, socket }
    };
    let mut media = spawn("media", "media");
    let mut clipboard = spawn("clipboard", "clipboard");

    let image = scratch.path("preview.png");
    fs::write(
        &image,
        [
            0x89u8, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x60, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xdd,
            0x8d, 0xb0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
        ],
    )
    .unwrap();
    let reply = invoke(
        &clipboard.socket,
        &["media", "new", &image.to_string_lossy()],
    );
    assert_eq!(reply, Reply::text("ok"));
    assert!(
        loaded_list(&clipboard.socket).is_empty(),
        "clipboard island must not host media locally"
    );
    clipboard.stop();
    media.stop();
}

#[test]
fn instance_debug_build_reports_artifact_and_source_stamp() {
    let scratch = Scratch::new("debug-build");
    let host = spawn_internal(&scratch, "promptd", "buildhost");
    let reply = invoke(&host.socket, &["buildhost", "debug", "build"]);
    match reply {
        Reply::Text { text } => {
            assert!(text.contains("artifact:"), "{text}");
            assert!(text.contains("stamp:"), "{text}");
            assert!(text.contains("set: promptd"), "{text}");
        }
        other => panic!("expected build text, got {other:?}"),
    }
}
