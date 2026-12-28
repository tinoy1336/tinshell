//! OS-domain modules served by the applets backend.

use std::collections::BTreeMap;

use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

pub mod battery;
pub mod bluetooth;
mod bluetooth_agent;
mod bluetooth_rate;
pub mod brightness;
pub mod commit;
pub mod cpu;
pub mod events;
pub mod fs;
pub mod keyboard;
pub mod media_window;
pub mod mpris;
pub mod network;
pub mod notifications;
pub mod power;
pub mod power_profile;
pub mod power_supply_events;
pub mod probe;
pub mod screengrab;
pub mod screengrab_naming;
pub mod system;
pub mod tablet;
pub mod tlp;
pub mod volume;
pub mod wifi;
pub mod workspaces;

/// One update queued by a domain for its subscribers.
#[derive(Debug, Clone, PartialEq)]
pub struct DomainEvent {
    pub member: String,
    pub value: Value,
}

impl DomainEvent {
    pub fn new(member: impl Into<String>, value: Value) -> Self {
        Self {
            member: member.into(),
            value,
        }
    }
}

/// One OS domain exposed to applet consumers.
pub trait Domain {
    /// Domain name used as the first request token.
    fn name(&self) -> &'static str;

    /// Supported member names.
    fn members(&self) -> &'static [&'static str];

    /// Invoke one member with its typed arguments.
    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError>;

    /// Take events queued since the last drain. The backend publishes them.
    fn take_events(&mut self) -> Vec<DomainEvent> {
        Vec::new()
    }

    /// Install a flag the domain's watcher and worker threads set when they
    /// queue an event, so the host loop can wake before its poll deadline.
    fn attach_wake(&mut self, _wake: self::events::WakeFlag) {}

    /// True when take_events must run even without a wake flag, either because
    /// the domain has time-based checks or because it does not signal wake.
    /// Built-in domains that signal every event override this to false.
    fn needs_poll(&self) -> bool {
        true
    }
}

/// Members whose payload is a stream event instead of a pulled value.
pub const PUSH_MEMBERS: &[&str] = &[
    "battery chargeThresholdStore.changed",
    "battery pluggedSinceStore.changed",
    "bluetooth adapterExists",
    "bluetooth bluetoothActionResult",
    "bluetooth listBluetoothDevices",
    "bluetooth subscribeBluetoothStatus",
    "mpris mprisState",
    "notifications dndEnabled",
    "power-profile onProfileChanged",
    "power-supply-events onPowerSupplyEvent",
    "screengrab recordingState",
    "screengrab showDockState",
    "tablet onTabletChange",
    "wifi savedSsidList",
    "wifi scanWifiNetworks",
    "wifi subscribeWifiStatus",
    "wifi wifiActionResult",
    "workspaces fetchWorkspaceState",
    "workspaces onWorkspaceEvents",
];

/// True when `domain member` is served from the backend event cache.
pub fn is_push_member(domain: &str, member: &str) -> bool {
    PUSH_MEMBERS.iter().any(|entry| {
        entry
            .split_once(' ')
            .is_some_and(|(entry_domain, entry_member)| {
                entry_domain == domain && entry_member == member
            })
    })
}

/// Result of resolving a request token to a registered member name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemberResolution {
    pub name: Option<String>,
    pub ambiguous: Vec<String>,
}

/// Resolve a member token. An exact name wins, then a case-insensitive match,
/// then the domain-word prefix, then one camelCase word. Unknown and
/// ambiguous tokens resolve to no name.
pub fn resolve_member(domain: &str, members: &[&str], token: &str) -> MemberResolution {
    if let Some(exact) = members.iter().find(|member| **member == token) {
        return MemberResolution {
            name: Some((*exact).to_string()),
            ambiguous: Vec::new(),
        };
    }
    let lower = token.to_lowercase();
    let exact_ci: Vec<&str> = members
        .iter()
        .copied()
        .filter(|member| member.to_lowercase() == lower)
        .collect();
    if exact_ci.len() == 1 {
        return MemberResolution {
            name: Some(exact_ci[0].to_string()),
            ambiguous: Vec::new(),
        };
    }
    let domain_word = domain.replace('-', "").to_lowercase();
    let prefixed_token = format!("{domain_word}{lower}");
    let prefixed: Vec<&str> = members
        .iter()
        .copied()
        .filter(|member| member.to_lowercase() == prefixed_token)
        .collect();
    if prefixed.len() == 1 {
        return MemberResolution {
            name: Some(prefixed[0].to_string()),
            ambiguous: Vec::new(),
        };
    }
    let matches: Vec<&str> = members
        .iter()
        .copied()
        .filter(|member| camel_words(member).contains(&lower))
        .collect();
    if matches.len() == 1 {
        return MemberResolution {
            name: Some(matches[0].to_string()),
            ambiguous: Vec::new(),
        };
    }
    let candidates = if !exact_ci.is_empty() {
        exact_ci
    } else if !prefixed.is_empty() {
        prefixed
    } else {
        matches
    };
    MemberResolution {
        name: None,
        ambiguous: candidates.into_iter().map(str::to_string).collect(),
    }
}

fn camel_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for character in name.chars() {
        if character.is_ascii_uppercase() && !current.is_empty() {
            words.push(current.to_lowercase());
            current.clear();
        }
        current.push(character);
    }
    if !current.is_empty() {
        words.push(current.to_lowercase());
    }
    words
}

pub fn register_all(domains: &mut BTreeMap<String, Box<dyn Domain>>) {
    let entries: Vec<Box<dyn Domain>> = vec![
        Box::new(battery::BatteryDomain),
        Box::new(bluetooth::BluetoothDomain),
        Box::new(brightness::BrightnessDomain),
        Box::new(cpu::CpuDomain::default()),
        Box::new(fs::FsDomain),
        Box::new(keyboard::KeyboardDomain),
        Box::new(media_window::MediaWindowDomain),
        Box::new(mpris::MprisDomain),
        Box::new(network::NetworkDomain),
        Box::new(notifications::NotificationsDomain::default()),
        Box::new(power::PowerDomain),
        Box::new(power_profile::PowerProfileDomain::default()),
        Box::new(power_supply_events::PowerSupplyEventsDomain),
        Box::new(screengrab::ScreengrabDomain::default()),
        Box::new(screengrab_naming::ScreengrabNamingDomain),
        Box::new(system::SystemDomain),
        Box::new(tablet::TabletDomain),
        Box::new(tlp::TlpDomain::default()),
        Box::new(volume::VolumeDomain),
        Box::new(wifi::WifiDomain),
        Box::new(workspaces::WorkspacesDomain),
    ];
    for domain in entries {
        domains.insert(domain.name().to_string(), domain);
    }
}

/// Shared not-implemented reply for scaffold domain members.
pub fn pending(member: &str) -> Result<Value, AppletError> {
    Err(AppletError {
        kind: AppletErrorKind::CallFailed,
        message: format!("applets backend member not implemented: {member}"),
    })
}

/// Shared unknown-member reply for scaffold domains.
pub fn unknown(domain: &str, member: &str) -> Result<Value, AppletError> {
    Err(AppletError {
        kind: AppletErrorKind::UnknownPath,
        message: format!("unknown member: {domain}.{member}"),
    })
}

/// Shared bad-argument reply for domain members.
pub(super) fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_resolution_covers_exact_case_prefix_and_camel_words() {
        let members = [
            "batteryState",
            "chargeThresholdStore.set",
            "chargeThresholdStore.get",
        ];
        assert_eq!(
            resolve_member("battery", &members, "batteryState").name,
            Some("batteryState".to_string())
        );
        assert_eq!(
            resolve_member("battery", &members, "BATTERYSTATE").name,
            Some("batteryState".to_string())
        );
        assert_eq!(
            resolve_member("battery", &members, "state").name,
            Some("batteryState".to_string())
        );
        assert_eq!(
            resolve_member("battery", &members, "chargeThresholdStore.set").name,
            Some("chargeThresholdStore.set".to_string())
        );
        assert_eq!(
            resolve_member("battery", &members, "chargeThresholdStore.set")
                .ambiguous
                .len(),
            0
        );
    }

    #[test]
    fn unknown_and_ambiguous_tokens_resolve_to_no_name() {
        let members = ["wifiStatus", "wifiRate"];
        let ambiguous = resolve_member("wifi", &members, "wifi");
        assert_eq!(ambiguous.name, None);
        assert_eq!(
            ambiguous.ambiguous,
            vec!["wifiStatus".to_string(), "wifiRate".to_string()]
        );
        let unknown = resolve_member("wifi", &members, "signal");
        assert_eq!(unknown.name, None);
        assert!(unknown.ambiguous.is_empty());
        let unknown_domain = resolve_member("nope", &[], "state");
        assert_eq!(unknown_domain.name, None);
        assert!(unknown_domain.ambiguous.is_empty());
    }

    #[test]
    fn push_member_table_matches_stream_members() {
        assert!(is_push_member("mpris", "mprisState"));
        assert!(is_push_member("notifications", "dndEnabled"));
        assert!(is_push_member("workspaces", "onWorkspaceEvents"));
        assert!(!is_push_member("mpris", "playPause"));
        assert!(!is_push_member("wifi", "mprisState"));
    }
}
