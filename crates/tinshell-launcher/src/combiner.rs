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
        let mut pending = Pending::default();

        if trimmed.starts_with(':') && !self.emoji_mode {
            self.emoji_mode = true;
        }
        let is_bang = trimmed.starts_with('!');
        let is_path = is_path_shaped(trimmed);
        let is_url = is_url_query(trimmed, ctx.apps);
        let time_enabled = config::bool_value(ctx.config, "sources.time", true);
        let units_enabled = config::bool_value(ctx.config, "sources.units", true);
        let emoji_only = self.emoji_mode;
        let mut bang_preview = None;

        if !emoji_only && (is_path || is_url) {
            if is_path {
                pending.paths = path_rows(trimmed, ctx);
            }
            if is_url {
                pending.urls = url_rows(trimmed, ctx);
            }
        } else if !emoji_only {
            if config::bool_value(ctx.config, "sources.applications", true) {
                pending.apps = ctx.apps.search(trimmed);
            }
            if !is_bang {
                let mut seen: std::collections::HashSet<String> =
                    pending.apps.iter().map(|row| row.id.clone()).collect();
                pending.history =
                    crate::sources::history::history_rows(trimmed, ctx.history, ctx.apps)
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
                        bang_preview = Some(text.to_string());
                    }
                }
            }
            if time_enabled && !is_bang {
                pending.time = crate::time::time_convert_at(trimmed, ctx.now_ms as i64);
            }
            if units_enabled && !is_bang {
                pending.units = crate::sources::units::unit_rows(trimmed);
            }
            if !is_bang {
                for shape in shape_rows(trimmed, ctx.now_ms as i64) {
                    let copy = shape.copy.unwrap_or_else(|| shape.title.clone());
                    pending.shapes.push(
                        LauncherRow::new(
                            format!("shape:{}", shape.title),
                            shape.title,
                            RowCategory::Calc,
                        )
                        .description(shape.description)
                        .icon("accessories-calculator")
                        .action(crate::types::RowAction::Copy(copy)),
                    );
                }
            }
        }

        if config::bool_value(ctx.config, "sources.emoji", true)
            && (emoji_only || (!is_bang && !is_path && !is_url))
            && let Some(row) =
                crate::sources::emoji::emoji_row(trimmed, self.emoji_mode, ctx.emoji, ctx.config)
        {
            pending.emoji = vec![row];
        }

        let ctx_emoji_mode = self.emoji_mode;
        self.pending = pending;
        self.pending_work = None;
        self.debounce_seq += 1;
        let batch = ResultBatch {
            results: self.snapshot(),
            incremental: false,
            emoji_mode: ctx_emoji_mode,
        };
        self.last_batch = Some(batch.clone());

        if emoji_only || is_path || is_url {
            return batch;
        }

        let want_implicit_calc = !is_bang
            && config::bool_value(ctx.config, "sources.calc", true)
            && crate::sources::calc::looks_like_math(trimmed)
            && self.pending.time.is_empty()
            && self.pending.units.is_empty()
            && self.pending.shapes.is_empty();
        let py_query = crate::sources::bangs::is_py_bang(text);
        let q_query = crate::sources::bangs::is_q_bang(text);
        let want_bang_async = py_query.is_some() || q_query.is_some() || bang_preview.is_some();
        if !want_implicit_calc && !want_bang_async {
            return batch;
        }
        let sequence = self.debounce_seq;
        self.pending_work = Some(AsyncWork {
            query: self.query.clone(),
            debounce_ms: config::calc_debounce_ms(ctx.config),
            sequence,
            want_implicit_calc,
            py_query,
            q_query,
            bang_preview,
        });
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
mod tests {
    use super::test_support::Fixture;
    use super::*;

    #[test]
    fn emoji_colon_enters_mode_and_suppresses_other_sources() {
        let fixture = Fixture::new("combiner-emoji");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let batch = combiner.query_did_change(":cat:", &ctx);
        assert!(batch.emoji_mode);
        assert!(combiner.is_emoji_mode());
        assert!(
            batch
                .results
                .iter()
                .all(|row| row.category == RowCategory::Emoji)
        );
        assert!(combiner.pending_work().is_none());
    }

    #[test]
    fn unit_rows_and_shapes_gate_calc_and_order() {
        let fixture = Fixture::new("combiner-units");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let batch = combiner.query_did_change("1 cup to ml", &ctx);
        assert_eq!(batch.results.len(), 1);
        assert_eq!(batch.results[0].title, "1 cup = 250 mL");
        assert!(combiner.pending_work().is_none());
        let shapes = combiner.query_did_change("#ff0000", &ctx);
        assert_eq!(shapes.results[0].title, "#FF0000 — rgb(255, 0, 0)");
        assert!(combiner.pending_work().is_none());
        let math = combiner.query_did_change("15% of 200", &ctx);
        assert!(math.results.is_empty());
        assert!(combiner.pending_work().is_some());
        assert_eq!(combiner.pending_work().unwrap().debounce_ms, 175);
    }

    #[test]
    fn path_and_url_queries_run_only_their_source() {
        let fixture = Fixture::new("combiner-path");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let path_batch = combiner.query_did_change("~/", &ctx);
        assert!(
            path_batch
                .results
                .iter()
                .any(|row| row.category == RowCategory::Path)
        );
        assert!(
            path_batch
                .results
                .iter()
                .all(|row| row.category == RowCategory::Path)
        );
        let url_batch = combiner.query_did_change("https://example.com", &ctx);
        assert_eq!(url_batch.results.len(), 1);
        assert_eq!(url_batch.results[0].category, RowCategory::Url);
        assert!(combiner.pending_work().is_none());
    }

    #[test]
    fn query_change_cancels_pending_kickoff_before_early_return() {
        let fixture = Fixture::new("combiner-cancel");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        combiner.query_did_change("2+2", &ctx);
        assert!(combiner.pending_work().is_some());
        let old_seq = combiner.pending_work().unwrap().sequence;
        let batch = combiner.query_did_change("/", &ctx);
        assert!(combiner.pending_work().is_none());
        assert!(!combiner.accepts_sequence(old_seq));
        assert!(
            batch
                .results
                .iter()
                .all(|row| row.category == RowCategory::Path)
        );
        combiner.query_did_change("2+2", &ctx);
        combiner.cancel();
        assert!(combiner.pending_work().is_none());
    }

    #[test]
    fn bang_query_suppresses_time_units_shapes_and_emoji() {
        let fixture = Fixture::new("combiner-bang");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let batch = combiner.query_did_change("!b64 hello", &ctx);
        assert_eq!(batch.results.len(), 1);
        assert_eq!(batch.results[0].title, "aGVsbG8=");
        assert_eq!(batch.results[0].category, RowCategory::Bang);
        let hints = combiner.query_did_change("!", &ctx);
        assert_eq!(hints.results.len(), 39);
        let narrowed = combiner.query_did_change("!co", &ctx);
        assert_eq!(narrowed.results.len(), 1);
        assert_eq!(narrowed.results[0].title, "!code <path>");
        assert_eq!(
            narrowed.results[0].action,
            crate::types::RowAction::ApplyBang("!code ".into())
        );
    }

    #[test]
    fn path_source_opens_existing_paths_and_offers_create_rows() {
        let fixture = Fixture::new("combiner-path-rows");
        let home = fixture.dir.join("home");
        std::fs::write(home.join("notes.txt"), "hello").unwrap();
        std::fs::create_dir_all(home.join("folder")).unwrap();
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let file = combiner.query_did_change("~/notes.txt", &ctx);
        assert!(
            file.results
                .iter()
                .any(|row| row.title.starts_with("Open — "))
        );
        assert!(
            file.results[0]
                .description
                .as_deref()
                .unwrap()
                .contains("text/plain")
        );
        let dir = combiner.query_did_change("~/folder", &ctx);
        assert_eq!(dir.results.len(), 1);
        assert_eq!(
            dir.results[0].title,
            format!("Open — {}", home.join("folder").display())
        );
        assert!(
            dir.results[0]
                .description
                .as_deref()
                .unwrap()
                .contains("directories")
        );
        let create = combiner.query_did_change("~/newdir/", &ctx);
        assert_eq!(create.results.len(), 2);
        assert!(create.results[0].title.starts_with("Create directory — "));
        assert!(create.results[1].title.starts_with("Create file — "));
        let create_file = combiner.query_did_change("~/new.txt", &ctx);
        assert!(create_file.results[0].title.starts_with("Create file — "));
        assert!(
            create_file.results[1]
                .title
                .starts_with("Create directory — ")
        );
        let glob_missing = combiner.query_did_change("~/new*.txt", &ctx);
        assert!(glob_missing.results.is_empty());
    }

    #[test]
    fn url_source_rewrites_shortcuts_and_opens_plain_urls() {
        let fixture = Fixture::new("combiner-url-rows");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let wiki = combiner.query_did_change("wiki:hyprland", &ctx);
        assert_eq!(wiki.results.len(), 1);
        assert_eq!(
            wiki.results[0].action,
            crate::types::RowAction::Open(
                "https://en.wikipedia.org/w/index.php?search=hyprland".into()
            )
        );
        assert!(
            wiki.results[0]
                .description
                .as_deref()
                .unwrap()
                .contains("https")
        );
        let plain = combiner.query_did_change("https://example.com/a b", &ctx);
        assert_eq!(
            plain.results[0].action,
            crate::types::RowAction::Open("https://example.com/a b".into())
        );
        let label = combiner.query_did_change("note: buy milk", &ctx);
        assert!(
            label
                .results
                .iter()
                .all(|row| row.category != RowCategory::Url)
        );
    }

    #[test]
    fn time_source_answers_through_the_combiner() {
        let fixture = Fixture::new("combiner-time-rows");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let batch = combiner.query_did_change("9pm utc to est", &ctx);
        let row = batch
            .results
            .iter()
            .find(|row| row.category == RowCategory::Time)
            .unwrap();
        assert!(row.title.contains("→"));
        assert!(row.title.contains("EST"));
        assert!(combiner.pending_work().is_none());
    }

    #[test]
    fn emoji_recents_rank_and_show_in_emoji_mode() {
        let mut fixture = Fixture::new("combiner-emoji-recents");
        fixture.emoji.record_glyph("😀", 50, 1000);
        fixture.emoji.record_glyph("🚀", 50, 2000);
        fixture.emoji.record_glyph("🚀", 50, 3000);
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let batch = combiner.set_emoji_mode(true, &ctx).unwrap();
        assert!(batch.emoji_mode);
        let row = &batch.results[0];
        assert_eq!(row.category, RowCategory::Emoji);
        assert_eq!(row.title, "Emoji - 2 recents");
        assert_eq!(row.emoji_entries[0].glyph, "🚀");
        assert_eq!(row.emoji_entries[1].glyph, "😀");
        let matches = combiner.query_did_change(":cat:", &ctx);
        assert_eq!(matches.results[0].category, RowCategory::Emoji);
        assert!(matches.results[0].title.starts_with("Emoji: cat - "));
    }

    #[test]
    fn history_source_matches_past_queries() {
        let fixture = Fixture::new("combiner-history");
        let history = vec!["firefox".to_string(), "1 cup to ml".to_string()];
        let ctx = fixture.context(&history);
        let mut combiner = Combiner::new();
        let batch = combiner.query_did_change("fire", &ctx);
        let row = batch
            .results
            .iter()
            .find(|row| row.category == RowCategory::History)
            .unwrap();
        assert_eq!(row.title, "firefox");
        assert_eq!(
            row.action,
            crate::types::RowAction::CommitQuery("firefox".into())
        );
    }

    #[test]
    fn history_app_row_does_not_duplicate_the_app_result() {
        let mut fixture = Fixture::new("combiner-history-app");
        std::fs::write(
            fixture.dir.join("apps/annotate.desktop"),
            "[Desktop Entry]\nType=Application\nName=Annotate\nIcon=annotate\nExec=annotate\n",
        )
        .unwrap();
        fixture.apps = crate::sources::applications::AppIndex::from_dir(&fixture.dir.join("apps"));
        let history = vec!["annotate".to_string(), "annotate".to_string()];
        let ctx = fixture.context(&history);
        let mut combiner = Combiner::new();
        let batch = combiner.query_did_change("annotate", &ctx);
        let identical = batch
            .results
            .iter()
            .filter(|row| row.id == "app:annotate.desktop")
            .count();
        assert_eq!(identical, 1);
        assert!(
            batch
                .results
                .iter()
                .all(|row| row.category != RowCategory::History)
        );
        let partial = combiner.query_did_change("ann", &ctx);
        let partial_rows = partial
            .results
            .iter()
            .filter(|row| row.title == "Annotate")
            .count();
        assert_eq!(partial_rows, 1);
    }

    #[test]
    fn bang_catalogue_dispatch_covers_text_data_and_path_rows() {
        let fixture = Fixture::new("combiner-bangs");
        let home = fixture.dir.join("home");
        std::fs::write(home.join("shot.png"), "png").unwrap();
        std::fs::write(home.join("notes.txt"), "text").unwrap();
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        let wiki = combiner.query_did_change("!wiki hyprland", &ctx);
        assert_eq!(wiki.results[0].title, "Wikipedia: hyprland");
        let rgb = combiner.query_did_change("!rgb #ff0000", &ctx);
        assert_eq!(rgb.results[0].title, "#FF0000 — rgb(255, 0, 0)");
        let sha = combiner.query_did_change("!sha abc", &ctx);
        assert_eq!(
            sha.results[0].title,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let bad = combiner.query_did_change("!b64d @@@", &ctx);
        assert_eq!(bad.results[0].title, "Not base64");
        assert_eq!(bad.results[0].action, crate::types::RowAction::Refuse);
        let json = combiner.query_did_change("!json [1,2]", &ctx);
        assert_eq!(json.results[0].title, "Valid JSON — 2 items");
        let cron = combiner.query_did_change("!cron @daily", &ctx);
        assert_eq!(cron.results[0].title, "At 00:00");
        let port = combiner.query_did_change("!port 22", &ctx);
        assert_eq!(port.results[0].title, "Port 22 — ssh/tcp");
        assert_eq!(
            port.results[0].description.as_deref(),
            Some("1 /etc/services entry")
        );
        let wc = combiner.query_did_change("!wc one two", &ctx);
        assert_eq!(wc.results[0].title, "2 words");
        let cc = combiner.query_did_change("!cc héllo", &ctx);
        assert_eq!(cc.results[0].title, "5 chars");
        let code = combiner.query_did_change("!code ~/x", &ctx);
        assert_eq!(code.results[0].title, "VS Code: ~/x");
        let url = combiner.query_did_change("!p https://example.com/a.mp4", &ctx);
        assert_eq!(url.results[0].title, "Play: https://example.com/a.mp4");
        let missing = combiner.query_did_change("!p ~/missing.mp4", &ctx);
        assert!(missing.results[0].title.starts_with("Nothing to play:"));
        let not_image = combiner.query_did_change("!a ~/notes.txt", &ctx);
        assert!(
            not_image.results[0]
                .title
                .starts_with("Nothing to annotate:")
        );
        let image = combiner.query_did_change("!a ~/shot.png", &ctx);
        assert!(image.results[0].title.starts_with("Annotate: "));
        let py = combiner.query_did_change("!py 2+2", &ctx);
        assert!(py.results.is_empty());
        assert_eq!(
            combiner.pending_work().unwrap().py_query.as_deref(),
            Some("2+2")
        );
        let q = combiner.query_did_change("!q 2+2", &ctx);
        assert!(q.results.is_empty());
        assert_eq!(
            combiner.pending_work().unwrap().q_query.as_deref(),
            Some("2+2")
        );
    }

    #[test]
    fn async_merge_keeps_incremental_and_drops_stale_query() {
        let fixture = Fixture::new("combiner-async");
        let ctx = fixture.context(&[]);
        let mut combiner = Combiner::new();
        combiner.query_did_change("2+2", &ctx);
        assert!(
            combiner
                .apply_async("other", AsyncOutcome::Calculated(None))
                .is_none()
        );
        let row = LauncherRow::new("calc", "4", RowCategory::Calc);
        let batch = combiner
            .apply_async("2+2", AsyncOutcome::Calculated(Some(row.clone())))
            .unwrap();
        assert!(batch.incremental);
        assert!(batch.results.contains(&row));
    }
}
