//! Query combiner, source priority and debounced async scheduling.

use std::path::PathBuf;

use tinshell_config::ConfigStore;
use tinshell_paths::Paths;

use crate::bang_token::{canonical, catalogue_entry, resolve_bang, split_bang};
use crate::config;
use crate::path_util::is_path_shaped;
use crate::sources::applications::AppIndex;
use crate::sources::path::path_rows;
use crate::sources::url::{is_url_query, url_rows};
use crate::state::LauncherState;
use crate::text_tools::{ServiceTable, shape_rows};
use crate::types::{LauncherRow, RowCategory};

/// Everything a synchronous source may read.
pub struct SourceContext<'a> {
    pub config: &'a ConfigStore,
    pub paths: &'a Paths,
    pub apps: &'a AppIndex,
    pub emoji: &'a LauncherState,
    pub emoji_mode: bool,
    pub history: &'a [String],
    pub now_ms: u64,
    pub home: String,
    pub cwd: PathBuf,
    pub tree_root: PathBuf,
    pub services: &'a ServiceTable,
}

/// One batch of rows emitted by the combiner.
#[derive(Debug, Clone, PartialEq)]
pub struct ResultBatch {
    pub results: Vec<LauncherRow>,
    pub incremental: bool,
    pub emoji_mode: bool,
}

/// Work to kick off after the debounce settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncWork {
    pub query: String,
    pub debounce_ms: u64,
    pub sequence: u64,
    pub want_implicit_calc: bool,
    pub py_query: Option<String>,
    pub q_query: Option<String>,
    pub bang_preview: Option<String>,
}

/// What an async source contributed.
#[derive(Debug, Clone, PartialEq)]
pub enum AsyncOutcome {
    Calculated(Option<LauncherRow>),
    Python(Option<LauncherRow>),
    Preview {
        rows: Vec<LauncherRow>,
        replace: bool,
    },
}

#[derive(Debug, Clone, Default)]
struct Pending {
    apps: Vec<LauncherRow>,
    history: Vec<LauncherRow>,
    bangs_sync: Vec<LauncherRow>,
    time: Vec<LauncherRow>,
    units: Vec<LauncherRow>,
    shapes: Vec<LauncherRow>,
    paths: Vec<LauncherRow>,
    urls: Vec<LauncherRow>,
    calc: Option<LauncherRow>,
    bangs_async: Vec<LauncherRow>,
    emoji: Vec<LauncherRow>,
}

/// Combiner state and callbacks.
#[derive(Default)]
pub struct Combiner {
    query: String,
    emoji_mode: bool,
    busy: bool,
    debounce_seq: u64,
    pending: Pending,
    pending_work: Option<AsyncWork>,
    last_batch: Option<ResultBatch>,
}

struct QueryFlags {
    is_bang: bool,
    is_path: bool,
    is_url: bool,
    emoji_only: bool,
    time_enabled: bool,
    units_enabled: bool,
}

fn collect_sync_sources(
    text: &str,
    trimmed: &str,
    ctx: &SourceContext<'_>,
    flags: &QueryFlags,
    emoji_mode: bool,
    pending: &mut Pending,
) -> Option<String> {
    let mut bang_preview = None;
    if !flags.emoji_only && (flags.is_path || flags.is_url) {
        if flags.is_path {
            pending.paths = path_rows(trimmed, ctx);
        }
        if flags.is_url {
            pending.urls = url_rows(trimmed, ctx);
        }
    } else if !flags.emoji_only {
        collect_application_sources(text, trimmed, ctx, flags, pending, &mut bang_preview);
    }
    if config::bool_value(ctx.config, "sources.emoji", true)
        && (flags.emoji_only || (!flags.is_bang && !flags.is_path && !flags.is_url))
        && let Some(row) =
            crate::sources::emoji::emoji_row(trimmed, emoji_mode, ctx.emoji, ctx.config)
    {
        pending.emoji = vec![row];
    }
    bang_preview
}

fn collect_application_sources(
    text: &str,
    trimmed: &str,
    ctx: &SourceContext<'_>,
    flags: &QueryFlags,
    pending: &mut Pending,
    bang_preview: &mut Option<String>,
) {
    if config::bool_value(ctx.config, "sources.applications", true) {
        pending.apps = ctx.apps.search(trimmed);
    }
    if !flags.is_bang {
        let mut seen: std::collections::HashSet<String> =
            pending.apps.iter().map(|row| row.id.clone()).collect();
        pending.history = crate::sources::history::history_rows(trimmed, ctx.history, ctx.apps)
            .into_iter()
            .filter(|row| seen.insert(row.id.clone()))
            .collect();
    }
    if config::bool_value(ctx.config, "sources.bangs", true) {
        pending.bangs_sync = crate::sources::bangs::bang_rows(text, ctx);
        let stripped = text.trim_start();
        if stripped.starts_with('!') {
            let (bang, arg) = split_bang(stripped);
            let cmd = resolve_bang(bang).unwrap_or(bang);
            if let Some(entry) = catalogue_entry(cmd)
                && entry.enrich.is_some()
                && !arg.trim().is_empty()
            {
                *bang_preview = Some(text.to_string());
            }
        }
    }
    if flags.time_enabled && !flags.is_bang {
        pending.time = crate::time::time_convert_at(trimmed, ctx.now_ms as i64);
    }
    if flags.units_enabled && !flags.is_bang {
        pending.units = crate::sources::units::unit_rows(trimmed);
    }
    if !flags.is_bang {
        pending.shapes = shape_rows_for(trimmed, ctx.now_ms as i64);
    }
}

fn schedule_async_work(
    combiner: &mut Combiner,
    ctx: &SourceContext<'_>,
    text: &str,
    trimmed: &str,
    is_bang: bool,
    bang_preview: Option<String>,
) {
    let want_implicit_calc = !is_bang
        && config::bool_value(ctx.config, "sources.calc", true)
        && crate::sources::calc::looks_like_math(trimmed)
        && combiner.pending.time.is_empty()
        && combiner.pending.units.is_empty()
        && combiner.pending.shapes.is_empty();
    let py_query = crate::sources::bangs::is_py_bang(text);
    let q_query = crate::sources::bangs::is_q_bang(text);
    let want_bang_async = py_query.is_some() || q_query.is_some() || bang_preview.is_some();
    if !want_implicit_calc && !want_bang_async {
        return;
    }
    let sequence = combiner.debounce_seq;
    combiner.pending_work = Some(AsyncWork {
        query: combiner.query.clone(),
        debounce_ms: config::calc_debounce_ms(ctx.config),
        sequence,
        want_implicit_calc,
        py_query,
        q_query,
        bang_preview,
    });
}

impl Combiner {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            emoji_mode: false,
            busy: false,
            debounce_seq: 0,
            pending: Pending::default(),
            pending_work: None,
            last_batch: None,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn is_emoji_mode(&self) -> bool {
        self.emoji_mode
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn pending_work(&self) -> Option<&AsyncWork> {
        self.pending_work.as_ref()
    }

    pub fn take_pending_work(&mut self) -> Option<AsyncWork> {
        self.pending_work.take()
    }

    pub fn last_batch(&self) -> Option<&ResultBatch> {
        self.last_batch.as_ref()
    }

    pub fn set_emoji_mode(&mut self, on: bool, ctx: &SourceContext<'_>) -> Option<ResultBatch> {
        if on == self.emoji_mode {
            return None;
        }
        self.emoji_mode = on;
        let query = self.query.clone();
        Some(self.query_did_change(&query, ctx))
    }

    fn snapshot(&self) -> Vec<LauncherRow> {
        let mut all = Vec::new();
        all.extend(self.pending.urls.clone());
        all.extend(self.pending.paths.clone());
        all.extend(self.pending.history.clone());
        all.extend(self.pending.bangs_sync.clone());
        all.extend(self.pending.bangs_async.clone());
        all.extend(self.pending.time.clone());
        all.extend(self.pending.units.clone());
        all.extend(self.pending.shapes.clone());
        if let Some(calc) = &self.pending.calc {
            all.push(calc.clone());
        }
        all.extend(self.pending.apps.clone());
        all.extend(self.pending.emoji.clone());
        all.sort_by_key(|row| {
            if let Some(rank) = row.recent_rank {
                (1u8, rank)
            } else {
                (row.category.priority(), usize::MAX)
            }
        });
        all
    }

    /// Recompute sources for `text`. Cancels any scheduled async work before
    /// any early return, so a stale kickoff can never merge.
    pub fn query_did_change(&mut self, text: &str, ctx: &SourceContext<'_>) -> ResultBatch {
        self.query = text.to_string();
        let trimmed = text.trim();

        if trimmed.starts_with(':') && !self.emoji_mode {
            self.emoji_mode = true;
        }
        let flags = QueryFlags {
            is_bang: trimmed.starts_with('!'),
            is_path: is_path_shaped(trimmed),
            is_url: is_url_query(trimmed, ctx.apps),
            time_enabled: config::bool_value(ctx.config, "sources.time", true),
            units_enabled: config::bool_value(ctx.config, "sources.units", true),
            emoji_only: self.emoji_mode,
        };
        let mut pending = Pending::default();
        let bang_preview =
            collect_sync_sources(text, trimmed, ctx, &flags, self.emoji_mode, &mut pending);
        self.pending = pending;
        self.pending_work = None;
        self.debounce_seq += 1;
        let batch = ResultBatch {
            results: self.snapshot(),
            incremental: false,
            emoji_mode: self.emoji_mode,
        };
        self.last_batch = Some(batch.clone());

        if flags.emoji_only || flags.is_path || flags.is_url {
            return batch;
        }
        schedule_async_work(self, ctx, text, trimmed, flags.is_bang, bang_preview);
        batch
    }

    /// Check whether a timer sequence still owns the query.
    pub fn accepts_sequence(&self, sequence: u64) -> bool {
        sequence == self.debounce_seq
    }

    /// Apply one async contribution if the query still matches.
    pub fn apply_async(&mut self, query: &str, outcome: AsyncOutcome) -> Option<ResultBatch> {
        if query != self.query {
            return None;
        }
        match outcome {
            AsyncOutcome::Calculated(row) => {
                self.pending.calc = row;
            }
            AsyncOutcome::Python(row) => {
                self.pending.bangs_async = row.into_iter().collect();
            }
            AsyncOutcome::Preview { rows, replace } => {
                if replace && !rows.is_empty() {
                    self.pending.bangs_sync.clear();
                }
                self.pending.bangs_async = if rows.is_empty() {
                    self.pending.bangs_async.clone()
                } else {
                    rows
                };
            }
        }
        let batch = ResultBatch {
            results: self.snapshot(),
            incremental: true,
            emoji_mode: self.emoji_mode,
        };
        self.last_batch = Some(batch.clone());
        Some(batch)
    }

    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    /// Drop any scheduled kickoff and pending preview.
    pub fn cancel(&mut self) {
        self.debounce_seq += 1;
        self.pending_work = None;
        self.busy = false;
    }
}

/// Run `!py` through python3 under a timeout cap.
pub fn run_python(query: &str, timeout_ms: u64) -> Option<LauncherRow> {
    let secs = timeout_ms.max(100).div_ceil(1000).max(1);
    let output = std::process::Command::new("timeout")
        .arg(secs.to_string())
        .arg("python3")
        .arg("-c")
        .arg(crate::sources::bangs::python_program())
        .arg(query)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    crate::sources::bangs::python_row(query, &stdout)
}

/// Whether a catalogue entry opts into previews.
pub fn enrichment_for(query: &str) -> Option<&'static str> {
    let trimmed = query.trim_start();
    let (bang, arg) = split_bang(trimmed);
    if arg.trim().is_empty() {
        return None;
    }
    let cmd = resolve_bang(bang)?;
    let entry = catalogue_entry(cmd)?;
    let _ = canonical(entry);
    entry.enrich
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::sources::applications::AppIndex;
    use std::path::Path;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tinshell_paths::MapEnv;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    pub struct Fixture {
        pub dir: PathBuf,
        pub paths: Paths,
        pub config: ConfigStore,
        pub apps: AppIndex,
        pub emoji: LauncherState,
        pub services: ServiceTable,
    }

    impl Fixture {
        pub fn new(name: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!(
                "tinshell-launcher-{name}-{}-{n}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("home")).unwrap();
            std::fs::create_dir_all(dir.join("apps")).unwrap();
            let paths = Paths::resolve(
                &MapEnv::new()
                    .with("HOME", dir.join("home").to_string_lossy())
                    .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                    .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                    .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                    .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                    .with("XDG_RUNTIME_DIR", dir.join("run").to_string_lossy()),
            )
            .unwrap();
            let config = config::open(&paths);
            let apps = AppIndex::from_dir(Path::new("/nonexistent"));
            let emoji = LauncherState::at_path(dir.join("state/emoji/state.json"));
            let services = crate::text_tools::parse_services("ssh 22/tcp\n");
            Self {
                dir,
                paths,
                config,
                apps,
                emoji,
                services,
            }
        }

        pub fn context<'a>(&'a self, history: &'a [String]) -> SourceContext<'a> {
            SourceContext {
                config: &self.config,
                paths: &self.paths,
                apps: &self.apps,
                emoji: &self.emoji,
                emoji_mode: false,
                history,
                now_ms: 1_700_000_000_000,
                home: self.dir.join("home").to_string_lossy().into_owned(),
                cwd: self.dir.clone(),
                tree_root: self.dir.clone(),
                services: &self.services,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
mod tests;

fn shape_rows_for(text: &str, now_ms: i64) -> Vec<LauncherRow> {
    shape_rows(text, now_ms)
        .into_iter()
        .map(|shape| {
            LauncherRow::new(
                format!("shape:{}", shape.title),
                shape.title,
                RowCategory::Calc,
            )
            .description(shape.description)
            .icon("accessories-calculator")
            .action(crate::types::RowAction::Preview)
        })
        .collect()
}
