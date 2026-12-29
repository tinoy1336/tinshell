//! Calculator source: curated unit rows plus qalc for everything else.

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tinshell_config::ConfigStore;

use crate::config;
use crate::types::{LauncherRow, LauncherSource, RowAction, RowCategory};
use crate::units::is_amount;

use super::units::unit_rows as curated_units;

const CURRENCY_CODES: &[&str] = &[
    "usd", "eur", "gbp", "jpy", "cad", "aud", "chf", "cny", "inr", "brl", "mxn", "krw", "sek",
    "nok", "dkk", "nzd", "sgd", "hkd", "zar", "rub", "try", "pln", "thb", "idr", "ils", "czk",
    "huf", "bitcoin", "btc",
];

const CURRENCY_WORDS: &[(&str, &str)] = &[
    ("dollar", "USD"),
    ("dollars", "USD"),
    ("buck", "USD"),
    ("bucks", "USD"),
    ("euro", "EUR"),
    ("euros", "EUR"),
    ("yen", "JPY"),
    ("yuan", "CNY"),
    ("renminbi", "CNY"),
    ("rupee", "INR"),
    ("rupees", "INR"),
    ("franc", "CHF"),
    ("francs", "CHF"),
];

const CURRENCY_TOKENS: &[&str] = &[
    "usd", "eur", "gbp", "jpy", "cad", "aud", "chf", "cny", "inr", "bitcoin", "btc", "dollar",
    "dollars", "euro", "euros", "pound", "pounds",
];

fn normalize_words(query: &str) -> String {
    let mut out = String::new();
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if word.is_empty() {
            return;
        }
        let lower = word.to_lowercase();
        if let Some((_, code)) = CURRENCY_WORDS.iter().find(|(name, _)| *name == lower) {
            out.push_str(code);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for ch in query.chars() {
        if ch.is_ascii_alphabetic() {
            word.push(ch);
        } else {
            flush(&mut word, &mut out);
            out.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

fn strip_grouped_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == ','
            && i > 0
            && chars[i - 1].is_ascii_digit()
            && i + 3 < chars.len()
            && chars[i + 1].is_ascii_digit()
            && chars[i + 2].is_ascii_digit()
            && chars[i + 3].is_ascii_digit()
            && chars.get(i + 4).is_none_or(|ch| !ch.is_ascii_digit())
        {
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn replace_convert_words(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    for word in words {
        let lower = word.to_lowercase();
        if matches!(lower.as_str(), "in" | "as" | "to") {
            out.push("to".to_string());
        } else {
            out.push(word.to_string());
        }
    }
    out.join(" ")
}

/// Normalize a raw query into qalc-friendly form.
pub fn normalize(query: &str) -> String {
    let words = normalize_words(query);
    let flat = strip_grouped_commas(&words);
    replace_convert_words(&flat)
}

fn is_currency_code(token: &str) -> bool {
    let lower = token.to_lowercase();
    CURRENCY_CODES.contains(&lower.as_str())
        || CURRENCY_WORDS.iter().any(|(name, _)| *name == lower)
}

fn parse_rate(expr: &str) -> Option<(String, String)> {
    let tokens: Vec<&str> = expr.split_whitespace().collect();
    if tokens.len() != 3 || tokens[1].to_lowercase() != "to" {
        return None;
    }
    if is_currency_code(tokens[0]) && is_currency_code(tokens[2]) {
        Some((tokens[0].to_string(), tokens[2].to_string()))
    } else {
        None
    }
}

fn parse_conversion(expr: &str) -> Option<(String, String, String)> {
    let tokens: Vec<&str> = expr.split_whitespace().collect();
    if tokens.len() != 4 || tokens[2].to_lowercase() != "to" {
        return None;
    }
    if is_amount(tokens[0]) {
        return Some((
            tokens[0].to_string(),
            tokens[1].to_string(),
            tokens[3].to_string(),
        ));
    }
    if is_amount(tokens[1]) {
        return Some((
            tokens[1].to_string(),
            tokens[0].to_string(),
            tokens[3].to_string(),
        ));
    }
    None
}

/// Does the query ask for a bare rate?
pub fn looks_like_rate(query: &str) -> bool {
    parse_rate(&normalize(query)).is_some()
}

/// Does the query ask for a bare amount in a currency?
pub fn looks_like_monetary_amount(query: &str) -> bool {
    let normalized = normalize(query);
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    tokens.len() == 2 && is_amount(tokens[0]) && is_currency_code(tokens[1])
}

fn looks_like_call(lower: &str) -> bool {
    let Some(open) = lower.find('(') else {
        return false;
    };
    lower.ends_with(')')
        && open > 0
        && lower[..open]
            .trim()
            .chars()
            .all(|ch| ch.is_ascii_alphabetic() || ch == '_')
}

fn looks_like_unit_conversion(words: &[&str]) -> bool {
    words.len() == 4
        && matches!(words[2], "to" | "in" | "as")
        && ((is_amount(words[0]) && !words[1].chars().any(char::is_whitespace))
            || (is_amount(words[1]) && !words[0].chars().any(char::is_whitespace)))
}

/// Does the query look like maths worth sending to qalc?
pub fn looks_like_math(query: &str) -> bool {
    let s = query.trim();
    if s.is_empty() {
        return false;
    }
    let has_digit = s.chars().any(|ch| ch.is_ascii_digit());
    if has_digit
        && s.chars()
            .any(|ch| matches!(ch, '-' | '+' | '*' | '/' | '^' | '%' | '(' | ')'))
    {
        return true;
    }
    if has_digit
        && s.chars().next().is_some_and(|ch| ch.is_ascii_digit())
        && s.chars()
            .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == ',' || ch.is_whitespace())
    {
        return true;
    }
    let lower = s.to_lowercase();
    if looks_like_call(&lower) {
        return true;
    }
    let words: Vec<&str> = lower.split_whitespace().collect();
    if looks_like_unit_conversion(&words) {
        return true;
    }
    looks_like_rate(s) || looks_like_monetary_amount(s)
}

/// Rewrite percent-of so qalc multiplies instead of reading `%` as remainder.
pub fn qalc_input(query: &str) -> String {
    let trimmed = query.trim();
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        i += 1;
    }
    if i == 0 || i >= bytes.len() || bytes[i] != b'%' {
        return query.to_string();
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let rest = &trimmed[i..];
    if rest.len() <= 2
        || !rest[..2].eq_ignore_ascii_case("of")
        || !rest[2..].starts_with(char::is_whitespace)
        || rest[2..].trim().is_empty()
    {
        return query.to_string();
    }
    let tail = rest[2..].trim_start();
    format!("{}% * {tail}", &trimmed[..trimmed.find('%').unwrap_or(0)])
}

fn fold_echo(text: &str) -> String {
    text.to_lowercase()
        .replace(['−', '–'], "-")
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect()
}

/// True when qalc echoed the expression back unchanged.
pub fn is_echo(answer: &str, expr: &str) -> bool {
    fold_echo(answer) == fold_echo(expr)
}

fn has_compound_unit(answer: &str, conversion: &Option<(String, String, String)>) -> bool {
    if !answer.contains('·') {
        return false;
    }
    match conversion {
        Some((_, from, to)) => {
            !from.contains('·') && !from.contains('*') && !to.contains('·') && !to.contains('*')
        }
        None => true,
    }
}

/// qalc process runner, injected for deterministic tests.
pub trait QalcRunner {
    /// Run qalc with arguments and return the first output line when exit 0.
    fn run(&self, args: &[String], timeout_ms: u64) -> Option<String>;
}

/// System runner with an external timeout guard.
pub struct SystemQalc;

impl QalcRunner for SystemQalc {
    fn run(&self, args: &[String], timeout_ms: u64) -> Option<String> {
        let secs = timeout_ms.max(100).div_ceil(1000).max(1);
        let output = std::process::Command::new("timeout")
            .arg(secs.to_string())
            .arg("qalc")
            .args(args)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let first = stdout.lines().next().unwrap_or("").trim();
        (!first.is_empty()).then(|| first.to_string())
    }
}

fn fetch_rate(
    from: &str,
    to: &str,
    need_refresh: bool,
    timeout_ms: u64,
    runner: &dyn QalcRunner,
) -> Option<String> {
    let mut args = Vec::new();
    if need_refresh {
        args.push("-e".to_string());
    }
    args.push("-t".to_string());
    args.push(format!("1 {from} to {to}"));
    let line = runner.run(&args, timeout_ms)?;
    Some(format!("1 {from} = {line}"))
}

fn ask_qalc(expr: &str, timeout_ms: u64, runner: &dyn QalcRunner) -> Option<String> {
    runner.run(
        &[
            "-t".to_string(),
            "-s".to_string(),
            "autoconversion 0".to_string(),
            expr.to_string(),
        ],
        timeout_ms,
    )
}

fn target_applied(
    conv: &(String, String, String),
    answer: &str,
    timeout_ms: u64,
    runner: &dyn QalcRunner,
) -> bool {
    if conv.1.to_lowercase() == conv.2.to_lowercase() {
        return true;
    }
    let source = format!("{} {}", conv.0, conv.1);
    if ask_qalc(&source, timeout_ms, runner).as_deref() == Some(answer) {
        return false;
    }
    if let Some((first, _rest)) = conv.2.split_once('/')
        && !first.is_empty()
    {
        let reduced = format!("{} {} to {}", conv.0, conv.1, first);
        if ask_qalc(&reduced, timeout_ms, runner).as_deref() == Some(answer) {
            return false;
        }
    }
    true
}

struct CalcContext {
    raw: String,
    expr: String,
    timeout_ms: u64,
    currency_timeout: u64,
    looks_monetary: bool,
    need_refresh: bool,
    conversion: Option<(String, String, String)>,
}

fn run_calc_answer(ctx: &CalcContext, runner: &dyn QalcRunner) -> Option<String> {
    let mut args = Vec::new();
    if ctx.need_refresh {
        args.push("-e".to_string());
    }
    args.push("-t".to_string());
    args.push(ctx.expr.clone());
    let timeout = if ctx.need_refresh {
        ctx.currency_timeout
    } else {
        ctx.timeout_ms
    };
    runner.run(&args, timeout)
}

fn calc_answer_description(ctx: &CalcContext, runner: &dyn QalcRunner) -> String {
    if ctx.looks_monetary
        && let Some(conv) = &ctx.conversion
        && let Some(rate) = fetch_rate(
            &conv.1,
            &conv.2,
            ctx.need_refresh,
            ctx.currency_timeout,
            runner,
        )
    {
        return format!("{rate}  ({})", ctx.raw);
    }
    ctx.raw.clone()
}

/// Evaluate a query through qalc with an injected runner and rate cache stamp.
pub fn calc_with(
    query: &str,
    store: &ConfigStore,
    runner: &dyn QalcRunner,
    rates_last_refresh: &mut u64,
    now_ms: u64,
) -> Option<LauncherRow> {
    let raw = query.trim();
    if raw.is_empty() {
        return None;
    }
    let expr = normalize(raw);
    let timeout_ms = config::calc_timeout_ms(store);
    let currency_timeout = config::currency_timeout_ms(store);
    let ttl = config::currency_cache_ms(store);
    let lower_expr = expr.to_lowercase();
    let looks_monetary = CURRENCY_TOKENS
        .iter()
        .any(|token| lower_expr.contains(token));
    let stale =
        ttl == 0 || *rates_last_refresh == 0 || now_ms.saturating_sub(*rates_last_refresh) > ttl;
    let need_refresh = looks_monetary && stale;
    let conversion = parse_conversion(&expr);
    if let Some((from, to)) = parse_rate(&expr)
        && conversion.is_none()
    {
        let line = fetch_rate(&from, &to, need_refresh, currency_timeout, runner)?;
        if line.contains('·') {
            return None;
        }
        if need_refresh {
            *rates_last_refresh = now_ms;
        }
        return Some(
            LauncherRow::new("calc:rate", line.clone(), RowCategory::Calc)
                .description(raw)
                .icon("accessories-calculator")
                .action(RowAction::Preview),
        );
    }
    let ctx = CalcContext {
        raw: raw.to_string(),
        expr,
        timeout_ms,
        currency_timeout,
        looks_monetary,
        need_refresh,
        conversion,
    };
    let answer = run_calc_answer(&ctx, runner)?;
    if is_echo(&answer, &ctx.expr) || has_compound_unit(&answer, &ctx.conversion) {
        return None;
    }
    if need_refresh {
        *rates_last_refresh = now_ms;
    }
    if let Some(conv) = &ctx.conversion
        && !target_applied(conv, &answer, timeout_ms, runner)
    {
        return None;
    }
    let description = calc_answer_description(&ctx, runner);
    Some(
        LauncherRow::new("calc:qalc", answer.clone(), RowCategory::Calc)
            .description(description)
            .icon("accessories-calculator")
            .action(RowAction::Preview),
    )
}

/// Evaluate through the system qalc process with the shared refresh stamp.
pub fn calc_row(query: &str, store: &ConfigStore) -> Option<LauncherRow> {
    static LAST_REFRESH: OnceLock<Mutex<u64>> = OnceLock::new();
    let mut guard = LAST_REFRESH.get_or_init(|| Mutex::new(0)).lock().ok()?;
    calc_with(
        query,
        store,
        &SystemQalc,
        &mut guard,
        tinshell_app::localtime::now_ms().max(0) as u64,
    )
}

/// Run qalc in a detached thread and post the row back over a channel.
pub fn spawn_calc(
    query: String,
    store: ConfigStore,
) -> std::sync::mpsc::Receiver<Option<LauncherRow>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(calc_row(&query, &store));
        std::thread::sleep(Duration::from_millis(0));
    });
    receiver
}

/// Calculator source adapter (curated rows sync; qalc is scheduled).
pub struct CalcSource;

impl LauncherSource for CalcSource {
    fn name(&self) -> &'static str {
        "calc"
    }

    fn query(&self, query: &str, ctx: &crate::combiner::SourceContext<'_>) -> Vec<LauncherRow> {
        if !crate::config::bool_value(ctx.config, "sources.calc", true) {
            return Vec::new();
        }
        if query.trim_start().starts_with('!') {
            return Vec::new();
        }
        curated_units(query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex as StdMutex;

    struct StubQalc {
        outputs: StdMutex<VecDeque<Option<String>>>,
        seen: StdMutex<Vec<Vec<String>>>,
    }

    impl StubQalc {
        fn new(outputs: Vec<Option<&str>>) -> Self {
            Self {
                outputs: StdMutex::new(
                    outputs.into_iter().map(|o| o.map(str::to_string)).collect(),
                ),
                seen: StdMutex::new(Vec::new()),
            }
        }
    }

    impl QalcRunner for StubQalc {
        fn run(&self, args: &[String], _timeout_ms: u64) -> Option<String> {
            self.seen.lock().unwrap().push(args.to_vec());
            self.outputs.lock().unwrap().pop_front().flatten()
        }
    }

    #[test]
    fn normalization_and_math_gate() {
        assert_eq!(normalize("10 dollars to euros"), "10 USD to EUR");
        assert_eq!(normalize("1,250 USD in CAD"), "1250 USD to CAD");
        assert_eq!(normalize("10 Usd To Cad"), "10 Usd to Cad");
        assert!(looks_like_math("15% of 200"));
        assert!(looks_like_math("sqrt(9)"));
        assert!(looks_like_math("5 kg to lb"));
        assert!(looks_like_math("usd to cad"));
        assert!(looks_like_math("5 usd"));
        assert!(!looks_like_math("you"));
        assert!(!looks_like_math("cat"));
        assert_eq!(qalc_input("15% of 200"), "15% * 200");
        assert_eq!(qalc_input("2 + 2"), "2 + 2");
        assert!(looks_like_rate("usd to cad"));
        assert!(looks_like_monetary_amount("5 usd"));
        assert!(is_echo("1 / 0", "1/0"));
    }

    #[test]
    fn qalc_answers_and_drops_echo_compound_and_ignored_target() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-launcher-calc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = tinshell_paths::Paths::resolve(
            &tinshell_paths::MapEnv::new()
                .with("HOME", dir.join("home").to_string_lossy())
                .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
                .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
                .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
                .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
                .with("XDG_RUNTIME_DIR", dir.join("run").to_string_lossy()),
        )
        .unwrap();
        let store = crate::config::open(&paths);
        let mut refresh = 0u64;
        let runner = StubQalc::new(vec![Some("20116.8 m")]);
        let row = calc_with("100 furlong to m", &store, &runner, &mut refresh, 1000).unwrap();
        assert_eq!(row.title, "20116.8 m");

        let runner = StubQalc::new(vec![Some("1 / 0")]);
        assert!(calc_with("1/0", &store, &runner, &mut refresh, 1000).is_none());

        let runner = StubQalc::new(vec![Some("TB·€²")]);
        assert!(calc_with("10 usd to cad", &store, &runner, &mut refresh, 1000).is_none());

        let runner = StubQalc::new(vec![Some("10 m"), Some("10 m")]);
        assert!(calc_with("10 m to s", &store, &runner, &mut refresh, 1000).is_none());

        let runner = StubQalc::new(vec![Some("0.9"), Some("USD 1"), Some("0.9")]);
        let row = calc_with("1 usd to cad", &store, &runner, &mut refresh, 1000).unwrap();
        assert_eq!(row.title, "0.9");
        assert_eq!(
            row.description.as_deref(),
            Some("1 usd = 0.9  (1 usd to cad)")
        );

        let mut refresh = 0u64;
        let runner = StubQalc::new(vec![
            Some("USD 34.8099"),
            Some("CAD 50"),
            Some("USD 0.6962"),
        ]);
        let row = calc_with("50 cad to usd", &store, &runner, &mut refresh, 1000).unwrap();
        assert_eq!(row.id, "calc:qalc");
        assert_eq!(row.title, "USD 34.8099");
        assert_eq!(row.category, RowCategory::Calc);
        assert_eq!(row.action, RowAction::Preview);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unit_rows_are_returned_for_curated_conversions() {
        let rows = curated_units("1 cup to ml");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "1 cup = 250 mL");
    }
}
