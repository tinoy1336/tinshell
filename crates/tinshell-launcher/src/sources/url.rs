//! URL source with explicit scheme detection and shortcut schemes.

use crate::combiner::SourceContext;
use crate::config;
use crate::text_tools::{
    site_arch_package, site_arch_wiki, site_aur, site_dictionary, site_github, site_search,
    site_wikipedia, site_youtube,
};
use crate::types::{LauncherRow, LauncherSource, RowCategory};

use super::applications::AppIndex;
use super::xdg_row::xdg_open_row;

const URI_SCHEMES: &[&str] = &[
    "http", "https", "ftp", "ftps", "file", "mailto", "magnet", "nfs", "sftp", "smb", "sms", "ssh",
    "tel", "webcal",
];

fn parse_url(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim();
    let (scheme, rest) = trimmed.split_once(':')?;
    if scheme.is_empty() || rest.is_empty() {
        return None;
    }
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '.' | '-')) {
        return None;
    }
    Some((scheme, rest))
}

fn shortcut_target(scheme: &str, rest: &str, search_base: &str) -> Option<String> {
    match scheme {
        "g" => site_search(search_base, rest),
        "gh" => site_github(rest),
        "wiki" => site_wikipedia(rest),
        "aw" => site_arch_wiki(rest),
        "yt" => site_youtube(rest),
        "pac" => site_arch_package(rest),
        "aur" => site_aur(rest),
        "def" => site_dictionary(rest),
        _ => None,
    }
}

/// URL-shaped query: a known URI scheme, a shortcut scheme, or a scheme the
/// desktop associates with a handler.
pub fn is_url_query(input: &str, index: &AppIndex) -> bool {
    let Some((scheme, _rest)) = parse_url(input) else {
        return false;
    };
    let scheme = scheme.to_lowercase();
    if shortcut_target(&scheme, "x", "https://www.google.com/search?q=").is_some() {
        return true;
    }
    if URI_SCHEMES.contains(&scheme.as_str()) {
        return true;
    }
    index.handler_for_scheme(&scheme).is_some()
}

pub fn scheme_handler_description(index: &AppIndex, scheme: &str) -> String {
    match index.handler_for_scheme(scheme) {
        Some(entry) if !entry.name.is_empty() => format!("open with {}", entry.name),
        Some(entry) => format!("open with {}", entry.display),
        None => format!("no application handles the {scheme} scheme"),
    }
}

/// Rows for a URL-shaped query.
pub fn url_rows(input: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
    let Some((scheme_raw, rest)) = parse_url(input) else {
        return Vec::new();
    };
    let scheme = scheme_raw.to_lowercase();
    let shortcut = shortcut_target(&scheme, rest, &config::search_url(ctx.config));
    let target = shortcut.clone().unwrap_or_else(|| input.trim().to_string());
    let handler_scheme = if shortcut.is_some() { "https" } else { &scheme };
    vec![xdg_open_row(
        &target,
        None,
        scheme_handler_description(ctx.apps, handler_scheme),
        "insert-link",
        RowCategory::Url,
        false,
    )]
}

/// URL source adapter.
pub struct UrlSource;

impl LauncherSource for UrlSource {
    fn name(&self) -> &'static str {
        "url"
    }

    fn query(&self, query: &str, ctx: &SourceContext<'_>) -> Vec<LauncherRow> {
        url_rows(query, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_detection_covers_uri_and_shortcut_schemes() {
        let index = AppIndex::default();
        assert!(is_url_query("https://example.com", &index));
        assert!(is_url_query("wiki:hyprland", &index));
        assert!(is_url_query("aur:hyprland", &index));
        assert!(!is_url_query("note: buy milk", &index));
        assert!(!is_url_query("example.com", &index));
        assert!(!is_url_query("https:", &index));
    }

    #[test]
    fn shortcut_rewrites_to_site_url() {
        assert_eq!(
            shortcut_target("wiki", "hyprland", "https://google.test/q=").as_deref(),
            Some("https://en.wikipedia.org/w/index.php?search=hyprland")
        );
        assert_eq!(
            shortcut_target("gh", "owner/repo", "").as_deref(),
            Some("https://github.com/owner/repo")
        );
        assert_eq!(shortcut_target("g", "", "base"), None);
        assert!(shortcut_target("https", "x", "").is_none());
    }
}
