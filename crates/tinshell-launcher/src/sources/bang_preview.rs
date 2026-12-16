//! Bang preview plans, payload parsers and bounded HTTP transport.

use std::collections::HashMap;
use std::fs;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::text_tools::{split_translate_target, url_arg};

pub const MAX_SUMMARY: usize = 200;
pub const DEFINE_WORD_CAP: usize = 5;
const YOUTUBE_SCAN_CHARS: usize = 900_000;
const YOUTUBE_MAX_ITEMS: usize = 3;
const TITLE_MATCH_THRESHOLD: f64 = 0.5;
const RECENT_MAX: usize = 20;

/// Preview source kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnrichKind {
    Wikipedia,
    ArchWiki,
    Wiktionary,
    ArchPackage,
    Aur,
    Ddg,
    Translate,
    Youtube,
}

impl EnrichKind {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "wikipedia" => Some(Self::Wikipedia),
            "archwiki" => Some(Self::ArchWiki),
            "wiktionary" => Some(Self::Wiktionary),
            "archpackage" => Some(Self::ArchPackage),
            "aur" => Some(Self::Aur),
            "ddg" => Some(Self::Ddg),
            "translate" => Some(Self::Translate),
            "youtube" => Some(Self::Youtube),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Wikipedia => "wikipedia",
            Self::ArchWiki => "archwiki",
            Self::Wiktionary => "wiktionary",
            Self::ArchPackage => "archpackage",
            Self::Aur => "aur",
            Self::Ddg => "ddg",
            Self::Translate => "translate",
            Self::Youtube => "youtube",
        }
    }

    pub fn timeout_secs(self) -> u64 {
        match self {
            Self::Wiktionary | Self::Ddg | Self::Translate => 3,
            Self::Wikipedia => 4,
            Self::ArchWiki | Self::ArchPackage | Self::Aur | Self::Youtube => 8,
        }
    }
}

/// One preview row item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewItem {
    pub title: String,
    pub description: String,
    pub url: String,
}

/// One recorded preview attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewOutcome {
    pub key: String,
    pub outcome: String,
    pub kind: String,
    pub reason: String,
    pub at: u64,
}

fn recent() -> &'static Mutex<Vec<PreviewOutcome>> {
    static RECENT: OnceLock<Mutex<Vec<PreviewOutcome>>> = OnceLock::new();
    RECENT.get_or_init(|| Mutex::new(Vec::new()))
}

fn record_outcome(key: &str, outcome: &str, kind: &str, reason: &str) {
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    if let Ok(mut list) = recent().lock() {
        list.insert(
            0,
            PreviewOutcome {
                key: key.to_string(),
                outcome: outcome.to_string(),
                kind: kind.to_string(),
                reason: reason.to_string(),
                at,
            },
        );
        list.truncate(RECENT_MAX);
    }
}

/// JSON payload for `launcher debug preview`.
pub fn preview_debug() -> String {
    let recent = recent()
        .lock()
        .map(|list| {
            list.iter()
                .map(|entry| {
                    json!({
                        "key": entry.key,
                        "outcome": entry.outcome,
                        "kind": entry.kind,
                        "reason": entry.reason,
                        "at": entry.at,
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    json!({"inflight": [], "cached": 0, "recent": recent}).to_string()
}

/// Words one preview query works in. Wiktionary defines each word separately.
pub fn preview_args(kind: EnrichKind, arg: &str) -> Vec<String> {
    if kind != EnrichKind::Wiktionary {
        let trimmed = arg.trim();
        return if trimmed.is_empty() {
            Vec::new()
        } else {
            vec![trimmed.to_string()]
        };
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for raw in arg.split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';') {
        let word: String = raw
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_string();
        if word.is_empty() || !seen.insert(word.to_lowercase()) {
            continue;
        }
        out.push(word);
        if out.len() == DEFINE_WORD_CAP {
            break;
        }
    }
    out
}

pub fn preview_word_count(kind: EnrichKind, arg: &str) -> usize {
    if kind != EnrichKind::Wiktionary {
        return usize::from(!arg.trim().is_empty());
    }
    let mut seen = std::collections::BTreeSet::new();
    for raw in arg.split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';') {
        let word: String = raw
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_string();
        if !word.is_empty() {
            seen.insert(word.to_lowercase());
        }
    }
    seen.len()
}

pub fn preview_cache_key(kind: EnrichKind, arg: &str) -> String {
    let folded = arg
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    format!("{}:{folded}", kind.name())
}

fn page_name(title: &str) -> String {
    let underscore = title.split_whitespace().collect::<Vec<_>>().join("_");
    url_arg(&underscore)
}

fn wikipedia_search_url(q: &str) -> String {
    format!(
        "https://en.wikipedia.org/w/api.php?action=query&format=json&generator=search&gsrsearch={}&gsrlimit=5&prop=extracts&exintro=1&explaintext=1&exsentences=2&redirects=1",
        url_arg(q)
    )
}

fn translate_url(arg: &str) -> Option<String> {
    let (text, target) = split_translate_target(arg);
    if text.trim().is_empty() {
        return None;
    }
    Some(format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t&q={}",
        url_arg(&target),
        url_arg(&text)
    ))
}

fn youtube_search_url(q: &str) -> String {
    format!(
        "https://www.youtube.com/results?search_query={}",
        url_arg(q)
    )
}

fn ddg_url(q: &str) -> String {
    format!(
        "https://api.duckduckgo.com/?format=json&no_html=1&skip_disambig=1&q={}",
        url_arg(q)
    )
}

fn arch_wiki_search_url(q: &str) -> String {
    format!(
        "https://wiki.archlinux.org/api.php?action=query&format=json&list=search&srsearch={}&srlimit=1",
        url_arg(q)
    )
}

fn arch_wiki_lead_url(title: &str) -> String {
    format!(
        "https://wiki.archlinux.org/api.php?action=query&format=json&prop=revisions&rvprop=content&rvslots=main&rvsection=0&titles={}&redirects=1",
        url_arg(title)
    )
}

fn wiktionary_definition_url(word: &str) -> String {
    format!(
        "https://en.wiktionary.org/api/rest_v1/page/definition/{}",
        url_arg(word)
    )
}

fn datamuse_synonyms_url(word: &str) -> String {
    format!(
        "https://api.datamuse.com/words?rel_syn={}&max=8",
        url_arg(word)
    )
}

fn arch_package_search_url(q: &str) -> String {
    format!(
        "https://archlinux.org/packages/search/json/?q={}&limit=8",
        url_arg(q)
    )
}

fn aur_info_url(name: &str) -> String {
    format!(
        "https://aur.archlinux.org/rpc/v5/info?arg%5B%5D={}",
        url_arg(name)
    )
}

/// The request plan for one source and argument.
pub fn plan_next(kind: EnrichKind, arg: &str, done: &[String]) -> Option<String> {
    let q = arg.trim();
    if q.is_empty() {
        return None;
    }
    match kind {
        EnrichKind::Translate => (done.is_empty()).then(|| translate_url(q)).flatten(),
        EnrichKind::Youtube => (done.is_empty()).then(|| youtube_search_url(q)),
        EnrichKind::Ddg => {
            if done.is_empty() {
                Some(ddg_url(q))
            } else if done.len() == 1 && parse_ddg(&done[0]).unwrap_or_default().is_empty() {
                Some(wikipedia_search_url(q))
            } else {
                None
            }
        }
        EnrichKind::Wikipedia => (done.is_empty()).then(|| wikipedia_search_url(q)),
        EnrichKind::ArchWiki => {
            if done.is_empty() {
                Some(arch_wiki_search_url(q))
            } else if done.len() == 1 {
                arch_wiki_search_title(&done[0]).map(|title| arch_wiki_lead_url(&title))
            } else {
                None
            }
        }
        EnrichKind::Wiktionary => match done.len() {
            0 => Some(wiktionary_definition_url(q)),
            1 => Some(datamuse_synonyms_url(q)),
            _ => None,
        },
        EnrichKind::ArchPackage => (done.is_empty()).then(|| arch_package_search_url(q)),
        EnrichKind::Aur => (done.is_empty()).then(|| aur_info_url(q)),
    }
}

/// Parse collected payloads into preview items.
pub fn plan_items(
    kind: EnrichKind,
    arg: &str,
    payloads: &[String],
    installed: &HashMap<String, String>,
) -> Option<Vec<PreviewItem>> {
    let first = payloads.first().map(String::as_str).unwrap_or("");
    match kind {
        EnrichKind::Translate => {
            if translate_url(arg).is_none() {
                Some(Vec::new())
            } else {
                parse_translate(first)
            }
        }
        EnrichKind::Youtube => parse_youtube(first),
        EnrichKind::Ddg => {
            let answered = parse_ddg(first)?;
            if !answered.is_empty() {
                return Some(answered);
            }
            match payloads.get(1) {
                Some(second) => parse_wikipedia(second, arg),
                None => Some(Vec::new()),
            }
        }
        EnrichKind::Wikipedia => parse_wikipedia(first, arg),
        EnrichKind::ArchWiki => parse_arch_wiki(first, payloads.get(1).map(String::as_str)),
        EnrichKind::Wiktionary => parse_wiktionary(first, payloads.get(1).map(String::as_str), arg),
        EnrichKind::ArchPackage => parse_arch_packages(first, arg, installed),
        EnrichKind::Aur => parse_aur(first, arg),
    }
}

fn str_value(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or("").to_string()
}

fn num_value(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|number| number.is_finite())
}

fn record(value: &Value) -> Option<&serde_json::Map<String, Value>> {
    value.as_object()
}

fn clip(text: &str, max: usize) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = single.chars().collect();
    if chars.len() <= max {
        return single;
    }
    let cut: String = chars[..max].iter().collect();
    let trimmed = match cut.rfind(' ') {
        Some(space) if space as f64 > max as f64 * 0.6 => cut[..space].trim_end().to_string(),
        _ => cut.trim_end().to_string(),
    };
    format!("{trimmed}…")
}

fn named_entity(name: &str) -> Option<&'static str> {
    match name.to_lowercase().as_str() {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        "nbsp" => Some(" "),
        _ => None,
    }
}

fn strip_html(html: &str) -> String {
    let mut without_tags = String::new();
    let mut in_tag = false;
    for ch in html.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            other if !in_tag => without_tags.push(other),
            _ => {}
        }
    }
    let bytes: Vec<char> = without_tags.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != '&' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < bytes.len() && end - i <= 12 && bytes[end] != ';' {
            end += 1;
        }
        if end < bytes.len() && bytes[end] == ';' {
            let entity: String = bytes[i + 1..end].iter().collect();
            if let Some(hex) = entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
            {
                if let Ok(value) = i64::from_str_radix(hex, 16)
                    && let Some(ch) = char::from_u32(value as u32)
                {
                    out.push(ch);
                    i = end + 1;
                    continue;
                }
            } else if let Some(dec) = entity.strip_prefix('#')
                && let Ok(value) = dec.parse::<i64>()
                && let Some(ch) = char::from_u32(value as u32)
            {
                out.push(ch);
                i = end + 1;
                continue;
            } else if let Some(replacement) = named_entity(&entity) {
                out.push_str(replacement);
                i = end + 1;
                continue;
            }
        }
        out.push('&');
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_wikitext(wikitext: &str) -> String {
    let mut out = wikitext.to_string();
    while let Some(start) = out.find("<!--") {
        let Some(rel_end) = out[start + 4..].find("-->") else {
            break;
        };
        out.replace_range(start..start + 4 + rel_end + 3, "");
    }
    while let Some(start) = out.find("<ref") {
        let Some(rel_end) = out[start..].find("</ref>") else {
            break;
        };
        out.replace_range(start..start + rel_end + 6, "");
    }
    let mut cleaned = String::new();
    let mut in_tag = false;
    for ch in out.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            other if !in_tag => cleaned.push(other),
            _ => {}
        }
    }
    out = cleaned;
    for _ in 0..5 {
        let Some(start) = out.find("{{") else {
            break;
        };
        let Some(rel_end) = out[start + 2..].find("}}") else {
            break;
        };
        out.replace_range(start..start + 2 + rel_end + 2, "");
    }
    while let Some(start) = out.find("[[") {
        let Some(rel_end) = out[start + 2..].find("]]") else {
            break;
        };
        let inner = out[start + 2..start + 2 + rel_end].to_string();
        let replacement = if let Some((namespace, rest)) = inner.split_once(':') {
            if namespace
                .chars()
                .all(|ch| ch.is_ascii_alphabetic() || ch == ' ' || ch == '_' || ch == '-')
                && !namespace.is_empty()
            {
                String::new()
            } else {
                let _ = rest;
                inner
                    .split_once('|')
                    .map(|(_, label)| label)
                    .unwrap_or(&inner)
                    .to_string()
            }
        } else {
            inner
                .split_once('|')
                .map(|(_, label)| label)
                .unwrap_or(&inner)
                .to_string()
        };
        out.replace_range(start..start + 2 + rel_end + 2, &replacement);
    }
    while out.contains("'''") {
        out = out.replace("'''", "");
    }
    while out.contains("''") {
        out = out.replace("''", "");
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_gloss(inner: &str) -> bool {
    let s = inner.trim();
    if s.is_empty() {
        return false;
    }
    let lower = s.to_lowercase();
    if matches!(
        lower.as_str(),
        "listen" | "help" | "info" | "audio" | "pronounced" | "pronunciation"
    ) {
        return true;
    }
    if s.starts_with('/') && s.ends_with('/') && s.len() >= 2 {
        return true;
    }
    if s.chars().any(|ch| "ˈˌːəɪʊɒθðʃʒŋɐɔɛ".contains(ch)) {
        return true;
    }
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() > 1
        && parts.iter().all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|ch| ch.is_ascii_alphabetic() || ch == '\'')
        })
}

fn prose_of(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '(' {
            let mut depth = 0usize;
            let mut end = i;
            while end < chars.len() {
                if chars[end] == '(' {
                    depth += 1;
                } else if chars[end] == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                end += 1;
            }
            if end < chars.len() {
                let inner: String = chars[i + 1..end].iter().collect();
                if is_gloss(&inner) {
                    out.push(' ');
                } else {
                    out.extend(chars[i..=end].iter());
                }
                i = end + 1;
                continue;
            }
        }
        if chars[i] == '[' {
            let mut end = i + 1;
            while end < chars.len() && chars[end].is_ascii_digit() {
                end += 1;
            }
            if end < chars.len() && chars[end] == ']' && end > i + 1 {
                out.push(' ');
                i = end + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    let mut prose = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = prose.to_lowercase();
    for prefix in ["for ", "this article is about "] {
        if lower.starts_with(prefix)
            && let Some(dot) = prose.find(". ")
        {
            let lead = &prose[..dot].to_lowercase();
            if lead.contains("see") || prefix == "this article is about " {
                prose = prose[dot + 2..].trim().to_string();
                break;
            }
        }
    }
    prose
}

fn stopword(word: &str) -> bool {
    matches!(
        word,
        "a" | "an"
            | "and"
            | "as"
            | "at"
            | "by"
            | "for"
            | "from"
            | "in"
            | "into"
            | "of"
            | "on"
            | "or"
            | "the"
            | "to"
            | "vs"
            | "with"
    )
}

fn significant_words(text: &str, strip_parenthetical: bool) -> Vec<String> {
    let named = if strip_parenthetical {
        match (text.find('('), text.rfind(')')) {
            (Some(open), Some(close)) if close + 1 == text.trim_end().len() && open < close => {
                &text[..open]
            }
            _ => text,
        }
    } else {
        text
    };
    named
        .to_lowercase()
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '+'))
        .filter(|word| word.len() >= 2 && !stopword(word))
        .map(str::to_string)
        .collect()
}

fn words_match(title_word: &str, query_word: &str) -> bool {
    if title_word == query_word {
        return true;
    }
    let (shorter, longer) = if title_word.len() <= query_word.len() {
        (title_word, query_word)
    } else {
        (query_word, title_word)
    };
    shorter.len() >= 4 && longer.starts_with(shorter)
}

fn scores(title_words: &[String], query_words: &[String]) -> bool {
    if title_words.is_empty() {
        return false;
    }
    let matched_query = query_words
        .iter()
        .filter(|q| title_words.iter().any(|t| words_match(t, q)))
        .count();
    let matched_title = title_words
        .iter()
        .filter(|t| query_words.iter().any(|q| words_match(t, q)))
        .count();
    let recall = matched_query as f64 / query_words.len() as f64;
    let cover = matched_title as f64 / title_words.len() as f64;
    recall.max(cover) >= TITLE_MATCH_THRESHOLD
}

fn title_names_query(title: &str, query: &str) -> bool {
    let title_words = significant_words(title, true);
    let query_words = significant_words(query, true);
    if title_words.is_empty() || query_words.is_empty() {
        let fold = |text: &str| -> String {
            text.to_lowercase()
                .chars()
                .filter(|ch| ch.is_ascii_alphanumeric())
                .collect()
        };
        let folded = fold(title);
        return !folded.is_empty() && folded == fold(query);
    }
    let qualifier: Vec<String> = significant_words(title, false)
        .into_iter()
        .filter(|word| !title_words.contains(word))
        .collect();
    scores(&title_words, &query_words) || scores(&qualifier, &query_words)
}

fn parse_wikipedia(payload: &str, query: &str) -> Option<Vec<PreviewItem>> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let pages = record(&value)?
        .get("query")
        .and_then(record)?
        .get("pages")
        .and_then(record)?;
    let mut hits: Vec<(i64, String, String)> = pages
        .values()
        .filter_map(|page| {
            let map = record(page)?;
            let title = str_value(map.get("title"));
            let extract = str_value(map.get("extract"));
            let index = num_value(map.get("index")).unwrap_or(0.0) as i64;
            Some((index, title, extract))
        })
        .collect();
    if hits.is_empty() {
        return None;
    }
    hits.sort_by_key(|(index, _, _)| *index);
    let related: Vec<&(i64, String, String)> = hits
        .iter()
        .filter(|(_, title, extract)| {
            !title.is_empty() && !extract.is_empty() && title_names_query(title, query)
        })
        .collect();
    if related.is_empty() {
        return Some(Vec::new());
    }
    Some(
        related
            .into_iter()
            .map(|(_, title, extract)| PreviewItem {
                title: format!("Wikipedia — {title}"),
                description: clip(&prose_of(extract), MAX_SUMMARY),
                url: format!("https://en.wikipedia.org/wiki/{}", page_name(title)),
            })
            .collect(),
    )
}

fn parse_translate(payload: &str) -> Option<Vec<PreviewItem>> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let root = value.as_array()?;
    let first = root.first()?.as_array()?;
    let mut parts = Vec::new();
    for segment in first {
        if let Some(piece) = segment
            .as_array()
            .and_then(|items| items.first())
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|piece| !piece.is_empty())
        {
            parts.push(piece.to_string());
        }
    }
    let translated = parts.join(" ");
    if translated.is_empty() {
        return Some(Vec::new());
    }
    Some(vec![PreviewItem {
        title: "Translation".into(),
        description: clip(&translated, MAX_SUMMARY),
        url: String::new(),
    }])
}

fn parse_youtube(payload: &str) -> Option<Vec<PreviewItem>> {
    let Some(start) = payload.find("ytInitialData") else {
        return Some(Vec::new());
    };
    let end = (start + YOUTUBE_SCAN_CHARS).min(payload.len());
    let window = &payload[start..end];
    let marker = "{\"videoRenderer\":{\"videoId\":\"";
    let mut items = Vec::new();
    let mut search_from = 0usize;
    while items.len() < YOUTUBE_MAX_ITEMS {
        let Some(rel) = window[search_from..].find(marker) else {
            break;
        };
        let id_start = search_from + rel + marker.len();
        if id_start + 11 > window.len() {
            break;
        }
        let id = &window[id_start..id_start + 11];
        if !id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
        {
            search_from = id_start;
            continue;
        }
        let after_end = (id_start + 4000).min(window.len());
        let after = &window[id_start..after_end];
        if let Some(title_marker) = after.find("\"title\":{\"runs\":[{\"text\":\"") {
            let title_start = title_marker + "\"title\":{\"runs\":[{\"text\":\"".len();
            let title_rest = &after[title_start..];
            let mut title = String::new();
            let mut escaped = false;
            for ch in title_rest.chars() {
                if escaped {
                    if ch == 'n' {
                        title.push(' ');
                    } else {
                        title.push(ch);
                    }
                    escaped = false;
                    continue;
                }
                match ch {
                    '\\' => escaped = true,
                    '"' => break,
                    other => title.push(other),
                }
            }
            let title = clip(&title.replace("\\u0026", "&"), 90);
            if !title.is_empty() {
                items.push(PreviewItem {
                    title,
                    description: format!("youtube.com/watch?v={id}"),
                    url: format!("https://www.youtube.com/watch?v={id}"),
                });
            }
        }
        search_from = id_start + 11;
    }
    Some(items)
}

fn parse_ddg(payload: &str) -> Option<Vec<PreviewItem>> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let root = record(&value)?;
    let text = [
        str_value(root.get("AbstractText")),
        str_value(root.get("Answer")),
        str_value(root.get("Definition")),
    ]
    .into_iter()
    .map(|part| part.trim().to_string())
    .find(|part| !part.is_empty());
    let mut items = Vec::new();
    if let Some(text) = text {
        let heading = str_value(root.get("Heading"));
        items.push(PreviewItem {
            title: if heading.is_empty() {
                "Instant answer".into()
            } else {
                heading
            },
            description: clip(&prose_of(&text), MAX_SUMMARY),
            url: str_value(root.get("AbstractURL")),
        });
    }
    if let Some(related) = root.get("RelatedTopics").and_then(Value::as_array) {
        for entry in related {
            let Some(topic) = record(entry) else {
                continue;
            };
            let text = str_value(topic.get("Text"));
            let url = str_value(topic.get("FirstURL"));
            if text.is_empty() || url.is_empty() {
                continue;
            }
            items.push(PreviewItem {
                title: format!("Related — {}", clip(&text, 60)),
                description: clip(&prose_of(&text), MAX_SUMMARY),
                url,
            });
            if items.len() >= 3 {
                break;
            }
        }
    }
    Some(items)
}

fn arch_wiki_search_title(payload: &str) -> Option<String> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let list = record(&value)?
        .get("query")?
        .as_object()?
        .get("search")?
        .as_array()?;
    let first = record(list.first()?)?;
    let title = str_value(first.get("title"));
    (!title.is_empty()).then_some(title)
}

fn arch_wiki_lead(payload: &str) -> Option<String> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let pages = record(&value)?
        .get("query")?
        .as_object()?
        .get("pages")?
        .as_object()?;
    for page in pages.values() {
        let revisions = record(page)?.get("revisions")?.as_array()?;
        let first = revisions.first().and_then(record)?;
        let main = first
            .get("slots")
            .and_then(record)?
            .get("main")
            .and_then(record)?;
        let prose = strip_wikitext(&str_value(main.get("*")));
        if !prose.is_empty() {
            return Some(prose);
        }
    }
    None
}

fn parse_arch_wiki(search_payload: &str, lead_payload: Option<&str>) -> Option<Vec<PreviewItem>> {
    let title = arch_wiki_search_title(search_payload)?;
    let Some(lead_payload) = lead_payload else {
        return Some(Vec::new());
    };
    let Some(lead) = arch_wiki_lead(lead_payload) else {
        return Some(Vec::new());
    };
    Some(vec![PreviewItem {
        title: format!("ArchWiki — {title}"),
        description: clip(&prose_of(&lead), MAX_SUMMARY),
        url: format!("https://wiki.archlinux.org/title/{}", page_name(&title)),
    }])
}

fn parse_datamuse(payload: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return Vec::new();
    };
    let Some(list) = value.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|entry| {
            let word = str_value(record(entry)?.get("word"));
            (!word.is_empty()).then_some(word)
        })
        .collect()
}

fn parse_wiktionary(
    def_payload: &str,
    syn_payload: Option<&str>,
    word: &str,
) -> Option<Vec<PreviewItem>> {
    let value: Value = serde_json::from_str(def_payload).ok()?;
    let root = record(&value)?;
    let blocks = root.get("en").and_then(Value::as_array);
    let mut items = Vec::new();
    if let Some(blocks) = blocks {
        for block in blocks {
            let Some(map) = record(block) else {
                continue;
            };
            let pos = str_value(map.get("partOfSpeech"));
            let definition = map
                .get("definitions")
                .and_then(Value::as_array)
                .and_then(|defs| {
                    defs.iter().filter_map(record).find_map(|entry| {
                        let text = str_value(entry.get("definition"));
                        (!text.is_empty()).then(|| clip(&strip_html(&text), MAX_SUMMARY))
                    })
                });
            let Some(definition) = definition else {
                continue;
            };
            if pos.is_empty() {
                continue;
            }
            let lower = pos.to_lowercase();
            items.push(PreviewItem {
                title: format!("{word} — {lower}"),
                description: format!("{lower} — {definition}"),
                url: format!(
                    "https://en.wiktionary.org/wiki/{}#{}",
                    url_arg(word),
                    url_arg(&pos)
                ),
            });
        }
    }
    if items.is_empty() {
        return Some(Vec::new());
    }
    if let Some(syn_payload) = syn_payload {
        let synonyms = parse_datamuse(syn_payload);
        if !synonyms.is_empty() {
            items.push(PreviewItem {
                title: format!("Synonyms: {}", clip(&synonyms.join(" · "), 120)),
                description: "Wiktionary · Enter opens the entry".into(),
                url: format!("https://en.wiktionary.org/wiki/{}", url_arg(word)),
            });
        }
    }
    Some(items)
}

fn package_version(package: &serde_json::Map<String, Value>) -> String {
    let version = str_value(package.get("pkgver"));
    let release = str_value(package.get("pkgrel"));
    if version.is_empty() {
        String::new()
    } else if release.is_empty() {
        version
    } else {
        format!("{version}-{release}")
    }
}

fn package_page(package: &serde_json::Map<String, Value>) -> String {
    let repo = Some(str_value(package.get("repo")))
        .filter(|repo| !repo.is_empty())
        .unwrap_or_else(|| "extra".into());
    let arch = Some(str_value(package.get("arch")))
        .filter(|arch| !arch.is_empty())
        .unwrap_or_else(|| "x86_64".into());
    format!(
        "https://archlinux.org/packages/{}/{}/{}/",
        url_arg(&repo),
        url_arg(&arch),
        url_arg(&str_value(package.get("pkgname")))
    )
}

fn parse_arch_packages(
    payload: &str,
    query: &str,
    installed: &HashMap<String, String>,
) -> Option<Vec<PreviewItem>> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let list = record(&value)?.get("results")?.as_array()?;
    let hits: Vec<&serde_json::Map<String, Value>> = list
        .iter()
        .filter_map(record)
        .filter(|package| !str_value(package.get("pkgname")).is_empty())
        .collect();
    if hits.is_empty() {
        return Some(Vec::new());
    }
    let wanted = query.to_lowercase();
    let chosen = hits
        .iter()
        .find(|package| str_value(package.get("pkgname")).to_lowercase() == wanted)
        .copied()
        .unwrap_or(hits[0]);
    let name = str_value(chosen.get("pkgname"));
    let maintainers: Vec<String> = chosen
        .get("maintainers")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let summary = [
        str_value(chosen.get("pkgdesc")),
        str_value(chosen.get("repo")),
        package_version(chosen),
        if maintainers.is_empty() {
            String::new()
        } else {
            format!("maintainer {}", maintainers.join(", "))
        },
        installed
            .get(&name)
            .map(|version| format!("installed {version}"))
            .unwrap_or_else(|| "not installed".into()),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let mut items = vec![PreviewItem {
        title: format!("Arch package — {name}"),
        description: clip(&summary, MAX_SUMMARY),
        url: package_page(chosen),
    }];
    for hit in hits
        .iter()
        .filter(|package| !std::ptr::eq(**package, chosen))
        .take(2)
    {
        items.push(PreviewItem {
            title: format!(
                "{} {} ({})",
                str_value(hit.get("pkgname")),
                package_version(hit),
                str_value(hit.get("repo"))
            ),
            description: clip(&str_value(hit.get("pkgdesc")), MAX_SUMMARY),
            url: package_page(hit),
        });
    }
    Some(items)
}

fn parse_aur(payload: &str, query: &str) -> Option<Vec<PreviewItem>> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let list = record(&value)?.get("results")?.as_array()?;
    let hits: Vec<&serde_json::Map<String, Value>> = list
        .iter()
        .filter_map(record)
        .filter(|package| !str_value(package.get("Name")).is_empty())
        .collect();
    if hits.is_empty() {
        return Some(Vec::new());
    }
    let wanted = query.to_lowercase();
    let chosen = hits
        .iter()
        .find(|package| str_value(package.get("Name")).to_lowercase() == wanted)
        .copied()
        .unwrap_or(hits[0]);
    let name = str_value(chosen.get("Name"));
    let votes = num_value(chosen.get("NumVotes"));
    let popularity = num_value(chosen.get("Popularity"));
    let maintainer = str_value(chosen.get("Maintainer"));
    let summary = [
        str_value(chosen.get("Description")),
        str_value(chosen.get("Version")),
        votes
            .map(|votes| {
                format!(
                    "{} {}",
                    votes as i64,
                    if votes == 1.0 { "vote" } else { "votes" }
                )
            })
            .unwrap_or_default(),
        popularity
            .map(|value| format!("popularity {value:.1}"))
            .unwrap_or_default(),
        if maintainer.is_empty() {
            "orphan".into()
        } else {
            format!("maintainer {maintainer}")
        },
        if str_value(chosen.get("OutOfDate")).is_empty() {
            String::new()
        } else {
            "flagged out of date".into()
        },
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    Some(vec![PreviewItem {
        title: format!("AUR — {name}"),
        description: clip(&summary, MAX_SUMMARY),
        url: format!("https://aur.archlinux.org/packages/{}", url_arg(&name)),
    }])
}

fn installed_packages() -> HashMap<String, String> {
    let mut index = HashMap::new();
    let Ok(entries) = fs::read_dir("/var/lib/pacman/local") else {
        return index;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(release_pos) = name.rfind('-') else {
            continue;
        };
        let Some(version_pos) = name[..release_pos].rfind('-') else {
            continue;
        };
        if version_pos > 0 {
            index.insert(
                name[..version_pos].to_string(),
                name[version_pos + 1..].to_string(),
            );
        }
    }
    index
}

fn fetch_text(url: &str, kind: EnrichKind) -> Result<String, String> {
    let timeout = kind.timeout_secs();
    let accept = if kind == EnrichKind::Youtube {
        "text/html"
    } else {
        "application/json"
    };
    let output = Command::new("timeout")
        .arg((timeout + 2).to_string())
        .arg("curl")
        .args([
            "-sS",
            "-L",
            "--max-time",
            &timeout.to_string(),
            "-A",
            if kind == EnrichKind::Youtube {
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36"
            } else {
                "tinshell-launcher-preview/1.0"
            },
            "-H",
            &format!("Accept: {accept}"),
            url,
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!("curl exited {}", output.status.code().unwrap_or(1)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Fetch and parse one preview query for one source. Empty means the caller
/// keeps the bang's own row.
pub fn fetch_preview(kind: EnrichKind, word: &str) -> Vec<PreviewItem> {
    let key = preview_cache_key(kind, word);
    let mut payloads = Vec::new();
    for _ in 0..3 {
        let Some(url) = plan_next(kind, word, &payloads) else {
            break;
        };
        match fetch_text(&url, kind) {
            Ok(body) => payloads.push(body),
            Err(error) => {
                record_outcome(&key, "error", "transient", &error);
                return Vec::new();
            }
        }
    }
    let installed = if kind == EnrichKind::ArchPackage {
        installed_packages()
    } else {
        HashMap::new()
    };
    let Some(items) = plan_items(kind, word, &payloads, &installed) else {
        record_outcome(
            &key,
            "error",
            "transient",
            &format!("unreadable {} payload", kind.name()),
        );
        return Vec::new();
    };
    if items.is_empty() {
        record_outcome(&key, "empty", "definitive-negative", "no match");
    } else {
        record_outcome(&key, "rows", "rows", &format!("{} row(s)", items.len()));
    }
    items
}

/// Fetch every word of a greedy query, skipping misses. Returns the items in
/// typed order with the overflow note on the first item.
pub fn fetch_greedy(kind: EnrichKind, arg: &str) -> Vec<PreviewItem> {
    let words = preview_args(kind, arg);
    let typed = preview_word_count(kind, arg);
    let mut items = Vec::new();
    for word in &words {
        let word_items = fetch_preview(kind, word);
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
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wikipedia_parser_guards_title_and_strips_gloss() {
        let payload = r#"{"query":{"pages":{"1":{"title":"Greetd","index":1,"extract":"Greetd ( AR-greet) is a login manager. It is small."},"2":{"title":"Phosh","index":2,"extract":"A shell."}}}}"#;
        let items = parse_wikipedia(payload, "greetd").unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Wikipedia — Greetd");
        assert_eq!(
            items[0].description,
            "Greetd is a login manager. It is small."
        );
        assert!(parse_wikipedia(payload, "unknownword").unwrap().is_empty());
        assert!(parse_wikipedia("not json", "x").is_none());
    }

    #[test]
    fn ddg_translate_and_youtube_parsers() {
        let ddg = r#"{"Heading":"Example","AbstractText":"An example is a case.","AbstractURL":"https://example.com","RelatedTopics":[{"Text":"Related one","FirstURL":"https://example.com/1"}]}"#;
        let items = parse_ddg(ddg).unwrap();
        assert_eq!(items[0].title, "Example");
        assert_eq!(items[1].title, "Related — Related one");
        let translate = r#"[[["Bonjour le monde","Hello world",null]],null,"en"]"#;
        let items = parse_translate(translate).unwrap();
        assert_eq!(items[0].description, "Bonjour le monde");
        let youtube = r#"ytInitialData{"videoRenderer":{"videoId":"abcdefghijk","title":{"runs":[{"text":"A video"}]}}}"#;
        let items = parse_youtube(youtube).unwrap();
        assert_eq!(items[0].title, "A video");
        assert_eq!(items[0].url, "https://www.youtube.com/watch?v=abcdefghijk");
    }

    #[test]
    fn archwiki_wiktionary_and_package_parsers() {
        let search = r#"{"query":{"search":[{"title":"Greetd"}]}}"#;
        let lead = r#"{"query":{"pages":{"1":{"revisions":[{"slots":{"main":{"*":"'''Greetd''' is a [[greeter|login manager]]. {{cite}}"}}}]}}}}"#;
        let items = parse_arch_wiki(search, Some(lead)).unwrap();
        assert_eq!(items[0].title, "ArchWiki — Greetd");
        assert_eq!(items[0].description, "Greetd is a login manager.");

        let def =
            r#"{"en":[{"partOfSpeech":"Noun","definitions":[{"definition":"A <a>thing</a>."}]}]}"#;
        let syn = r#"[{"word":"object"}]"#;
        let items = parse_wiktionary(def, Some(syn), "thing").unwrap();
        assert_eq!(items[0].title, "thing — noun");
        assert_eq!(items[0].description, "noun — A thing.");
        assert!(items[1].title.starts_with("Synonyms: object"));

        let arch = r#"{"results":[{"pkgname":"greeter","pkgver":"1","pkgrel":"2","pkgdesc":"Other"},{"pkgname":"greetd","pkgver":"0.10","pkgrel":"1","repo":"extra","pkgdesc":"Login manager","maintainers":["alice"]}]}"#;
        let items = parse_arch_packages(arch, "greetd", &HashMap::new()).unwrap();
        assert_eq!(items[0].title, "Arch package — greetd");
        assert!(items[0].description.contains("maintainer alice"));
        assert!(items[0].description.contains("not installed"));

        let aur = r#"{"results":[{"Name":"greetd","Description":"Login","Version":"0.10-1","NumVotes":5,"Popularity":2.345,"Maintainer":"bob"}]}"#;
        let items = parse_aur(aur, "greetd").unwrap();
        assert_eq!(items[0].title, "AUR — greetd");
        assert!(items[0].description.contains("5 votes"));
        assert!(items[0].description.contains("popularity 2.3"));
    }

    #[test]
    fn word_splitting_plans_and_keys() {
        assert_eq!(
            preview_args(EnrichKind::Wiktionary, " archaic, obsolete; Archaic "),
            vec!["archaic", "obsolete"]
        );
        assert_eq!(preview_word_count(EnrichKind::Wiktionary, "a b a"), 2);
        assert_eq!(
            preview_cache_key(EnrichKind::Aur, "  Greetd "),
            "aur:greetd"
        );
        assert!(plan_next(EnrichKind::Wikipedia, "x", &[]).is_some());
        assert!(plan_next(EnrichKind::Wikipedia, "x", &["p".into()]).is_none());
        assert!(plan_next(EnrichKind::Translate, "   ", &[]).is_none());
        assert!(title_names_query(
            "Rust (programming language)",
            "rust ownership"
        ));
        assert!(!title_names_query("Phosh", "greetd"));
    }

    #[test]
    fn html_and_wikitext_strip_to_prose() {
        assert_eq!(strip_html("<a>hi</a> &amp; &#65;"), "hi & A");
        assert_eq!(
            strip_wikitext("Lead [[Link|label]] and [[Category:X|y]] <ref>r</ref> ''ital''"),
            "Lead label and ital"
        );
        assert_eq!(prose_of("Word (pronounced) is here.[1]"), "Word is here.");
    }
}
