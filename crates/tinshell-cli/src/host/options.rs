use super::*;

/// Options for the `start` subcommand.
pub struct StartOptions {
    pub set_raw: String,
    pub set: Vec<String>,
    pub name: String,
    pub foreground: bool,
    pub force: bool,
    pub if_absent: bool,
    pub extra_argv: Vec<String>,
}

/// Parse a raw app set into sorted unique app names.
pub fn resolve_set(raw: &str) -> Result<Vec<String>, String> {
    if raw.trim().is_empty() {
        return Err("empty app set".to_string());
    }
    let raw = if raw.trim() == "shell" {
        LONG_RUNNING_APPS.join(",")
    } else {
        raw.to_string()
    };
    let mut set = BTreeSet::new();
    for part in raw.split(',') {
        let app = part.trim();
        if app.is_empty() {
            continue;
        }
        if !ALL_APPS.contains(&app) {
            return Err(format!(
                "unknown app '{app}' (known: {})",
                ALL_APPS.join(" ")
            ));
        }
        set.insert(app.to_string());
    }
    if set.is_empty() {
        return Err("empty app set".to_string());
    }
    Ok(set.into_iter().collect())
}

/// Default instance name for a raw set and its resolved members.
pub fn default_instance_name(set_raw: &str, set: &[String]) -> String {
    if set_raw.trim() == "shell" {
        "shell".to_string()
    } else {
        set.join(".")
    }
}

/// True when at least one app in the set is eager.
pub fn has_eager_member(set: &[String]) -> bool {
    set.iter().any(|app| !LAZY_APPS.contains(&app.as_str()))
}

pub fn parse_start_options(args: &[String]) -> Result<StartOptions, String> {
    let mut set_raw = None;
    let mut name = None;
    let mut foreground = false;
    let mut force = false;
    let mut if_absent = false;
    let mut extra_argv = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        match arg {
            "--set" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--set needs a value".to_string())?;
                set_raw = Some(value.clone());
                index += 2;
            }
            "--name" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--name needs a value".to_string())?;
                name = Some(value.clone());
                index += 2;
            }
            "--foreground" => {
                foreground = true;
                index += 1;
            }
            "--force" => {
                force = true;
                index += 1;
            }
            "--if-absent" => {
                if_absent = true;
                index += 1;
            }
            "--" => {
                extra_argv.extend(args[index + 1..].iter().cloned());
                break;
            }
            other if other.starts_with("--set=") => {
                set_raw = Some(other["--set=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--name=") => {
                name = Some(other["--name=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown option {other}"));
            }
            other => {
                if set_raw.is_none() {
                    set_raw = Some(other.to_string());
                    index += 1;
                } else {
                    extra_argv.extend(args[index..].iter().cloned());
                    break;
                }
            }
        }
    }
    let raw = set_raw.ok_or_else(|| "start requires an app set".to_string())?;
    let set = resolve_set(&raw)?;
    let resolved_name = name.unwrap_or_else(|| default_instance_name(&raw, &set));
    if !valid_instance_name(&resolved_name) {
        return Err(format!(
            "illegal instance name '{resolved_name}' (allowed: [A-Za-z0-9_.-])"
        ));
    }
    Ok(StartOptions {
        set_raw: raw,
        set,
        name: resolved_name,
        foreground,
        force,
        if_absent,
        extra_argv,
    })
}

pub(super) fn parse_internal_options(
    args: &[String],
) -> Result<(Vec<String>, String, Vec<String>), String> {
    let options = parse_start_options(args)?;
    Ok((options.set, options.name, options.extra_argv))
}

pub(super) fn parse_warm_options(args: &[String]) -> Result<(Vec<String>, Option<String>), String> {
    let mut set_raw = None;
    let mut name = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--set" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--set needs a value".to_string())?;
                set_raw = Some(value.clone());
                index += 2;
            }
            "--name" => {
                let value = args
                    .get(index + 1)
                    .ok_or_else(|| "--name needs a value".to_string())?;
                name = Some(value.clone());
                index += 2;
            }
            other if other.starts_with("--set=") => {
                set_raw = Some(other["--set=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--name=") => {
                name = Some(other["--name=".len()..].to_string());
                index += 1;
            }
            other if other.starts_with("--") => {
                return Err(format!("unknown option {other}"));
            }
            other => {
                if set_raw.is_none() {
                    set_raw = Some(other.to_string());
                    index += 1;
                } else {
                    return Err(format!("unexpected argument '{other}'"));
                }
            }
        }
    }
    let raw = set_raw.ok_or_else(|| "warm requires an app set".to_string())?;
    Ok((resolve_set(&raw)?, name))
}

pub(super) fn host_env_pairs(set: &[String], name: &str, paths: &Paths) -> Vec<(String, String)> {
    let mut env = Vec::new();
    for (key, value) in SESSION_ENV {
        env.push(((*key).to_string(), (*value).to_string()));
    }
    env.push(("TINSHELL_HOST_SET".to_string(), set.join(",")));
    env.push(("TINSHELL_HOST_INSTANCE".to_string(), name.to_string()));
    if has_eager_member(set) {
        env.push(("TINSHELL_SHELL".to_string(), "1".to_string()));
    }
    env.push((
        "TINSHELL_HOME".to_string(),
        crate::common::tree_root().display().to_string(),
    ));
    env.push((
        "TINSHELL_CRASH_LOG".to_string(),
        paths.crash_log.display().to_string(),
    ));
    for key in [
        "TINSHELL_DEV",
        "TINSHELL_CONFIG_DIR",
        "TINSHELL_STATE_DIR",
        "TINSHELL_DATA_DIR",
        "TINSHELL_CACHE_DIR",
        "TINSHELL_RUNTIME_DIR",
        "TINSHELL_CLIPBOARD_DIR",
        "TINSHELL_VAR_DIR",
        "TINSHELL_RUN_DIR",
        "TINSHELL_GREETER_DIR",
        "TINSHELL_SPLASH_DIR",
        "TINSHELL_GPU_IMAGES",
        "TINSHELL_APPLETS_SOCKET",
        "TINSHELL_DEBUG_LOG_DIR",
        "TINSHELL_ROUTE_LOCK_DIR",
        "TINSHELL_GREETER_STATE_FILE",
        "XDG_CONFIG_HOME",
        "XDG_STATE_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_RUNTIME_DIR",
        "HOME",
        "USER",
        "PATH",
        "HYPRLAND_INSTANCE_SIGNATURE",
        "DBUS_SESSION_BUS_ADDRESS",
    ] {
        if let Ok(value) = std::env::var(key)
            && !env.iter().any(|(existing, _)| existing == key)
        {
            env.push((key.to_string(), value));
        }
    }
    env
}

pub(super) fn crash_wrapper_command(
    crash_log: &Path,
    host_binary: &Path,
    set: &[String],
    name: &str,
    extra_argv: &[String],
) -> Command {
    let script = "exec 2> >(tee -a \"$1\" >&2); shift; exec \"$@\"";
    let mut command = Command::new("/bin/bash");
    command.arg("-c").arg(script).arg("_");
    command.arg(crash_log);
    command.arg(host_binary);
    command.arg("internal-serve");
    command.arg("--set").arg(set.join(","));
    command.arg("--name").arg(name);
    if !extra_argv.is_empty() {
        command.arg("--");
        command.args(extra_argv);
    }
    command
}

pub(super) fn current_host_binary() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        return Ok(exe);
    }
    bin_path("tinshell-host").ok_or_else(|| "cannot locate tinshell-host binary".to_string())
}
