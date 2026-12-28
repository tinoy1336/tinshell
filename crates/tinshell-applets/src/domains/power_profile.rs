//! Power profile state, daemon reads and persisted auto mode.

use std::env;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};
use tinshell_state::{StateKey, StateStore};

use super::fs::run_bounded;
use super::probe::AsyncProbe;
use super::{Domain, DomainEvent, bad_arg, unknown};

const SERVICE: &str = "org.freedesktop.UPower.PowerProfiles";
const PATH: &str = "/org/freedesktop/UPower/PowerProfiles";
const IFACE: &str = "org.freedesktop.UPower.PowerProfiles";

/// Power profiles the applet understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Performance,
    Balanced,
    PowerSaver,
    Unknown,
}

impl Profile {
    /// Applet spelling and daemon property spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Performance => "performance",
            Profile::Balanced => "balanced",
            Profile::PowerSaver => "power-saver",
            Profile::Unknown => "unknown",
        }
    }
}

/// Map the daemon's `ActiveProfile` string onto the applet profile set.
pub fn profile_from_string(value: &str) -> Profile {
    match value {
        "performance" => Profile::Performance,
        "balanced" => Profile::Balanced,
        "power-saver" => Profile::PowerSaver,
        _ => Profile::Unknown,
    }
}

/// The stored hand-picked profile to apply, or none when nothing may move.
pub fn profile_to_restore(current: Profile, stored: Option<Profile>) -> Option<Profile> {
    let stored = stored?;
    if stored == Profile::Unknown || current == Profile::Unknown || stored == current {
        return None;
    }
    Some(stored)
}

/// Per-user state file for auto mode and the last hand-picked profile.
pub fn profile_store_path() -> PathBuf {
    if let Ok(dir) = env::var("TINSHELL_STATE_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir).join("apps/power-profile/state.json");
    }
    let state_home = env::var("XDG_STATE_HOME")
        .ok()
        .filter(|value| value.starts_with('/'))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var("HOME").unwrap_or_else(|_| "/".to_string())).join(".local/state")
        });
    state_home.join("tinshell/apps/power-profile/state.json")
}

/// Validators for the persisted keys.
pub fn profile_store_keys() -> Vec<StateKey> {
    vec![
        StateKey::new("autoProfile", Value::is_boolean),
        StateKey::new("profile", |value| {
            value
                .as_str()
                .is_some_and(|text| profile_from_string(text) != Profile::Unknown)
        }),
    ]
}

fn open_store() -> StateStore {
    StateStore::new(profile_store_path(), 1, profile_store_keys())
}

/// Extract the string from a busctl property reply such as `s "balanced"`.
pub fn parse_busctl_string_property(output: &str) -> Option<String> {
    let trimmed = output.trim();
    if let Some(start) = trimmed.find('"')
        && let Some(end) = trimmed.rfind('"')
        && end > start
    {
        return Some(trimmed[start + 1..end].to_string());
    }
    trimmed
        .split_whitespace()
        .last()
        .map(|token| token.trim_matches('"').to_string())
}

/// Parse a busctl `ActiveProfile` reply into a profile.
pub fn parse_profile_property(output: &str) -> Profile {
    match parse_busctl_string_property(output) {
        Some(name) => profile_from_string(&name),
        None => Profile::Unknown,
    }
}

/// Read the active profile from the power daemon.
pub fn read_profile_value() -> Profile {
    let args = [
        "--system",
        "get-property",
        SERVICE,
        PATH,
        IFACE,
        "ActiveProfile",
    ];
    match run_bounded("busctl", &args, 1000) {
        Ok(output) if output.success => parse_profile_property(&output.stdout),
        _ => Profile::Unknown,
    }
}

/// Write the active profile through the power daemon, reporting refusals.
pub fn write_profile_value(profile: Profile) -> Result<(), String> {
    if profile == Profile::Unknown {
        return Err("unknown power profile".to_string());
    }
    let args = [
        "--system",
        "set-property",
        SERVICE,
        PATH,
        IFACE,
        "ActiveProfile",
        "s",
        profile.as_str(),
    ];
    match run_bounded("busctl", &args, 1000) {
        Ok(output) if output.success => Ok(()),
        Ok(output) => Err(if output.stderr.is_empty() {
            format!("busctl exited {:?}", output.exit_code)
        } else {
            output.stderr.clone()
        }),
        Err(error) => Err(error.to_string()),
    }
}

fn profile_probe() -> &'static AsyncProbe<String> {
    static PROBE: OnceLock<AsyncProbe<String>> = OnceLock::new();
    PROBE.get_or_init(|| {
        AsyncProbe::new("power-profile-probe", || {
            read_profile_value().as_str().to_string()
        })
    })
}

pub(crate) fn cached_profile() -> Option<String> {
    profile_probe().cached()
}

/// Poll floor for profile reads; the D-Bus watch requests an immediate refresh.
const PROFILE_POLL_MIN_INTERVAL_MS: u64 = 30_000;

/// Stream member marker for profile changes.
fn no_sample(member: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::NoSample,
        message: format!("power-profile {member} is a stream member"),
    }
}

#[derive(Default)]
pub struct PowerProfileDomain {
    events: Option<super::events::DbusWatch>,
    wake: Option<super::events::WakeFlag>,
}

#[allow(non_upper_case_globals)]
pub const PowerProfileDomain: PowerProfileDomain = PowerProfileDomain {
    events: None,
    wake: None,
};

impl Domain for PowerProfileDomain {
    fn name(&self) -> &'static str {
        "power-profile"
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake.clone());
        profile_probe().set_wake(wake);
    }

    fn needs_poll(&self) -> bool {
        false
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

    fn take_events(&mut self) -> Vec<super::DomainEvent> {
        if self.events.is_none() {
            self.events =
                super::events::spawn_dbus_watch(SERVICE, "onProfileChanged", self.wake.clone());
        }
        let mut events = self
            .events
            .as_ref()
            .map(super::events::DbusWatch::drain)
            .unwrap_or_default();
        let probe = profile_probe();
        if !events.is_empty() {
            probe.request_now();
        }
        if probe.take_completed()
            && let Some(profile) = probe.cached()
        {
            events.push(DomainEvent::new("readProfile", json!(profile)));
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("power-profile", member);
        }
        match member {
            "profileStore.path" => Ok(json!(profile_store_path().to_string_lossy())),
            "profileStore.get" => {
                let key = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("get expects a key"))?;
                let store = open_store();
                Ok(store.get(key).cloned().unwrap_or(Value::Null))
            }
            "profileStore.ready" => Ok(json!(true)),
            "profileStore.set" => {
                let key = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("set expects a key"))?;
                let Some(value) = args.get(1) else {
                    return Err(bad_arg("set expects a value"));
                };
                let mut store = open_store();
                Ok(json!(store.set(key, value.clone())))
            }
            "profileStore.reload" => {
                let mut store = open_store();
                store.reload();
                Ok(Value::Null)
            }
            "profileStore.dump" => Ok(json!(open_store().dump())),
            "readProfile" => Ok(json!(
                profile_probe()
                    .get(Duration::from_millis(PROFILE_POLL_MIN_INTERVAL_MS))
                    .unwrap_or_else(|| "unknown".to_string())
            )),
            "writeProfile" => {
                let name = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("writeProfile expects a profile name"))?;
                let profile = profile_from_string(name);
                write_profile_value(profile).map_err(|message| AppletError {
                    kind: AppletErrorKind::CallFailed,
                    message: format!("power-profile writeProfile: {message}"),
                })?;
                if profile != Profile::Unknown {
                    profile_probe().set_cached(profile.as_str().to_string());
                }
                Ok(Value::Null)
            }
            "onProfileChanged" => Err(no_sample("onProfileChanged")),
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn profile_name_mapping_pins_unknown_edges() {
        assert_eq!(profile_from_string("performance"), Profile::Performance);
        assert_eq!(profile_from_string("balanced"), Profile::Balanced);
        assert_eq!(profile_from_string("power-saver"), Profile::PowerSaver);
        assert_eq!(profile_from_string("powersave"), Profile::Unknown);
        assert_eq!(profile_from_string("turbo"), Profile::Unknown);
        assert_eq!(profile_from_string(""), Profile::Unknown);
        assert_eq!(profile_from_string("Balanced"), Profile::Unknown);
    }

    #[test]
    fn restore_decision_edges() {
        assert_eq!(profile_to_restore(Profile::Balanced, None), None);
        assert_eq!(
            profile_to_restore(Profile::Performance, Some(Profile::Performance)),
            None
        );
        assert_eq!(
            profile_to_restore(Profile::Unknown, Some(Profile::Performance)),
            None
        );
        assert_eq!(
            profile_to_restore(Profile::Balanced, Some(Profile::Performance)),
            Some(Profile::Performance)
        );
        assert_eq!(
            profile_to_restore(Profile::Performance, Some(Profile::PowerSaver)),
            Some(Profile::PowerSaver)
        );
    }

    #[test]
    fn busctl_property_parsing() {
        assert_eq!(
            parse_busctl_string_property("s \"balanced\"\n"),
            Some("balanced".to_string())
        );
        assert_eq!(
            parse_profile_property("s \"power-saver\""),
            Profile::PowerSaver
        );
        assert_eq!(parse_profile_property("s \"turbo\""), Profile::Unknown);
        assert_eq!(
            parse_busctl_string_property("balanced"),
            Some("balanced".to_string())
        );
    }

    #[test]
    fn store_keys_accept_bool_and_known_profiles_only() {
        let mut dir = env::temp_dir();
        dir.push(format!("tinshell-profile-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("state.json");
        let mut store = StateStore::new(&path, 1, profile_store_keys());
        assert!(store.set("autoProfile", json!(true)));
        assert!(!store.set("autoProfile", json!("yes")));
        assert!(store.set("profile", json!("performance")));
        assert!(!store.set("profile", json!("turbo")));
        assert!(!store.set("unknown", json!(1)));
        assert_eq!(store.get("autoProfile"), Some(&json!(true)));
        assert_eq!(store.get("profile"), Some(&json!("performance")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn domain_reports_store_path_and_stream_marker() {
        let mut domain = PowerProfileDomain::default();
        assert!(domain.call("profileStore.path", &[]).unwrap().is_string());
        assert!(domain.take_events().is_empty());
        assert_eq!(
            domain.call("onProfileChanged", &[]).unwrap_err().kind,
            AppletErrorKind::NoSample
        );
        assert_eq!(
            domain.call("writeProfile", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
}
