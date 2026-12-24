//! TLP profile fallback domain.

use std::sync::OnceLock;
use std::time::Duration;

use serde_json::{Value, json};
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::run_bounded;
use super::power_profile::{Profile, cached_profile, read_profile_value};
use super::probe::AsyncProbe;
use super::{Domain, DomainEvent, unknown};

/// Parse `tlp-stat -s` output into a profile when a line names one.
pub fn parse_tlp_stat(text: &str) -> Option<Profile> {
    if text.contains("performance") {
        return Some(Profile::Performance);
    }
    if text.contains("power-saver") || text.contains("powersave") {
        return Some(Profile::PowerSaver);
    }
    if text.contains("balanced") {
        return Some(Profile::Balanced);
    }
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("Mode:") else {
            continue;
        };
        let mode = rest.trim().to_lowercase();
        if mode.contains("performance") {
            return Some(Profile::Performance);
        }
        if mode.contains("power") {
            return Some(Profile::PowerSaver);
        }
        if mode.contains("balanced") || mode.contains("default") {
            return Some(Profile::Balanced);
        }
    }
    None
}

/// Colour key for a profile: red for performance, green for power-saver, else none.
pub fn tlp_profile_colour(profile: &str) -> &'static str {
    match profile {
        "performance" => "red",
        "power-saver" => "green",
        _ => "none",
    }
}

/// Read the active profile, falling back to `tlp-stat -s` when the daemon is silent.
pub fn read_tlp_profile() -> Profile {
    let primary = read_profile_value();
    if primary != Profile::Unknown {
        return primary;
    }
    match run_bounded("tlp-stat", &["-s"], 1500) {
        Ok(output) if output.success => parse_tlp_stat(&output.stdout).unwrap_or(Profile::Balanced),
        _ => Profile::Balanced,
    }
}

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

/// Poll floor for TLP fallback reads; profile changes arrive from the watch.
const TLP_POLL_MIN_INTERVAL_MS: u64 = 15_000;

fn read_tlp_profile_cached() -> Profile {
    if let Some(profile) = cached_profile()
        && profile != "unknown"
    {
        return super::power_profile::profile_from_string(&profile);
    }
    read_tlp_profile()
}

fn tlp_probe() -> &'static AsyncProbe<String> {
    static PROBE: OnceLock<AsyncProbe<String>> = OnceLock::new();
    PROBE.get_or_init(|| {
        AsyncProbe::new("tlp-probe", || {
            read_tlp_profile_cached().as_str().to_string()
        })
    })
}

#[derive(Default)]
pub struct TlpDomain {
    wake: Option<super::events::WakeFlag>,
}

impl Domain for TlpDomain {
    fn name(&self) -> &'static str {
        "tlp"
    }

    fn members(&self) -> &'static [&'static str] {
        &["tlpProfile", "tlpProfileColour"]
    }

    fn attach_wake(&mut self, wake: super::events::WakeFlag) {
        self.wake = Some(wake.clone());
        tlp_probe().set_wake(wake);
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn take_events(&mut self) -> Vec<DomainEvent> {
        let probe = tlp_probe();
        let mut events = Vec::new();
        if probe.take_completed()
            && let Some(profile) = probe.cached()
        {
            events.push(DomainEvent::new("tlpProfile", json!(profile)));
        }
        events
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("tlp", member);
        }
        match member {
            "tlpProfile" => {
                if let Some(first) = args.first()
                    && !first.is_null()
                    && first.as_f64().is_none()
                {
                    return Err(bad_arg("poll interval must be a number"));
                }
                Ok(json!(
                    tlp_probe()
                        .get(Duration::from_millis(TLP_POLL_MIN_INTERVAL_MS))
                        .unwrap_or_else(|| "balanced".to_string())
                ))
            }
            "tlpProfileColour" => {
                let profile = args
                    .first()
                    .and_then(Value::as_str)
                    .ok_or_else(|| bad_arg("tlpProfileColour expects a profile name"))?;
                Ok(json!(tlp_profile_colour(profile)))
            }
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tlp_stat_parsing_matches_the_documented_order() {
        assert_eq!(
            parse_tlp_stat("Mode = performance\n"),
            Some(Profile::Performance)
        );
        assert_eq!(
            parse_tlp_stat("power-saver selected"),
            Some(Profile::PowerSaver)
        );
        assert_eq!(parse_tlp_stat("powersave"), Some(Profile::PowerSaver));
        assert_eq!(parse_tlp_stat("balanced"), Some(Profile::Balanced));
        assert_eq!(parse_tlp_stat("Mode: power"), Some(Profile::PowerSaver));
        assert_eq!(parse_tlp_stat("Mode: default"), Some(Profile::Balanced));
        assert_eq!(parse_tlp_stat("Mode: balanced"), Some(Profile::Balanced));
        assert_eq!(
            parse_tlp_stat("Mode: performance"),
            Some(Profile::Performance)
        );
        assert_eq!(parse_tlp_stat("nothing here"), None);
        assert_eq!(
            parse_tlp_stat("performance balanced"),
            Some(Profile::Performance)
        );
    }

    #[test]
    fn colour_mapping_returns_known_buckets() {
        assert_eq!(tlp_profile_colour("performance"), "red");
        assert_eq!(tlp_profile_colour("power-saver"), "green");
        assert_eq!(tlp_profile_colour("balanced"), "none");
        assert_eq!(tlp_profile_colour("unknown"), "none");
    }

    #[test]
    fn domain_answers_colour_and_validates_arguments() {
        let mut domain = TlpDomain::default();
        assert_eq!(
            domain
                .call("tlpProfileColour", &[json!("performance")])
                .unwrap(),
            json!("red")
        );
        assert_eq!(
            domain.call("tlpProfileColour", &[]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("tlpProfile", &[json!("bad")]).unwrap_err().kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
}
