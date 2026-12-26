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
#[allow(clippy::too_many_arguments)]
pub fn record(
    history: &NoteHistory,
    prev_text: &str,
    next_text: &str,
    caret_before: usize,
    caret_after: usize,
    now_ms: u64,
    origin: HistoryOrigin,
) -> NoteHistory {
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
    let merged = steps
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
    let cursor = step.cb.min(utf16_len(text));
    let mut next = history.clone();
    next.at -= 1;
    next.cursor = cursor;
    Some(HistoryReplay {
        history: next,
        text: apply_backward(text, step),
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
    let cursor = step.ca.min(utf16_len(text));
    let mut next = history.clone();
    next.at += 1;
    next.cursor = cursor;
    Some(HistoryReplay {
        history: next,
        text: apply_forward(text, step),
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

/// Parse a history file. Malformed input reads as `None`.
pub fn parse_history(raw: &str) -> Option<NoteHistory> {
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let object = parsed.as_object()?;
    if finite_number(object.get("v")?)? != f64::from(HISTORY_VERSION) {
        return None;
    }
    let path = object.get("path")?.as_str()?.to_string();
    let base = object.get("base")?.as_str()?.to_string();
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
    let owner = object.get("owner")?.as_object()?;
    let instance = owner.get("instance")?.as_str()?.to_string();
    let pid_value = finite_number(owner.get("pid")?)?;
    if pid_value.fract() != 0.0
        || pid_value < f64::from(i32::MIN)
        || pid_value > f64::from(i32::MAX)
    {
        return None;
    }
    Some(NoteHistory {
        v: HISTORY_VERSION,
        path,
        base,
        steps,
        at,
        folded,
        cursor,
        owner: HistoryOwner {
            instance,
            pid: pid_value as i32,
        },
        updated,
    })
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
    let owner = object.get("owner")?.as_object()?;
    let instance = owner.get("instance")?.as_str()?.to_string();
    let pid_value = finite_number(owner.get("pid")?)?;
    if pid_value.fract() != 0.0
        || pid_value < f64::from(i32::MIN)
        || pid_value > f64::from(i32::MAX)
    {
        return None;
    }
    Some(NoteHistory {
        v: HISTORY_VERSION,
        path: path.to_string(),
        base: String::new(),
        steps,
        at,
        folded,
        cursor,
        owner: HistoryOwner {
            instance,
            pid: pid_value as i32,
        },
        updated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> HistoryOwner {
        HistoryOwner {
            instance: "probe".into(),
            pid: 4242,
        }
    }

    #[test]
    fn path_key_is_twelve_hex_digits() {
        let _ = owner();
        let key = path_key("/tmp/tester/notes/ideas.md");
        assert_eq!(key.len(), 12);
        assert!(key.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(key, path_key("/tmp/tester/notes/ideas.md"));
        assert_ne!(key, path_key("/tmp/tester/notes/other.md"));
    }

    #[test]
    fn history_file_name_uses_the_path_key() {
        let name = history_file_name("/tmp/note.md");
        assert!(name.starts_with("history-"));
        assert!(name.ends_with(".json"));
        assert_eq!(name.len(), "history-".len() + 12 + ".json".len());
    }

    #[test]
    fn history_model_round_trips_json_field_names() {
        let history = NoteHistory {
            v: HISTORY_VERSION,
            path: "/tmp/note.md".into(),
            base: "base".into(),
            steps: vec![HistoryStep {
                o: 1,
                d: "x".into(),
                i: "y".into(),
                cb: 1,
                ca: 2,
                t: 5,
            }],
            at: 1,
            folded: 0,
            cursor: 2,
            owner: HistoryOwner {
                instance: "shell".into(),
                pid: 7,
            },
            updated: 9,
        };
        let value = serde_json::to_value(&history).unwrap();
        assert_eq!(value["v"], 1);
        assert_eq!(value["steps"][0]["o"], 1);
        assert_eq!(value["steps"][0]["d"], "x");
        assert_eq!(value["steps"][0]["i"], "y");
        assert_eq!(value["owner"]["instance"], "shell");
        let decoded: NoteHistory = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, history);
    }

    fn rng(seed: u32) -> impl FnMut() -> f64 {
        let mut state = seed;
        move || {
            state = state.wrapping_add(0x6d2b_79f5);
            let mut t = state;
            t = t.wrapping_mul(t ^ (t >> 15) | 1);
            t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
            (((t ^ (t >> 14)) as f64) / 4_294_967_296.0).fract()
        }
    }

    const ALPHABET: &[char] = &['a', 'b', 'c', 'd', 'e', 'f', 'g', ' ', '\n'];

    fn random_edit(text: &str, random: &mut impl FnMut() -> f64) -> (String, usize, usize) {
        let units: Vec<char> = text.chars().collect();
        let pick = units
            .len()
            .min((random() * (units.len() + 1) as f64) as usize);
        if units.len() > 8 && random() < 0.45 {
            let at = pick.min(units.len() - 1);
            let len = 1 + ((random() * units.len().saturating_sub(at).min(6) as f64) as usize);
            let mut next: String = units[..at].iter().collect();
            next.extend(units[at + len..].iter());
            return (next, (at + len).min(units.len()), at);
        }
        let len = 1 + (random() * 5.0) as usize;
        let mut chunk = String::new();
        for _ in 0..len {
            chunk.push(ALPHABET[(random() * ALPHABET.len() as f64) as usize % ALPHABET.len()]);
        }
        let mut next: String = units[..pick].iter().collect();
        next.push_str(&chunk);
        next.extend(units[pick..].iter());
        (next, pick, pick + len)
    }

    fn user(instance: &str) -> HistoryOwner {
        HistoryOwner {
            instance: instance.to_string(),
            pid: 4242,
        }
    }

    #[test]
    fn fuzz_uncoalesced_undo_redo_identity_holds() {
        let mut random = rng(7);
        let mut reference = String::new();
        let mut states = vec![reference.clone()];
        let mut history = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
        let mut clock = 0u64;
        for _ in 0..120 {
            let (next, before, after) = random_edit(&reference, &mut random);
            clock += 100_000;
            history = record(
                &history,
                &reference,
                &next,
                before,
                after,
                clock,
                HistoryOrigin::User,
            );
            reference = next;
            states.push(reference.clone());
            assert_eq!(reconstruct(&history), reference);
        }
        assert_eq!(history.at, states.len() - 1);
        let mut text = reference.clone();
        let mut walk = history.clone();
        for depth in (1..states.len()).rev() {
            let replay = undo(&walk, &text).expect("undo must walk back");
            walk = replay.history;
            text = replay.text;
            assert_eq!(text, states[depth - 1]);
        }
        assert!(undo(&walk, &text).is_none());
        for expected in states.iter().skip(1) {
            let replay = redo(&walk, &text).expect("redo must walk forward");
            walk = replay.history;
            text = replay.text;
            assert_eq!(&text, expected);
        }
        assert!(redo(&walk, &text).is_none());
    }

    #[test]
    fn fuzz_coalesced_chain_stays_reconstructible_and_undo_is_identity() {
        let mut random = rng(11);
        let mut reference = String::new();
        let mut history = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
        let mut clock = 0u64;
        for _ in 0..300 {
            let (next, before, after) = random_edit(&reference, &mut random);
            clock += (random() * 400.0) as u64;
            history = record(
                &history,
                &reference,
                &next,
                before,
                after,
                clock,
                HistoryOrigin::User,
            );
            reference = next;
            assert_eq!(reconstruct(&history), reference);
            if let Some(replay) = undo(&history, &reference)
                && let Some(redone) = redo(&replay.history, &replay.text)
            {
                assert_eq!(redone.text, reference);
            }
        }
    }

    #[test]
    fn diff_splice_and_replay_guards_match_old_rules() {
        let insert = diff_step("hello world", "hello brave world").unwrap();
        assert_eq!(insert.o, 6);
        assert_eq!(insert.d, "");
        assert_eq!(insert.i, "brave ");
        let delete = diff_step("abcXYZdef", "abcdef").unwrap();
        assert_eq!(delete.o, 3);
        assert_eq!(delete.d, "XYZ");
        assert_eq!(delete.i, "");
        assert!(diff_step("same", "same").is_none());
        let step = HistoryStep {
            o: 2,
            d: "XY".into(),
            i: "Z".into(),
            cb: 2,
            ca: 3,
            t: 0,
        };
        assert_eq!(apply_forward("abXYc", &step), "abZc");
        assert_eq!(apply_backward("abZc", &step), "abXYc");
        let mut history = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
        history = record(&history, "abc", "abcd", 3, 4, 1000, HistoryOrigin::User);
        let replayed = record(&history, "abcd", "abc", 4, 3, 1001, HistoryOrigin::Replay);
        assert_eq!(replayed, history, "a replay records no step");
        assert!(agrees(&history, "abcd"));
        let undone = undo(&history, "abcd").unwrap();
        assert_eq!(undone.text, "abc");
        assert_eq!(redo(&undone.history, &undone.text).unwrap().text, "abcd");
        let stale = undo(&history, "stale").and_then(|r| redo(&r.history, &r.text));
        assert!(stale.is_none());
    }

    #[test]
    fn folding_enforces_step_and_payload_caps_without_changing_text() {
        let mut reference = String::new();
        let mut history = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
        let mut clock = 0u64;
        for index in 0..900 {
            let chunk: String =
                std::iter::repeat_n(char::from(b'a' + (index % 26) as u8), 400).collect();
            let next = format!("{reference}{chunk}");
            clock += 100_000;
            history = record(
                &history,
                &reference,
                &next,
                reference.chars().count(),
                next.chars().count(),
                clock,
                HistoryOrigin::User,
            );
            reference = next;
        }
        let bytes: usize = history
            .steps
            .iter()
            .map(|step| utf16_len(&step.d) + utf16_len(&step.i))
            .sum();
        assert!(history.steps.len() <= MAX_STEPS);
        assert!(bytes <= MAX_LOG_BYTES);
        assert!(history.folded > 0);
        assert_eq!(reconstruct(&history), reference);
        assert!(history.at <= history.steps.len());
        let mut text = reference.clone();
        let mut walk = history.clone();
        let mut guard = 0;
        while let Some(replay) = undo(&walk, &text) {
            walk = replay.history;
            text = replay.text;
            guard += 1;
            assert!(guard <= MAX_STEPS + 10);
        }
        assert_eq!(walk.at, 0);
        assert_eq!(reanchor(&walk, &text).base, text);
        let before = history.folded;
        let folded = fold(&history, 5);
        if history.at >= 5 {
            assert_eq!(folded.folded, before + 5);
        } else {
            assert_eq!(folded.folded, before);
        }
        assert_eq!(reconstruct(&folded), reference);
        assert_eq!(fold(&history, 0), history);
    }

    #[test]
    fn coalescing_boundaries_match_typing_backspace_and_newline_rules() {
        fn typing(delay_ms: u64, texts: &[&str]) -> NoteHistory {
            let mut history = empty_history(
                "/tmp/note.md",
                texts[0],
                texts[0].chars().count(),
                user("probe"),
                0,
            );
            let mut reference = texts[0].to_string();
            for (index, next) in texts.iter().enumerate().skip(1) {
                history = record(
                    &history,
                    &reference,
                    next,
                    reference.chars().count(),
                    next.chars().count(),
                    index as u64 * delay_ms,
                    HistoryOrigin::User,
                );
                reference = next.to_string();
            }
            history
        }
        assert_eq!(typing(799, &["", "a", "ab"]).steps.len(), 1);
        assert_eq!(typing(800, &["", "a", "ab"]).steps.len(), 1);
        assert_eq!(typing(801, &["", "a", "ab"]).steps.len(), 2);
        assert_eq!(typing(100, &["", "a", "a\n"]).steps.len(), 2);

        let mut caret = empty_history("/tmp/note.md", "x", 1, user("probe"), 0);
        caret = record(&caret, "x", "xz", 1, 2, 1000, HistoryOrigin::User);
        caret = record(&caret, "xz", "xzq", 1, 2, 1100, HistoryOrigin::User);
        assert_eq!(caret.steps.len(), 2);

        let long = "z".repeat(MAX_STEP_CHARS);
        let mut ceiling = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
        ceiling = record(
            &ceiling,
            "",
            &long,
            0,
            MAX_STEP_CHARS,
            1000,
            HistoryOrigin::User,
        );
        ceiling = record(
            &ceiling,
            &long,
            &format!("{long}z"),
            MAX_STEP_CHARS,
            MAX_STEP_CHARS + 1,
            1100,
            HistoryOrigin::User,
        );
        assert_eq!(ceiling.steps.len(), 2);

        let mut backspaces = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
        backspaces = record(&backspaces, "abc", "ab", 3, 2, 1000, HistoryOrigin::User);
        backspaces = record(&backspaces, "ab", "a", 2, 1, 1100, HistoryOrigin::User);
        assert_eq!(backspaces.steps.len(), 1);
        assert_eq!(undo(&backspaces, "a").unwrap().text, "abc");

        let mut mixed = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
        mixed = record(&mixed, "abc", "abcX", 3, 4, 1000, HistoryOrigin::User);
        mixed = record(&mixed, "abcX", "abc", 3, 4, 1050, HistoryOrigin::User);
        assert_eq!(mixed.steps.len(), 2);

        let big = "y".repeat(MAX_TEXT_CHARS + 10);
        let mut oversized = empty_history("/tmp/note.md", "", 0, user("probe"), 0);
        oversized = record(
            &oversized,
            "",
            &big,
            0,
            big.len(),
            1000,
            HistoryOrigin::User,
        );
        assert!(oversized.steps.is_empty());
        assert_eq!(oversized.base, big);
        assert!(agrees(&oversized, &big));
    }

    #[test]
    fn hydrate_and_parse_reject_bad_files_and_foreign_paths() {
        let mut history = empty_history("/tmp/note.md", "abc", 3, user("probe"), 0);
        history = record(&history, "abc", "abcd", 3, 4, 1000, HistoryOrigin::User);
        let good = hydrate(
            Some(history.clone()),
            "/tmp/note.md",
            "abcd",
            4,
            user("me"),
            2000,
        );
        assert_eq!(good.status, HistoryStatus::Loaded);
        let changed = hydrate(
            Some(history.clone()),
            "/tmp/note.md",
            "edited elsewhere",
            4,
            user("me"),
            2000,
        );
        assert_eq!(changed.status, HistoryStatus::Reanchored);
        assert_eq!(changed.history.base, "edited elsewhere");
        assert_eq!(changed.history.folded, 1);
        assert!(undo(&changed.history, "edited elsewhere").is_none());
        let foreign = hydrate(
            Some(history.clone()),
            "/tmp/other.md",
            "abcd",
            4,
            user("me"),
            2000,
        );
        assert_eq!(foreign.status, HistoryStatus::None);
        assert!(foreign.history.steps.is_empty());
        assert_eq!(foreign.history.base, "abcd");

        let serialized = serialize(&history);
        assert_eq!(parse_history(&serialized), Some(history.clone()));
        let bad = [
            "",
            "{",
            "[]",
            "null",
            "nonsense",
            r#"{"v":2,"path":"/tmp/note.md","base":"abc","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
            r#"{"v":"1","path":"/tmp/note.md","base":"abc","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
            r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[],"at":5,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
            r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[],"at":-1,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
            r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[{"o":"x","d":"","i":"","cb":0,"ca":0,"t":0}],"at":1,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
            r#"{"v":1,"path":"/tmp/note.md","base":"abc","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":null}"#,
            r#"{"v":1,"path":7,"base":"a","steps":[],"at":0,"folded":0,"cursor":0,"updated":0,"owner":{"instance":"x","pid":1}}"#,
        ];
        for raw in bad {
            assert_eq!(parse_history(raw), None, "malformed input: {raw}");
        }
        assert_eq!(
            hydrate(
                parse_history("{"),
                "/tmp/note.md",
                "on disk",
                0,
                user("me"),
                1
            )
            .status,
            HistoryStatus::None
        );
    }

    #[test]
    fn owner_guard_read_only_rules_match_old_matrix() {
        let mine = HistoryOwner {
            instance: "shell".into(),
            pid: 100,
        };
        let alive = |pid: i32| pid == 200 || pid == 100;
        assert!(owner_read_only(
            Some(&HistoryOwner {
                instance: "notes".into(),
                pid: 200
            }),
            &mine,
            alive
        ));
        assert!(!owner_read_only(Some(&mine), &mine, alive));
        assert!(!owner_read_only(
            Some(&HistoryOwner {
                instance: "notes".into(),
                pid: 200
            }),
            &mine,
            |_| false
        ));
        assert!(!owner_read_only(
            Some(&HistoryOwner {
                instance: "notes".into(),
                pid: -1
            }),
            &mine,
            alive
        ));
        assert!(!owner_read_only(None, &mine, alive));
        assert!(owner_read_only(
            Some(&HistoryOwner {
                instance: "other".into(),
                pid: 100
            }),
            &mine,
            alive
        ));
    }

    #[test]
    fn path_keys_and_hash_use_utf16_units() {
        assert_eq!(hash_text("abc"), "1a47e90b");
        let emoji_key = path_key("/tmp/\u{1f600}.md");
        assert_eq!(emoji_key.len(), 12);
        assert!(emoji_key.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_ne!(emoji_key, path_key("/tmp/a.md"));
    }
}
