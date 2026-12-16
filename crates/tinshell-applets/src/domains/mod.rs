//! OS-domain modules served by the applets backend.

use std::collections::BTreeMap;

use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

pub mod battery;
pub mod bluetooth;
pub mod brightness;
pub mod cpu;
pub mod fs;
pub mod media_window;
pub mod mpris;
pub mod network;
pub mod power;
pub mod power_profile;
pub mod power_supply_events;
pub mod screengrab;
pub mod screengrab_naming;
pub mod system;
pub mod tablet;
pub mod tlp;
pub mod volume;
pub mod wifi;
pub mod workspaces;

/// One OS domain exposed to applet consumers.
pub trait Domain: Send {
    /// Domain name used as the first request token.
    fn name(&self) -> &'static str;

    /// Supported member names.
    fn members(&self) -> &'static [&'static str];

    /// Invoke one member with its typed arguments.
    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError>;
}

pub fn register_all(domains: &mut BTreeMap<String, Box<dyn Domain>>) {
    let entries: Vec<Box<dyn Domain>> = vec![
        Box::new(battery::BatteryDomain),
        Box::new(bluetooth::BluetoothDomain),
        Box::new(brightness::BrightnessDomain),
        Box::new(cpu::CpuDomain),
        Box::new(fs::FsDomain),
        Box::new(media_window::MediaWindowDomain),
        Box::new(mpris::MprisDomain),
        Box::new(network::NetworkDomain),
        Box::new(power::PowerDomain),
        Box::new(power_profile::PowerProfileDomain),
        Box::new(power_supply_events::PowerSupplyEventsDomain),
        Box::new(screengrab::ScreengrabDomain),
        Box::new(screengrab_naming::ScreengrabNamingDomain),
        Box::new(system::SystemDomain),
        Box::new(tablet::TabletDomain),
        Box::new(tlp::TlpDomain),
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
