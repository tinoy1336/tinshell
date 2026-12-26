//! Detached external application spawning for shell processes.

use std::process::{Command, Stdio};

/// Build the command line that runs `argv` in its own transient user scope.
///
/// The scope lands in `app.slice` so a restart of the shell unit cgroup does
/// not reap launched applications. Variable expansion is disabled so command
/// arguments reach the application unchanged.
pub fn scoped_spawn_argv(argv: &[String]) -> Vec<String> {
    let mut out = vec![
        "systemd-run".to_string(),
        "--user".to_string(),
        "--scope".to_string(),
        "--collect".to_string(),
        "--quiet".to_string(),
        "--slice=app.slice".to_string(),
        "--expand-environment=no".to_string(),
        "--".to_string(),
    ];
    out.extend(argv.iter().cloned());
    out
}

fn spawn_quiet(program: &str, args: &[String]) -> Result<(), String> {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn spawn_detached_with(runner: &str, argv: &[String]) -> Result<(), String> {
    let Some((program, args)) = argv.split_first() else {
        return Ok(());
    };
    let scoped = scoped_spawn_argv(argv);
    if let Some((_, scoped_args)) = scoped.split_first()
        && spawn_quiet(runner, scoped_args).is_ok()
    {
        return Ok(());
    }
    spawn_quiet(program, args)
}

/// Spawn an external command in a transient user scope so it survives a
/// restart of the owning unit. Falls back to a direct spawn when
/// `systemd-run` cannot be started.
pub fn spawn_detached(argv: &[String]) -> Result<(), String> {
    spawn_detached_with("systemd-run", argv)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct Scratch {
        dir: PathBuf,
    }

    impl Scratch {
        fn new(name: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "tinshell-app-detach-{}-{name}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self { dir }
        }

        fn script(&self, name: &str, body: &str) -> PathBuf {
            let path = self.dir.join(name);
            std::fs::write(&path, body).unwrap();
            let mut permissions = std::fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&path, permissions).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn wait_for_file(path: &Path) -> String {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(text) = std::fs::read_to_string(path) {
                return text;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {path:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn scoped_argv_runs_command_in_its_own_app_slice_scope() {
        let argv = vec![
            "/usr/bin/xdg-open".to_string(),
            "/tmp/file name".to_string(),
        ];
        assert_eq!(
            scoped_spawn_argv(&argv),
            vec![
                "systemd-run",
                "--user",
                "--scope",
                "--collect",
                "--quiet",
                "--slice=app.slice",
                "--expand-environment=no",
                "--",
                "/usr/bin/xdg-open",
                "/tmp/file name",
            ]
        );
    }

    #[test]
    fn fake_systemd_run_receives_detachment_arguments_cwd_and_env() {
        let scratch = Scratch::new("fake-runner");
        let record = scratch.dir.join("record.txt");
        let record_tmp = scratch.dir.join("record.tmp");
        let runner = scratch.script(
            "fake-systemd-run",
            &format!(
                "#!/bin/sh\n{{\n  printf 'cwd=%s\\n' \"$PWD\"\n  printf 'home=%s\\n' \"$HOME\"\n  printf 'argc=%s\\n' \"$#\"\n  printf 'args=%s\\n' \"$*\"\n}} > '{}'\nmv '{}' '{}'\nexit 0\n",
                record_tmp.to_string_lossy(),
                record_tmp.to_string_lossy(),
                record.to_string_lossy()
            ),
        );
        let app_marker = scratch.dir.join("app-ran.txt");
        let app = scratch.script(
            "fake-app",
            &format!("#!/bin/sh\necho ran > '{}'\n", app_marker.to_string_lossy()),
        );
        let argv = vec![
            app.to_string_lossy().into_owned(),
            "--flag".to_string(),
            "${TINSHELL_DETACH}".to_string(),
        ];
        spawn_detached_with(&runner.to_string_lossy(), &argv).expect("fake runner spawns");
        let text = wait_for_file(&record);
        let current = std::env::current_dir().unwrap();
        assert!(text.contains(&format!("cwd={}\n", current.to_string_lossy())));
        if let Ok(home) = std::env::var("HOME") {
            assert!(text.contains(&format!("home={home}\n")));
        }
        assert!(text.contains(&format!("argc={}\n", 10)));
        assert!(text.contains(
            "args=--user --scope --collect --quiet --slice=app.slice --expand-environment=no -- "
        ));
        assert!(text.contains(&format!(
            "{} --flag ${{TINSHELL_DETACH}}",
            app.to_string_lossy()
        )));
        assert!(!app_marker.exists(), "fake runner must not spawn the app");
    }

    #[test]
    fn missing_systemd_run_falls_back_to_direct_spawn() {
        let scratch = Scratch::new("fallback");
        let marker = scratch.dir.join("fallback-ran.txt");
        let marker_tmp = scratch.dir.join("fallback-ran.tmp");
        let app = scratch.script(
            "fake-app",
            &format!(
                "#!/bin/sh\necho ran > '{}'\nmv '{}' '{}'\n",
                marker_tmp.to_string_lossy(),
                marker_tmp.to_string_lossy(),
                marker.to_string_lossy()
            ),
        );
        let argv = vec![app.to_string_lossy().into_owned(), "--fallback".to_string()];
        let missing = scratch.dir.join("missing-systemd-run");
        spawn_detached_with(&missing.to_string_lossy(), &argv).expect("direct fallback spawns");
        let text = wait_for_file(&marker);
        assert_eq!(text.trim(), "ran");
    }
}
