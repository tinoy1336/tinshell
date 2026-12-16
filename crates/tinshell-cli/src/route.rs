//! Router CLI over the command IPC socket.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tinshell_ipc::protocol::Call;
use tinshell_ipc::{Reply, RouteMap, RouteOutcome, RouterIo, TransportError, route};
use tinshell_paths::Paths;

use crate::common::{bin_path, live_instances, probe_namespaces};

fn usage() -> &'static str {
    "usage: tinshell-route [--map PATH] [--no-start] <app> <command> [args...]"
}

/// Parsed router arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteArgs {
    pub map: Option<PathBuf>,
    pub no_start: bool,
    pub argv: Vec<String>,
}

/// Parse router arguments: options precede the app token; the rest is argv.
pub fn parse_args(args: &[String]) -> Result<RouteArgs, String> {
    let mut map = None;
    let mut no_start = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--no-start" => {
                no_start = true;
                index += 1;
            }
            "--map" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--map needs a path".to_string())?;
                map = Some(PathBuf::from(value));
                index += 2;
            }
            "--" => {
                index += 1;
                break;
            }
            other if other.starts_with("--map=") => {
                map = Some(PathBuf::from(&other["--map=".len()..]));
                index += 1;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown option {other}"));
            }
            _ => break,
        }
    }
    let argv: Vec<String> = args[index..].to_vec();
    if argv.is_empty() {
        return Err("missing app".to_string());
    }
    if argv.len() < 2 {
        return Err(format!("missing command for '{}'", argv[0]));
    }
    Ok(RouteArgs {
        map,
        no_start,
        argv,
    })
}

/// Resolve the route map path from the flag, environment or data directory.
pub fn route_map_path(explicit: Option<&Path>, paths: &Paths) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    if let Ok(value) = std::env::var("TINSHELL_ROUTE_MAP")
        && !value.is_empty()
    {
        return PathBuf::from(value);
    }
    paths.data_dir.join("route-map.conf")
}

struct RealRouter {
    paths: Paths,
    first_app: String,
}

impl RouterIo for RealRouter {
    fn live_instances(&self) -> Vec<String> {
        live_instances(&self.paths)
            .into_iter()
            .map(|instance| instance.name)
            .collect()
    }

    fn serves(&mut self, instance: &str, app: &str) -> bool {
        probe_namespaces(&self.paths, instance)
            .is_some_and(|namespaces| namespaces.iter().any(|ns| ns == app))
    }

    fn forward(&mut self, instance: &str, argv: &[String]) -> Result<Reply, TransportError> {
        let request = tinshell_ipc::Request::new(
            1,
            Call::Invoke {
                argv: argv.to_vec(),
            },
        );
        match tinshell_ipc::send_request(&self.paths.instance_socket_path(instance), &request) {
            Ok(response) => Ok(response.reply),
            Err(error) => Err(TransportError::new(error.to_string())),
        }
    }

    fn cold_start(&mut self, instance: &str) -> bool {
        let first_app = self.first_app.clone();
        let lock_path = self.paths.route_lock_path(&first_app);
        if let Some(parent) = lock_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(file) = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
        else {
            return false;
        };
        if file.lock().is_err() {
            return false;
        }
        if self.serves(instance, &first_app) {
            return true;
        }
        let Some(host) = bin_path("tinshell-host") else {
            return false;
        };
        let Ok(mut child) = Command::new(&host)
            .arg("start")
            .arg("--set")
            .arg(instance)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut up = false;
        let mut child_exited = false;
        while Instant::now() < deadline {
            if self.serves(instance, &first_app) {
                up = true;
                break;
            }
            if !child_exited {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        child_exited = true;
                        if !status.success() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        child_exited = true;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !up && !child_exited {
            let _ = child.kill();
            let _ = child.wait();
        }
        drop(file);
        up
    }
}

/// Run the router CLI.
pub fn run(args: &[String]) -> i32 {
    if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
        println!("{}", usage());
        return 0;
    }
    let paths = match Paths::from_env() {
        Ok(paths) => paths,
        Err(error) => {
            eprintln!("tinshell-route: {error}");
            return 1;
        }
    };
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("tinshell-route: {error}");
            eprintln!("{}", usage());
            return 1;
        }
    };
    let map_path = route_map_path(parsed.map.as_deref(), &paths);
    let text = match fs::read_to_string(&map_path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!(
                "tinshell-route: route map unreadable: {}: {error}",
                map_path.display()
            );
            return 1;
        }
    };
    let map = match RouteMap::parse(&text) {
        Ok(map) => map,
        Err(error) => {
            eprintln!("tinshell-route: {}", map_path.display());
            eprintln!("tinshell-route: {error}");
            return 1;
        }
    };
    let mut router = RealRouter {
        paths,
        first_app: parsed.argv[0].clone(),
    };
    let outcome: RouteOutcome = route(&map, &parsed.argv, parsed.no_start, &mut router);
    if let Some(stdout) = outcome.stdout() {
        print!("{stdout}");
    }
    if let Some(stderr) = outcome.stderr() {
        eprint!("{stderr}");
    }
    outcome.exit_code()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::MapEnv;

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
                )
                .with(
                    "TINSHELL_ROUTE_LOCK_DIR",
                    dir.join("locks").to_string_lossy(),
                ),
        )
        .unwrap()
    }

    #[test]
    fn parse_args_supports_flags_before_app_and_keeps_command_tokens() {
        let args = vec![
            "--map".to_string(),
            "/tmp/map.conf".to_string(),
            "--no-start".to_string(),
            "notes".to_string(),
            "open".to_string(),
            "a b.md".to_string(),
        ];
        let parsed = parse_args(&args).unwrap();
        assert_eq!(parsed.map, Some(PathBuf::from("/tmp/map.conf")));
        assert!(parsed.no_start);
        assert_eq!(
            parsed.argv,
            vec![
                "notes".to_string(),
                "open".to_string(),
                "a b.md".to_string()
            ]
        );
    }

    #[test]
    fn parse_args_requires_app_and_command() {
        assert_eq!(parse_args(&[]).unwrap_err(), "missing app");
        assert_eq!(
            parse_args(&["dock".to_string()]).unwrap_err(),
            "missing command for 'dock'"
        );
        assert!(
            parse_args(&["--bogus".to_string()])
                .unwrap_err()
                .contains("unknown option")
        );
    }

    #[test]
    fn map_resolution_prefers_flag_then_env_then_data_dir() {
        let dir = std::env::temp_dir().join(format!("tinshell-route-map-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = dev_paths(&dir);
        assert_eq!(
            route_map_path(Some(Path::new("/tmp/explicit")), &paths),
            PathBuf::from("/tmp/explicit")
        );
        if std::env::var_os("TINSHELL_ROUTE_MAP").is_none() {
            assert_eq!(
                route_map_path(None, &paths),
                paths.data_dir.join("route-map.conf")
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_rejects_unknown_flags_before_forwarding() {
        assert!(
            parse_args(&["--foo".to_string(), "dock".to_string(), "ping".to_string()]).is_err()
        );
    }

    #[test]
    fn real_router_serves_false_for_missing_instance() {
        let dir = std::env::temp_dir().join(format!("tinshell-route-live-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let paths = dev_paths(&dir);
        let mut router = RealRouter {
            paths,
            first_app: "dock".to_string(),
        };
        assert!(!router.serves("shell", "dock"));
        assert!(router.live_instances().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
