//! Greeter colour palette derived from the dock config menu and shadow tokens.

use tinshell_dock::DockConfig;
use tinshell_draw::Paint;

/// Convert a config colour pair to Cairo paint channels.
///
/// Config entries store 0..1 floats; a channel above 1 is treated as 0..255
/// so authored 0..255 values resolve to the same colour.
pub fn config_paint(rgb: [f64; 3], alpha: f64) -> Paint {
    let channel = |value: f64| {
        if value > 1.0 { value / 255.0 } else { value }
    };
    Paint::new(channel(rgb[0]), channel(rgb[1]), channel(rgb[2]), alpha)
}

/// Source-over composite of two translucent paints.
pub fn blend(top: Paint, bottom: Paint) -> Paint {
    let alpha = top.a + bottom.a * (1.0 - top.a);
    if alpha <= 0.0 {
        return Paint::new(0.0, 0.0, 0.0, 0.0);
    }
    Paint::new(
        (top.r * top.a + bottom.r * bottom.a * (1.0 - top.a)) / alpha,
        (top.g * top.a + bottom.g * bottom.a * (1.0 - top.a)) / alpha,
        (top.b * top.a + bottom.b * bottom.a * (1.0 - top.a)) / alpha,
        (alpha * 10000.0).round() / 10000.0,
    )
}

/// Greeter colours resolved from the dock appearance block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GreeterPalette {
    pub text: Paint,
    pub muted_text: Paint,
    pub accent: Paint,
    pub danger: Paint,
    pub glass: Paint,
    pub row: Paint,
    pub row_active: Paint,
    pub shadow: Paint,
    pub shadow_offset: f64,
    pub glow_alpha: f64,
}

impl GreeterPalette {
    /// Mirrored defaults matching the shipped dock menu appearance.
    pub fn mirrored_defaults() -> Self {
        Self {
            text: Paint::new(0.9, 0.9, 0.9, 0.9),
            muted_text: Paint::new(0.65, 0.65, 0.65, 0.8),
            accent: Paint::new(0.54, 0.71, 0.97, 0.95),
            danger: Paint::new(0.9, 0.3, 0.3, 0.9),
            glass: Paint::new(0.04, 0.05, 0.07, 0.55),
            row: Paint::new(1.0, 1.0, 1.0, 0.1),
            row_active: Paint::new(1.0, 1.0, 1.0, 0.16),
            shadow: Paint::new(0.0, 0.0, 0.0, 0.44),
            shadow_offset: 1.0,
            glow_alpha: 0.22,
        }
    }

    /// Convert the dock config's menu tokens to the greeter palette.
    pub fn from_dock_config(config: &DockConfig) -> Self {
        let menu = &config.appearance.menu;
        Self {
            text: menu.text.paint(),
            muted_text: menu.muted_text.paint(),
            accent: menu.accent.paint(),
            danger: menu.danger.paint(),
            glass: menu.bg.paint(),
            row: menu.row_highlight.paint(),
            row_active: menu.row_active.paint(),
            shadow: config
                .appearance
                .text_shadow
                .paint(config.appearance.text_shadow.alpha),
            shadow_offset: config.appearance.text_shadow.offset,
            glow_alpha: menu.glow_alpha,
        }
    }

    /// Input field accent: the text tone rather than the menu accent.
    pub fn field_accent(&self) -> Paint {
        self.text
    }

    /// Shadow paint for text drawn over the wallpaper.
    pub fn shadow(&self) -> (Paint, f64) {
        (self.shadow, self.shadow_offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrored_defaults_match_the_dock_menu_tokens() {
        let dock = DockConfig::default();
        let from_dock = GreeterPalette::from_dock_config(&dock);
        let mirrored = GreeterPalette::mirrored_defaults();
        assert!((from_dock.text.r - mirrored.text.r).abs() < 1e-12);
        assert!((from_dock.text.a - mirrored.text.a).abs() < 1e-12);
        assert!((from_dock.glass.a - mirrored.glass.a).abs() < 1e-12);
        assert!((from_dock.shadow.a - mirrored.shadow.a).abs() < 1e-12);
        assert_eq!(from_dock.shadow_offset, 1.0);
        assert_eq!(from_dock.field_accent(), from_dock.text);
        assert_eq!(mirrored.glow_alpha, dock.appearance.menu.glow_alpha);
    }

    #[test]
    fn blend_composites_row_active_over_glass() {
        let glass = Paint::new(0.04, 0.05, 0.07, 0.55);
        let active = Paint::new(1.0, 1.0, 1.0, 0.16);
        let mixed = blend(active, glass);
        let expected_alpha = 0.16 + 0.55 * (1.0 - 0.16);
        assert!((mixed.a - expected_alpha).abs() < 1e-4);
        let expected_r = (1.0 * 0.16 + 0.04 * 0.55 * 0.84) / expected_alpha;
        assert!((mixed.r - expected_r).abs() < 1e-9);
        assert_eq!(config_paint([255.0, 0.0, 0.0], 1.0).r, 1.0);
    }
}
