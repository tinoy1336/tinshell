//! Launcher app state, command integration and process execution.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, CommandResponder, CommandResult, ConfigApp, Service,
    ServiceError, ServiceHooks, WindowApplication, WindowBinding, WindowEvent, WindowId,
    register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_ipc::{ErrorKind, Reply};
use tinshell_paths::Paths;
use tinshell_ui::RenderTarget;
use tinshell_window::{
    Anchors, ContentExtent, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec,
    SurfaceDimension, WindowSpec,
};

use crate::async_job::{
    AsyncJob, AsyncResult, AsyncTask, AsyncTaskRunner, JobPoll, PreviewPlan, SystemTaskRunner,
    build_task, spawn, task_is_empty,
};
use crate::combiner::{AsyncOutcome, AsyncWork, SourceContext};
use crate::config;
use crate::insert::{
    InsertDeps, InsertMode, InsertRequest, InsertSettings, TargetInfo, Typer, execute_insertion,
};
use crate::sources::applications::AppIndex;
use crate::sources::bangs::system_services;
use crate::state::{HistoryStore, LauncherState};
use crate::text_tools::ServiceTable;
use crate::types::RowAction;
use crate::window::{Activation, LauncherWindow};

/// Effects the launcher needs from the host process.
pub trait LauncherExecutor {
    fn copy(&mut self, text: &str) -> Result<(), String>;
    fn open(&mut self, target: &str) -> Result<(), String>;
    fn launch(
        &mut self,
        command: &str,
        desktop_id: &str,
        float: bool,
        prime: bool,
    ) -> Result<(), String>;
    fn spawn(&mut self, argv: &[String]) -> Result<(), String>;
    fn create_open(&mut self, path: &str, directory: bool) -> Result<(), String>;
    fn active_window(&mut self) -> Option<TargetInfo>;
    fn insert(
        &mut self,
        glyphs: &str,
        settings: &InsertSettings,
        target_before: Option<TargetInfo>,
    );

    /// Capture the focused window for a new launcher session. Implementations
    /// may invalidate insertions scheduled by an earlier pick.
    fn begin_pick(&mut self) -> Option<TargetInfo> {
        self.active_window()
    }

    /// Cancel any insertion still waiting on its delay.
    fn reset_target(&mut self) {}
}

fn detached(argv: &[String]) -> Result<(), String> {
    let Some((program, args)) = argv.split_first() else {
        return Ok(());
    };
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn lua_string_literal(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn hyprctl_json(subcommand: &str) -> Option<serde_json::Value> {
    let output = Command::new("timeout")
        .args(["3", "hyprctl", "-j", subcommand])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn launch_pinned(command: &str, float: bool) -> Result<(), String> {
    let workspace = hyprctl_json("activeworkspace")
        .and_then(|value| value.get("id").and_then(serde_json::Value::as_i64));
    let literal = lua_string_literal(command);
    let lua = match (workspace, float) {
        (Some(id), true) => format!("hl.dsp.exec_cmd({literal}, {{workspace={id}, float=true}})"),
        (Some(id), false) => format!("hl.dsp.exec_cmd({literal}, {{workspace={id}}})"),
        (None, true) => format!("hl.dsp.exec_cmd({literal}, {{float=true}})"),
        (None, false) => format!("hl.dsp.exec_cmd({literal})"),
    };
    detached(&["hyprctl".into(), "dispatch".into(), lua])
}

fn clipboard_text() -> Option<String> {
    let output = Command::new("timeout")
        .args(["1", "wl-paste", "--no-newline"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn write_clipboard(text: &str) -> Result<(), String> {
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|error| error.to_string())?;
    }
    child.wait().map_err(|error| error.to_string())?;
    Ok(())
}

struct SystemInsertDeps;

impl InsertDeps for SystemInsertDeps {
    fn has_binary(&self, name: &str) -> bool {
        std::env::var_os("PATH")
            .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(name).is_file()))
            .unwrap_or(false)
    }

    fn copy_to_clipboard(&self, text: &str) -> Result<(), String> {
        write_clipboard(text)
    }

    fn run(&self, argv: &[String]) -> Result<i32, String> {
        let Some((program, args)) = argv.split_first() else {
            return Ok(1);
        };
        let status = Command::new("timeout")
            .arg("2")
            .arg(program)
            .args(args)
            .status()
            .map_err(|error| error.to_string())?;
        Ok(status.code().unwrap_or(1))
    }
}

fn probe_active_window() -> Option<TargetInfo> {
    let value = hyprctl_json("activewindow")?;
    let address = value.get("address")?.as_str()?;
    if address.is_empty() {
        return None;
    }
    let class = value
        .get("class")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_string();
    Some(TargetInfo {
        address: address.to_string(),
        class,
    })
}

/// System effects backed by subprocesses and bounded probes.
pub struct SystemExecutor {
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Default for SystemExecutor {
    fn default() -> Self {
        Self {
            generation: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }
}

impl SystemExecutor {
    pub(crate) fn bump_generation(&self) -> u64 {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    #[cfg(test)]
    pub(crate) fn is_stale(&self, generation: u64) -> bool {
        self.generation.load(std::sync::atomic::Ordering::SeqCst) != generation
    }
}

impl LauncherExecutor for SystemExecutor {
    fn begin_pick(&mut self) -> Option<TargetInfo> {
        self.bump_generation();
        self.active_window()
    }

    fn reset_target(&mut self) {
        self.bump_generation();
    }

    fn copy(&mut self, text: &str) -> Result<(), String> {
        write_clipboard(text)
    }

    fn open(&mut self, target: &str) -> Result<(), String> {
        tinshell_app::spawn_detached(&["xdg-open".into(), target.to_string()])
    }

    fn launch(
        &mut self,
        command: &str,
        _desktop_id: &str,
        float: bool,
        prime: bool,
    ) -> Result<(), String> {
        if prime {
            let wrapped = format!(
                "env -u VK_ICD_FILENAMES -u __EGL_VENDOR_LIBRARY_FILENAMES prime-run {command}"
            );
            return launch_pinned(&wrapped, float);
        }
        launch_pinned(command, float)
    }

    fn spawn(&mut self, argv: &[String]) -> Result<(), String> {
        tinshell_app::spawn_detached(argv)
    }

    fn create_open(&mut self, path: &str, directory: bool) -> Result<(), String> {
        let path_ref = Path::new(path);
        if !path_ref.exists() {
            if directory {
                std::fs::create_dir_all(path_ref).map_err(|error| error.to_string())?;
            } else if let Some(parent) = path_ref.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                std::fs::File::create(path_ref).map_err(|error| error.to_string())?;
            }
        }
        self.open(path)
    }

    fn active_window(&mut self) -> Option<TargetInfo> {
        probe_active_window()
    }

    fn insert(
        &mut self,
        glyphs: &str,
        settings: &InsertSettings,
        target_before: Option<TargetInfo>,
    ) {
        let glyphs = glyphs.to_string();
        let settings = settings.clone();
        let generation = self.bump_generation();
        let current = std::sync::Arc::clone(&self.generation);
        std::thread::spawn(move || {
            let stale = || current.load(std::sync::atomic::Ordering::SeqCst) != generation;
            if stale() {
                return;
            }
            let prior = if settings.restore_clipboard {
                clipboard_text()
            } else {
                None
            };
            std::thread::sleep(std::time::Duration::from_millis(settings.delay_ms));
            if stale() {
                return;
            }
            let target_after = probe_active_window();
            let wtype_available = SystemInsertDeps.has_binary(crate::insert::TYPER_WTYPE);
            let ydotool_available = SystemInsertDeps.has_binary(crate::insert::TYPER_YDOTOOL);
            let req = InsertRequest {
                glyph: glyphs.clone(),
                mode: settings.mode,
                prefer_typer: settings.prefer_typer,
                terminal_classes: settings.terminal_classes.clone(),
                restore_clipboard: settings.restore_clipboard,
                target_before,
                target_after,
                wtype_available,
                ydotool_available,
            };
            let outcome = execute_insertion(&SystemInsertDeps, &req, prior.as_deref());
            if outcome.restore_clipboard
                && let Some(prior) = prior
            {
                std::thread::sleep(std::time::Duration::from_millis(settings.restore_delay_ms));
                if clipboard_text().as_deref() == Some(glyphs.as_str()) {
                    let _ = write_clipboard(&prior);
                }
            }
        });
    }
}

/// One launcher instance.
pub struct LauncherApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: LauncherState,
    pub window: LauncherWindow,
    pub apps: AppIndex,
    pub services: ServiceTable,
    pub now_ms: Option<u64>,
    pub tree_root: Option<PathBuf>,
    pub executor: Box<dyn LauncherExecutor>,
    pub history: HistoryStore,
    pub window_id: Option<WindowId>,
    pub surface_size: (f64, f64),
    pub monitor_width: f64,
    pub pressed_pointer: Option<(f64, f64)>,
    pub modifiers: tinshell_ui::input::Modifiers,
    pub host_now_ms: u64,
    pub async_due_ms: Option<u64>,
    pub async_sequence: Option<u64>,
    async_job: Option<AsyncJob>,
    pending_query_commit: Option<String>,
    pending_debug_reply: Option<CommandResponder>,
    async_runner: Arc<dyn AsyncTaskRunner>,
    wake_notifier: Option<Arc<dyn Fn() + Send + Sync>>,
    content_generation: u64,
    content_fingerprint: Option<u64>,
}

struct ContextInputs<'a> {
    config: &'a ConfigStore,
    env: &'a AppEnv,
    apps: &'a AppIndex,
    state: &'a LauncherState,
    services: &'a ServiceTable,
    history: &'a [String],
    now_ms: u64,
    tree_root: PathBuf,
    cwd: PathBuf,
}

impl LauncherApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "launcher accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let state = LauncherState::open(&env.paths);
        let history = HistoryStore::open(&env.paths);
        let apps = AppIndex::load(&env.paths);
        let mut window = LauncherWindow::new();
        window.history = history.queries();
        Ok(Self {
            config,
            state,
            env,
            window,
            apps,
            services: system_services().clone(),
            now_ms: None,
            tree_root: None,
            executor: Box::new(SystemExecutor::default()),
            history,
            window_id: None,
            surface_size: (1280.0, 900.0),
            monitor_width: 1280.0,
            pressed_pointer: None,
            modifiers: tinshell_ui::input::Modifiers::default(),
            host_now_ms: 0,
            async_due_ms: None,
            async_sequence: None,
            async_job: None,
            pending_query_commit: None,
            pending_debug_reply: None,
            async_runner: Arc::new(SystemTaskRunner),
            wake_notifier: None,
            content_generation: 0,
            content_fingerprint: None,
        })
    }

    /// Construct an app with injected dependencies for tests.
    pub fn with_parts(
        env: AppEnv,
        config: ConfigStore,
        state: LauncherState,
        apps: AppIndex,
        services: ServiceTable,
        executor: Box<dyn LauncherExecutor>,
    ) -> Self {
        let history = HistoryStore::open(&env.paths);
        let mut window = LauncherWindow::new();
        window.history = history.queries();
        Self {
            env,
            config,
            state,
            window,
            apps,
            services,
            now_ms: None,
            tree_root: None,
            executor,
            history,
            window_id: None,
            surface_size: (1280.0, 900.0),
            monitor_width: 1280.0,
            pressed_pointer: None,
            modifiers: tinshell_ui::input::Modifiers::default(),
            host_now_ms: 0,
            async_due_ms: None,
            async_sequence: None,
            async_job: None,
            pending_query_commit: None,
            pending_debug_reply: None,
            async_runner: Arc::new(SystemTaskRunner),
            wake_notifier: None,
            content_generation: 0,
            content_fingerprint: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_async_runner(mut self, runner: Arc<dyn AsyncTaskRunner>) -> Self {
        self.async_runner = runner;
        self
    }

    /// Install the host loop eventfd wake notifier for finished background work.
    pub fn attach_wake_notifier(&mut self, notify: Arc<dyn Fn() + Send + Sync>) {
        self.wake_notifier = Some(notify);
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("launcher");
        crate::commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    /// Attach the debounce deadline and timer tick to the shared loop.
    pub fn host_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_deadline(|app: &Self| app.next_deadline_ms())
            .with_tick(|app, now_ms| app.tick(now_ms))
    }

    /// Wrap the launcher in the shared service loop.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        let wake = service.runtime.wake_handle();
        service.state.attach_wake_notifier(wake.notifier());
        service.set_hooks(Self::host_hooks());
        Ok(service)
    }

    /// Earliest debounce or window animation deadline in monotonic milliseconds.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let async_deadline = self.window.combiner.pending_work().map(|work| {
            if self.async_sequence == Some(work.sequence) {
                self.async_due_ms.unwrap_or(0)
            } else {
                0
            }
        });
        let animation = self.window.next_animation_deadline_ms(self.host_now_ms);
        match (async_deadline, animation) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Advance the async query debounce, drain finished work and start due work.
    pub fn poll_async(&mut self, now_ms: u64) -> bool {
        self.host_now_ms = now_ms;
        self.window.tick(now_ms);
        self.persist_history();
        let mut changed = self.drain_async();
        let Some((sequence, debounce_ms)) = self
            .window
            .combiner
            .pending_work()
            .map(|work| (work.sequence, work.debounce_ms))
        else {
            self.async_due_ms = None;
            self.async_sequence = None;
            return changed;
        };
        if self.async_sequence != Some(sequence) || self.async_due_ms.is_none() {
            self.async_sequence = Some(sequence);
            self.async_due_ms = Some(now_ms.saturating_add(debounce_ms));
            return changed;
        }
        if now_ms < self.async_due_ms.unwrap_or(now_ms) {
            return changed;
        }
        self.async_due_ms = None;
        self.async_sequence = None;
        let Some(work) = self.window.combiner.take_pending_work() else {
            return changed;
        };
        changed |= self.start_async_work(&work);
        changed
    }

    fn drain_async(&mut self) -> bool {
        let Some(job) = self.async_job.as_ref() else {
            return false;
        };
        let sequence = job.sequence;
        let query = job.query.clone();
        let poll = job.poll();
        if !self.window.combiner.accepts_sequence(sequence) {
            self.async_job = None;
            self.window.busy = false;
            self.cancel_debug_reply();
            self.discard_pending_query_commit(&query);
            return true;
        }
        match poll {
            JobPoll::Pending => false,
            JobPoll::Done(result) => {
                self.async_job = None;
                match result {
                    AsyncResult::Done(task) => {
                        let applied = self.apply_async_result(&query, AsyncResult::Done(task));
                        self.window.busy = false;
                        self.reply_debug_snapshot();
                        if applied {
                            self.complete_pending_query_commit(&query);
                        } else {
                            self.discard_pending_query_commit(&query);
                        }
                    }
                    AsyncResult::Cancelled => {
                        self.window.busy = false;
                        self.cancel_debug_reply();
                        self.discard_pending_query_commit(&query);
                    }
                    AsyncResult::Failed(message) => {
                        self.window.busy = false;
                        self.fail_debug_reply(&message);
                        self.discard_pending_query_commit(&query);
                    }
                }
                true
            }
            JobPoll::Disconnected => {
                self.async_job = None;
                self.window.busy = false;
                self.fail_debug_reply("background task disconnected");
                self.discard_pending_query_commit(&query);
                true
            }
        }
    }

    fn start_pending_query_commit(&mut self, query: &str) {
        self.pending_query_commit = Some(query.to_string());
        self.async_due_ms = None;
        self.async_sequence = None;
        self.async_job = None;
        self.window.busy = false;
        let Some(work) = self.window.combiner.take_pending_work() else {
            self.pending_query_commit = None;
            self.rollback_recent_commit();
            return;
        };
        if !self.start_async_work(&work) {
            self.pending_query_commit = None;
            self.rollback_recent_commit();
        }
    }

    fn rollback_recent_commit(&mut self) {
        self.window_context(|window, ctx| window.restore_recent_commit_snapshot(ctx));
    }

    fn discard_pending_query_commit(&mut self, query: &str) {
        if self.pending_query_commit.as_deref() == Some(query) {
            self.pending_query_commit = None;
            self.rollback_recent_commit();
        }
    }

    fn complete_pending_query_commit(&mut self, query: &str) {
        if self.pending_query_commit.as_deref() != Some(query) {
            return;
        }
        self.pending_query_commit = None;
        self.window.busy = false;
        if !self.window.visible || self.window.combiner.query().trim() != query.trim() {
            self.window_context(|window, _| window.clear_recent_commit_snapshot());
            return;
        }
        let activation = self.window_context(|window, ctx| window.activate_selected(ctx));
        if !activation.ran || matches!(activation.action, RowAction::CommitQuery(_)) {
            self.rollback_recent_commit();
            return;
        }
        self.window_context(|window, _| window.clear_recent_commit_snapshot());
        self.execute_activation(&activation);
    }

    fn start_async_work(&mut self, work: &AsyncWork) -> bool {
        let Some(task) = self.prepare_task(work) else {
            self.window.busy = false;
            return false;
        };
        self.window.busy = true;
        match spawn(
            work,
            task,
            Arc::clone(&self.async_runner),
            self.wake_notifier.clone(),
        ) {
            Ok(job) => {
                self.async_job = Some(job);
                true
            }
            Err(_) => {
                self.window.busy = false;
                false
            }
        }
    }

    fn cancel_async_job(&mut self) {
        if self.async_job.take().is_some() {
            self.window.busy = false;
        }
        self.pending_query_commit = None;
        self.cancel_debug_reply();
    }

    fn cancel_stale_async(&mut self) {
        let stale = self
            .async_job
            .as_ref()
            .is_some_and(|job| !self.window.combiner.accepts_sequence(job.sequence));
        if stale {
            self.async_job = None;
            self.window.busy = false;
            self.cancel_debug_reply();
            self.pending_query_commit = None;
        }
    }

    fn reply_debug_snapshot(&mut self) {
        let Some(responder) = self.pending_debug_reply.take() else {
            return;
        };
        let snapshot =
            self.window_context(|window, ctx| window.debug_snapshot(ctx, 2880.0, 1800.0));
        let _ = responder.respond_reply(Reply::text(snapshot));
    }

    fn cancel_debug_reply(&mut self) {
        let Some(responder) = self.pending_debug_reply.take() else {
            return;
        };
        let _ = responder.respond_reply(Reply::error(
            ErrorKind::Cancelled,
            "launcher debug query cancelled",
        ));
    }

    fn fail_debug_reply(&mut self, message: &str) {
        let Some(responder) = self.pending_debug_reply.take() else {
            return;
        };
        let _ = responder.respond_reply(Reply::error(
            ErrorKind::Internal,
            format!("launcher debug query failed: {message}"),
        ));
    }

    fn prepare_task(&self, work: &AsyncWork) -> Option<AsyncTask> {
        let preview = work
            .bang_preview
            .as_deref()
            .and_then(|input| self.preview_plan(input));
        let task = build_task(work, &self.config, preview);
        (!task_is_empty(&task)).then_some(task)
    }

    fn preview_plan(&self, input: &str) -> Option<PreviewPlan> {
        let trimmed = input.trim_start();
        if !trimmed.starts_with('!') {
            return None;
        }
        let (bang, arg) = crate::bang_token::split_bang(trimmed);
        let cmd = crate::bang_token::resolve_bang(bang)?;
        let entry = crate::bang_token::catalogue_entry(cmd)?;
        let kind = entry
            .enrich
            .and_then(crate::sources::bang_preview::EnrichKind::parse)?;
        if arg.trim().is_empty() {
            return None;
        }
        let sync_row = self
            .window
            .combiner
            .last_batch()
            .and_then(|batch| {
                batch
                    .results
                    .iter()
                    .find(|row| row.category == crate::RowCategory::Bang)
            })
            .cloned();
        Some(PreviewPlan {
            kind,
            arg: arg.to_string(),
            entry_icon: entry.icon.to_string(),
            fallback_title: entry.title.to_string(),
            sync_row,
        })
    }

    fn apply_async_result(&mut self, query: &str, result: AsyncResult) -> bool {
        let AsyncResult::Done(task) = result else {
            return false;
        };
        let mut changed = false;
        if let Some(row) = task.python
            && let Some(batch) = self
                .window
                .combiner
                .apply_async(query, AsyncOutcome::Python(row))
        {
            self.window.apply_batch(batch, &self.config);
            changed = true;
        }
        if let Some(row) = task.calc
            && let Some(batch) = self
                .window
                .combiner
                .apply_async(query, AsyncOutcome::Calculated(row))
        {
            self.window.apply_batch(batch, &self.config);
            changed = true;
        }
        if let Some(rows) = task.preview
            && !rows.is_empty()
            && let Some(batch) = self.window.combiner.apply_async(
                query,
                AsyncOutcome::Preview {
                    rows,
                    replace: true,
                },
            )
        {
            self.window.apply_batch(batch, &self.config);
            changed = true;
        }
        if changed {
            self.window.commit_noninteractive_async(query);
            self.persist_history();
        }
        changed
    }

    pub fn tick(&mut self, now_ms: u64) {
        let _ = self.poll_async(now_ms);
        if self.window.visible {
            self.window.advance_flicks(now_ms, &self.config);
            self.sync_content_height();
            self.update_content_generation();
        }
    }

    fn sync_content_height(&mut self) {
        self.window.anim_clock_ms = self.host_now_ms;
        let width = config::card_width(&self.config, self.monitor_width);
        self.window.set_card_width(width);
        self.window.retarget_height_for_width(&self.config, width);
    }

    fn update_content_generation(&mut self) {
        let fingerprint = self.window.visual_fingerprint(&self.config);
        if self.content_fingerprint != Some(fingerprint) {
            self.content_fingerprint = Some(fingerprint);
            self.content_generation = self.content_generation.wrapping_add(1);
        }
    }

    fn extent_size(&self) -> (u32, u32) {
        let (width, natural_height) =
            crate::v1_render::target_size(&self.window, &self.config, self.monitor_width);
        let animated = self.window.current_height();
        let height = if animated > 0.0 {
            animated.round().max(1.0) as u32
        } else {
            natural_height
        };
        (width, height)
    }

    pub fn now_ms(&self) -> u64 {
        self.now_ms
            .unwrap_or_else(|| tinshell_app::localtime::now_ms().max(0) as u64)
    }

    fn tree_root(&self) -> PathBuf {
        if let Some(root) = &self.tree_root {
            return root.clone();
        }
        if let Ok(home) = std::env::var("TINSHELL_HOME")
            && !home.is_empty()
        {
            return PathBuf::from(home);
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
    }

    fn context_for<'a>(inputs: ContextInputs<'a>) -> SourceContext<'a> {
        SourceContext {
            config: inputs.config,
            paths: &inputs.env.paths,
            apps: inputs.apps,
            emoji: inputs.state,
            emoji_mode: false,
            history: inputs.history,
            now_ms: inputs.now_ms,
            home: inputs.env.paths.home.to_string_lossy().into_owned(),
            cwd: inputs.cwd,
            tree_root: inputs.tree_root,
            services: inputs.services,
        }
    }

    fn context_with_history<'a>(&'a self, history: &'a [String]) -> SourceContext<'a> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        Self::context_for(ContextInputs {
            config: &self.config,
            env: &self.env,
            apps: &self.apps,
            state: &self.state,
            services: &self.services,
            history,
            now_ms: self.now_ms(),
            tree_root: self.tree_root(),
            cwd,
        })
    }

    pub(crate) fn window_context<T>(
        &mut self,
        f: impl FnOnce(&mut LauncherWindow, &SourceContext<'_>) -> T,
    ) -> T {
        let history = self.window.history.clone();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let eval = self.now_ms();
        let root = self.tree_root();
        self.window.anim_clock_ms = self.host_now_ms;
        self.window
            .set_card_width(crate::config::card_width(&self.config, self.monitor_width));
        let ctx = Self::context_for(ContextInputs {
            config: &self.config,
            env: &self.env,
            apps: &self.apps,
            state: &self.state,
            services: &self.services,
            history: &history,
            now_ms: eval,
            tree_root: root,
            cwd,
        });
        let outcome = f(&mut self.window, &ctx);
        drop(ctx);
        self.update_content_generation();
        outcome
    }

    pub fn show(&mut self) {
        self.cancel_async_job();
        self.window.target_before = self.executor.begin_pick();
        self.window_context(|window, ctx| window.show(ctx));
    }

    pub fn hide(&mut self) {
        self.cancel_async_job();
        self.flush_records();
        self.executor.reset_target();
        self.window.anim_clock_ms = self.host_now_ms;
        self.window.hide();
        self.persist_history();
        self.update_content_generation();
    }

    pub fn toggle(&mut self) -> bool {
        if self.window.visible {
            self.hide();
            false
        } else {
            self.show();
            true
        }
    }

    pub fn emoji_mode(&mut self) {
        self.window_context(|window, ctx| window.emoji_mode(ctx));
    }

    pub fn set_query(&mut self, text: &str) {
        self.pending_query_commit = None;
        self.window.clear_recent_commit_snapshot();
        self.window_context(|window, ctx| window.set_query(text, ctx));
        self.cancel_stale_async();
    }

    pub fn debug_query(&mut self, text: &str) -> String {
        let started = self.window_context(|window, ctx| window.start_debug_query(text, ctx));
        if let Err(error) = started {
            return serde_json::json!({ "error": error }).to_string();
        }
        self.settle_async();
        self.window_context(|window, ctx| window.debug_snapshot(ctx, 2880.0, 1800.0))
    }

    /// Start one hidden debug query, returning an immediate snapshot when
    /// synchronous sources answer without pending background work.
    pub fn begin_debug_query(&mut self, text: &str) -> Result<Option<String>, &'static str> {
        if self.pending_debug_reply.is_some() {
            return Err("launcher debug query already in flight");
        }
        let started = self.window_context(|window, ctx| window.start_debug_query(text, ctx));
        if let Err(error) = started {
            return Ok(Some(serde_json::json!({ "error": error }).to_string()));
        }
        let Some(work) = self.window.combiner.pending_work().cloned() else {
            return Ok(Some(self.window_context(|window, ctx| {
                window.debug_snapshot(ctx, 2880.0, 1800.0)
            })));
        };
        self.async_due_ms = None;
        self.async_sequence = None;
        self.async_job = None;
        self.window.busy = false;
        let Some(task) = self.prepare_task(&work) else {
            let _ = self.window.combiner.take_pending_work();
            return Ok(Some(self.window_context(|window, ctx| {
                window.debug_snapshot(ctx, 2880.0, 1800.0)
            })));
        };
        self.window.anim_clock_ms = self.host_now_ms;
        self.window
            .set_card_width(crate::config::card_width(&self.config, self.monitor_width));
        self.window.busy = true;
        let _ = self.window.combiner.take_pending_work();
        match spawn(
            &work,
            task,
            Arc::clone(&self.async_runner),
            self.wake_notifier.clone(),
        ) {
            Ok(job) => {
                self.async_job = Some(job);
                Ok(None)
            }
            Err(_) => {
                self.window.busy = false;
                Ok(Some(self.window_context(|window, ctx| {
                    window.debug_snapshot(ctx, 2880.0, 1800.0)
                })))
            }
        }
    }

    /// Store the IPC responder for a deferred debug query started by
    /// [`Self::begin_debug_query`].
    pub fn store_debug_reply(&mut self, responder: CommandResponder) {
        self.pending_debug_reply = Some(responder);
    }

    /// Run pending debounced async work synchronously for debug snapshots.
    pub fn settle_async(&mut self) {
        self.async_due_ms = None;
        self.async_sequence = None;
        self.async_job = None;
        let Some(work) = self.window.combiner.take_pending_work() else {
            return;
        };
        let Some(task) = self.prepare_task(&work) else {
            self.window.busy = false;
            return;
        };
        self.window.anim_clock_ms = self.host_now_ms;
        self.window
            .set_card_width(crate::config::card_width(&self.config, self.monitor_width));
        self.window.busy = true;
        let result = self
            .async_runner
            .run(task, Arc::new(AtomicBool::new(false)));
        let applied = self.apply_async_result(&work.query, result);
        self.window.busy = false;
        if applied {
            self.complete_pending_query_commit(&work.query);
        } else {
            self.discard_pending_query_commit(&work.query);
        }
    }

    /// Run one debug query through the background worker and reply through
    /// the IPC responder once the result merges.
    pub fn start_debug_query_command(
        &mut self,
        text: &str,
        responder: CommandResponder,
    ) -> CommandResult {
        match self.begin_debug_query(text) {
            Ok(Some(snapshot)) => CommandResult::Reply(Reply::text(snapshot)),
            Ok(None) => {
                self.store_debug_reply(responder);
                CommandResult::Deferred
            }
            Err(message) => CommandResult::Reply(Reply::error(ErrorKind::Busy, message)),
        }
    }

    pub fn debug_entry(&self) -> String {
        self.window.debug_entry()
    }

    pub fn debug_preview(&self) -> String {
        crate::sources::bangs::preview_debug()
    }

    pub fn debug_scroll(&mut self, unit: &str, dy: f64, target: &str) -> String {
        self.window.anim_clock_ms = self.host_now_ms;
        self.window
            .debug_scroll(unit, dy, target, 2880.0, 1800.0, &self.config)
    }

    pub fn emoji_debug(&self) -> String {
        crate::sources::emoji::emoji_debug(&self.config, &self.state, self.now_ms())
    }

    pub fn reload_apps(&mut self) {
        self.apps = AppIndex::load(&self.env.paths);
    }

    pub fn emoji_insert(&mut self, glyph: &str) {
        let settings = insert_settings(&self.config);
        let target = self.executor.begin_pick();
        self.executor.insert(glyph, &settings, target);
    }

    fn flush_records(&mut self) {
        let records = std::mem::take(&mut self.window.pending_records);
        let max = config::recents_max(&self.config);
        let now = self.now_ms();
        for glyph in records {
            self.state.record_glyph(&glyph, max, now);
        }
    }

    pub(crate) fn flush_pending_effects(&mut self) {
        self.flush_records();
        if let Some(glyphs) = self.window.pending_insertion.take() {
            let settings = insert_settings(&self.config);
            let target = self.window.target_before.clone();
            self.executor.insert(&glyphs, &settings, target);
        }
    }

    pub(crate) fn persist_history(&mut self) {
        if self.window.pending_history.is_empty() {
            return;
        }
        let _ = self.window.take_pending_history();
        self.history.set_queries(&self.window.history);
    }

    pub(crate) fn execute_activation(&mut self, activation: &Activation) {
        self.flush_pending_effects();
        if !matches!(activation.action, RowAction::CommitQuery(_)) {
            self.pending_query_commit = None;
            self.window.clear_recent_commit_snapshot();
        }
        match &activation.action {
            RowAction::Copy(text) => {
                let _ = self.executor.copy(text);
            }
            RowAction::Open(target) => {
                let _ = self.executor.open(target);
            }
            RowAction::Launch {
                command,
                desktop_id,
                float,
                prime,
            } => {
                let _ = self.executor.launch(command, desktop_id, *float, *prime);
            }
            RowAction::Spawn(argv) => {
                let _ = self.executor.spawn(argv);
            }
            RowAction::CreateOpen { path, directory } => {
                let _ = self.executor.create_open(path, *directory);
            }
            RowAction::CommitQuery(query) => {
                self.start_pending_query_commit(query);
            }
            RowAction::Refuse
            | RowAction::Preview
            | RowAction::ApplyBang(_)
            | RowAction::SetQuery(_)
            | RowAction::Emoji => {}
        }
        self.persist_history();
    }

    pub fn activate_selected(&mut self) -> Activation {
        let activation = self.window_context(|window, ctx| window.activate_selected(ctx));
        self.execute_activation(&activation);
        activation
    }

    pub fn key(
        &mut self,
        key: tinshell_ui::input::Key,
        modifiers: tinshell_ui::input::Modifiers,
    ) -> crate::window::KeyOutcome {
        let clipboard_shortcut = modifiers.ctrl
            && !modifiers.alt
            && !modifiers.super_key
            && matches!(
                key,
                tinshell_ui::input::Key::Character('c' | 'C' | 'x' | 'X' | 'v' | 'V')
            );
        let text_before = self.window.input.text().to_string();
        let outcome = if clipboard_shortcut {
            let mut clipboard = tinshell_ui::SystemTextClipboard;
            self.window_context(|window, ctx| {
                window.handle_clipboard_key(key, modifiers, ctx, &mut clipboard)
            })
        } else {
            self.window_context(|window, ctx| window.handle_key(key, modifiers, ctx))
        };
        if let crate::window::KeyOutcome::Activate(activation) = &outcome {
            self.execute_activation(activation);
        }
        let pending_commit = matches!(
            &outcome,
            crate::window::KeyOutcome::Activate(activation)
                if matches!(activation.action, RowAction::CommitQuery(_))
        );
        if !pending_commit
            && (matches!(outcome, crate::window::KeyOutcome::Hide)
                || self.window.input.text() != text_before)
        {
            self.pending_query_commit = None;
            self.window.clear_recent_commit_snapshot();
        }
        if matches!(outcome, crate::window::KeyOutcome::Hide) {
            self.flush_records();
        } else {
            self.window.reset_cursor_blink(self.host_now_ms);
        }
        self.persist_history();
        outcome
    }

    pub fn render_png(
        &self,
        target: tinshell_ui::RenderTarget,
    ) -> Result<Vec<u8>, tinshell_ui::UiError> {
        self.window.render_png(target, &self.config)
    }

    pub fn source_context<'a>(&'a self, history: &'a [String]) -> SourceContext<'a> {
        self.context_with_history(history)
    }

    pub fn paths(&self) -> &Paths {
        &self.env.paths
    }
}

impl WindowApplication for LauncherApp {
    fn output_event(&mut self, event: &tinshell_app::OutputEvent) {
        let info = &event.output;
        let width = if info.mode_width > 0 {
            f64::from(info.mode_width)
        } else if info.physical_width > 0 {
            f64::from(info.physical_width)
        } else {
            return;
        };
        let scale = if info.scale > 0 {
            f64::from(info.scale)
        } else {
            1.0
        };
        let logical = (width / scale).max(1.0);
        if logical.is_finite() {
            self.monitor_width = logical;
            if self.window.visible {
                self.sync_content_height();
                self.update_content_generation();
            }
        }
    }

    fn window_bindings(&self) -> Vec<WindowBinding> {
        if !self.window.visible {
            return Vec::new();
        }
        let (width, height) = self.extent_size();
        let spec = WindowSpec::layer(
            LayerSurfaceSpec::new(
                self.env.identity.layer_namespace(LayerNamespace::Launcher),
                Layer::Overlay,
            )
            .anchors(Anchors::NONE)
            .keyboard(KeyboardInteractivity::Exclusive)
            .size(SurfaceDimension::Px(width), SurfaceDimension::Px(height)),
        );
        vec![WindowBinding::new("launcher", spec)]
    }

    fn window_content_extent(&self, key: &str) -> Option<ContentExtent> {
        if key != "launcher" || !self.window.visible {
            return None;
        }
        let (_, height) = self.extent_size();
        Some(ContentExtent::height(height))
    }

    fn window_content_generation(&self, key: &str) -> u64 {
        if key == "launcher" {
            self.content_generation
        } else {
            0
        }
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if key != "launcher" {
            return;
        }
        let _ = self.handle_window_event(event);
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        if key != "launcher" || !self.window.visible {
            return tinshell_ui::CursorRole::Default;
        }
        let layout = self
            .window
            .layout(self.surface_size.0, self.surface_size.1, &self.config);
        tinshell_ui::text_input_cursor_at(layout.entry_row, x, y)
    }

    fn render_window(
        &mut self,
        key: &str,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        if key != "launcher" {
            return Err(format!("unknown launcher window '{key}'"));
        }
        let (width, height) = if width > 0 && height > 0 {
            (f64::from(width), f64::from(height))
        } else {
            let (fallback_width, fallback_height) = self.extent_size();
            (f64::from(fallback_width), f64::from(fallback_height))
        };
        let target = RenderTarget::new(width.max(1.0), height.max(1.0), scale);
        self.window
            .render_surface(target, &self.config)
            .map_err(|error| error.to_string())
    }
}

impl ConfigApp for LauncherApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

/// Build insertion settings from a config store.
pub fn insert_settings(store: &ConfigStore) -> InsertSettings {
    InsertSettings {
        mode: InsertMode::parse(&config::insert_mode(store)),
        prefer_typer: Typer::parse(&config::insert_typer(store)),
        terminal_classes: config::terminal_classes(store),
        restore_clipboard: config::insert_restore_clipboard(store),
        delay_ms: config::insert_delay_ms(store),
        restore_delay_ms: config::insert_restore_delay_ms(store),
    }
}
