//! Annotation tool and stroke model.

use serde::{Deserialize, Serialize};

/// Active annotation tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    Freehand,
    Highlight,
    Arrow,
    Rect,
    Ellipse,
    Text,
}

impl ToolMode {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "freehand" | "pen" => Some(ToolMode::Freehand),
            "highlight" => Some(ToolMode::Highlight),
            "arrow" => Some(ToolMode::Arrow),
            "rect" => Some(ToolMode::Rect),
            "ellipse" | "circle" => Some(ToolMode::Ellipse),
            "text" => Some(ToolMode::Text),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ToolMode::Freehand => "freehand",
            ToolMode::Highlight => "highlight",
            ToolMode::Arrow => "arrow",
            ToolMode::Rect => "rect",
            ToolMode::Ellipse => "ellipse",
            ToolMode::Text => "text",
        }
    }
}

/// Active tool settings. Geometry lives in image pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolState {
    pub mode: ToolMode,
    pub colour: String,
    pub line_width: f64,
    pub font_size: f64,
}

impl ToolState {
    pub fn new(mode: ToolMode, colour: impl Into<String>, line_width: f64, font_size: f64) -> Self {
        Self {
            mode,
            colour: colour.into(),
            line_width,
            font_size,
        }
    }
}

/// One recorded annotation stroke in image-space pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Stroke {
    #[serde(rename = "freehand")]
    Freehand {
        colour: String,
        width: f64,
        points: Vec<[f64; 2]>,
        #[serde(default, skip_serializing_if = "is_false")]
        highlighter: bool,
    },
    #[serde(rename = "arrow")]
    Arrow {
        colour: String,
        width: f64,
        from: [f64; 2],
        to: [f64; 2],
    },
    #[serde(rename = "rect")]
    Rect {
        colour: String,
        width: f64,
        from: [f64; 2],
        to: [f64; 2],
        #[serde(default, skip_serializing_if = "is_false")]
        ellipse: bool,
    },
    #[serde(rename = "text")]
    Text {
        colour: String,
        width: f64,
        pos: [f64; 2],
        text: String,
        font_size: f64,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Parse `#rrggbb` into red, green and blue channels in 0..1.
pub fn hex_to_rgb(text: &str) -> [f64; 3] {
    let trimmed = text.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return [0.15, 0.15, 0.15];
    }
    let Ok(value) = u32::from_str_radix(hex, 16) else {
        return [0.15, 0.15, 0.15];
    };
    [
        f64::from(((value >> 16) & 0xff) as u8) / 255.0,
        f64::from(((value >> 8) & 0xff) as u8) / 255.0,
        f64::from((value & 0xff) as u8) / 255.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_and_colours_match_expected_spellings() {
        assert_eq!(ToolMode::parse("pen"), Some(ToolMode::Freehand));
        assert_eq!(ToolMode::parse("circle"), Some(ToolMode::Ellipse));
        assert_eq!(ToolMode::parse("unknown"), None);
        assert_eq!(ToolMode::Freehand.as_str(), "freehand");
        assert_eq!(hex_to_rgb("#ff8000"), [1.0, 128.0 / 255.0, 0.0]);
        assert_eq!(hex_to_rgb("nope"), [0.15, 0.15, 0.15]);
    }

    #[test]
    fn stroke_serializes_with_old_type_tags() {
        let stroke = Stroke::Rect {
            colour: "#8ab5f7".into(),
            width: 9.0,
            from: [1.0, 2.0],
            to: [3.0, 4.0],
            ellipse: false,
        };
        let value = serde_json::to_value(&stroke).unwrap();
        assert_eq!(value["type"], "rect");
        assert_eq!(value["from"], serde_json::json!([1.0, 2.0]));
        assert!(value.get("ellipse").is_none());
    }
}
