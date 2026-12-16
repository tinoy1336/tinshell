//! Bang catalogue and token grammar.

/// One catalogue entry.
#[derive(Debug, Clone, Copy)]
pub struct BangEntry {
    pub prefix: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    pub label: Option<&'static str>,
    pub aliases: &'static [&'static str],
    pub path_arg: bool,
    pub enrich: Option<&'static str>,
}

/// The bang catalogue in order.
pub static BANG_CATALOGUE: &[BangEntry] = &[
    BangEntry {
        prefix: "!py ",
        title: "!py <expr>",
        description: "evaluate python (expressions + statements)",
        icon: "utilities-terminal",
        label: None,
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!q ",
        title: "!q <expr>",
        description: "force calculator (units / constants / currency)",
        icon: "accessories-calculator",
        label: None,
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!f ",
        title: "!f <query>",
        description: "search the web in firefox",
        icon: "firefox",
        label: None,
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!c ",
        title: "!c <query>",
        description: "search the web in chromium",
        icon: "chromium",
        label: None,
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!g ",
        title: "!g <query>",
        description: "search the web in the default browser",
        icon: "system-search",
        label: Some("Search"),
        aliases: &[],
        path_arg: false,
        enrich: Some("ddg"),
    },
    BangEntry {
        prefix: "!fp ",
        title: "!fp <query>",
        description: "search in a firefox private window",
        icon: "firefox",
        label: Some("Private search"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!ci ",
        title: "!ci <query>",
        description: "search in a chromium incognito window",
        icon: "chromium",
        label: Some("Incognito search"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!wiki ",
        title: "!wiki <query>",
        description: "search Wikipedia",
        icon: "help-browser",
        label: Some("Wikipedia"),
        aliases: &["!w"],
        path_arg: false,
        enrich: Some("wikipedia"),
    },
    BangEntry {
        prefix: "!aw ",
        title: "!aw <query>",
        description: "search the Arch Wiki",
        icon: "help-browser",
        label: Some("ArchWiki"),
        aliases: &[],
        path_arg: false,
        enrich: Some("archwiki"),
    },
    BangEntry {
        prefix: "!gh ",
        title: "!gh <query|owner/repo>",
        description: "search GitHub, or open an owner/repo directly",
        icon: "applications-development",
        label: Some("GitHub"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!yt ",
        title: "!yt <query>",
        description: "search YouTube",
        icon: "applications-multimedia",
        label: Some("YouTube"),
        aliases: &[],
        path_arg: false,
        enrich: Some("youtube"),
    },
    BangEntry {
        prefix: "!def ",
        title: "!def <word…>",
        description: "look one or more words up in Wiktionary",
        icon: "accessories-dictionary",
        label: Some("Define"),
        aliases: &["!d", "!df"],
        path_arg: false,
        enrich: Some("wiktionary"),
    },
    BangEntry {
        prefix: "!tr ",
        title: "!tr <text> [to <lang>]",
        description: "translate text (English unless a `to <lang>` tail says otherwise)",
        icon: "accessories-dictionary",
        label: None,
        aliases: &[],
        path_arg: false,
        enrich: Some("translate"),
    },
    BangEntry {
        prefix: "!pac ",
        title: "!pac <package>",
        description: "search the Arch package database",
        icon: "package-x-generic",
        label: Some("Arch package"),
        aliases: &[],
        path_arg: false,
        enrich: Some("archpackage"),
    },
    BangEntry {
        prefix: "!aur ",
        title: "!aur <package>",
        description: "search the Arch User Repository",
        icon: "package-x-generic",
        label: Some("AUR"),
        aliases: &[],
        path_arg: false,
        enrich: Some("aur"),
    },
    BangEntry {
        prefix: "!man ",
        title: "!man <page>",
        description: "read a manual page in a terminal",
        icon: "utilities-terminal",
        label: Some("Man page"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!port ",
        title: "!port <number>",
        description: "name the service a port belongs to",
        icon: "network-server",
        label: Some("Port"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!grab ",
        title: "!grab",
        description: "capture a screen region (the Print-key pipeline)",
        icon: "camera-photo",
        label: Some("Capture region"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!pick ",
        title: "!pick",
        description: "pick a screen colour onto the clipboard",
        icon: "applications-graphics",
        label: Some("Pick a colour"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!kill ",
        title: "!kill <name>",
        description: "SIGTERM every process with this exact name",
        icon: "window-close",
        label: Some("Kill"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!mixer ",
        title: "!mixer",
        description: "open the PipeWire mixer (pavucontrol)",
        icon: "audio-volume-high",
        label: Some("Audio mixer"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!b64 ",
        title: "!b64 <text>",
        description: "base64-encode text",
        icon: "text-x-generic",
        label: Some("Base64"),
        aliases: &["!be"],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!b64d ",
        title: "!b64d <text>",
        description: "base64-decode text",
        icon: "text-x-generic",
        label: Some("Base64 decode"),
        aliases: &["!bd"],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!enc ",
        title: "!enc <text>",
        description: "percent-encode text for a URL",
        icon: "text-x-generic",
        label: Some("Encoded"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!dec ",
        title: "!dec <text>",
        description: "percent-decode URL text",
        icon: "text-x-generic",
        label: Some("Decoded"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!json ",
        title: "!json <text>",
        description: "validate and format JSON",
        icon: "text-x-generic",
        label: Some("JSON"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!rgb ",
        title: "!rgb <colour>",
        description: "read a colour code as rgb / hsl / contrast",
        icon: "applications-graphics",
        label: Some("Colour"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!cron ",
        title: "!cron <expr>",
        description: "read a cron expression out loud",
        icon: "appointment-soon",
        label: Some("Cron"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!jwt ",
        title: "!jwt <token>",
        description: "decode a JWT (claims, not verified)",
        icon: "dialog-password",
        label: Some("JWT"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!epoch ",
        title: "!epoch [number]",
        description: "read an epoch (or the current time) as a date",
        icon: "clock",
        label: Some("Epoch"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!sha ",
        title: "!sha <text>",
        description: "SHA-256 of the text",
        icon: "security-high",
        label: Some("SHA-256"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!md5 ",
        title: "!md5 <text>",
        description: "MD5 of the text",
        icon: "security-high",
        label: Some("MD5"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!uuid ",
        title: "!uuid",
        description: "generate a random v4 UUID",
        icon: "dialog-password",
        label: Some("UUID"),
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!wc ",
        title: "!wc <text>",
        description: "count words in text",
        icon: "text-x-generic",
        label: None,
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!cc ",
        title: "!cc <text>",
        description: "count characters in text",
        icon: "text-x-generic",
        label: None,
        aliases: &[],
        path_arg: false,
        enrich: None,
    },
    BangEntry {
        prefix: "!n ",
        title: "!n <name>",
        description: "open or create a note (TINSHELL notes app)",
        icon: "text-x-generic",
        label: None,
        aliases: &[],
        path_arg: true,
        enrich: None,
    },
    BangEntry {
        prefix: "!p ",
        title: "!p <path-or-url>",
        description: "open media in the TINSHELL media app",
        icon: "video-x-generic",
        label: None,
        aliases: &[],
        path_arg: true,
        enrich: None,
    },
    BangEntry {
        prefix: "!code ",
        title: "!code <path>",
        description: "open a file or directory in VS Code",
        icon: "vscode",
        label: None,
        aliases: &[],
        path_arg: true,
        enrich: None,
    },
    BangEntry {
        prefix: "!a ",
        title: "!a <path>",
        description: "annotate an image (TINSHELL annotate app)",
        icon: "applications-graphics",
        label: None,
        aliases: &[],
        path_arg: true,
        enrich: None,
    },
];

pub fn canonical(entry: &BangEntry) -> &'static str {
    entry.prefix.trim()
}

/// The catalogue entry for a canonical spelling.
pub fn catalogue_entry(spelling: &str) -> Option<&'static BangEntry> {
    BANG_CATALOGUE
        .iter()
        .find(|entry| canonical(entry) == spelling)
}

fn aliases() -> Vec<(&'static str, &'static str)> {
    BANG_CATALOGUE
        .iter()
        .flat_map(|entry| {
            entry
                .aliases
                .iter()
                .map(move |alias| (*alias, canonical(entry)))
        })
        .collect()
}

/// Resolve a typed bang token: exact, alias, then unique prefix.
pub fn resolve_bang(token: &str) -> Option<&'static str> {
    let lower = token.to_lowercase();
    if let Some(entry) = BANG_CATALOGUE
        .iter()
        .find(|entry| canonical(entry) == lower)
    {
        return Some(canonical(entry));
    }
    if let Some((_, target)) = aliases().into_iter().find(|(alias, _)| *alias == lower) {
        return Some(target);
    }
    let matches: Vec<&'static str> = BANG_CATALOGUE
        .iter()
        .map(canonical)
        .filter(|canonical| canonical.starts_with(&lower))
        .collect();
    (matches.len() == 1).then(|| matches[0])
}

/// Split `!bang arg…` into token and trimmed argument.
pub fn split_bang(input: &str) -> (&str, &str) {
    match input.find(' ') {
        None => (input, ""),
        Some(index) => (&input[..index], input[index + 1..].trim()),
    }
}

/// The path argument of a path-taking bang, or null when it is not one.
pub fn path_bang_argument(text: &str) -> Option<String> {
    let trimmed = text.trim_start();
    if !trimmed.starts_with('!') {
        return None;
    }
    let (bang, query) = split_bang(trimmed);
    let resolved = resolve_bang(bang)?;
    let entry = catalogue_entry(resolved)?;
    if !entry.path_arg {
        return None;
    }
    if trimmed.len() == bang.len() {
        return None;
    }
    Some(query.to_string())
}

/// Replace the leading bang token, preserving the typed argument.
pub fn splice_bang_token(text: &str, prefix: &str) -> String {
    let token_end = text.find([' ', '\t']).unwrap_or(text.len());
    format!("{prefix}{}", text[token_end..].trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_has_39_unique_entries_and_aliases() {
        assert_eq!(BANG_CATALOGUE.len(), 39);
        let mut names: Vec<&str> = BANG_CATALOGUE.iter().map(canonical).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 39);
        for (alias, target) in aliases() {
            assert!(!names.contains(&alias), "alias collides: {alias}");
            assert!(names.contains(&target), "alias target missing: {target}");
        }
    }

    #[test]
    fn resolve_precedence_exact_alias_prefix() {
        assert_eq!(resolve_bang("!c"), Some("!c"));
        assert_eq!(resolve_bang("!code"), Some("!code"));
        assert_eq!(resolve_bang("!co"), Some("!code"));
        assert_eq!(resolve_bang("!w"), Some("!wiki"));
        assert_eq!(resolve_bang("!wc"), Some("!wc"));
        assert_eq!(resolve_bang("!d"), Some("!def"));
        assert_eq!(resolve_bang("!df"), Some("!def"));
        assert_eq!(resolve_bang("!"), None);
        assert_eq!(resolve_bang("!zz"), None);
    }

    #[test]
    fn split_and_path_argument_preserve_typed_text() {
        assert_eq!(split_bang("!p ~/x"), ("!p", "~/x"));
        assert_eq!(split_bang("!grab"), ("!grab", ""));
        assert_eq!(path_bang_argument("!p ~/x").as_deref(), Some("~/x"));
        assert_eq!(path_bang_argument("!co ~/x").as_deref(), Some("~/x"));
        assert_eq!(path_bang_argument("!p").as_deref(), None);
        assert_eq!(path_bang_argument("!p ").as_deref(), Some(""));
        assert_eq!(path_bang_argument("!g query").as_deref(), None);
        assert_eq!(splice_bang_token("!co ~/x", "!code "), "!code ~/x");
    }

    #[test]
    fn path_bangs_are_the_four_documented_tokens() {
        let path: Vec<&str> = BANG_CATALOGUE
            .iter()
            .filter(|entry| entry.path_arg)
            .map(canonical)
            .collect();
        assert_eq!(path, vec!["!n", "!p", "!code", "!a"]);
    }
}
