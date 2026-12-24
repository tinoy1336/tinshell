//! Workspace state domain.
//!
//! Active workspace reads come from `hyprctl -j activeworkspace`. Workspace
//! switches dispatch through Hyprland's Lua API so the same command works on
//! the current compositor version. The event socket emits `workspace>>`,
//! `focusedmon>>` and `configreload>>` lines; the line parser here is the
//! shared shape clients match.

use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::run_bounded;
use super::probe::AsyncProbe;
use super::{Domain, DomainEvent, unknown};

pub const RECONNECT_MS: u64 = 5_000;
pub const RECONNECT_MAX_MS: u64 = 30_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceState {
    pub active: i64,
}

/// Parse the numeric workspace id from `hyprctl -j activeworkspace`.
pub fn parse_active_workspace(json: &str) -> i64 {
    let Ok(parsed) = serde_json::from_str::<Value>(json) else {
        return 0;
    };
    let id = match parsed.get("id") {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::String(text)) => text.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    };
    if !id.is_finite() || id == 0.0 {
        return 0;
    }
    id as i64
}

/// Parse a positive numeric workspace id token.
pub fn parse_workspace_id(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || !trimmed
            .strip_prefix('-')
            .unwrap_or(trimmed)
            .chars()
            .all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let id = trimmed.parse::<i64>().ok()?;
    (id > 0).then_some(id)
}

/// Workspace id named by one socket2 event line. Returns `None` for unrelated
/// lines; `Some(None)` for a relevant line with no numeric id (`configreload>>`,
/// `workspace>>name`) so the caller falls back to fetching the active one.
pub fn event_workspace_id(line: &str) -> Option<Option<i64>> {
    let trimmed = line.trim_end_matches(['\n', '\r']);
    if let Some(rest) = trimmed.strip_prefix("workspace>>") {
        return Some(parse_workspace_id(rest));
    }
    if let Some(rest) = trimmed.strip_prefix("focusedmon>>") {
        let id = rest
            .rsplit_once(',')
            .and_then(|(_, right)| parse_workspace_id(right));
        return Some(id);
    }
    if trimmed.starts_with("configreload>>") {
        return Some(None);
    }
    None
}

/// Reconnect delay schedule for the event stream: 5 s doubling to 30 s.
pub fn next_reconnect_backoff(current_ms: u64) -> u64 {
    current_ms.saturating_mul(2).min(RECONNECT_MAX_MS)
}

/// OS operations behind the workspaces domain.
pub trait WorkspaceProvider: Send {
    fn fetch_active(&mut self) -> i64;
    fn jump_to(&mut self, id: i64);
}

/// Default provider calling `hyprctl`.
pub struct SystemWorkspaceProvider;

fn workspace_probe() -> &'static AsyncProbe<i64> {
    static PROBE: OnceLock<AsyncProbe<i64>> = OnceLock::new();
    PROBE.get_or_init(|| {
        AsyncProbe::new("workspaces-probe", || {
            let mut provider = SystemWorkspaceProvider;
            provider.fetch_active()
        })
    })
}

impl WorkspaceProvider for SystemWorkspaceProvider {
    fn fetch_active(&mut self) -> i64 {
        match run_bounded("hyprctl", &["-j", "activeworkspace"], 3000) {
            Ok(output) if output.success => parse_active_workspace(&output.stdout),
            _ => 0,
        }
    }

    fn jump_to(&mut self, id: i64) {
        let command = format!("hl.dsp.focus({{ workspace = {id} }})");
        let _ = run_bounded("hyprctl", &["dispatch", &command], 3000);
    }
}

struct WorkspacesState {
    provider: Box<dyn WorkspaceProvider>,
}

#[derive(Default)]
pub struct WorkspacesDomain {
    inner: Option<WorkspacesState>,
    events: Option<super::events::WorkspaceWatch>,
    wake: Option<super::events::WakeFlag>,
}

#[allow(non_upper_case_globals)]
pub const WorkspacesDomain: WorkspacesDomain = WorkspacesDomain {
    inner: None,
    events: None,
    wake: None,
};

impl WorkspacesDomain {
    pub fn with_provider(provider: Box<dyn WorkspaceProvider>) -> Self {
        Self {
            inner: Some(WorkspacesState { provider }),
            events: None,
            wake: None,
        }
    }

    fn provider(&mut self) -> &mut dyn WorkspaceProvider {
        &mut *self
            .inner
            .get_or_insert_with(|| WorkspacesState {
                provider: Box::new(SystemWorkspaceProvider),
            })
            .provider
    }
}

impl Domain for WorkspacesDomain {
    fn name(&self) -> &'static str {
        "workspaces"
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake.clone());
        workspace_probe().set_wake(wake);
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn members(&self) -> &'static [&'static str] {
        &[
            "fetchWorkspaceState",
            "jumpToWorkspace",
            "onWorkspaceEvents",
        ]
    }

    fn take_events(&mut self) -> Vec<super::DomainEvent> {
        if self.events.is_none() {
            self.events = super::events::spawn_workspace_watch(self.wake.clone());
        }
        let mut events = self
            .events
            .as_ref()
            .map(super::events::WorkspaceWatch::drain)
            .unwrap_or_default();
        let fallback = events.iter().any(|event| {
            event
                .value
                .get("event")
                .and_then(serde_json::Value::as_array)
                .and_then(|items| items.first())
                .is_none_or(serde_json::Value::is_null)
        });
        let probe = workspace_probe();
        if fallback {
            probe.request_now();
        }
        if probe.take_completed()
            && let Some(active) = probe.cached()
        {
            events.push(DomainEvent::new(
                "onWorkspaceEvents",
                serde_json::json!({"event": [{"active": active}]}),
            ));
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        match member {
            "fetchWorkspaceState" => {
                let active = if self.inner.is_some() {
                    self.provider().fetch_active()
                } else {
                    workspace_probe()
                        .get(Duration::from_millis(200))
                        .unwrap_or(0)
                };
                Ok(serde_json::json!({"event": [{"active": active}]}))
            }
            "jumpToWorkspace" => {
                let Some(value) = args.first() else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "jumpToWorkspace expects a workspace id".to_string(),
                    });
                };
                let id = match value {
                    Value::Number(number) => number.as_f64().map(|n| n as i64),
                    Value::String(text) => text.trim().parse::<i64>().ok(),
                    _ => None,
                };
                let Some(id) = id else {
                    return Err(AppletError {
                        kind: AppletErrorKind::BadArg,
                        message: "jumpToWorkspace expects a workspace id".to_string(),
                    });
                };
                self.provider().jump_to(id);
                Ok(Value::Null)
            }
            "onWorkspaceEvents" => Err(AppletError {
                kind: AppletErrorKind::NoSample,
                message: "workspaces onWorkspaceEvents has no event yet".to_string(),
            }),
            other => unknown("workspaces", other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct FakeWorkspaces {
        active: i64,
        jumps: Arc<Mutex<Vec<i64>>>,
    }

    impl WorkspaceProvider for FakeWorkspaces {
        fn fetch_active(&mut self) -> i64 {
            self.active
        }
        fn jump_to(&mut self, id: i64) {
            self.jumps.lock().unwrap().push(id);
        }
    }

    #[test]
    fn active_workspace_json_parses_numbers_strings_and_fallbacks() {
        assert_eq!(parse_active_workspace(r#"{"id": 3, "name": "3"}"#), 3);
        assert_eq!(parse_active_workspace(r#"{"id": "7"}"#), 7);
        assert_eq!(parse_active_workspace(r#"{"id": 0}"#), 0);
        assert_eq!(parse_active_workspace(r#"{"name": "3"}"#), 0);
        assert_eq!(parse_active_workspace("not json"), 0);
        assert_eq!(parse_active_workspace("{}"), 0);
    }

    #[test]
    fn workspace_id_requires_positive_integer() {
        assert_eq!(parse_workspace_id("3"), Some(3));
        assert_eq!(parse_workspace_id(" 11\n"), Some(11));
        assert_eq!(parse_workspace_id("0"), None);
        assert_eq!(parse_workspace_id("-2"), None);
        assert_eq!(parse_workspace_id("name"), None);
        assert_eq!(parse_workspace_id(""), None);
    }

    #[test]
    fn socket_events_extract_line_ids_and_fallback_markers() {
        assert_eq!(event_workspace_id("workspace>>3"), Some(Some(3)));
        assert_eq!(event_workspace_id("workspace>>special"), Some(None));
        assert_eq!(event_workspace_id("focusedmon>>DP-1,5"), Some(Some(5)));
        assert_eq!(event_workspace_id("focusedmon>>DP-1,name"), Some(None));
        assert_eq!(event_workspace_id("focusedmon>>DP-1"), Some(None));
        assert_eq!(event_workspace_id("configreload>>"), Some(None));
        assert_eq!(event_workspace_id("workspacev2>>3,3"), None);
        assert_eq!(event_workspace_id("activewindow>>kitty"), None);
    }

    #[test]
    fn reconnect_backoff_doubles_to_cap() {
        assert_eq!(next_reconnect_backoff(RECONNECT_MS), 10_000);
        assert_eq!(next_reconnect_backoff(20_000), RECONNECT_MAX_MS);
        assert_eq!(next_reconnect_backoff(RECONNECT_MAX_MS), RECONNECT_MAX_MS);
    }

    #[test]
    fn domain_returns_event_envelope_and_dispatches_jump() {
        let jumps = Arc::new(Mutex::new(Vec::new()));
        let mut domain = WorkspacesDomain::with_provider(Box::new(FakeWorkspaces {
            active: 4,
            jumps: Arc::clone(&jumps),
        }));
        assert_eq!(
            domain.call("fetchWorkspaceState", &[]).unwrap(),
            json!({"event": [{"active": 4}]})
        );
        assert_eq!(
            domain.call("jumpToWorkspace", &[json!(9)]).unwrap(),
            Value::Null
        );
        assert_eq!(
            domain.call("jumpToWorkspace", &[json!("10")]).unwrap(),
            Value::Null
        );
        assert_eq!(*jumps.lock().unwrap(), vec![9, 10]);
        assert_eq!(
            domain.call("jumpToWorkspace", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain
                .call("jumpToWorkspace", &[json!("x")])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("onWorkspaceEvents", &[]).unwrap_err().kind,
            AppletErrorKind::NoSample
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
    #[test]
    fn fallback_workspace_event_is_preserved_and_requests_a_probe() {
        let watch = super::super::events::spawn_test_workspace_watch(
            "printf 'workspace>>special\\nfocusedmon>>DP-1,name\\n'",
        )
        .expect("fake workspace watch spawns");
        let mut domain = WorkspacesDomain::with_provider(Box::new(FakeWorkspaces {
            active: 4,
            jumps: Arc::new(Mutex::new(Vec::new())),
        }));
        domain.events = Some(watch);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut events = Vec::new();
        while events.len() < 2 && std::time::Instant::now() < deadline {
            events.extend(domain.take_events());
            if events.len() < 2 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert!(events.len() >= 2);
        assert!(
            events
                .iter()
                .all(|event| event.value == json!({"event": [null]}))
        );
    }
}
