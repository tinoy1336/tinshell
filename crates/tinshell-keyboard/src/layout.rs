//! Keyboard layout data and row selection.

use std::sync::OnceLock;

use serde::Deserialize;

/// Action performed by a key without a keysym.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyAction {
    Space,
    Backspace,
    Enter,
    Tab,
    Caps,
    Shift,
    Symbols,
    Layout,
    Hide,
    Gap,
    Emoji,
    Letters,
}

impl KeyAction {
    /// Keysym sent for a repeatable action key.
    pub fn keysym(self) -> Option<&'static str> {
        match self {
            KeyAction::Space => Some("space"),
            KeyAction::Backspace => Some("BackSpace"),
            KeyAction::Enter => Some("Return"),
            KeyAction::Tab => Some("Tab"),
            _ => None,
        }
    }
}

/// Horizontal label placement inside a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum KeyAlign {
    #[default]
    Center,
    Left,
    Right,
}

/// One key in a layout row.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyDef {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub keysym: Option<String>,
    #[serde(default)]
    pub shift_keysym: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub swipe_keysym: Option<String>,
    #[serde(default)]
    pub action: Option<KeyAction>,
    #[serde(default)]
    pub width: Option<f64>,
    #[serde(default)]
    pub repeat: bool,
    #[serde(default)]
    pub align: KeyAlign,
}

impl KeyDef {
    /// Width in grid units, default one.
    pub fn width_units(&self) -> f64 {
        self.width.unwrap_or(1.0)
    }

    /// Text drawn on the key. The spacebar is always blank.
    pub fn display_label(&self) -> &str {
        if self.action == Some(KeyAction::Space) {
            return "";
        }
        self.label
            .as_deref()
            .or(self.keysym.as_deref())
            .or_else(|| self.action.map(action_label))
            .unwrap_or("")
    }
}

fn action_label(action: KeyAction) -> &'static str {
    match action {
        KeyAction::Space => "space",
        KeyAction::Backspace => "backspace",
        KeyAction::Enter => "enter",
        KeyAction::Tab => "tab",
        KeyAction::Caps => "caps",
        KeyAction::Shift => "shift",
        KeyAction::Symbols => "symbols",
        KeyAction::Layout => "layout",
        KeyAction::Hide => "hide",
        KeyAction::Gap => "gap",
        KeyAction::Emoji => "emoji",
        KeyAction::Letters => "letters",
    }
}

/// One row of keys.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RowDef {
    pub keys: Vec<KeyDef>,
    #[serde(default)]
    pub gap: Option<f64>,
}

/// One complete layout with optional symbol and emoji layers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LayoutDef {
    pub name: String,
    pub rows: Vec<RowDef>,
    #[serde(default)]
    pub symbols: Option<Vec<RowDef>>,
    #[serde(default)]
    pub emoji: Option<Vec<RowDef>>,
}

/// Visible key layer of a layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutLayer {
    #[default]
    Base,
    Symbols,
    Emoji,
}

impl LayoutLayer {
    pub fn from_state(symbols: bool, emoji: bool) -> Self {
        if emoji {
            LayoutLayer::Emoji
        } else if symbols {
            LayoutLayer::Symbols
        } else {
            LayoutLayer::Base
        }
    }
}

const STANDARD_JSON: &str = include_str!("../layouts/standard.json");
const THUMBS_JSON: &str = include_str!("../layouts/thumbs.json");

fn parsed_layouts() -> &'static [LayoutDef] {
    static LAYOUTS: OnceLock<Vec<LayoutDef>> = OnceLock::new();
    LAYOUTS.get_or_init(|| {
        let standard: LayoutDef =
            serde_json::from_str(STANDARD_JSON).expect("standard layout parses");
        let thumbs: LayoutDef = serde_json::from_str(THUMBS_JSON).expect("thumbs layout parses");
        vec![standard, thumbs]
    })
}

/// Shipped layout names in cycle order.
pub fn layout_names() -> &'static [&'static str] {
    &["standard", "thumbs"]
}

/// Look up a layout by name.
pub fn get_layout(name: &str) -> Option<&'static LayoutDef> {
    parsed_layouts().iter().find(|layout| layout.name == name)
}

/// Rows visible for one layer. A missing layer falls back to the base rows.
pub fn active_rows(layout: &LayoutDef, layer: LayoutLayer) -> &[RowDef] {
    match layer {
        LayoutLayer::Emoji => layout.emoji.as_deref().unwrap_or(&layout.rows),
        LayoutLayer::Symbols => layout.symbols.as_deref().unwrap_or(&layout.rows),
        LayoutLayer::Base => &layout.rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_load_in_cycle_order() {
        assert_eq!(layout_names(), &["standard", "thumbs"]);
        let standard = get_layout("standard").unwrap();
        let thumbs = get_layout("thumbs").unwrap();
        assert_eq!(standard.name, "standard");
        assert_eq!(thumbs.name, "thumbs");
        assert!(get_layout("missing").is_none());
    }

    #[test]
    fn standard_has_five_rows_and_five_symbol_rows() {
        let layout = get_layout("standard").unwrap();
        assert_eq!(layout.rows.len(), 5);
        assert_eq!(layout.symbols.as_ref().unwrap().len(), 5);
        assert!(layout.emoji.is_none());
        assert_eq!(layout.rows[0].keys[0].label.as_deref(), Some("Esc"));
        assert_eq!(layout.rows[0].keys[0].keysym.as_deref(), Some("Escape"));
        assert_eq!(layout.rows[0].keys[0].align, KeyAlign::Left);
        assert_eq!(layout.rows[4].keys[3].action, Some(KeyAction::Space));
        assert_eq!(layout.rows[4].keys[3].display_label(), "");
        assert!(layout.rows[4].keys[3].repeat);
    }

    #[test]
    fn thumbs_has_rows_symbols_and_emoji_layers_with_gap_markers() {
        let layout = get_layout("thumbs").unwrap();
        assert_eq!(layout.rows.len(), 5);
        assert_eq!(layout.symbols.as_ref().unwrap().len(), 5);
        assert_eq!(layout.emoji.as_ref().unwrap().len(), 5);
        assert_eq!(layout.rows[0].gap, Some(4.0));
        assert_eq!(layout.rows[0].keys[5].action, Some(KeyAction::Gap));
        assert_eq!(layout.rows[0].keys[5].width, Some(4.0));
        assert_eq!(layout.rows[4].gap, Some(0.0));
        let emoji = layout.emoji.as_ref().unwrap();
        assert_eq!(emoji[0].keys[0].text.as_deref(), Some("😀"));
        assert_eq!(emoji[4].keys[0].action, Some(KeyAction::Letters));
        assert_eq!(emoji[4].keys[6].action, Some(KeyAction::Hide));
        assert_eq!(
            layout.rows[4].keys[5].swipe_keysym.as_deref(),
            Some("exclam")
        );
    }

    #[test]
    fn active_rows_selects_layer_with_base_fallback() {
        let standard = get_layout("standard").unwrap();
        assert_eq!(
            active_rows(standard, LayoutLayer::Base)[0].keys[0]
                .label
                .as_deref(),
            Some("Esc")
        );
        assert_eq!(
            active_rows(standard, LayoutLayer::Symbols)[0].keys[1]
                .keysym
                .as_deref(),
            Some("exclam")
        );
        assert_eq!(
            active_rows(standard, LayoutLayer::Emoji)[0].keys[1]
                .keysym
                .as_deref(),
            Some("1")
        );
    }
}
