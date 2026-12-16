//! Launcher query sources. Each source lives in its own file.

pub mod applications;
pub mod bang_preview;
pub mod bangs;
pub mod calc;
pub mod emoji;
pub mod history;
pub mod path;
pub mod time;
pub mod units;
pub mod url;
pub mod xdg_row;

use crate::types::LauncherSource;

/// Every registered source in query precedence order.
pub fn all_sources() -> Vec<Box<dyn LauncherSource>> {
    vec![
        Box::new(applications::ApplicationsSource),
        Box::new(path::PathSource),
        Box::new(url::UrlSource),
        Box::new(bangs::BangsSource),
        Box::new(time::TimeSource),
        Box::new(units::UnitsSource),
        Box::new(calc::CalcSource),
        Box::new(emoji::EmojiSource),
        Box::new(history::HistorySource),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_sources_are_unique_and_named() {
        let sources = all_sources();
        let names: Vec<&str> = sources.iter().map(|source| source.name()).collect();
        assert_eq!(names.len(), 9);
        for name in [
            "applications",
            "path",
            "url",
            "bangs",
            "time",
            "units",
            "calc",
            "emoji",
            "history",
        ] {
            assert!(names.contains(&name), "missing source {name}");
        }
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len());
    }
}
