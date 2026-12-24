//! Kernel power-supply uevent filter domain.

use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::{Domain, unknown};

/// Device names the battery applet reacts to.
pub fn is_power_supply_device(name: &str) -> bool {
    name.contains("BAT") || name.contains("AC")
}

/// The stream member cannot report a sample until a kernel uevent fires.
fn no_sample() -> AppletError {
    AppletError {
        kind: AppletErrorKind::NoSample,
        message: "power-supply-events onPowerSupplyEvent is a stream member".to_string(),
    }
}

pub struct PowerSupplyEventsDomain;

impl Domain for PowerSupplyEventsDomain {
    fn name(&self) -> &'static str {
        "power-supply-events"
    }

    fn members(&self) -> &'static [&'static str] {
        &["onPowerSupplyEvent"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("power-supply-events", member);
        }
        if args.first().is_some_and(|value| !value.is_null()) {
            return Err(AppletError {
                kind: AppletErrorKind::BadArg,
                message: "onPowerSupplyEvent takes no arguments".to_string(),
            });
        }
        Err(no_sample())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn device_filter_matches_battery_and_ac_names() {
        assert!(is_power_supply_device("BAT0"));
        assert!(is_power_supply_device("BAT1"));
        assert!(is_power_supply_device("AC0"));
        assert!(is_power_supply_device("AC"));
        assert!(is_power_supply_device("hid-BATTERY"));
        assert!(!is_power_supply_device("ucsi-source-psy-USBC000:001"));
        assert!(!is_power_supply_device("Display"));
    }

    #[test]
    fn domain_reports_stream_marker_and_unknown_member() {
        let mut domain = PowerSupplyEventsDomain;
        assert_eq!(
            domain.call("onPowerSupplyEvent", &[]).unwrap_err().kind,
            AppletErrorKind::NoSample
        );
        assert_eq!(
            domain
                .call("onPowerSupplyEvent", &[json!(1)])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
    }
}
