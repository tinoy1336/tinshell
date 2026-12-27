use super::*;

/// Output of a bounded subprocess run.
pub struct CommandOutput {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    #[allow(dead_code)]
    pub stderr: Vec<u8>,
}

/// Run a subprocess with a hard timeout and drained pipes.
pub fn run_bounded(
    program: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
    timeout: Duration,
) -> Result<CommandOutput, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_thread = stdout_pipe.map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let stderr_thread = stderr_pipe.map(|mut pipe| {
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = pipe.read_to_end(&mut buffer);
            buffer
        })
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status.code()),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err("command timed out".to_string());
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(error.to_string());
            }
        }
    };
    let stdout = stdout_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = stderr_thread
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let status = status?;
    Ok(CommandOutput {
        status,
        stdout,
        stderr,
    })
}

/// Hyprland bridge that runs bounded `hyprctl` subprocesses.
#[derive(Debug, Clone)]
pub struct SystemHyprland {
    timeout: Duration,
}

impl Default for SystemHyprland {
    fn default() -> Self {
        Self::new(HYPR_COMMAND_TIMEOUT)
    }
}

impl SystemHyprland {
    pub fn new(timeout: Duration) -> Self {
        Self { timeout }
    }
}

impl HyprlandBridge for SystemHyprland {
    fn eval(&mut self, code: &str) -> Result<(), String> {
        let output = run_bounded("hyprctl", &["eval", code], self.timeout)?;
        if output.status == Some(0) {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }

    fn clients(&mut self) -> Result<Vec<HyprClient>, String> {
        let output = run_bounded("hyprctl", &["-j", "clients"], self.timeout)?;
        if output.status != Some(0) {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
        }
        parse_clients_json(&String::from_utf8_lossy(&output.stdout))
            .ok_or_else(|| "hyprctl clients JSON did not parse".to_string())
    }

    fn dispatch(&mut self, lua: &str) -> Result<(), String> {
        let output = run_bounded("hyprctl", &["dispatch", lua], self.timeout)?;
        if output.status == Some(0) {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }

    fn workspaces(&mut self) -> Result<Vec<PlacementWorkspace>, String> {
        let raw = self.json(["-j", "workspaces"])?;
        Ok(parse_placement_workspaces_json(&raw))
    }

    fn active_workspace(&mut self) -> Result<Option<f64>, String> {
        let raw = self.json(["-j", "activeworkspace"])?;
        Ok(parse_active_workspace_json(&raw))
    }

    fn monitors(&mut self) -> Result<Vec<PlacementOutput>, String> {
        let raw = self.json(["-j", "monitors"])?;
        Ok(parse_placement_monitors_json(&raw))
    }
}

impl SystemHyprland {
    pub(super) fn json<const N: usize>(&mut self, args: [&str; N]) -> Result<String, String> {
        let output = run_bounded("hyprctl", &args, self.timeout)?;
        if output.status == Some(0) {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
}

/// Parse `hyprctl -j workspaces` output into placement workspaces.
pub fn parse_placement_workspaces_json(raw: &str) -> Vec<PlacementWorkspace> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let id = item.get("id").and_then(Value::as_f64)?;
            if !id.is_finite() {
                return None;
            }
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            Some(PlacementWorkspace { id, name })
        })
        .collect()
}

/// Parse `hyprctl -j activeworkspace` output into a workspace id.
pub fn parse_active_workspace_json(raw: &str) -> Option<f64> {
    serde_json::from_str::<Value>(raw)
        .ok()?
        .get("id")?
        .as_f64()
        .filter(|id| id.is_finite())
}

/// Parse `hyprctl -j monitors` output into placement outputs.
pub fn parse_placement_monitors_json(raw: &str) -> Vec<PlacementOutput> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let mut outputs: Vec<PlacementOutput> = items
        .iter()
        .filter_map(|monitor| {
            let width = monitor.get("width").and_then(Value::as_f64)?;
            let height = monitor.get("height").and_then(Value::as_f64)?;
            let scale = monitor
                .get("scale")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite() && *value > 0.0)
                .unwrap_or(1.0);
            let transform = monitor
                .get("transform")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let quarter_turn = transform.rem_euclid(2) == 1;
            let w = (if quarter_turn { height } else { width }) / scale;
            let h = (if quarter_turn { width } else { height }) / scale;
            if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
                return None;
            }
            let name = monitor
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            let description = monitor
                .get("description")
                .and_then(Value::as_str)
                .filter(|description| !description.is_empty())
                .map(str::to_string);
            Some(PlacementOutput {
                name,
                description,
                x: monitor.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                y: monitor.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                w,
                h,
                primary: monitor.get("focused").and_then(Value::as_bool) == Some(true),
            })
        })
        .collect();
    if !outputs.is_empty() && !outputs.iter().any(|output| output.primary) {
        outputs[0].primary = true;
    }
    outputs
}
