//! Captured launcher fixture scenarios rendered through the production window.

use tinshell_config::ConfigStore;
use tinshell_ui::RenderTarget;

use crate::sources::emoji::search_entries;
use crate::types::{EmojiEntry, LauncherRow, RowAction, RowCategory};
use crate::window::LauncherWindow;

pub fn store() -> ConfigStore {
    ConfigStore::new(
        "/tmp/tinshell-launcher-v1-render-test.json",
        crate::schema(),
        crate::defaults(),
    )
}

fn row(title: &str, description: &str, icon: &str) -> LauncherRow {
    LauncherRow::new(title, title, RowCategory::App)
        .description(description)
        .icon(icon)
        .action(RowAction::Refuse)
}

fn app_row(title: &str, description: &str) -> LauncherRow {
    let mut row = row(title, description, "utilities-terminal");
    row.run_prime = Some(Box::new(RowAction::Refuse));
    row
}

fn emoji_row(title: &str, query: &str) -> LauncherRow {
    let entries = search_entries(query, usize::MAX);
    let mut row = LauncherRow::new(title, title, RowCategory::Emoji);
    row.emoji_entries = entries;
    row
}

pub struct Scenario {
    pub name: &'static str,
    pub width: f64,
    pub height: f64,
    pub window: LauncherWindow,
}

impl Scenario {
    pub fn render_png(&self, store: &ConfigStore) -> Result<Vec<u8>, tinshell_ui::UiError> {
        self.window
            .render_png(RenderTarget::new(self.width, self.height, 2.0), store)
    }
}

fn window(input: &str) -> LauncherWindow {
    let mut window = LauncherWindow::new();
    window.visible = true;
    window.focused = false;
    window.show_cursor = false;
    window.v1_reference_glyphs = true;
    window.input.set_text(input);
    window
}

pub fn scenarios() -> Vec<Scenario> {
    let mut out = Vec::new();
    let mut add = |name: &'static str, width: f64, height: f64, window: LauncherWindow| {
        out.push(Scenario {
            name,
            width,
            height,
            window,
        });
    };
    add("launcher-empty", 307.0, 48.0, window(""));
    add("launcher-results-empty", 307.0, 48.0, window("zzzzzz"));
    {
        let mut w = window("10 km in mi");
        w.results = vec![row(
            "10 km = 6.21371 mi",
            "1 km = 0.621371 mi",
            "accessories-calculator",
        )];
        w.selected = 0;
        add("launcher-units", 307.0, 96.0, w);
    }
    {
        let mut w = window("https://example.invalid/");
        w.results = vec![row(
            "Open — https://example.invalid/",
            "no application handles the https scheme",
            "insert-link",
        )];
        w.selected = 0;
        add("launcher-url", 307.0, 96.0, w);
    }
    {
        let mut w = window("12*(3+4)");
        w.results = vec![row("84", "12*(3+4)", "accessories-calculator")];
        w.selected = 0;
        add("launcher-calculator", 307.0, 96.0, w);
    }
    {
        let mut w = window("!w tinshell");
        w.busy = true;
        w.results = vec![row(
            "Wikipedia: tinshell",
            "no application handles the https scheme",
            "help-browser",
        )];
        w.selected = 0;
        add("launcher-bang-search", 307.0, 96.0, w);
    }
    {
        let mut w = window("!w tinshell");
        w.results = vec![
            row(
                "Wikipedia: tinshell",
                "Tinshell is a fixture desktop shell used for deterministic harness captures.",
                "help-browser",
            )
            .preview(),
        ];
        w.selected = 0;
        add("launcher-bang-preview", 307.0, 109.0, w);
    }
    {
        let mut w = window("term");
        let title = format!(
            "Emoji: term - {} matches",
            search_entries("term", usize::MAX).len()
        );
        w.results = vec![
            app_row("Harness Terminal", "Fixture terminal application"),
            emoji_row(&title, "term"),
        ];
        w.selected = 0;
        add("launcher-results-apps", 468.0, 274.0, w);
    }
    {
        let mut w = window(":face");
        let title = format!(
            "Emoji: face - {} matches",
            search_entries(":face", usize::MAX).len()
        );
        w.results = vec![emoji_row(&title, ":face")];
        w.selected = 0;
        add("launcher-emoji-grid", 1208.0, 274.0, w);
    }
    {
        let mut w = window("");
        let mut recent =
            LauncherRow::new("Emoji - 2 recents", "Emoji - 2 recents", RowCategory::Emoji);
        recent.emoji_entries = vec![
            EmojiEntry {
                glyph: "🐱".into(),
                name: "cat".into(),
                keywords: Vec::new(),
            },
            EmojiEntry {
                glyph: "🚀".into(),
                name: "rocket".into(),
                keywords: Vec::new(),
            },
        ];
        w.results = vec![recent];
        w.selected = 0;
        add("launcher-emoji-recents", 320.0, 226.0, w);
    }
    let nav_rows = |selected: usize| {
        let mut w = window("term");
        let title = format!(
            "Emoji: term - {} matches",
            search_entries("term", usize::MAX).len()
        );
        w.results = vec![
            app_row("Harness Term 01", "Fixture term application 01"),
            app_row("Harness Term 02", "Fixture term application 02"),
            app_row("Harness Terminal", "Fixture terminal application"),
            emoji_row(&title, "term"),
        ];
        w.selected = selected;
        w
    };
    add("launcher-keyboard-navigation", 468.0, 288.0, nav_rows(2));
    add("launcher-row-hover", 468.0, 288.0, nav_rows(0));
    {
        let mut w = window("term");
        w.results = vec![
            app_row("Harness Term 06", "Fixture term application 06"),
            app_row("Harness Term 07", "Fixture term application 07"),
            app_row("Harness Term 10", "Fixture term application 10"),
            app_row("Harness Term 11", "Fixture term application 11"),
            app_row("Harness Term 08", "Fixture term application 08"),
        ];
        w.selected = 0;
        w.scroll_offset = 1.0;
        add("launcher-scroll-results", 468.0, 288.0, w);
    }
    out
}
