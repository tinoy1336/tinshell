//! Shared UI style tokens derived from the theme.

use std::sync::OnceLock;

use tinshell_draw::Paint;
use tinshell_theme::Theme;

/// Inherited GTK 10 pt font at the live 96 dpi settings portal.
pub const LIVE_INHERITED_FONT_SIZE: f64 = 13653.0 / 1024.0;

/// Colours, radii and text sizes used by the shared widgets.
#[derive(Debug, Clone, PartialEq)]
pub struct UiStyle {
    pub font_family: String,
    pub body_size: f64,
    pub small_size: f64,
    pub title_size: f64,
    pub ink: Paint,
    pub ink_emphasis: Paint,
    pub ink_muted: Paint,
    pub ink_faint: Paint,
    pub accent: Paint,
    pub surface: Paint,
    pub panel: Paint,
    pub hover: Paint,
    pub selected: Paint,
    pub hairline: Paint,
    pub danger: Paint,
    pub panel_radius: f64,
    pub row_radius: f64,
    pub row_padding: (f64, f64),
    pub row_height: f64,
    pub gap: f64,
    pub focus_ring: f64,
}

impl UiStyle {
    /// Build widget tokens from the suite theme.
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            font_family: theme.font_family.clone(),
            body_size: theme.font_size_body,
            small_size: 11.0,
            title_size: 14.0,
            ink: theme.ink.into(),
            ink_emphasis: theme.ink_emphasis.into(),
            ink_muted: theme.ink_muted.into(),
            ink_faint: theme.ink_faint.into(),
            accent: theme.accent.into(),
            surface: theme.surface.into(),
            panel: theme.panel.into(),
            hover: theme.wash.into(),
            selected: theme.row_selected.into(),
            hairline: theme.hairline.into(),
            danger: Paint::from_rgb8(230, 77, 77, 0.95),
            panel_radius: theme.panel_radius,
            row_radius: theme.row_radius,
            row_padding: theme.row_padding,
            row_height: 40.0,
            gap: 8.0,
            focus_ring: 1.5,
        }
    }

    /// Shipped token values.
    pub fn builtin() -> Self {
        static BUILTIN: OnceLock<UiStyle> = OnceLock::new();
        BUILTIN
            .get_or_init(|| Self::from_theme(&Theme::builtin()))
            .clone()
    }
}
