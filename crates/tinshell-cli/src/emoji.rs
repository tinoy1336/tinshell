//! Emoji table generator and drift check over Unicode emoji-test data and CLDR
//! annotations.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FILLERS: &[&str] = &[
    "a", "an", "and", "of", "the", "with", "in", "on", "plus", "for",
];

/// One emoji table entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiEntry {
    pub glyph: String,
    pub name: String,
    pub keywords: Vec<String>,
}

/// Parsed table with source metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generated {
    pub version: String,
    pub digest: String,
    pub entries: Vec<EmojiEntry>,
}

fn usage() -> &'static str {
    "usage: tinshell-emoji --source <path|url> [--annotations <path|url>] [--check]"
}

fn tokens(text: &str) -> Vec<String> {
    let lowered = text.to_lowercase();
    lowered
        .split(|ch: char| !(ch.is_ascii_lowercase() || ch.is_ascii_digit()))
        .filter(|token| !token.is_empty() && !FILLERS.contains(token))
        .map(str::to_string)
        .collect()
}

fn keepable(codepoints: &str) -> bool {
    let parts: Vec<&str> = codepoints.split_whitespace().collect();
    if parts.len() > 2 || parts.contains(&"200D") {
        return false;
    }
    for part in parts {
        let Ok(value) = u32::from_str_radix(part, 16) else {
            return false;
        };
        if (0x1f3fb..=0x1f3ff).contains(&value) || (0x1f9b0..=0x1f9b3).contains(&value) {
            return false;
        }
    }
    true
}

fn parse_annotation_entry(candidate: &str) -> Option<(&str, &str)> {
    let rest = candidate.strip_prefix("<annotation cp=\"")?;
    let quote = rest.find('"')?;
    let glyph = &rest[..quote];
    let after = &rest[quote + 1..];
    if after.starts_with(" type=\"tts\"") {
        return None;
    }
    let body = after.strip_prefix('>')?.strip_suffix("</annotation>")?;
    Some((glyph, body))
}

fn annotations(source: &str) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    let mut rest = source;
    while let Some(start) = rest.find("<annotation ") {
        let Some(end_offset) = rest[start..].find("</annotation>") else {
            break;
        };
        let candidate = &rest[start..start + end_offset + "</annotation>".len()];
        if let Some((glyph, body)) = parse_annotation_entry(candidate)
            && !body.is_empty()
        {
            let words = tokens(body);
            if !words.is_empty() {
                out.insert(glyph.to_string(), words);
            }
        }
        rest = &rest[start + end_offset + "</annotation>".len()..];
    }
    out
}

struct DataLine<'a> {
    codepoints: &'a str,
    status: &'a str,
    glyph: &'a str,
    name: &'a str,
}

fn parse_data_line(line: &str) -> Result<Option<DataLine<'_>>, String> {
    let Some(semi) = line.find(';') else {
        return Err(unparsable(line));
    };
    let codepoints = &line[..semi];
    if codepoints.is_empty()
        || !codepoints
            .chars()
            .all(|ch| ch.is_ascii_hexdigit() || ch == ' ')
    {
        return Err(unparsable(line));
    }
    let rest = line[semi + 1..].trim_start();
    let status_end = rest
        .find(char::is_whitespace)
        .ok_or_else(|| unparsable(line))?;
    let status = &rest[..status_end];
    if status.is_empty() {
        return Err(unparsable(line));
    }
    let rest = rest[status_end..].trim_start();
    let rest = rest.strip_prefix('#').ok_or_else(|| unparsable(line))?;
    let rest = rest.trim_start();
    let glyph_end = rest
        .find(char::is_whitespace)
        .ok_or_else(|| unparsable(line))?;
    let glyph = &rest[..glyph_end];
    if glyph.is_empty() {
        return Err(unparsable(line));
    }
    let rest = rest[glyph_end..].trim_start();
    let version_end = rest
        .find(char::is_whitespace)
        .ok_or_else(|| unparsable(line))?;
    let version = &rest[..version_end];
    if !version.starts_with('E') || version.len() < 2 {
        return Err(unparsable(line));
    }
    let name = rest[version_end..].trim_start();
    if name.is_empty() {
        return Err(unparsable(line));
    }
    Ok(Some(DataLine {
        codepoints,
        status,
        glyph,
        name,
    }))
}

fn unparsable(line: &str) -> String {
    let preview: String = line.chars().take(80).collect();
    format!("unparsable data line: {preview}")
}

/// Parse an emoji-test document and optional annotation text.
pub fn parse(source: &str, annotated: &BTreeMap<String, Vec<String>>) -> Result<Generated, String> {
    let lines: Vec<&str> = source.split('\n').collect();
    let version_line = lines
        .iter()
        .find(|line| line.starts_with("# Version:"))
        .ok_or_else(|| "no '# Version:' line - is this emoji-test.txt?".to_string())?;
    let version = version_line["# Version:".len()..].trim().to_string();
    let mut entries = Vec::new();
    let mut group = String::new();
    let mut subgroup = String::new();
    let mut found_group = false;
    for line in &lines {
        if let Some(rest) = line.strip_prefix("# group:") {
            group = rest.trim().to_string();
            found_group = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("# subgroup:") {
            subgroup = rest.trim().to_string();
            continue;
        }
        if !found_group || line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let parsed = parse_data_line(line)?.ok_or_else(|| unparsable(line))?;
        if parsed.status != "fully-qualified" {
            continue;
        }
        if group == "Component" {
            continue;
        }
        if !keepable(parsed.codepoints) {
            continue;
        }
        let mut keywords: Vec<String> = Vec::new();
        let mut names = tokens(parsed.name);
        names.extend(tokens(&subgroup));
        if let Some(words) = annotated.get(parsed.glyph) {
            names.extend(words.iter().cloned());
        }
        for token in names {
            if !keywords.contains(&token) {
                keywords.push(token);
            }
        }
        entries.push(EmojiEntry {
            glyph: parsed.glyph.to_string(),
            name: parsed.name.to_string(),
            keywords,
        });
    }
    if entries.is_empty() {
        return Err("parsed no emoji from the source file".to_string());
    }
    let mut hasher = Sha256::new();
    hasher.update(source.as_bytes());
    let digest = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(Generated {
        version,
        digest,
        entries,
    })
}

fn read_input(arg: &str) -> Result<String, String> {
    if let Some(rest) = arg.strip_prefix("file://") {
        return fs::read_to_string(rest).map_err(|error| format!("{rest}: {error}"));
    }
    if arg.starts_with("http://") || arg.starts_with("https://") {
        let output = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--max-time",
                "60",
                arg,
            ])
            .output()
            .map_err(|error| format!("{arg}: {error}"))?;
        if !output.status.success() {
            return Err(format!("{arg}: download failed"));
        }
        return String::from_utf8(output.stdout).map_err(|error| format!("{arg}: {error}"));
    }
    fs::read_to_string(arg).map_err(|error| format!("{arg}: {error}"))
}

fn asset_path() -> PathBuf {
    crate::common::tree_root().join("crates/tinshell-launcher/assets/emoji.json")
}

#[derive(Debug)]
struct EmojiArgs {
    source: String,
    annotations: Option<String>,
    check: bool,
}

fn parse_args(args: &[String]) -> Result<EmojiArgs, String> {
    let mut source = None;
    let mut annotations = None;
    let mut check = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--source" => {
                let Some(value) = args.get(index + 1) else {
                    return Err("--source needs a value".to_string());
                };
                source = Some(value.clone());
                index += 2;
            }
            other if other.starts_with("--source=") => {
                source = Some(other["--source=".len()..].to_string());
                index += 1;
            }
            "--annotations" => {
                let Some(value) = args.get(index + 1) else {
                    return Err("--annotations needs a value".to_string());
                };
                annotations = Some(value.clone());
                index += 2;
            }
            other if other.starts_with("--annotations=") => {
                annotations = Some(other["--annotations=".len()..].to_string());
                index += 1;
            }
            "--check" => {
                check = true;
                index += 1;
            }
            "-h" | "--help" => return Err("help".to_string()),
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    let source = source.ok_or_else(|| "--source is required".to_string())?;
    Ok(EmojiArgs {
        source,
        annotations,
        check,
    })
}

/// Run the emoji CLI.
pub fn run(args: &[String]) -> i32 {
    let parsed = match parse_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            if error == "help" {
                println!("{}", usage());
                return 0;
            }
            eprintln!("tinshell-emoji: {error}");
            eprintln!("{}", usage());
            return 2;
        }
    };
    let source = match read_input(&parsed.source) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("tinshell-emoji: {error}");
            return 2;
        }
    };
    let annotated = match parsed.annotations {
        Some(path) => match read_input(&path) {
            Ok(text) => annotations(&text),
            Err(error) => {
                eprintln!("tinshell-emoji: {error}");
                return 2;
            }
        },
        None => BTreeMap::new(),
    };
    let generated = match parse(&source, &annotated) {
        Ok(generated) => generated,
        Err(error) => {
            eprintln!("tinshell-emoji: {error}");
            return 2;
        }
    };
    let asset = asset_path();
    if parsed.check {
        let text = match fs::read_to_string(&asset) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("tinshell-emoji: {}: {error}", asset.display());
                return 2;
            }
        };
        let current: Vec<EmojiEntry> = match serde_json::from_str(&text) {
            Ok(entries) => entries,
            Err(error) => {
                eprintln!("tinshell-emoji: {}: {error}", asset.display());
                return 2;
            }
        };
        if current == generated.entries {
            println!(
                "emoji.json: current - emoji {}, {} entries",
                generated.version,
                current.len()
            );
            return 0;
        }
        let known: std::collections::BTreeSet<&str> =
            current.iter().map(|entry| entry.glyph.as_str()).collect();
        let generated_set: std::collections::BTreeSet<&str> = generated
            .entries
            .iter()
            .map(|entry| entry.glyph.as_str())
            .collect();
        let missing = generated
            .entries
            .iter()
            .filter(|entry| !known.contains(entry.glyph.as_str()))
            .count();
        let extra = current
            .iter()
            .filter(|entry| !generated_set.contains(entry.glyph.as_str()))
            .count();
        eprintln!(
            "emoji.json is stale: {} committed vs {} from emoji {} ({missing} missing, {extra} no longer in the source). Run tinshell-emoji --source <path>.",
            current.len(),
            generated.entries.len(),
            generated.version
        );
        return 1;
    }
    if let Some(parent) = asset.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let bytes = match serde_json::to_vec(&generated.entries) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("tinshell-emoji: {error}");
            return 2;
        }
    };
    if let Err(error) = tinshell_fs::write_atomic(&asset, &bytes) {
        eprintln!("tinshell-emoji: {}: {error}", asset.display());
        return 2;
    }
    println!(
        "emoji.json: emoji {}, {} entries (sha256 {}...)",
        generated.version,
        generated.entries.len(),
        &generated.digest[..16.min(generated.digest.len())]
    );
    0
}

/// Read the generated table asset path for tests.
pub fn asset_path_for_test() -> PathBuf {
    asset_path()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        [
            "# Emoji test fixture",
            "# Version: 15.1",
            "",
            "# group: Smileys & Emotion",
            "# subgroup: face-smiling",
            "1F600 ; fully-qualified # 😀 E1.0 grinning face",
            "1F601 ; minimally-qualified # 😁 E1.0 beaming face",
            "# group: Flags",
            "# subgroup: flag",
            "1F1E6 1F1E8 ; fully-qualified # 🇦🇨 E2.0 flag: Ascension Island",
            "# group: Component",
            "# subgroup: skin-tone",
            "1F3FB ; fully-qualified # 🏻 E1.0 light skin tone",
            "# group: People & Body",
            "# subgroup: person",
            "1F44B 1F3FB ; fully-qualified # 👋🏻 E1.0 waving hand: light skin tone",
            "1F469 200D 1F4BB ; fully-qualified # 👩‍💻 E4.0 woman technologist",
            "270B 1F3FB ; component # ✋🏻 E1.0 raised hand",
            "",
        ]
        .join("\n")
    }

    #[test]
    fn parses_fully_qualified_single_glyphs_and_skips_variants() {
        let generated = parse(&fixture(), &BTreeMap::new()).unwrap();
        assert_eq!(generated.version, "15.1");
        assert_eq!(generated.entries.len(), 2);
        assert_eq!(generated.entries[0].glyph, "😀");
        assert_eq!(generated.entries[0].name, "grinning face");
        assert!(
            generated.entries[0]
                .keywords
                .contains(&"smiling".to_string())
        );
        assert_eq!(generated.entries[1].glyph, "🇦🇨");
        assert!(generated.entries[1].keywords.contains(&"flag".to_string()));
        assert!(
            generated.entries[1]
                .keywords
                .contains(&"ascension".to_string())
        );
    }

    #[test]
    fn annotations_merge_keywords_and_skip_tts_lines() {
        let source = "<annotation cp=\"😀\" type=\"tts\">grinning face</annotation>\n<annotation cp=\"😀\">cheer | happy</annotation>\n";
        let annotated = annotations(source);
        let generated = parse(&fixture(), &annotated).unwrap();
        assert!(generated.entries[0].keywords.contains(&"cheer".to_string()));
        assert!(generated.entries[0].keywords.contains(&"happy".to_string()));
        assert_eq!(
            generated.entries[0]
                .keywords
                .iter()
                .filter(|word| *word == "grinning")
                .count(),
            1
        );
    }

    #[test]
    fn missing_version_and_bad_lines_are_errors() {
        assert!(parse("not emoji data\n", &BTreeMap::new()).is_err());
        let bad = "# Version: 1\n# group: G\n# subgroup: s\nnot a data line\n";
        assert!(parse(bad, &BTreeMap::new()).is_err());
    }

    #[test]
    fn arguments_require_source_and_reject_unknown_flags() {
        assert!(parse_args(&[]).unwrap_err().contains("--source"));
        let args = vec![
            "--source".to_string(),
            "fixture.txt".to_string(),
            "--check".to_string(),
        ];
        let parsed = parse_args(&args).unwrap();
        assert!(parsed.check);
        assert_eq!(parsed.source, "fixture.txt");
        assert!(parse_args(&["--bogus".to_string()]).is_err());
    }
}
