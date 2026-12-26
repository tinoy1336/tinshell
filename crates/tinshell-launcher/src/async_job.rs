//! Background launcher work: python, calculator and bang previews.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use tinshell_config::ConfigStore;

use crate::combiner::{AsyncWork, run_python};
use crate::config;
use crate::sources::bang_preview::{
    EnrichKind, PreviewItem, fetch_preview, preview_args, preview_word_count,
};
use crate::sources::calc::calc_row;
use crate::sources::xdg_row::xdg_open_row;
use crate::types::{LauncherRow, RowAction, RowCategory};

/// Planner data captured for one bang preview request.
#[derive(Debug, Clone)]
pub struct PreviewPlan {
    pub kind: EnrichKind,
    pub arg: String,
    pub entry_icon: String,
    pub fallback_title: String,
    pub sync_row: Option<LauncherRow>,
}

/// Work owned by one background thread.
pub struct AsyncTask {
    pub py_query: Option<String>,
    pub py_timeout_ms: u64,
    pub calc_query: Option<String>,
    pub config: ConfigStore,
    pub preview: Option<PreviewPlan>,
}

/// Rows and scalar results produced by one background task.
#[derive(Debug, Default)]
pub struct AsyncTaskResult {
    /// `None` when no python query ran; `Some(None)` when it ran without a row.
    pub python: Option<Option<LauncherRow>>,
    /// `None` when no calculator query ran; `Some(None)` when it ran without a row.
    pub calc: Option<Option<LauncherRow>>,
    pub preview: Option<Vec<LauncherRow>>,
}

/// Outcome of a background task.
#[derive(Debug)]
pub enum AsyncResult {
    Done(Box<AsyncTaskResult>),
    Cancelled,
    Failed(String),
}

/// Compute one background task away from the event loop.
pub trait AsyncTaskRunner: Send + Sync {
    fn run(&self, task: AsyncTask, cancelled: Arc<AtomicBool>) -> AsyncResult;
}

/// Default runner using the configured subprocess and preview transports.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemTaskRunner;

impl AsyncTaskRunner for SystemTaskRunner {
    fn run(&self, task: AsyncTask, cancelled: Arc<AtomicBool>) -> AsyncResult {
        if cancelled.load(Ordering::SeqCst) {
            return AsyncResult::Cancelled;
        }
        let mut result = AsyncTaskResult::default();
        if let Some(query) = task.py_query {
            result.python = Some(run_python(&query, task.py_timeout_ms));
            if cancelled.load(Ordering::SeqCst) {
                return AsyncResult::Cancelled;
            }
        }
        if let Some(query) = task.calc_query {
            result.calc = Some(calc_row(&query, &task.config));
            if cancelled.load(Ordering::SeqCst) {
                return AsyncResult::Cancelled;
            }
        }
        if let Some(plan) = task.preview {
            result.preview = Some(preview_rows(&plan, &cancelled));
            if cancelled.load(Ordering::SeqCst) {
                return AsyncResult::Cancelled;
            }
        }
        AsyncResult::Done(Box::new(result))
    }
}

fn preview_rows(plan: &PreviewPlan, cancelled: &AtomicBool) -> Vec<LauncherRow> {
    let words = preview_args(plan.kind, &plan.arg);
    let mut rows = Vec::new();
    if words.len() > 1 {
        let typed = preview_word_count(plan.kind, &plan.arg);
        let mut items = Vec::new();
        for word in &words {
            if cancelled.load(Ordering::SeqCst) {
                return Vec::new();
            }
            let word_items = fetch_preview(plan.kind, word);
            if let Some(first) = word_items.into_iter().next() {
                items.push(PreviewItem {
                    title: format!("Define: {word}"),
                    description: first.description,
                    url: first.url,
                });
            }
        }
        if !items.is_empty() && words.len() < typed {
            items[0].description = format!(
                "{} · {} of {} words",
                items[0].description,
                words.len(),
                typed
            );
        }
        for item in items {
            rows.push(xdg_open_row(
                &item.url,
                Some(item.title),
                item.description,
                &plan.entry_icon,
                RowCategory::Bang,
                true,
            ));
        }
        return rows;
    }
    let Some(word) = words.first() else {
        return rows;
    };
    if cancelled.load(Ordering::SeqCst) {
        return Vec::new();
    }
    let items = fetch_preview(plan.kind, word);
    if let Some(primary) = items.first() {
        let (title, target, icon) = match plan.sync_row.as_ref() {
            Some(row) => {
                let target = match &row.action {
                    RowAction::Open(target) => target.clone(),
                    _ => primary.url.clone(),
                };
                (
                    row.title.clone(),
                    target,
                    row.icon.clone().unwrap_or_else(|| plan.entry_icon.clone()),
                )
            }
            None => (
                plan.fallback_title.clone(),
                primary.url.clone(),
                plan.entry_icon.clone(),
            ),
        };
        rows.push(xdg_open_row(
            &target,
            Some(title),
            primary.description.clone(),
            &icon,
            RowCategory::Bang,
            true,
        ));
        for item in items.iter().skip(1) {
            rows.push(xdg_open_row(
                &item.url,
                Some(item.title.clone()),
                item.description.clone(),
                &icon,
                RowCategory::Bang,
                true,
            ));
        }
    }
    rows
}

/// One in-flight background task on the UI thread.
pub struct AsyncJob {
    pub sequence: u64,
    pub query: String,
    receiver: Receiver<AsyncResult>,
    cancel: Arc<AtomicBool>,
}

impl Drop for AsyncJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

/// Non-blocking state check for one job.
pub enum JobPoll {
    Pending,
    Done(AsyncResult),
    Disconnected,
}

impl AsyncJob {
    pub fn poll(&self) -> JobPoll {
        match self.receiver.try_recv() {
            Ok(result) => JobPoll::Done(result),
            Err(TryRecvError::Empty) => JobPoll::Pending,
            Err(TryRecvError::Disconnected) => JobPoll::Disconnected,
        }
    }
}

/// Spawn one background task and return its UI-side handle.
pub fn spawn(
    work: &AsyncWork,
    task: AsyncTask,
    runner: Arc<dyn AsyncTaskRunner>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> Result<AsyncJob, String> {
    let (sender, receiver) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    thread::Builder::new()
        .name("launcher-async".to_string())
        .spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| {
                runner.run(task, Arc::clone(&worker_cancel))
            }))
            .unwrap_or_else(|_| AsyncResult::Failed("async task panicked".to_string()));
            let _ = sender.send(result);
            if let Some(wake) = wake {
                wake();
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(AsyncJob {
        sequence: work.sequence,
        query: work.query.clone(),
        receiver,
        cancel,
    })
}

/// Build a task from the combiner work and current runner limits.
pub fn build_task(
    work: &AsyncWork,
    config: &ConfigStore,
    preview: Option<PreviewPlan>,
) -> AsyncTask {
    let calc_query = if let Some(query) = work.q_query.clone() {
        Some(query)
    } else if work.want_implicit_calc {
        Some(crate::sources::calc::qalc_input(&work.query))
    } else {
        None
    };
    AsyncTask {
        py_query: work.py_query.clone(),
        py_timeout_ms: config::calc_timeout_ms(config),
        calc_query,
        config: config.clone(),
        preview,
    }
}

/// True when a task has no work at all.
pub fn task_is_empty(task: &AsyncTask) -> bool {
    task.py_query.is_none() && task.calc_query.is_none() && task.preview.is_none()
}
