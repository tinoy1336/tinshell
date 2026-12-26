//! Lazy app lifecycle, loaded-set memory and exclusive restore claims.
//!
//! A resident instance registers apps that load on first use and unload after
//! their last window closes. The loaded set lives per owner under the runtime
//! directory so a restart can restore what was running. Global restore signals
//! are arbitrated by an exclusive claim per app so two resident instances
//! never mount one app on the same durable data.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tinshell_paths::Paths;

use crate::timers::MAX_TIMER_MS;

/// Default idle grace before an app unloads after its last window closes.
pub const DEFAULT_GRACE_MS: f64 = 60_000.0;

pub type LazyMount<S> = fn(&mut S) -> Result<(), String>;
pub type LazyUnmount<S> = fn(&mut S);
pub type LazyRestoreIf<S> = fn(&S) -> bool;

fn never_restore<S>(_: &S) -> bool {
    false
}

/// One lazy app's callbacks and unload grace.
#[derive(Debug, Clone)]
pub struct LazyAppSpec<S> {
    pub name: String,
    pub grace_ms: f64,
    pub mount: LazyMount<S>,
    pub unmount: LazyUnmount<S>,
    pub restore_if: LazyRestoreIf<S>,
}

impl<S> LazyAppSpec<S> {
    pub fn new(name: impl Into<String>, mount: LazyMount<S>, unmount: LazyUnmount<S>) -> Self {
        Self {
            name: name.into(),
            grace_ms: DEFAULT_GRACE_MS,
            mount,
            unmount,
            restore_if: never_restore,
        }
    }

    /// Idle grace in milliseconds. Non-finite or non-positive values disable
    /// the unload timer; larger values clamp to the uint32 range.
    pub fn grace_ms(mut self, grace_ms: f64) -> Self {
        self.grace_ms = grace_ms;
        self
    }

    pub fn restore_if(mut self, restore_if: LazyRestoreIf<S>) -> Self {
        self.restore_if = restore_if;
        self
    }
}

struct LazyEntry<S> {
    spec: LazyAppSpec<S>,
    loaded: bool,
}

/// Per-owner loaded-set memory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedMemory {
    #[serde(default)]
    pub loaded: Vec<String>,
    #[serde(default)]
    pub fail_counts: BTreeMap<String, u32>,
}

impl LoadedMemory {
    /// Read the memory file. A missing, unreadable or corrupt file counts as no
    /// memory and reports `file_existed: false`.
    pub fn read(path: &Path) -> LoadedMemoryRead {
        let Ok(raw) = fs::read_to_string(path) else {
            return LoadedMemoryRead {
                memory: LoadedMemory::default(),
                file_existed: false,
            };
        };
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return LoadedMemoryRead {
                memory: LoadedMemory::default(),
                file_existed: false,
            };
        };
        let mut memory = LoadedMemory::default();
        if let Some(loaded) = parsed.get("loaded").and_then(|value| value.as_array()) {
            memory.loaded = loaded
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect();
        }
        if let Some(counts) = parsed.get("failCounts").and_then(|value| value.as_object()) {
            for (name, count) in counts {
                if let Some(count) = count.as_u64() {
                    memory
                        .fail_counts
                        .insert(name.clone(), count.min(u64::from(u32::MAX)) as u32);
                }
            }
        }
        LoadedMemoryRead {
            memory,
            file_existed: true,
        }
    }

    /// Write the memory atomically.
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        tinshell_fs::write_atomic(path, &bytes)
    }
}

/// Loaded memory plus whether a usable file existed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedMemoryRead {
    pub memory: LoadedMemory,
    pub file_existed: bool,
}

/// Exclusive restore claim payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreClaim {
    pub instance: String,
    pub pid: i32,
}

/// Read a claim file, returning none when it is missing or unreadable.
pub fn read_restore_claim(path: &Path) -> Option<RestoreClaim> {
    let raw = fs::read_to_string(path).ok()?;
    let parsed: RestoreClaim = serde_json::from_str(&raw).ok()?;
    Some(parsed)
}

fn pid_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Take an exclusive restore claim. An existing claim held by another live
/// process refuses; a dead or same-instance holder is reclaimed. An unusable
/// claim path grants the claim so a read-only runtime directory does not block
/// a restore.
pub fn take_restore_claim(path: &Path, claim: &RestoreClaim) -> bool {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = fs::create_dir_all(parent);
    }
    for _attempt in 0..2 {
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(mut file) => {
                let bytes = match serde_json::to_vec(claim) {
                    Ok(bytes) => bytes,
                    Err(_) => return true,
                };
                let _ = file.write_all(&bytes);
                return true;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Some(held) = read_restore_claim(path)
                    && held.instance != claim.instance
                    && pid_alive(held.pid)
                {
                    return false;
                }
                let _ = fs::remove_file(path);
            }
            Err(_) => return true,
        }
    }
    false
}

/// Release a claim file. A missing claim is a no-op.
pub fn release_restore_claim(path: &Path) {
    let _ = fs::remove_file(path);
}

/// Result of one restore pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub attempted: Vec<String>,
    pub loaded: Vec<String>,
    pub failed: Vec<String>,
    pub dropped: Vec<String>,
    /// Candidates skipped because another live process holds the claim.
    pub claim_busy: Vec<String>,
}

/// Lazy app registry for one host state type.
pub struct LazyHost<S> {
    entries: BTreeMap<String, LazyEntry<S>>,
    registration_order: Vec<String>,
    unload_deadlines: BTreeMap<String, u64>,
    paths: Option<Paths>,
    instance: String,
    pid: i32,
    production_shell: bool,
    restoring: bool,
    claim_retry: BTreeSet<String>,
    last_error: Option<String>,
}

impl<S> Default for LazyHost<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S> LazyHost<S> {
    /// Registry without restore persistence, for tests and hosts without
    /// runtime paths.
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            registration_order: Vec::new(),
            unload_deadlines: BTreeMap::new(),
            paths: None,
            instance: "shell".to_string(),
            pid: std::process::id() as i32,
            production_shell: false,
            restoring: false,
            claim_retry: BTreeSet::new(),
            last_error: None,
        }
    }

    /// Registry bound to one instance's loaded-set file and restore claims.
    pub fn with_restore(
        paths: Paths,
        instance: impl Into<String>,
        pid: i32,
        production_shell: bool,
    ) -> Self {
        Self {
            paths: Some(paths),
            instance: instance.into(),
            pid,
            production_shell,
            ..Self::new()
        }
    }

    pub fn register(&mut self, spec: LazyAppSpec<S>) {
        self.unload_deadlines.remove(&spec.name);
        if !self.registration_order.contains(&spec.name) {
            self.registration_order.push(spec.name.clone());
        }
        self.entries.insert(
            spec.name.clone(),
            LazyEntry {
                spec,
                loaded: false,
            },
        );
    }

    pub fn is_registered(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn is_loaded(&self, name: &str) -> bool {
        self.entries.get(name).is_some_and(|entry| entry.loaded)
    }

    /// Loaded app names in sorted order.
    pub fn loaded_apps(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|(_, entry)| entry.loaded)
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Load an app once. A failed mount leaves it unloaded and records the
    /// error.
    pub fn ensure_loaded(&mut self, state: &mut S, name: &str) -> bool {
        let Some(entry) = self.entries.get(name) else {
            return false;
        };
        if entry.loaded {
            return true;
        }
        let result = (entry.spec.mount)(state);
        match result {
            Ok(()) => {
                if let Some(entry) = self.entries.get_mut(name) {
                    entry.loaded = true;
                }
                self.unload_deadlines.remove(name);
                self.last_error = None;
                if !self.restoring {
                    self.persist_loaded();
                }
                true
            }
            Err(error) => {
                self.last_error = Some(error);
                false
            }
        }
    }

    /// Arm the idle unload deadline. Non-finite or non-positive grace leaves no
    /// timer; a value above the uint32 range clamps. Returns true when a
    /// deadline was armed.
    pub fn schedule_unload(&mut self, name: &str, now_ms: u64) -> bool {
        let Some(entry) = self.entries.get(name) else {
            return false;
        };
        if !entry.loaded || self.unload_deadlines.contains_key(name) {
            return false;
        }
        let grace = entry.spec.grace_ms;
        if !grace.is_finite() || grace <= 0.0 {
            return false;
        }
        let delay = grace.floor().clamp(0.0, MAX_TIMER_MS as f64) as u64;
        self.unload_deadlines
            .insert(name.to_string(), now_ms.saturating_add(delay));
        true
    }

    /// Cancel a pending idle unload deadline.
    pub fn cancel_unload(&mut self, name: &str) -> bool {
        self.unload_deadlines.remove(name).is_some()
    }

    pub fn next_unload_deadline(&self) -> Option<u64> {
        self.unload_deadlines.values().copied().min()
    }

    /// Unload every app whose grace has elapsed at `now_ms`.
    pub fn poll_unloads(&mut self, state: &mut S, now_ms: u64) -> Vec<String> {
        if self.unload_deadlines.is_empty() {
            return Vec::new();
        }
        let due: Vec<String> = self
            .unload_deadlines
            .iter()
            .filter(|(_, deadline)| **deadline <= now_ms)
            .map(|(name, _)| name.clone())
            .collect();
        let mut unloaded = Vec::new();
        for name in due {
            self.unload_deadlines.remove(&name);
            if self.unload_now(state, &name, true) {
                unloaded.push(name);
            }
        }
        unloaded
    }

    /// Unmount one app now. `persist: false` keeps the loaded-set memory and
    /// the claim for a clean shutdown.
    pub fn unload_now(&mut self, state: &mut S, name: &str, persist: bool) -> bool {
        let Some(entry) = self.entries.get_mut(name) else {
            return false;
        };
        if !entry.loaded {
            return false;
        }
        entry.loaded = false;
        let unmount = entry.spec.unmount;
        self.unload_deadlines.remove(name);
        unmount(state);
        if persist {
            if let Some(paths) = &self.paths {
                release_restore_claim(&paths.restore_claim_path(name));
            }
            self.persist_loaded();
        }
        true
    }

    /// Unload every loaded app without clearing the loaded-set memory.
    pub fn unload_all(&mut self, state: &mut S) {
        let names = self.loaded_apps();
        for name in names {
            self.unload_now(state, &name, false);
        }
    }

    /// Write the currently loaded set to this instance's memory file.
    pub fn persist_loaded(&mut self) {
        if self.restoring {
            return;
        }
        let Some(paths) = self.paths.clone() else {
            return;
        };
        let path = self.loaded_state_path(&paths);
        let prior = LoadedMemory::read(&path);
        let memory = LoadedMemory {
            loaded: self.loaded_apps(),
            fail_counts: prior.memory.fail_counts,
        };
        let _ = memory.write(&path);
    }

    fn loaded_state_path(&self, paths: &Paths) -> PathBuf {
        if self.production_shell {
            paths.lazy_loaded_path(None)
        } else {
            paths.lazy_loaded_path(Some(&self.instance))
        }
    }

    /// Restore candidates from the loaded set and the apps' durable restore
    /// signals. Two consecutive failed restores drop an app from the loaded
    /// set; a failed load releases its claim.
    pub fn restore(&mut self, state: &mut S) -> RestoreReport {
        let Some(paths) = self.paths.clone() else {
            return RestoreReport::default();
        };
        let memory_path = self.loaded_state_path(&paths);
        let read = LoadedMemory::read(&memory_path);
        let mut memory = read.memory.clone();

        let mut candidates: Vec<String> = Vec::new();
        for name in &memory.loaded {
            if self.entries.contains_key(name) && !candidates.contains(name) {
                candidates.push(name.clone());
            }
        }
        if self.production_shell || !read.file_existed {
            for name in &self.registration_order {
                if let Some(entry) = self.entries.get(name)
                    && (entry.spec.restore_if)(state)
                    && !candidates.contains(name)
                {
                    candidates.push(name.clone());
                }
            }
        }
        candidates.sort_by_key(|name| {
            self.registration_order
                .iter()
                .position(|registered| registered == name)
                .unwrap_or(usize::MAX)
        });

        let claim = RestoreClaim {
            instance: self.instance.clone(),
            pid: self.pid,
        };
        let mut to_restore = Vec::new();
        let mut report = RestoreReport::default();
        for name in candidates {
            if take_restore_claim(&paths.restore_claim_path(&name), &claim) {
                to_restore.push(name);
            } else {
                self.claim_retry.insert(name.clone());
                report.claim_busy.push(name);
            }
        }

        self.restoring = true;
        for name in &to_restore {
            report.attempted.push(name.clone());
            if self.ensure_loaded(state, name) {
                memory.fail_counts.remove(name);
                report.loaded.push(name.clone());
            } else {
                release_restore_claim(&paths.restore_claim_path(name));
                let count = memory.fail_counts.entry(name.clone()).or_insert(0);
                *count += 1;
                report.failed.push(name.clone());
                if *count >= 2 {
                    memory.loaded.retain(|entry| entry != name);
                    report.dropped.push(name.clone());
                }
            }
        }
        self.restoring = false;

        let final_loaded = union_loaded(&memory.loaded, self.loaded_apps());
        if !self.production_shell && !read.file_existed && final_loaded.is_empty() {
            return report;
        }
        let written = LoadedMemory {
            loaded: final_loaded,
            fail_counts: memory.fail_counts,
        };
        let _ = written.write(&memory_path);
        report
    }

    /// True when at least one restorable app waits on another live claim.
    pub fn has_claim_retry(&self) -> bool {
        !self.claim_retry.is_empty()
    }

    /// Retry candidates skipped because another live process held the claim.
    /// Busy candidates stay queued; a failed load counts toward the drop rule.
    pub fn retry_claim_busy(&mut self, state: &mut S) -> RestoreReport {
        let Some(paths) = self.paths.clone() else {
            return RestoreReport::default();
        };
        let mut report = RestoreReport::default();
        if self.claim_retry.is_empty() {
            return report;
        }
        let memory_path = self.loaded_state_path(&paths);
        let read = LoadedMemory::read(&memory_path);
        let mut memory = read.memory.clone();
        let claim = RestoreClaim {
            instance: self.instance.clone(),
            pid: self.pid,
        };
        let pending: Vec<String> = self.claim_retry.iter().cloned().collect();
        self.restoring = true;
        for name in pending {
            if !self.entries.contains_key(&name) {
                self.claim_retry.remove(&name);
                continue;
            }
            if !take_restore_claim(&paths.restore_claim_path(&name), &claim) {
                report.claim_busy.push(name);
                continue;
            }
            self.claim_retry.remove(&name);
            report.attempted.push(name.clone());
            if self.ensure_loaded(state, &name) {
                memory.fail_counts.remove(&name);
                report.loaded.push(name);
            } else {
                release_restore_claim(&paths.restore_claim_path(&name));
                let count = memory.fail_counts.entry(name.clone()).or_insert(0);
                *count += 1;
                report.failed.push(name.clone());
                if *count >= 2 {
                    memory.loaded.retain(|entry| entry != &name);
                    report.dropped.push(name);
                }
            }
        }
        self.restoring = false;
        if !report.loaded.is_empty() || !report.failed.is_empty() {
            let final_loaded = union_loaded(&memory.loaded, self.loaded_apps());
            let written = LoadedMemory {
                loaded: final_loaded,
                fail_counts: memory.fail_counts,
            };
            let _ = written.write(&memory_path);
        }
        report
    }
}

fn union_loaded(saved: &[String], loaded: Vec<String>) -> Vec<String> {
    let mut union: Vec<String> = Vec::new();
    for name in saved.iter().cloned().chain(loaded) {
        if !union.contains(&name) {
            union.push(name);
        }
    }
    union
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-app-lazy-{}-{n}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn paths_at(dir: &Path) -> Paths {
        let env = tinshell_paths::MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        Paths::resolve(&env).unwrap()
    }

    #[derive(Default)]
    struct AppState {
        mounts: usize,
        unmounts: usize,
        restore_note: bool,
        fail: bool,
    }

    fn mount(state: &mut AppState) -> Result<(), String> {
        state.mounts += 1;
        if state.fail {
            Err("boom".to_string())
        } else {
            Ok(())
        }
    }

    fn unmount(state: &mut AppState) {
        state.unmounts += 1;
    }

    fn restore_note(state: &AppState) -> bool {
        state.restore_note
    }

    #[test]
    fn loaded_memory_reports_missing_corrupt_and_valid_files() {
        let dir = scratch_dir("memory");
        let path = dir.join("lazy-loaded.json");
        let missing = LoadedMemory::read(&path);
        assert!(!missing.file_existed);
        assert!(missing.memory.loaded.is_empty());

        fs::write(&path, b"{broken").unwrap();
        let corrupt = LoadedMemory::read(&path);
        assert!(!corrupt.file_existed);

        let memory = LoadedMemory {
            loaded: vec!["notes".into()],
            fail_counts: BTreeMap::from([("notes".to_string(), 1)]),
        };
        memory.write(&path).unwrap();
        let read = LoadedMemory::read(&path);
        assert!(read.file_existed);
        assert_eq!(read.memory, memory);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restore_claim_is_exclusive_reclaims_dead_pids_and_releases() {
        let dir = scratch_dir("claim");
        let path = dir.join("restore-claim-notes");
        let mine = RestoreClaim {
            instance: "shell".into(),
            pid: std::process::id() as i32,
        };
        let other = RestoreClaim {
            instance: "dock".into(),
            pid: std::process::id() as i32,
        };
        assert!(take_restore_claim(&path, &mine));
        assert!(!take_restore_claim(&path, &other));
        assert_eq!(read_restore_claim(&path), Some(mine.clone()));
        release_restore_claim(&path);
        assert!(!path.exists());

        let dead = RestoreClaim {
            instance: "dock".into(),
            pid: i32::MAX,
        };
        assert!(take_restore_claim(&path, &dead));
        assert!(take_restore_claim(&path, &mine));
        release_restore_claim(&path);
        release_restore_claim(&path);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn lazy_host_loads_clamps_grace_and_unloads_on_deadline() {
        let mut host = LazyHost::new();
        host.register(LazyAppSpec::new("notes", mount, unmount).grace_ms(f64::INFINITY));
        let mut state = AppState::default();
        assert!(host.ensure_loaded(&mut state, "notes"));
        assert!(host.ensure_loaded(&mut state, "notes"));
        assert_eq!(state.mounts, 1);
        assert!(!host.schedule_unload("notes", 0));
        assert_eq!(host.next_unload_deadline(), None);

        host.register(LazyAppSpec::new("files", mount, unmount).grace_ms(f64::MAX));
        assert!(host.ensure_loaded(&mut state, "files"));
        assert!(host.schedule_unload("files", 10));
        assert!(!host.schedule_unload("files", 10));
        assert_eq!(host.next_unload_deadline(), Some(10 + MAX_TIMER_MS));
        assert!(
            host.poll_unloads(&mut state, 10 + MAX_TIMER_MS - 1)
                .is_empty()
        );
        assert_eq!(
            host.poll_unloads(&mut state, 10 + MAX_TIMER_MS),
            vec!["files"]
        );
        assert_eq!(state.unmounts, 1);
        assert!(!host.is_loaded("files"));

        host.register(LazyAppSpec::new("annotate", mount, unmount).grace_ms(0.0));
        assert!(host.ensure_loaded(&mut state, "annotate"));
        assert!(!host.schedule_unload("annotate", 0));
        host.register(LazyAppSpec::new("media", mount, unmount).grace_ms(50.0));
        assert!(host.ensure_loaded(&mut state, "media"));
        assert!(host.schedule_unload("media", 100));
        assert!(host.cancel_unload("media"));
        assert!(host.poll_unloads(&mut state, 1000).is_empty());
        assert!(host.is_loaded("media"));
    }

    #[test]
    fn restore_adopts_candidates_and_drops_after_two_failures() {
        let dir = scratch_dir("restore");
        let paths = paths_at(&dir);
        let memory_path = paths.lazy_loaded_path(Some("dock"));
        LoadedMemory {
            loaded: vec!["notes".into(), "files".into()],
            fail_counts: BTreeMap::new(),
        }
        .write(&memory_path)
        .unwrap();

        let mut host =
            LazyHost::with_restore(paths.clone(), "dock", std::process::id() as i32, false);
        host.register(LazyAppSpec::new("notes", mount, unmount).restore_if(restore_note));
        host.register(LazyAppSpec::new("files", mount, unmount).restore_if(restore_note));
        let mut state = AppState {
            restore_note: true,
            ..AppState::default()
        };
        let report = host.restore(&mut state);
        assert_eq!(report.loaded, vec!["notes", "files"]);
        assert_eq!(state.mounts, 2);
        assert!(paths.restore_claim_path("notes").exists());
        assert!(paths.restore_claim_path("files").exists());

        let mut failing =
            LazyHost::with_restore(paths_at(&dir), "dock", std::process::id() as i32, false);
        failing.register(LazyAppSpec::new("notes", mount, unmount));
        let mut bad = AppState {
            fail: true,
            ..AppState::default()
        };
        let first = failing.restore(&mut bad);
        assert_eq!(first.failed, vec!["notes"]);
        assert!(!paths.restore_claim_path("notes").exists());
        let second = failing.restore(&mut bad);
        assert_eq!(second.dropped, vec!["notes"]);
        let memory = LoadedMemory::read(&memory_path);
        assert!(!memory.memory.loaded.contains(&"notes".to_string()));
        assert_eq!(memory.memory.fail_counts.get("notes"), Some(&2));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn island_restore_skips_durable_signal_when_memory_file_exists_and_does_not_write_empty_file() {
        let dir = scratch_dir("island");
        let paths = paths_at(&dir);
        let memory_path = paths.lazy_loaded_path(Some("dock"));
        LoadedMemory {
            loaded: Vec::new(),
            fail_counts: BTreeMap::new(),
        }
        .write(&memory_path)
        .unwrap();
        let mut host =
            LazyHost::with_restore(paths.clone(), "dock", std::process::id() as i32, false);
        host.register(LazyAppSpec::new("notes", mount, unmount).restore_if(restore_note));
        let mut state = AppState {
            restore_note: true,
            ..AppState::default()
        };
        let report = host.restore(&mut state);
        assert!(report.attempted.is_empty());
        assert_eq!(state.mounts, 0);

        let fresh_dir = scratch_dir("island-fresh");
        let fresh_paths = paths_at(&fresh_dir);
        let mut fresh = LazyHost::with_restore(
            fresh_paths.clone(),
            "dock",
            std::process::id() as i32,
            false,
        );
        fresh.register(LazyAppSpec::new("notes", mount, unmount).restore_if(restore_note));
        let report = fresh.restore(&mut state);
        assert_eq!(report.loaded, vec!["notes"]);
        assert!(fresh_paths.lazy_loaded_path(Some("dock")).exists());

        let missing_paths = paths_at(&scratch_dir("island-empty"));
        let mut empty = LazyHost::with_restore(
            missing_paths.clone(),
            "dock",
            std::process::id() as i32,
            false,
        );
        empty.register(LazyAppSpec::new("notes", mount, unmount));
        let report = empty.restore(&mut AppState::default());
        assert!(report.attempted.is_empty());
        assert!(!missing_paths.lazy_loaded_path(Some("dock")).exists());
        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(fresh_dir);
    }

    #[test]
    fn claim_busy_waits_without_failure_count_and_retries_to_union() {
        let dir = scratch_dir("claim-busy");
        let paths = paths_at(&dir);
        let claim_path = paths.restore_claim_path("notes");
        assert!(take_restore_claim(
            &claim_path,
            &RestoreClaim {
                instance: "other".into(),
                pid: std::process::id() as i32,
            }
        ));
        let mut host = LazyHost::with_restore(paths.clone(), "shell", 999_999, true);
        host.register(LazyAppSpec::new("notes", mount, unmount).restore_if(restore_note));
        let mut state = AppState {
            restore_note: true,
            ..AppState::default()
        };
        let report = host.restore(&mut state);
        assert_eq!(report.claim_busy, vec!["notes"]);
        assert!(report.failed.is_empty());
        assert_eq!(state.mounts, 0);
        assert!(host.has_claim_retry());
        let memory = LoadedMemory::read(&paths.lazy_loaded_path(None));
        assert!(memory.memory.fail_counts.is_empty());

        release_restore_claim(&claim_path);
        let retry = host.retry_claim_busy(&mut state);
        assert_eq!(retry.loaded, vec!["notes"]);
        assert_eq!(state.mounts, 1);
        assert!(!host.has_claim_retry());
        let memory = LoadedMemory::read(&paths.lazy_loaded_path(None));
        assert_eq!(memory.memory.loaded, vec!["notes"]);
        assert!(paths.restore_claim_path("notes").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn production_restore_unions_durable_signal_apps_into_loaded_memory() {
        let dir = scratch_dir("union");
        let paths = paths_at(&dir);
        LoadedMemory::default()
            .write(&paths.lazy_loaded_path(None))
            .unwrap();
        let mut host = LazyHost::with_restore(paths.clone(), "shell", 999_999, true);
        host.register(LazyAppSpec::new("notes", mount, unmount).restore_if(restore_note));
        let mut state = AppState {
            restore_note: true,
            ..AppState::default()
        };
        let report = host.restore(&mut state);
        assert_eq!(report.loaded, vec!["notes"]);
        let memory = LoadedMemory::read(&paths.lazy_loaded_path(None));
        assert_eq!(memory.memory.loaded, vec!["notes"]);
        let _ = fs::remove_dir_all(dir);
    }
}
