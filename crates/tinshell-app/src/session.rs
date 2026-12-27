//! Shared window session records, close semantics and compositor placement.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tinshell_state::StateKey;

use crate::event::OutputInfo;

mod hyprland;
mod placement;
mod records;
mod tracker;

pub use hyprland::*;
pub use placement::*;
pub use records::*;
pub use tracker::*;

/// True when a path exists and is non-empty. Shared restore predicate helper.
pub fn path_exists(path: &str) -> bool {
    !path.is_empty() && Path::new(path).exists()
}

/// Read a JSON file and extract a window session, returning none on errors.
pub fn read_window_session(path: &Path) -> Option<WindowSession> {
    let raw = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    WindowSession::from_value(&value)
}

#[cfg(test)]
mod tests;
