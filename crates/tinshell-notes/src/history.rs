//! Per-note edit history model, splice arithmetic and file-path hashing.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Undo depth per note.
pub const MAX_STEPS: usize = 400;
/// Total step payload in UTF-16 code units per note.
pub const MAX_LOG_BYTES: usize = 256 * 1024;
/// One coalesced step stops here.
pub const MAX_STEP_CHARS: usize = 3000;
/// Above this note size the chain becomes a single snapshot.
pub const MAX_TEXT_CHARS: usize = 256 * 1024;
/// Consecutive edits within this gap merge into one undo step.
pub const COALESCE_MS: u64 = 800;
/// Steps retired per fold.
pub const FOLD_CHUNK: usize = 64;
pub const HISTORY_VERSION: u32 = 1;

/// One splice applied to the baseline text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryStep {
    pub o: usize,
    pub d: String,
    pub i: String,
    pub cb: usize,
    pub ca: usize,
    pub t: u64,
}

/// Instance and process id that wrote a history file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryOwner {
    pub instance: String,
    pub pid: i32,
}

/// A note's serialized edit chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteHistory {
    #[serde(default = "default_version")]
    pub v: u32,
    pub path: String,
    pub base: String,
    pub steps: Vec<HistoryStep>,
    pub at: usize,
    pub folded: usize,
    pub cursor: usize,
    pub owner: HistoryOwner,
    pub updated: u64,
}

fn default_version() -> u32 {
    HISTORY_VERSION
}

/// FNV-1a over UTF-16 code units, matching the stored history path keys.
pub fn hash_text(text: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for unit in text.encode_utf16() {
        hash ^= u32::from(unit);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// Twelve-hex path key used in history file names.
pub fn path_key(path: &str) -> String {
    let units = path.encode_utf16().count();
    let combined = format!(
        "{}{}",
        hash_text(path),
        hash_text(&format!("k{}:{}", units, path))
    );
    combined.chars().take(12).collect()
}

/// Outcome of reconciling a stored chain with the note on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryStatus {
    Loaded,
    Reanchored,
    None,
}

/// History file name for a note path.
pub fn history_file_name(note_path: &str) -> String {
    format!("history-{}.json", path_key(note_path))
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text_from(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn splice_text(text: &str, start: usize, removed: usize, inserted: &str) -> String {
    let source = units(text);
    let start = start.min(source.len());
    let end = start.saturating_add(removed).min(source.len());
    let mut out = Vec::with_capacity(source.len().saturating_sub(end - start) + inserted.len());
    out.extend_from_slice(&source[..start]);
    out.extend(inserted.encode_utf16());
    out.extend_from_slice(&source[end..]);
    text_from(&out)
}

/// The splice that turns `prev` into `next`; `None` when they are equal.
pub fn diff_step(prev: &str, next: &str) -> Option<HistoryStepFields> {
    if prev == next {
        return None;
    }
    let prev_units = units(prev);
    let next_units = units(next);
    let max = prev_units.len().min(next_units.len());
    let mut start = 0;
    while start < max && prev_units[start] == next_units[start] {
        start += 1;
    }
    let mut end_prev = prev_units.len();
    let mut end_next = next_units.len();
    while end_prev > start
        && end_next > start
        && prev_units[end_prev - 1] == next_units[end_next - 1]
    {
        end_prev -= 1;
        end_next -= 1;
    }
    Some(HistoryStepFields {
        o: start,
        d: text_from(&prev_units[start..end_prev]),
        i: text_from(&next_units[start..end_next]),
    })
}

/// Offset and text parts of one diff splice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryStepFields {
    pub o: usize,
    pub d: String,
    pub i: String,
}

/// Apply a step forward (redo and replay direction).
pub fn apply_forward(text: &str, step: &HistoryStep) -> String {
    splice_text(text, step.o, utf16_len(&step.d), &step.i)
}

/// Apply a step backward (undo direction).
pub fn apply_backward(text: &str, step: &HistoryStep) -> String {
    splice_text(text, step.o, utf16_len(&step.i), &step.d)
}

/// The text the chain describes at `at`.
pub fn reconstruct(history: &NoteHistory) -> String {
    let mut text = history.base.clone();
    let upper = history.at.min(history.steps.len());
    for step in &history.steps[..upper] {
        text = apply_forward(&text, step);
    }
    text
}

fn log_bytes(history: &NoteHistory) -> usize {
    history
        .steps
        .iter()
        .map(|step| utf16_len(&step.d) + utf16_len(&step.i))
        .sum()
}

/// Build an empty chain at `base`.
pub fn empty_history(
    path: impl Into<String>,
    base: impl Into<String>,
    cursor: usize,
    owner: HistoryOwner,
    now_ms: u64,
) -> NoteHistory {
    NoteHistory {
        v: HISTORY_VERSION,
        path: path.into(),
        base: base.into(),
        steps: Vec::new(),
        at: 0,
        folded: 0,
        cursor,
        owner,
        updated: now_ms / 1000,
    }
}

/// Replace the chain with a snapshot of `text`.
pub fn reanchor(history: &NoteHistory, text: &str) -> NoteHistory {
    NoteHistory {
        v: HISTORY_VERSION,
        path: history.path.clone(),
        base: text.to_string(),
        steps: Vec::new(),
        at: 0,
        folded: history.folded + history.steps.len(),
        cursor: history.cursor.min(utf16_len(text)),
        owner: history.owner.clone(),
        updated: history.updated,
    }
}

/// Fold `k` steps from the log into the baseline.
pub fn fold(history: &NoteHistory, k: usize) -> NoteHistory {
    let n = k.min(history.at);
    if n == 0 {
        return history.clone();
    }
    let mut base = history.base.clone();
    for step in &history.steps[..n] {
        base = apply_forward(&base, step);
    }
    NoteHistory {
        v: history.v,
        path: history.path.clone(),
        base,
        steps: history.steps[n..].to_vec(),
        at: history.at - n,
        folded: history.folded + n,
        cursor: history.cursor,
        owner: history.owner.clone(),
        updated: history.updated,
    }
}

/// Fold until the log sits within the step and payload caps.
pub fn bound(history: &NoteHistory) -> NoteHistory {
    let mut out = history.clone();
    while (out.steps.len() > MAX_STEPS || log_bytes(&out) > MAX_LOG_BYTES) && out.at > 0 {
        out = fold(&out, out.at.min(FOLD_CHUNK));
    }
    out
}

fn continues(prev: &HistoryStep, head: &HistoryStep, now_ms: u64) -> bool {
    if now_ms > prev.t.saturating_add(COALESCE_MS) {
        return false;
    }
    if head.cb != prev.ca {
        return false;
    }
    if head.d.is_empty() && !head.i.is_empty() && prev.d.is_empty() {
        if head.o != prev.o + utf16_len(&prev.i) {
            return false;
        }
        if head.i.contains('\n') {
            return false;
        }
        return utf16_len(&prev.i) + utf16_len(&head.i) <= MAX_STEP_CHARS;
    }
    if head.i.is_empty() && !head.d.is_empty() && prev.i.is_empty() {
        let adjacent = head.o == prev.o || head.o + utf16_len(&head.d) == prev.o;
        if !adjacent {
            return false;
        }
        return utf16_len(&prev.d) + utf16_len(&head.d) <= MAX_STEP_CHARS;
    }
    false
}

/// Snapshot history with its baseline deferred until the buffer is needed.
pub fn deferred_snapshot(path: &str, owner: HistoryOwner, now_ms: u64) -> NoteHistory {
    NoteHistory {
        v: HISTORY_VERSION,
        path: path.to_string(),
        base: String::new(),
        steps: Vec::new(),
        at: 0,
        folded: 0,
        cursor: 0,
        owner,
        updated: now_ms / 1000,
    }
}

/// True when a note edit exceeds the history snapshot threshold.
pub fn exceeds_text_cap(text: &str) -> bool {
    if text.len() <= MAX_TEXT_CHARS {
        return false;
    }
    // UTF-16 code units never exceed UTF-8 bytes, and each unit covers at
    // most three UTF-8 bytes, so large buffers skip the full scan.
    if text.len() > MAX_TEXT_CHARS.saturating_mul(3) || text.is_ascii() {
        return true;
    }
    utf16_len(text) > MAX_TEXT_CHARS
}

/// Replace the chain with a snapshot of `text` at `caret_after`.
pub fn reanchor_edit(history: &NoteHistory, text: &str, caret_after: usize) -> NoteHistory {
    NoteHistory {
        v: history.v,
        path: history.path.clone(),
        base: text.to_string(),
        steps: Vec::new(),
        at: 0,
        folded: history.folded + history.steps.len(),
        cursor: caret_after,
        owner: history.owner.clone(),
        updated: history.updated,
    }
}

impl NoteHistory {
    /// Replace the baseline text, reusing its allocation when possible.
    pub fn set_base(&mut self, text: &str) {
        if self.base.capacity() < text.len() {
            let target = text.len().saturating_add(4096);
            self.base
                .reserve_exact(target.saturating_sub(self.base.len()));
        }
        self.base.clear();
        self.base.push_str(text);
    }

    /// Rewrite this chain into one snapshot, reusing the baseline allocation.
    pub fn reanchor_edit_in_place(&mut self, text: &str, caret_after: usize) {
        if self.base.capacity() < text.len() {
            let target = text.len().saturating_add(4096);
            self.base
                .reserve_exact(target.saturating_sub(self.base.len()));
        }
        self.base.clear();
        self.base.push_str(text);
        self.folded += self.steps.len();
        self.steps.clear();
        self.at = 0;
        self.cursor = caret_after;
    }
}

/// Record one user edit, coalescing adjacent typing or deletion runs.
pub fn record(
    history: &NoteHistory,
    prev_text: &str,
    next_text: &str,
    caret_before: usize,
    caret_after: usize,
    now_ms: u64,
    origin: HistoryOrigin,
) -> NoteHistory {
    record_inner(
        history,
        RecordRequest {
            prev_text,
            next_text,
            caret_before,
            caret_after,
            now_ms,
            origin,
            coalesce: true,
        },
    )
}

/// Record one user edit as its own undo step without merging adjacent edits.
pub(crate) fn record_standalone(
    history: &NoteHistory,
    prev_text: &str,
    next_text: &str,
    caret_before: usize,
    caret_after: usize,
    now_ms: u64,
    origin: HistoryOrigin,
) -> NoteHistory {
    record_inner(
        history,
        RecordRequest {
            prev_text,
            next_text,
            caret_before,
            caret_after,
            now_ms,
            origin,
            coalesce: false,
        },
    )
}

struct RecordRequest<'a> {
    prev_text: &'a str,
    next_text: &'a str,
    caret_before: usize,
    caret_after: usize,
    now_ms: u64,
    origin: HistoryOrigin,
    coalesce: bool,
}

fn record_inner(history: &NoteHistory, request: RecordRequest<'_>) -> NoteHistory {
    let RecordRequest {
        prev_text,
        next_text,
        caret_before,
        caret_after,
        now_ms,
        origin,
        coalesce,
    } = request;
    if origin == HistoryOrigin::Replay {
        return history.clone();
    }
    if exceeds_text_cap(next_text) {
        return reanchor_edit(history, next_text, caret_after);
    }
    let Some(diff) = diff_step(prev_text, next_text) else {
        return NoteHistory {
            cursor: caret_after,
            ..history.clone()
        };
    };
    let mut steps = history.steps[..history.at.min(history.steps.len())].to_vec();
    let head = HistoryStep {
        o: diff.o,
        d: diff.d,
        i: diff.i,
        cb: caret_before,
        ca: caret_after,
        t: now_ms,
    };
    let merged = coalesce
        && steps
            .last()
            .is_some_and(|last| continues(last, &head, now_ms));
    if merged {
        let last = steps.pop().expect("checked by is_some_and");
        let merged = if last.d.is_empty() {
            HistoryStep {
                i: format!("{}{}", last.i, head.i),
                ca: caret_after,
                t: now_ms,
                ..last
            }
        } else if head.o + utf16_len(&head.d) == last.o {
            HistoryStep {
                o: head.o,
                d: format!("{}{}", head.d, last.d),
                ca: caret_after,
                t: now_ms,
                ..last
            }
        } else {
            HistoryStep {
                d: format!("{}{}", last.d, head.d),
                ca: caret_after,
                t: now_ms,
                ..last
            }
        };
        steps.push(merged);
    } else {
        steps.push(head);
    }
    let at = steps.len();
    bound(&NoteHistory {
        v: history.v,
        path: history.path.clone(),
        base: history.base.clone(),
        steps,
        at,
        folded: history.folded,
        cursor: caret_after,
        owner: history.owner.clone(),
        updated: history.updated,
    })
}

/// Source of one buffer change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOrigin {
    User,
    Replay,
}

/// Result of one undo or redo step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryReplay {
    pub history: NoteHistory,
    pub text: String,
    pub cursor: usize,
}

/// Step back one edit, refusing when the buffer disagrees with the chain.
pub fn undo(history: &NoteHistory, text: &str) -> Option<HistoryReplay> {
    if history.at == 0 || history.at > history.steps.len() {
        return None;
    }
    let step = &history.steps[history.at - 1];
    let source = units(text);
    let start = step.o.min(source.len());
    let end = start.saturating_add(utf16_len(&step.i)).min(source.len());
    if source.get(start..end) != Some(units(&step.i).as_slice()) {
        return None;
    }
    let next_text = apply_backward(text, step);
    let cursor = step.cb.min(utf16_len(&next_text));
    let mut next = history.clone();
    next.at -= 1;
    next.cursor = cursor;
    Some(HistoryReplay {
        history: next,
        text: next_text,
        cursor,
    })
}

/// Step forward one undone edit, refusing when the buffer disagrees.
pub fn redo(history: &NoteHistory, text: &str) -> Option<HistoryReplay> {
    if history.at >= history.steps.len() {
        return None;
    }
    let step = &history.steps[history.at];
    let source = units(text);
    let start = step.o.min(source.len());
    let end = start.saturating_add(utf16_len(&step.d)).min(source.len());
    if source.get(start..end) != Some(units(&step.d).as_slice()) {
        return None;
    }
    let next_text = apply_forward(text, step);
    let cursor = step.ca.min(utf16_len(&next_text));
    let mut next = history.clone();
    next.at += 1;
    next.cursor = cursor;
    Some(HistoryReplay {
        history: next,
        text: next_text,
        cursor,
    })
}

/// Outcome of loading a chain against the note text read from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HydratedHistory {
    pub history: NoteHistory,
    pub status: HistoryStatus,
}

/// Reconcile a stored chain with the note text on disk.
pub fn hydrate(
    parsed: Option<NoteHistory>,
    path: &str,
    disk_text: &str,
    cursor: usize,
    owner: HistoryOwner,
    now_ms: u64,
) -> HydratedHistory {
    let Some(parsed) = parsed.filter(|parsed| parsed.path == path) else {
        return HydratedHistory {
            history: empty_history(path, disk_text, cursor, owner, now_ms),
            status: HistoryStatus::None,
        };
    };
    let matches = if parsed.at == 0 && parsed.steps.is_empty() {
        parsed.base == disk_text
    } else {
        reconstruct(&parsed) == disk_text
    };
    if matches {
        HydratedHistory {
            history: parsed,
            status: HistoryStatus::Loaded,
        }
    } else {
        HydratedHistory {
            history: reanchor(&parsed, disk_text),
            status: HistoryStatus::Reanchored,
        }
    }
}

/// True while the chain still describes `disk_text`.
pub fn agrees(history: &NoteHistory, disk_text: &str) -> bool {
    if history.at == 0 && history.steps.is_empty() {
        return history.base == disk_text;
    }
    reconstruct(history) == disk_text
}

/// True when another live process owns this note's chain.
pub fn owner_read_only(
    file_owner: Option<&HistoryOwner>,
    mine: &HistoryOwner,
    pid_alive: impl Fn(i32) -> bool,
) -> bool {
    let Some(file_owner) = file_owner else {
        return false;
    };
    if file_owner.pid <= 0 {
        return false;
    }
    if file_owner.pid == mine.pid && file_owner.instance == mine.instance {
        return false;
    }
    if !pid_alive(file_owner.pid) {
        return false;
    }
    true
}

/// Serialize a chain as compact JSON.
pub fn serialize(history: &NoteHistory) -> String {
    serde_json::to_string(history).unwrap_or_else(|_| "{}".to_string())
}

fn finite_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

fn nonneg_integer(value: &Value) -> Option<u64> {
    let number = finite_number(value)?;
    if number < 0.0 || number.fract() != 0.0 || number > u64::MAX as f64 {
        return None;
    }
    Some(number as u64)
}

fn parse_step(value: &Value) -> Option<HistoryStep> {
    let object = value.as_object()?;
    let o = usize::try_from(nonneg_integer(object.get("o")?)?).ok()?;
    let d = object.get("d")?.as_str()?.to_string();
    let i = object.get("i")?.as_str()?.to_string();
    let cb = usize::try_from(nonneg_integer(object.get("cb")?)?).ok()?;
    let ca = usize::try_from(nonneg_integer(object.get("ca")?)?).ok()?;
    let t = nonneg_integer(object.get("t")?)?;
    Some(HistoryStep { o, d, i, cb, ca, t })
}

fn parse_history_fields(
    object: &serde_json::Map<String, Value>,
    path: String,
    base: String,
) -> Option<NoteHistory> {
    let steps = object
        .get("steps")?
        .as_array()?
        .iter()
        .map(parse_step)
        .collect::<Option<Vec<_>>>()?;
    let at = usize::try_from(nonneg_integer(object.get("at")?)?).ok()?;
    if at > steps.len() {
        return None;
    }
    let cursor = usize::try_from(nonneg_integer(object.get("cursor")?)?).ok()?;
    let folded = usize::try_from(nonneg_integer(object.get("folded")?)?).ok()?;
    let updated = nonneg_integer(object.get("updated")?)?;
    let owner = parse_history_owner(object.get("owner")?)?;
    Some(NoteHistory {
        v: HISTORY_VERSION,
        path,
        base,
        steps,
        at,
        folded,
        cursor,
        owner,
        updated,
    })
}

fn parse_history_owner(value: &Value) -> Option<HistoryOwner> {
    let owner = value.as_object()?;
    let instance = owner.get("instance")?.as_str()?.to_string();
    let pid_value = finite_number(owner.get("pid")?)?;
    if pid_value.fract() != 0.0
        || pid_value < f64::from(i32::MIN)
        || pid_value > f64::from(i32::MAX)
    {
        return None;
    }
    Some(HistoryOwner {
        instance,
        pid: pid_value as i32,
    })
}

/// Parse a history file. Malformed input reads as `None`.
pub fn parse_history(raw: &str) -> Option<NoteHistory> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let object = parsed.as_object()?;
    if finite_number(object.get("v")?)? != f64::from(HISTORY_VERSION) {
        return None;
    }
    let path = object.get("path")?.as_str()?.to_string();
    let base = object.get("base")?.as_str()?.to_string();
    parse_history_fields(object, path, base)
}

/// Parse the metadata suffix of an oversized snapshot history without loading
/// its baseline string. `tail` is the final bytes of the history file.
pub(crate) fn parse_history_tail(tail: &[u8], path: &str) -> Option<NoteHistory> {
    let text = String::from_utf8_lossy(tail);
    let marker = "\"steps\":";
    let index = text.rfind(marker)?;
    let fragment = format!("{{{}", &text[index..]);
    let parsed: Value = serde_json::from_str(&fragment).ok()?;
    let object = parsed.as_object()?;
    parse_history_fields(object, path.to_string(), String::new())
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
