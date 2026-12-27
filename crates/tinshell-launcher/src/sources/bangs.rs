//! Bang command dispatch built on the catalogue grammar.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use crate::bang_token::{
    BANG_CATALOGUE, BangEntry, canonical, catalogue_entry, resolve_bang, split_bang,
};
use crate::combiner::SourceContext;
use crate::config;
use crate::path_util::{expand_path_in, glob_path_in, is_glob_query};
use crate::text_tools::{
    base64_decode, base64_encode, decode_jwt, describe_cron, format_instant, format_relative,
    json_size, language_name, parse_colour, parse_epoch_input, parse_json, parse_port,
    percent_decode, percent_encode, pretty_json, services_for_port, site_arch_package,
    site_arch_wiki, site_aur, site_dictionary, site_github, site_search, site_translate,
    site_wikipedia, site_youtube, split_translate_target,
};
use crate::time_util;
use crate::types::{LauncherRow, LauncherSource, RowAction, RowCategory};

use super::path::{FileKind, file_type_at};
use super::url::scheme_handler_description;
use super::xdg_row::xdg_open_row;

const MAX_TITLE: usize = 160;
const MAX_COPY: usize = 5000;

fn truncate_chars(text: &str, max: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max {
        text.to_string()
    } else {
        format!("{}…", chars[..max].iter().collect::<String>().trim_end())
    }
}

fn value_title(text: &str) -> String {
    let single = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&single, MAX_TITLE)
}

fn titled(entry: &BangEntry, arg: &str) -> String {
    if canonical(entry) == "!def" {
        let words = preview_args("wiktionary", arg);
        let first = words.first().cloned().unwrap_or_default();
        return if words.len() > 1 {
            format!("Define: {first} …")
        } else {
            format!("Define: {}", arg.trim())
        };
    }
    if canonical(entry) == "!tr" {
        let (_, target) = split_translate_target(arg);
        return format!("Translate to {}", language_name(&target));
    }
    let trimmed = arg.trim();
    match entry.label {
        None => trimmed.to_string(),
        Some(label) if trimmed.is_empty() => label.to_string(),
        Some(label) => format!("{label}: {trimmed}"),
    }
}

fn preview_args(kind: &str, arg: &str) -> Vec<String> {
    if kind != "wiktionary" {
        return if arg.trim().is_empty() {
            Vec::new()
        } else {
            vec![arg.trim().to_string()]
        };
    }
    let mut out: Vec<String> = Vec::new();
    for raw in arg.split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';') {
        let cleaned = raw.trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '-');
        if cleaned.is_empty() {
            continue;
        }
        if out
            .iter()
            .any(|seen| seen.to_lowercase() == cleaned.to_lowercase())
        {
            continue;
        }
        out.push(cleaned.to_string());
        if out.len() == 5 {
            break;
        }
    }
    out
}

fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let mut message = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_le_bytes());
    let mut a0 = 0x67452301u32;
    let mut b0 = 0xefcdab89u32;
    let mut c0 = 0x98badcfeu32;
    let mut d0 = 0x10325476u32;
    for chunk in message.chunks(64) {
        let mut words = [0u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            *word = u32::from_le_bytes([
                chunk[index * 4],
                chunk[index * 4 + 1],
                chunk[index * 4 + 2],
                chunk[index * 4 + 3],
            ]);
        }
        let mut a = a0;
        let mut b = b0;
        let mut c = c0;
        let mut d = d0;
        for i in 0..64 {
            let (f, g) = if i < 16 {
                ((b & c) | (!b & d), i)
            } else if i < 32 {
                ((d & b) | (!d & c), (5 * i + 1) % 16)
            } else if i < 48 {
                (b ^ c ^ d, (3 * i + 5) % 16)
            } else {
                (c ^ (b | !d), (7 * i) % 16)
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(words[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = String::new();
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

fn sha256_hex(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    let read_ok = fs::File::open("/dev/urandom")
        .and_then(|mut file| {
            use std::io::Read;
            file.read_exact(&mut bytes)
        })
        .is_ok();
    if !read_ok {
        let now = time_util::now_ms();
        bytes[..8].copy_from_slice(&now.to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn refusal_row(verb: &str, query: &str, error: &str) -> LauncherRow {
    LauncherRow::new(
        format!("bang-refusal:{verb}:{}", query.trim()),
        format!("Nothing to {verb}: {}", query.trim()),
        RowCategory::Bang,
    )
    .description(error)
    .icon("dialog-warning")
    .action(RowAction::Refuse)
}

fn value_refusal(title: &str, description: &str) -> LauncherRow {
    LauncherRow::new(format!("bang-refusal:{title}"), title, RowCategory::Bang)
        .description(description)
        .icon("dialog-warning")
        .action(RowAction::Refuse)
}

fn catalogue_row(entry: &BangEntry) -> LauncherRow {
    let shorthands = if entry.aliases.is_empty() {
        String::new()
    } else {
        format!(" · also {}", entry.aliases.join(", "))
    };
    LauncherRow::new(
        format!("bang-hint:{}", canonical(entry)),
        entry.title,
        RowCategory::Bang,
    )
    .description(format!("{}{shorthands}", entry.description))
    .icon(entry.icon)
    .action(RowAction::ApplyBang(entry.prefix.to_string()))
}

fn catalogue_rows(spelling: Option<&str>) -> Vec<LauncherRow> {
    match spelling {
        Some(spelling) => BANG_CATALOGUE
            .iter()
            .filter(|entry| canonical(entry) == spelling)
            .map(catalogue_row)
            .collect(),
        None => BANG_CATALOGUE.iter().map(catalogue_row).collect(),
    }
}

fn url_bang_row(entry: &BangEntry, arg: &str, url: String, ctx: &SourceContext<'_>) -> LauncherRow {
    let scheme = url
        .split_once(':')
        .map(|(scheme, _)| scheme.to_lowercase())
        .unwrap_or_else(|| "https".to_string());
    let mut row = xdg_open_row(
        &url,
        Some(titled(entry, arg)),
        scheme_handler_description(ctx.apps, &scheme),
        entry.icon,
        RowCategory::Bang,
        false,
    );
    row.id = format!("bang:{}:{}", canonical(entry), arg.trim());
    row
}

fn browser_search_row(
    key: &str,
    icon: &str,
    title: &str,
    query: &str,
    ctx: &SourceContext<'_>,
) -> LauncherRow {
    let base = config::search_url(ctx.config);
    let url = format!("{base}{}", crate::text_tools::url_arg(query));
    let browser = if key == "bangs.browserFirefox" {
        config::browser_firefox(ctx.config)
    } else {
        config::browser_chromium(ctx.config)
    };
    LauncherRow::new(
        format!("bang:{}:{query}", key),
        format!("{title}: {query}"),
        RowCategory::Bang,
    )
    .description(format!("open in {icon}"))
    .icon(icon)
    .action(RowAction::Spawn(vec![browser, url]))
}

fn path_targets(
    query: &str,
    allow_url: bool,
    ctx: &SourceContext<'_>,
) -> Result<Vec<String>, String> {
    let typed = query.trim();
    if allow_url
        && [
            "http://", "https://", "rtsp://", "rtmp://", "mms://", "srt://", "ftp://", "udp://",
            "tcp://",
        ]
        .iter()
        .any(|prefix| typed.to_lowercase().starts_with(prefix))
    {
        return Ok(vec![typed.to_string()]);
    }
    if is_glob_query(typed) {
        let result = glob_path_in(
            typed,
            std::path::Path::new(&ctx.home),
            std::path::Path::new(&ctx.cwd),
            50,
            false,
        );
        let matches: Vec<String> = result
            .suggestions
            .into_iter()
            .filter(|suggestion| !suggestion.is_dir)
            .filter(|suggestion| file_type_at(&suggestion.path, true) == Some(FileKind::File))
            .map(|suggestion| suggestion.path)
            .collect();
        if matches.is_empty() {
            return Err(format!("no file matches {typed}"));
        }
        return Ok(matches);
    }
    let path = expand_path_in(
        typed,
        std::path::Path::new(&ctx.home),
        std::path::Path::new(&ctx.cwd),
    );
    match file_type_at(&path, true) {
        None => Err(format!("no such file or directory: {path}")),
        Some(FileKind::Directory) => Err(format!("is a directory: {path}")),
        Some(FileKind::Other) => Err(format!("not a regular file: {path}")),
        Some(FileKind::File) => Ok(vec![path]),
    }
}

fn is_still_image(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_lowercase);
    matches!(
        ext.as_deref(),
        Some("png")
            | Some("jpg")
            | Some("jpeg")
            | Some("gif")
            | Some("webp")
            | Some("bmp")
            | Some("tif")
            | Some("tiff")
            | Some("avif")
            | Some("heic")
    )
}

fn tree_script(ctx: &SourceContext<'_>, relative: &str) -> String {
    ctx.tree_root.join(relative).to_string_lossy().into_owned()
}

fn produced_bang(entry: &BangEntry, arg: &str, ctx: &SourceContext<'_>) -> Option<LauncherRow> {
    let key = canonical(entry);
    let search_base = config::search_url(ctx.config);
    let trimmed = arg.trim();
    match key {
        "!g" | "!wiki" | "!aw" | "!gh" | "!yt" | "!def" | "!pac" | "!aur" | "!tr" => {
            produced_search_bang(entry, arg, ctx, key)
        }
        "!fp" | "!ci" => produced_browser_bang(entry, arg, ctx, key, search_base, trimmed),
        "!man" | "!grab" | "!pick" | "!kill" | "!mixer" | "!n" | "!code" => {
            produced_system_bang(entry, arg, ctx, key, trimmed)
        }
        "!port" => produced_port_bang(entry, arg, ctx, trimmed),
        "!b64" | "!b64d" | "!enc" | "!dec" | "!wc" | "!cc" => {
            produced_encoder_bang(entry, arg, key, trimmed)
        }
        "!sha" | "!md5" | "!uuid" => produced_hash_bang(entry, arg, key, trimmed),
        "!json" | "!rgb" => produced_data_bang(entry, arg, key, trimmed),
        "!cron" | "!jwt" | "!epoch" => produced_clock_bang(entry, arg, ctx, key, trimmed),
        _ => None,
    }
}

fn produced_search_bang(
    entry: &BangEntry,
    arg: &str,
    ctx: &SourceContext<'_>,
    key: &str,
) -> Option<LauncherRow> {
    let url = match key {
        "!g" => site_search(&config::search_url(ctx.config), arg)?,
        "!wiki" => site_wikipedia(arg)?,
        "!aw" => site_arch_wiki(arg)?,
        "!gh" => site_github(arg)?,
        "!yt" => site_youtube(arg)?,
        "!def" => site_dictionary(arg)?,
        "!pac" => site_arch_package(arg)?,
        "!aur" => site_aur(arg)?,
        "!tr" => {
            let (text, target) = split_translate_target(arg);
            site_translate(&text, &target)?
        }
        _ => return None,
    };
    Some(url_bang_row(entry, arg, url, ctx))
}

fn produced_browser_bang(
    entry: &BangEntry,
    arg: &str,
    ctx: &SourceContext<'_>,
    key: &str,
    search_base: String,
    trimmed: &str,
) -> Option<LauncherRow> {
    let url = site_search(&search_base, arg)?;
    let flags: Vec<String> = match key {
        "!fp" => vec![
            config::browser_firefox(ctx.config),
            "--private-window".into(),
            url,
        ],
        "!ci" => vec![
            config::browser_chromium(ctx.config),
            "--incognito".into(),
            url,
        ],
        _ => return None,
    };
    Some(
        LauncherRow::new(
            format!("bang:{}:{trimmed}", &key[1..]),
            value_title(&titled(entry, arg)),
            RowCategory::Bang,
        )
        .description(entry.description)
        .icon(entry.icon)
        .action(RowAction::Spawn(flags)),
    )
}

fn produced_system_bang(
    entry: &BangEntry,
    arg: &str,
    ctx: &SourceContext<'_>,
    key: &str,
    trimmed: &str,
) -> Option<LauncherRow> {
    match key {
        "!man" => {
            if trimmed.is_empty() {
                return None;
            }
            Some(
                LauncherRow::new(
                    format!("bang:man:{trimmed}"),
                    value_title(&titled(entry, arg)),
                    RowCategory::Bang,
                )
                .description(entry.description)
                .icon(entry.icon)
                .action(RowAction::Spawn(vec![
                    "kitty".into(),
                    "--single-instance".into(),
                    "man".into(),
                    trimmed.to_string(),
                ])),
            )
        }
        "!grab" => Some(
            LauncherRow::new("bang:grab", "Capture region", RowCategory::Bang)
                .description(entry.description)
                .icon(entry.icon)
                .action(RowAction::Spawn(vec![tree_script(
                    ctx,
                    "scripts/ensure-screengrab.sh",
                )])),
        ),
        "!pick" => Some(
            LauncherRow::new("bang:pick", "Pick a colour", RowCategory::Bang)
                .description(entry.description)
                .icon(entry.icon)
                .action(RowAction::Spawn(vec!["hyprpicker".into(), "-a".into()])),
        ),
        "!kill" => {
            if trimmed.is_empty() {
                return None;
            }
            Some(
                LauncherRow::new(
                    format!("bang:kill:{trimmed}"),
                    format!("Kill: {trimmed}"),
                    RowCategory::Bang,
                )
                .description(entry.description)
                .icon(entry.icon)
                .action(RowAction::Spawn(vec![
                    "pkill".into(),
                    "-TERM".into(),
                    "-x".into(),
                    trimmed.to_string(),
                ])),
            )
        }
        "!mixer" => Some(
            LauncherRow::new("bang:mixer", "Audio mixer", RowCategory::Bang)
                .description(entry.description)
                .icon(entry.icon)
                .action(RowAction::Spawn(vec!["pavucontrol".into()])),
        ),
        "!n" => {
            if trimmed.is_empty() {
                return None;
            }
            Some(
                LauncherRow::new(
                    format!("bang:n:{trimmed}"),
                    format!("Note: {trimmed}"),
                    RowCategory::Bang,
                )
                .description("open or create in the notes app")
                .icon(entry.icon)
                .action(RowAction::Spawn(vec![
                    tree_script(ctx, "scripts/ensure-notes-new.sh"),
                    "open".into(),
                    trimmed.to_string(),
                ])),
            )
        }
        "!code" => {
            if trimmed.is_empty() {
                return None;
            }
            let path = expand_path_in(
                arg,
                std::path::Path::new(&ctx.home),
                std::path::Path::new(&ctx.cwd),
            );
            Some(
                LauncherRow::new(
                    format!("bang:code:{trimmed}"),
                    format!("VS Code: {trimmed}"),
                    RowCategory::Bang,
                )
                .description("open file or directory in Visual Studio Code")
                .icon(entry.icon)
                .action(RowAction::Spawn(vec!["code".into(), path])),
            )
        }
        _ => None,
    }
}

fn produced_port_bang(
    entry: &BangEntry,
    arg: &str,
    ctx: &SourceContext<'_>,
    trimmed: &str,
) -> Option<LauncherRow> {
    let Some(port) = parse_port(arg) else {
        return if trimmed.is_empty() {
            None
        } else {
            Some(value_refusal("Not a port number", "a port is 1-65535"))
        };
    };
    let names = services_for_port(ctx.services, port, 6);
    if names.is_empty() {
        return Some(value_refusal(
            &format!("Port {port}"),
            "no service in /etc/services declares this port",
        ));
    }
    Some(
        LauncherRow::new(
            format!("bang:port:{port}"),
            format!(
                "Port {port} — {}",
                names.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
            ),
            RowCategory::Bang,
        )
        .description(format!(
            "{} /etc/services entr{}",
            names.len(),
            if names.len() == 1 { "y" } else { "ies" }
        ))
        .icon(entry.icon)
        .action(RowAction::Copy(names.join(" "))),
    )
}

fn produced_encoder_bang(
    entry: &BangEntry,
    arg: &str,
    key: &str,
    trimmed: &str,
) -> Option<LauncherRow> {
    match key {
        "!b64" => {
            if trimmed.is_empty() {
                return None;
            }
            let encoded = base64_encode(arg);
            Some(
                LauncherRow::new("bang:b64", encoded.clone(), RowCategory::Bang)
                    .description("base64 — Enter copies it")
                    .icon(entry.icon)
                    .action(RowAction::Copy(encoded)),
            )
        }
        "!b64d" => {
            if trimmed.is_empty() {
                return None;
            }
            let Some(decoded) = base64_decode(arg) else {
                return Some(value_refusal(
                    "Not base64",
                    "expected standard or url-safe base64",
                ));
            };
            Some(
                LauncherRow::new("bang:b64d", value_title(&decoded), RowCategory::Bang)
                    .description("decoded — Enter copies it")
                    .icon(entry.icon)
                    .action(RowAction::Copy(decoded)),
            )
        }
        "!enc" => {
            if trimmed.is_empty() {
                return None;
            }
            let encoded = percent_encode(arg);
            Some(
                LauncherRow::new("bang:enc", encoded.clone(), RowCategory::Bang)
                    .description("percent-encoded — Enter copies it")
                    .icon(entry.icon)
                    .action(RowAction::Copy(encoded)),
            )
        }
        "!dec" => {
            if trimmed.is_empty() {
                return None;
            }
            let Some(decoded) = percent_decode(arg) else {
                return Some(value_refusal("Not percent-encoded", "a malformed % escape"));
            };
            Some(
                LauncherRow::new("bang:dec", value_title(&decoded), RowCategory::Bang)
                    .description("percent-decoded — Enter copies it")
                    .icon(entry.icon)
                    .action(RowAction::Copy(decoded)),
            )
        }
        "!wc" => {
            if trimmed.is_empty() {
                return None;
            }
            let n = arg
                .split_whitespace()
                .filter(|word| !word.is_empty())
                .count();
            let shown = truncate_chars(arg, MAX_TITLE);
            Some(
                LauncherRow::new(
                    "bang:wc",
                    format!("{n} word{}", if n == 1 { "" } else { "s" }),
                    RowCategory::Bang,
                )
                .description(format!("word count of \"{shown}\""))
                .icon(entry.icon)
                .action(RowAction::Copy(n.to_string())),
            )
        }
        "!cc" => {
            if trimmed.is_empty() {
                return None;
            }
            let n = arg.chars().count();
            let shown = truncate_chars(arg, MAX_TITLE);
            Some(
                LauncherRow::new(
                    "bang:cc",
                    format!("{n} char{}", if n == 1 { "" } else { "s" }),
                    RowCategory::Bang,
                )
                .description(format!("char count of \"{shown}\""))
                .icon(entry.icon)
                .action(RowAction::Copy(n.to_string())),
            )
        }
        _ => None,
    }
}

fn produced_hash_bang(
    entry: &BangEntry,
    arg: &str,
    key: &str,
    trimmed: &str,
) -> Option<LauncherRow> {
    match key {
        "!sha" => {
            if trimmed.is_empty() {
                return None;
            }
            let digest = sha256_hex(arg);
            Some(
                LauncherRow::new("bang:sha", digest.clone(), RowCategory::Bang)
                    .description("sha256 — Enter copies it")
                    .icon(entry.icon)
                    .action(RowAction::Copy(digest)),
            )
        }
        "!md5" => {
            if trimmed.is_empty() {
                return None;
            }
            let digest = md5_hex(arg.as_bytes());
            Some(
                LauncherRow::new("bang:md5", digest.clone(), RowCategory::Bang)
                    .description("md5 — Enter copies it")
                    .icon(entry.icon)
                    .action(RowAction::Copy(digest)),
            )
        }
        "!uuid" => {
            let uuid = random_uuid();
            Some(
                LauncherRow::new("bang:uuid", uuid.clone(), RowCategory::Bang)
                    .description("random v4 UUID — Enter copies it")
                    .icon(entry.icon)
                    .action(RowAction::Copy(uuid)),
            )
        }
        _ => None,
    }
}

fn produced_data_bang(
    entry: &BangEntry,
    arg: &str,
    key: &str,
    trimmed: &str,
) -> Option<LauncherRow> {
    match key {
        "!json" => {
            if trimmed.is_empty() {
                return None;
            }
            let Some(pretty) = pretty_json(arg) else {
                return Some(value_refusal("Not JSON", "the text does not parse as JSON"));
            };
            let value = parse_json(arg)?;
            let size = json_size(&value);
            let shape = if value.is_array() {
                format!("{size} {}", if size == 1 { "item" } else { "items" })
            } else if size > 0 {
                format!("{size} {}", if size == 1 { "key" } else { "keys" })
            } else {
                "a value".to_string()
            };
            let lines = pretty.lines().count();
            Some(
                LauncherRow::new(
                    "bang:json",
                    format!("Valid JSON — {shape}"),
                    RowCategory::Bang,
                )
                .description(format!("{lines} lines formatted — Enter copies them"))
                .icon(entry.icon)
                .action(RowAction::Copy(pretty)),
            )
        }
        "!rgb" => {
            if trimmed.is_empty() {
                return None;
            }
            let Some(colour) = parse_colour(arg) else {
                return Some(value_refusal(
                    "Not a colour code",
                    "expected #rrggbb, #rgb, #rrggbbaa or rgb(r, g, b)",
                ));
            };
            let copy = if colour.a < 1.0 {
                colour.hex_alpha.clone()
            } else {
                colour.hex.clone()
            };
            Some(
                LauncherRow::new(
                    "bang:rgb",
                    format!("{} — {}", colour.hex, colour.css),
                    RowCategory::Bang,
                )
                .description(format!(
                    "{} · luminance {:.3} · contrast {:.2}:1 on white, {:.2}:1 on black — Enter copies {}",
                    colour.hsl,
                    colour.luminance,
                    colour.contrast_on_white,
                    colour.contrast_on_black,
                    copy
                ))
                .icon(entry.icon)
                .action(RowAction::Copy(copy)),
            )
        }
        _ => None,
    }
}

fn produced_clock_bang(
    entry: &BangEntry,
    arg: &str,
    ctx: &SourceContext<'_>,
    key: &str,
    trimmed: &str,
) -> Option<LauncherRow> {
    match key {
        "!cron" => {
            if trimmed.is_empty() {
                return None;
            }
            let Some(description) = describe_cron(arg) else {
                return Some(value_refusal(
                    "Not a cron expression",
                    "expected five fields, or @daily / @hourly / @weekly…",
                ));
            };
            Some(
                LauncherRow::new("bang:cron", value_title(&description), RowCategory::Bang)
                    .description(format!("cron: {trimmed} — Enter copies it"))
                    .icon(entry.icon)
                    .action(RowAction::Copy(trimmed.to_string())),
            )
        }
        "!jwt" => {
            if trimmed.is_empty() {
                return None;
            }
            let Some(parts) = decode_jwt(arg) else {
                return Some(value_refusal(
                    "Not a JWT",
                    "expected header.payload.signature",
                ));
            };
            let alg = parts
                .header
                .get("alg")
                .map(|value| match value {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "none".to_string());
            let mut bits = vec![format!("alg {alg}")];
            if let Some(exp) = parts.payload.get("exp").and_then(serde_json::Value::as_i64) {
                let instant = format_instant(exp * 1000);
                bits.push(format!(
                    "expires {} ({})",
                    instant.utc,
                    format_relative(exp * 1000, ctx.now_ms as i64)
                ));
            } else {
                let claims: Vec<&String> = parts.payload.keys().take(6).collect();
                if !claims.is_empty() {
                    bits.push(format!(
                        "claims: {}",
                        claims
                            .iter()
                            .map(|claim| claim.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
            }
            let copy = serde_json::to_string_pretty(&serde_json::Value::Object(parts.payload))
                .unwrap_or_default();
            Some(
                LauncherRow::new("bang:jwt", "JWT", RowCategory::Bang)
                    .description(format!(
                        "{} — decode only, the signature is NOT verified",
                        bits.join(" · ")
                    ))
                    .icon(entry.icon)
                    .action(RowAction::Copy(copy)),
            )
        }
        "!epoch" => {
            let ms = if trimmed.is_empty() {
                ctx.now_ms as i64
            } else {
                match parse_epoch_input(trimmed) {
                    Some(value) => value,
                    None => {
                        return Some(value_refusal(
                            "Not an epoch",
                            "expected seconds, milliseconds or a date string",
                        ));
                    }
                }
            };
            let instant = format_instant(ms);
            Some(
                LauncherRow::new("bang:epoch", instant.utc.clone(), RowCategory::Bang)
                    .description(format!(
                        "{} local · {} · {} ms — Enter copies {}",
                        instant.local,
                        format_relative(ms, ctx.now_ms as i64),
                        instant.ms,
                        instant.iso
                    ))
                    .icon(entry.icon)
                    .action(RowAction::Copy(instant.iso)),
            )
        }
        _ => None,
    }
}

fn glob_rows(arg: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
    match path_targets(arg, true, ctx) {
        Err(error) => vec![refusal_row("play", arg, &error)],
        Ok(paths) => paths
            .into_iter()
            .map(|path| {
                LauncherRow::new(
                    format!("bang:p:{path}"),
                    format!("Play: {path}"),
                    RowCategory::Bang,
                )
                .description("open in the TINSHELL media app")
                .icon("video-x-generic")
                .action(RowAction::Spawn(vec![
                    tree_script(ctx, "scripts/ensure-media-open.sh"),
                    path,
                ]))
            })
            .collect(),
    }
}

fn annotate_rows(arg: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
    match path_targets(arg, false, ctx) {
        Err(error) => vec![refusal_row("annotate", arg, &error)],
        Ok(files) => {
            let images: Vec<String> = files
                .into_iter()
                .filter(|path| is_still_image(path))
                .collect();
            if images.is_empty() {
                return vec![refusal_row(
                    "annotate",
                    arg,
                    &format!("not a still image: {}", arg.trim()),
                )];
            }
            images
                .into_iter()
                .map(|path| {
                    LauncherRow::new(
                        format!("bang:a:{path}"),
                        format!("Annotate: {path}"),
                        RowCategory::Bang,
                    )
                    .description("open the image in the TINSHELL annotate app")
                    .icon("applications-graphics")
                    .action(RowAction::Spawn(vec![
                        tree_script(ctx, "scripts/ensure-annotate-open.sh"),
                        path,
                    ]))
                })
                .collect()
        }
    }
}

/// Synchronous rows for a bang query. Async `!py` and `!q` are scheduled by the
/// combiner and produce no sync row.
pub fn bang_rows(input: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
    let trimmed = input.trim_start();
    if !trimmed.starts_with('!') {
        return Vec::new();
    }
    let (bang, query) = split_bang(trimmed);
    if bang == "!" {
        return catalogue_rows(None);
    }
    let cmd = resolve_bang(bang).unwrap_or(bang);
    if cmd != bang && query.is_empty() {
        return catalogue_rows(Some(cmd));
    }
    match cmd {
        "!f" => {
            if query.is_empty() {
                return Vec::new();
            }
            return vec![browser_search_row(
                "bangs.browserFirefox",
                "firefox",
                "Search Firefox",
                query,
                ctx,
            )];
        }
        "!c" => {
            if query.is_empty() {
                return Vec::new();
            }
            return vec![browser_search_row(
                "bangs.browserChromium",
                "chromium",
                "Search Chromium",
                query,
                ctx,
            )];
        }
        "!py" | "!q" => {
            if query.is_empty() {
                return Vec::new();
            }
            return Vec::new();
        }
        "!p" => return glob_rows(query, ctx),
        "!a" => return annotate_rows(query, ctx),
        _ => {}
    }
    let Some(entry) = catalogue_entry(cmd) else {
        let lower = bang.to_lowercase();
        let filtered: Vec<LauncherRow> = BANG_CATALOGUE
            .iter()
            .filter(|entry| canonical(entry).to_lowercase().starts_with(&lower))
            .map(catalogue_row)
            .collect();
        return if filtered.is_empty() {
            catalogue_rows(None)
        } else {
            filtered
        };
    };
    if query.is_empty() && !matches!(canonical(entry), "!grab" | "!pick" | "!mixer" | "!uuid") {
        return Vec::new();
    }
    produced_bang(entry, query, ctx).into_iter().collect()
}

/// Build the python runner program used by `!py`.
pub fn python_program() -> &'static str {
    "import sys\n_q = sys.argv[1]\ntry:\n    print(eval(_q, {'__builtins__': __builtins__}, {}))\nexcept SyntaxError:\n    import io, contextlib\n    _b = io.StringIO()\n    with contextlib.redirect_stdout(_b):\n        exec(_q, {'__builtins__': __builtins__}, {})\n    sys.stdout.write(_b.getvalue())\n"
}

/// Turn python output into a copy row.
pub fn python_row(query: &str, stdout: &str) -> Option<LauncherRow> {
    let out = stdout.trim();
    if out.is_empty() {
        return None;
    }
    let single = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = truncate_chars(&single, MAX_TITLE);
    let mut copy_text = out.to_string();
    let mut description = format!("python: {query}");
    if out.len() > MAX_COPY {
        let path = std::env::temp_dir().join(format!(
            "tinshell-py-{}-{}.txt",
            time_util::now_ms(),
            std::process::id()
        ));
        if fs::write(&path, out).is_ok() {
            let path_text = path.to_string_lossy().into_owned();
            description.push_str(&format!(" · full output: {path_text}"));
            copy_text = path_text;
        }
    }
    Some(
        LauncherRow::new("bang:py", title, RowCategory::Bang)
            .description(description)
            .icon("utilities-terminal")
            .action(RowAction::Copy(copy_text)),
    )
}

/// Whether a query is the async python bang.
pub fn is_py_bang(input: &str) -> Option<String> {
    let trimmed = input.trim_start();
    if !trimmed.starts_with('!') {
        return None;
    }
    let (bang, query) = split_bang(trimmed);
    let cmd = resolve_bang(bang).unwrap_or(bang);
    (matches!(cmd, "!py") && !query.is_empty()).then(|| query.to_string())
}

/// Whether a query is the async forced calculator bang.
pub fn is_q_bang(input: &str) -> Option<String> {
    let trimmed = input.trim_start();
    if !trimmed.starts_with('!') {
        return None;
    }
    let (bang, query) = split_bang(trimmed);
    let cmd = resolve_bang(bang).unwrap_or(bang);
    (matches!(cmd, "!q") && !query.is_empty()).then(|| query.to_string())
}

/// Debug payload for `launcher debug preview`.
pub fn preview_debug() -> String {
    super::bang_preview::preview_debug()
}

/// Bangs source adapter.
pub struct BangsSource;

impl LauncherSource for BangsSource {
    fn name(&self) -> &'static str {
        "bangs"
    }

    fn query(&self, query: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
        if !config::bool_value(ctx.config, "sources.bangs", true) {
            return Vec::new();
        }
        bang_rows(query, ctx)
    }
}

// A cache for `/etc/services` is still useful for host callers that do not
// provide a table.
pub fn system_services() -> &'static crate::text_tools::ServiceTable {
    static TABLE: OnceLock<crate::text_tools::ServiceTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let text = fs::read_to_string("/etc/services").unwrap_or_default();
        crate::text_tools::parse_services(&text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combiner::test_support::Fixture;
    use std::os::unix::fs::PermissionsExt;

    fn spawn_argv(row: &LauncherRow) -> Vec<String> {
        match &row.action {
            RowAction::Spawn(argv) => argv.clone(),
            other => panic!("expected spawn action, got {other:?}"),
        }
    }

    #[test]
    fn bang_rows_spawn_the_v2_tree_scripts_with_router_arguments() {
        let fixture = Fixture::new("bang-scripts");
        std::fs::create_dir_all(fixture.dir.join("home")).unwrap();
        let media = fixture.dir.join("home/clip.mp4");
        std::fs::write(&media, b"x").unwrap();
        let image = fixture.dir.join("home/shot.png");
        std::fs::write(&image, b"x").unwrap();
        let mut ctx = fixture.context(&[]);
        ctx.tree_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let root = ctx.tree_root.clone();

        let grab = &bang_rows("!grab", &ctx)[0];
        let grab_argv = spawn_argv(grab);
        assert_eq!(
            grab_argv,
            vec![
                root.join("scripts/ensure-screengrab.sh")
                    .to_string_lossy()
                    .into_owned()
            ]
        );
        assert!(Path::new(&grab_argv[0]).is_file());

        let note = &bang_rows("!n ideas", &ctx)[0];
        let note_argv = spawn_argv(note);
        assert_eq!(
            note_argv,
            vec![
                root.join("scripts/ensure-notes-new.sh")
                    .to_string_lossy()
                    .into_owned(),
                "open".into(),
                "ideas".into(),
            ]
        );
        assert!(Path::new(&note_argv[0]).is_file());

        let play = &bang_rows(&format!("!p {}", media.display()), &ctx)[0];
        let play_argv = spawn_argv(play);
        assert_eq!(
            play_argv,
            vec![
                root.join("scripts/ensure-media-open.sh")
                    .to_string_lossy()
                    .into_owned(),
                media.to_string_lossy().into_owned(),
            ]
        );
        assert!(Path::new(&play_argv[0]).is_file());

        let annotate = &bang_rows(&format!("!a {}", image.display()), &ctx)[0];
        let annotate_argv = spawn_argv(annotate);
        assert_eq!(
            annotate_argv,
            vec![
                root.join("scripts/ensure-annotate-open.sh")
                    .to_string_lossy()
                    .into_owned(),
                image.to_string_lossy().into_owned(),
            ]
        );
        assert!(Path::new(&annotate_argv[0]).is_file());
    }

    #[test]
    fn bang_scripts_dispatch_through_the_router_script() {
        let fixture = Fixture::new("bang-router");
        let media = fixture.dir.join("home/clip.mp4");
        std::fs::write(&media, b"x").unwrap();
        let image = fixture.dir.join("home/shot.png");
        std::fs::write(&image, b"x").unwrap();
        let mut ctx = fixture.context(&[]);
        ctx.tree_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let bin_dir = fixture.dir.join("fake-bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let fake_route = bin_dir.join("tinshell-route");
        std::fs::write(
            &fake_route,
            "#!/usr/bin/env bash\nprintf 'route:%s\\n' \"$*\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&fake_route, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path_env = format!(
            "{}:{}",
            bin_dir.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let run = |query: &str| {
            let row = &bang_rows(query, &ctx)[0];
            let argv = spawn_argv(row);
            let output = std::process::Command::new(&argv[0])
                .args(&argv[1..])
                .env("HOME", fixture.dir.join("home"))
                .env("PATH", &path_env)
                .env("TINSHELL_BIN_DIR", &bin_dir)
                .env("TINSHELL_HOME", &ctx.tree_root)
                .env("XDG_CONFIG_HOME", fixture.dir.join("config"))
                .env("XDG_STATE_HOME", fixture.dir.join("state"))
                .env("XDG_DATA_HOME", fixture.dir.join("data"))
                .env("XDG_RUNTIME_DIR", fixture.dir.join("run"))
                .output()
                .unwrap();
            assert!(output.status.success(), "script failed: {output:?}");
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        assert_eq!(
            run("!grab"),
            "route:--no-start dock screengrab capture still select"
        );
        assert_eq!(run("!n ideas"), "route:notes open ideas");
        assert_eq!(
            run(&format!("!p {}", media.display())),
            format!("route:media open {}", media.display())
        );
        assert_eq!(
            run(&format!("!a {}", image.display())),
            format!("route:annotate open {}", image.display())
        );
    }

    #[test]
    fn md5_sha_and_uuid_have_expected_shapes() {
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let uuid = random_uuid();
        assert_eq!(uuid.len(), 36);
        assert_eq!(uuid.as_bytes()[14], b'4');
    }

    #[test]
    fn preview_args_split_dedupe_and_cap() {
        assert_eq!(
            preview_args("wiktionary", " archaic, obsolete; Archaic well-being "),
            vec!["archaic", "obsolete", "well-being"]
        );
        assert_eq!(
            preview_args("wiktionary", "a b c d e f"),
            vec!["a", "b", "c", "d", "e"]
        );
        assert_eq!(preview_args("wikipedia", " x "), vec!["x"]);
        assert!(preview_args("wikipedia", "  ").is_empty());
    }

    #[test]
    fn json_bangs_and_refusals() {
        let table = crate::text_tools::parse_services("ssh 22/tcp\nhttp 80/tcp\n");
        // Context construction is covered in combiner tests; pure helpers are
        // checked directly here.
        let value = parse_json("[1,2]").unwrap();
        assert_eq!(json_size(&value), 2);
        assert_eq!(value, serde_json::json!([1, 2]));
        assert_eq!(services_for_port(&table, 22, 6), vec!["ssh/tcp"]);
    }
}
