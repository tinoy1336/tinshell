//! Live applet state fed by the applets backend.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use tinshell_applets::Backend;
use tinshell_applets::applets::battery::ChargeCounter;
use tinshell_applets::domains::battery::battery_ac_state;
use tinshell_ipc::applets::AppletEnvelope;
use tinshell_ui::TextBuffer;

use crate::clock::ReadoutSource;
use crate::config::{ConfigColour, DockConfig};
use crate::input::PanelOrigin;
use crate::layout::{Axis, DockGeometry};
use crate::live::{
    EasedValue, ElementFade, ReleaseSettle, RingSmoother, SPIN_EASE_BACK_MS, SPIN_TURN_MS,
    StepIcon, ValueTick, ease_out_cubic, ease_quad_in_out, frame_deadline_ms, frame_interval_ms,
};
use crate::panels::{icon_centre_y_to_value, value_to_icon_centre_y};
use crate::runner::ExternalRunner;

fn value_of<F>(envelope: AppletEnvelope, read: F) -> Option<Value>
where
    F: FnOnce(&Value) -> Option<Value>,
{
    match envelope {
        AppletEnvelope::Ok(value) => read(&value).or(Some(value)),
        AppletEnvelope::Error(_) => None,
    }
}

fn event_values(value: &Value) -> Vec<Value> {
    value
        .get("event")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| vec![value.clone()])
}

fn option_f64_changed(before: Option<f64>, after: Option<f64>) -> bool {
    match (before, after) {
        (None, None) => false,
        (Some(a), Some(b)) => (a - b).abs() > f64::EPSILON,
        _ => true,
    }
}

fn call_ok(backend: &mut Backend, domain: &str, member: &str, args: &[Value]) -> Option<Value> {
    value_of(backend.call(domain, member, args), |value| {
        Some(value.clone())
    })
}

fn call_str(backend: &mut Backend, domain: &str, member: &str, args: &[Value]) -> Option<String> {
    match backend.call(domain, member, args) {
        AppletEnvelope::Ok(Value::String(text)) => Some(text),
        _ => None,
    }
}

fn call_bool(backend: &mut Backend, domain: &str, member: &str, args: &[Value]) -> Option<bool> {
    match backend.call(domain, member, args) {
        AppletEnvelope::Ok(Value::Bool(value)) => Some(value),
        _ => None,
    }
}

mod applets;
mod continuous;
mod models;
mod refresh;
mod step;
mod updates;

use applets::RING_DEADBAND;

pub use applets::*;
pub use continuous::*;
pub use models::*;
pub use step::*;
