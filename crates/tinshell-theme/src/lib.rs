//! Theme tokens and palette carrier checks for tinshell v2.
//!
//! Tokens come from the pinned house palette. `Theme::from_palette` derives
//! every colour and geometry token from a palette document, and
//! `Theme::builtin` holds the current token values. Carrier records carry the
//! template, palette and output digests so the palette gate can report drift,
//! a pin mismatch or a failed render with the same exit codes as before.

use std::collections::BTreeMap;

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

/// The suite monospace face.
pub const FONT_FAMILY: &str = "JetBrainsMono Nerd Font";

/// Colour with 8-bit RGB channels and a 0..1 alpha.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Colour {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: f64,
}

impl Colour {
    /// Parse `#rrggbb` with a supplied alpha.
    pub fn hex_alpha(hex: &str, alpha: f64) -> Result<Self, ThemeError> {
        if !(0.0..=1.0).contains(&alpha) || alpha.is_nan() {
            return Err(ThemeError::InvalidAlpha(alpha));
        }
        let trimmed = hex.strip_prefix('#').unwrap_or(hex);
        if trimmed.len() != 6 || !trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(ThemeError::InvalidHex(hex.to_string()));
        }
        let value = u32::from_str_radix(trimmed, 16)
            .map_err(|_| ThemeError::InvalidHex(hex.to_string()))?;
        Ok(Self {
            r: ((value >> 16) & 0xff) as u8,
            g: ((value >> 8) & 0xff) as u8,
            b: (value & 0xff) as u8,
            a: alpha,
        })
    }

    /// Parse `#rrggbb` as opaque.
    pub fn hex(hex: &str) -> Result<Self, ThemeError> {
        Self::hex_alpha(hex, 1.0)
    }

    /// Hex spelling without alpha.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// `rgba(r, g, b, a)` spelling with the alpha formatted the way the
    /// palette renderer writes it.
    pub fn to_rgba_css(self) -> String {
        format!(
            "rgba({}, {}, {}, {})",
            self.r,
            self.g,
            self.b,
            format_alpha(self.a)
        )
    }

    /// Channels as 0..1 floats for Cairo drawing.
    pub fn channels(self) -> (f64, f64, f64, f64) {
        (
            f64::from(self.r) / 255.0,
            f64::from(self.g) / 255.0,
            f64::from(self.b) / 255.0,
            self.a,
        )
    }
}

/// Format an alpha the way the palette renderer does.
pub fn format_alpha(alpha: f64) -> String {
    let mut text = alpha.to_string();
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    text
}

/// Theme errors.
#[derive(Debug, Error, PartialEq)]
pub enum ThemeError {
    #[error("invalid hex colour: {0}")]
    InvalidHex(String),
    #[error("invalid alpha: {0}")]
    InvalidAlpha(f64),
    #[error("palette is not valid JSON: {0}")]
    PaletteJson(String),
    #[error("palette version {0} is unsupported")]
    PaletteVersion(u64),
    #[error("token {0} has no colour")]
    MissingColour(String),
    #[error("token {0} has no opacity")]
    MissingOpacity(String),
}

/// One palette entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PaletteToken {
    pub hex: Option<String>,
    pub alpha: Option<f64>,
}

/// Flattened palette tokens keyed by `group.token`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Palette {
    tokens: BTreeMap<String, PaletteToken>,
}

impl Palette {
    /// Parse the version 2 colourway palette JSON document.
    pub fn parse(json: &str) -> Result<Self, ThemeError> {
        let value: Value = serde_json::from_str(json)
            .map_err(|error| ThemeError::PaletteJson(error.to_string()))?;
        let version = value.get("version").and_then(Value::as_u64).unwrap_or(0);
        if version != 2 {
            return Err(ThemeError::PaletteVersion(version));
        }
        let groups = value
            .get("groups")
            .and_then(Value::as_object)
            .ok_or_else(|| ThemeError::PaletteJson("missing groups".to_string()))?;
        let mut tokens = BTreeMap::new();
        for (group, entries) in groups {
            let entries = entries.as_object().ok_or_else(|| {
                ThemeError::PaletteJson(format!("group {group} is not an object"))
            })?;
            for (name, entry) in entries {
                let entry = entry.as_object().ok_or_else(|| {
                    ThemeError::PaletteJson(format!("token {group}.{name} is not an object"))
                })?;
                let hex = entry
                    .get("hex")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                let alpha = entry.get("alpha").and_then(Value::as_f64);
                tokens.insert(format!("{group}.{name}"), PaletteToken { hex, alpha });
            }
        }
        Ok(Self { tokens })
    }

    /// Build a palette from explicit tokens.
    pub fn from_tokens(tokens: BTreeMap<String, PaletteToken>) -> Self {
        Self { tokens }
    }

    /// Look up one token.
    pub fn find(&self, path: &str) -> Option<&PaletteToken> {
        self.tokens.get(path)
    }

    /// Colour token without alpha requirements.
    pub fn colour(&self, path: &str) -> Result<Colour, ThemeError> {
        let token = self
            .find(path)
            .ok_or_else(|| ThemeError::MissingColour(path.to_string()))?;
        let hex = token
            .hex
            .as_deref()
            .ok_or_else(|| ThemeError::MissingColour(path.to_string()))?;
        Colour::hex(hex)
    }

    /// Opacity token.
    pub fn opacity(&self, path: &str) -> Result<f64, ThemeError> {
        let token = self
            .find(path)
            .ok_or_else(|| ThemeError::MissingOpacity(path.to_string()))?;
        token
            .alpha
            .ok_or_else(|| ThemeError::MissingOpacity(path.to_string()))
    }

    /// Colour token carrying its own alpha.
    pub fn translucent(&self, path: &str) -> Result<Colour, ThemeError> {
        let token = self
            .find(path)
            .ok_or_else(|| ThemeError::MissingColour(path.to_string()))?;
        let hex = token
            .hex
            .as_deref()
            .ok_or_else(|| ThemeError::MissingColour(path.to_string()))?;
        let alpha = token
            .alpha
            .ok_or_else(|| ThemeError::MissingOpacity(path.to_string()))?;
        Colour::hex_alpha(hex, alpha)
    }

    /// Colour token painted at another token's opacity.
    pub fn painted(&self, colour_path: &str, opacity_path: &str) -> Result<Colour, ThemeError> {
        let colour = self.colour(colour_path)?;
        let alpha = self.opacity(opacity_path)?;
        if !(0.0..=1.0).contains(&alpha) || alpha.is_nan() {
            return Err(ThemeError::InvalidAlpha(alpha));
        }
        Ok(Colour {
            r: colour.r,
            g: colour.g,
            b: colour.b,
            a: alpha,
        })
    }
}

/// Runtime theme tokens derived from the palette.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub font_family: String,
    pub ink: Colour,
    pub ink_emphasis: Colour,
    pub ink_muted: Colour,
    pub ink_faint: Colour,
    pub accent: Colour,
    pub surface: Colour,
    pub panel: Colour,
    pub wash: Colour,
    pub row_selected: Colour,
    pub hairline: Colour,
    pub scrollbar_thumb: Colour,
    pub scrollbar_thumb_hover: Colour,
    pub scrollbar_thumb_active: Colour,
    pub panel_radius: f64,
    pub row_radius: f64,
    pub row_padding: (f64, f64),
    pub blur: f64,
    pub font_size_body: f64,
}

impl Theme {
    /// Derive every token from a palette document.
    pub fn from_palette(palette: &Palette) -> Result<Self, ThemeError> {
        Ok(Self {
            font_family: FONT_FAMILY.to_string(),
            ink: palette.colour("text.primary")?,
            ink_emphasis: palette.colour("text.strong")?,
            ink_muted: palette.colour("text.muted")?,
            ink_faint: palette.translucent("text.faint")?,
            accent: palette.colour("accent.primary")?,
            surface: palette.colour("surface.base")?,
            panel: palette.painted("surface.base", "opacity.panel")?,
            wash: palette.translucent("interaction.wash")?,
            row_selected: palette.translucent("interaction.row-selected")?,
            hairline: palette.translucent("border.hairline")?,
            scrollbar_thumb: palette.translucent("interaction.scrollbar-thumb")?,
            scrollbar_thumb_hover: palette.translucent("interaction.scrollbar-thumb-hover")?,
            scrollbar_thumb_active: palette.translucent("interaction.scrollbar-thumb-active")?,
            panel_radius: 14.0,
            row_radius: 12.0,
            row_padding: (6.0, 12.0),
            blur: 20.0,
            font_size_body: 12.0,
        })
    }

    /// Current shipped token values.
    pub fn builtin() -> Self {
        static BUILTIN: OnceLock<Theme> = OnceLock::new();
        BUILTIN.get_or_init(Self::builtin_uncached).clone()
    }

    fn builtin_uncached() -> Self {
        let colour =
            |hex: &str, alpha: f64| Colour::hex_alpha(hex, alpha).expect("valid builtin colour");
        Self {
            font_family: FONT_FAMILY.to_string(),
            ink: colour("#e6e6e6", 1.0),
            ink_emphasis: colour("#ffffff", 1.0),
            ink_muted: colour("#a6a6a6", 1.0),
            ink_faint: colour("#a6a6a6", 0.55),
            accent: colour("#8ab5f7", 1.0),
            surface: colour("#0a0c11", 1.0),
            panel: colour("#0a0c11", 0.5),
            wash: colour("#ffffff", 0.1),
            row_selected: colour("#0a0c11", 0.72),
            hairline: colour("#ffffff", 0.06),
            scrollbar_thumb: colour("#ffffff", 0.22),
            scrollbar_thumb_hover: colour("#ffffff", 0.3),
            scrollbar_thumb_active: colour("#ffffff", 0.45),
            panel_radius: 14.0,
            row_radius: 12.0,
            row_padding: (6.0, 12.0),
            blur: 20.0,
            font_size_body: 12.0,
        }
    }

    /// CSS custom-property block for the colour and geometry tokens.
    pub fn css_tokens(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "--tinshell-font-family: \"{}\", monospace;\n",
            self.font_family
        ));
        out.push_str(&format!("--tinshell-ink: {};\n", self.ink.to_hex()));
        out.push_str(&format!(
            "--tinshell-ink-emphasis: {};\n",
            self.ink_emphasis.to_hex()
        ));
        out.push_str(&format!(
            "--tinshell-ink-muted: {};\n",
            self.ink_muted.to_hex()
        ));
        out.push_str(&format!(
            "--tinshell-ink-faint: {};\n",
            self.ink_faint.to_rgba_css()
        ));
        out.push_str(&format!("--tinshell-accent: {};\n", self.accent.to_hex()));
        out.push_str(&format!(
            "--tinshell-panel: {};\n",
            self.panel.to_rgba_css()
        ));
        out.push_str(&format!("--tinshell-wash: {};\n", self.wash.to_rgba_css()));
        out.push_str(&format!(
            "--tinshell-row-selected: {};\n",
            self.row_selected.to_rgba_css()
        ));
        out.push_str(&format!(
            "--tinshell-hairline: {};\n",
            self.hairline.to_rgba_css()
        ));
        out.push_str(&format!(
            "--tinshell-scrollbar-thumb: {};\n",
            self.scrollbar_thumb.to_rgba_css()
        ));
        out.push_str(&format!(
            "--tinshell-scrollbar-thumb-hover: {};\n",
            self.scrollbar_thumb_hover.to_rgba_css()
        ));
        out.push_str(&format!(
            "--tinshell-scrollbar-thumb-active: {};\n",
            self.scrollbar_thumb_active.to_rgba_css()
        ));
        out.push_str(&format!(
            "--tinshell-panel-radius: {}px;\n",
            self.panel_radius
        ));
        out.push_str(&format!("--tinshell-row-radius: {}px;\n", self.row_radius));
        out.push_str(&format!(
            "--tinshell-row-padding: {}px {}px;\n",
            self.row_padding.0, self.row_padding.1
        ));
        out.push_str(&format!("--tinshell-blur: {}px;\n", self.blur));
        out.push_str(&format!(
            "--tinshell-font-size-body: {}px;\n",
            self.font_size_body
        ));
        out
    }
}

/// Palette pin from the repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PalettePin {
    pub renderer: RendererPin,
    pub palette: PalettePinInfo,
}

/// Pinned renderer package and version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RendererPin {
    pub package: String,
    pub version: String,
}

/// Pinned palette source and digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PalettePinInfo {
    pub repository: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    pub path: String,
    pub revision: String,
    pub sha256: String,
}

/// Digest record beside a generated carrier.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CarrierRecord {
    pub version: u32,
    pub template: DigestRef,
    pub palette: PaletteDigestRef,
    pub output: DigestRef,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DigestRef {
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaletteDigestRef {
    pub sha256: String,
    pub revision: String,
}

/// Palette gate failures mapped to their CLI exit codes.
#[derive(Debug, Error, PartialEq)]
pub enum CarrierError {
    #[error("pin mismatch: {0}")]
    PinMismatch(String),
    #[error("drift: {0}")]
    Drift(String),
    #[error("render failed: {0}")]
    RenderFailure(String),
}

impl CarrierError {
    /// Exit code for the palette gate: 1 drift or pin mismatch, 2 render
    /// failure.
    pub fn exit_code(&self) -> i32 {
        match self {
            CarrierError::PinMismatch(_) | CarrierError::Drift(_) => 1,
            CarrierError::RenderFailure(_) => 2,
        }
    }
}

impl PalettePin {
    /// Parse pin JSON.
    pub fn parse(json: &str) -> Result<Self, CarrierError> {
        let pin: Self = serde_json::from_str(json)
            .map_err(|error| CarrierError::RenderFailure(format!("pin unreadable: {error}")))?;
        let shaped = !pin.renderer.package.is_empty()
            && !pin.renderer.version.is_empty()
            && !pin.palette.revision.is_empty()
            && is_digest(&pin.palette.sha256);
        if !shaped {
            return Err(CarrierError::RenderFailure(
                "pin names no renderer version, no palette revision and no digest".to_string(),
            ));
        }
        Ok(pin)
    }

    /// Check palette bytes against the pinned digest.
    pub fn validate_palette(&self, palette_bytes: &[u8]) -> Result<(), CarrierError> {
        let actual = sha256_hex(palette_bytes);
        if actual != self.palette.sha256 {
            return Err(CarrierError::PinMismatch(format!(
                "palette digest {actual} does not match pin {}",
                self.palette.sha256
            )));
        }
        Ok(())
    }
}

impl CarrierRecord {
    /// Parse a carrier record JSON document.
    pub fn parse(json: &str) -> Result<Self, CarrierError> {
        let record: Self = serde_json::from_str(json)
            .map_err(|error| CarrierError::RenderFailure(format!("record unreadable: {error}")))?;
        if record.version != 1 {
            return Err(CarrierError::RenderFailure(format!(
                "record version {} is unsupported",
                record.version
            )));
        }
        Ok(record)
    }
}

/// Verify a palette, template and rendered carrier against its pin and record.
pub fn check_carrier(
    pin: &PalettePin,
    record: &CarrierRecord,
    palette_bytes: &[u8],
    template_bytes: &[u8],
    output_bytes: &[u8],
) -> Result<(), CarrierError> {
    let palette_sha = sha256_hex(palette_bytes);
    if palette_sha != pin.palette.sha256 {
        return Err(CarrierError::PinMismatch(format!(
            "palette digest {palette_sha} does not match pin {}",
            pin.palette.sha256
        )));
    }
    if record.palette.sha256 != pin.palette.sha256 || record.palette.sha256 != palette_sha {
        return Err(CarrierError::Drift(
            "record was rendered from another palette".to_string(),
        ));
    }
    if record.palette.revision != pin.palette.revision {
        return Err(CarrierError::Drift(
            "record carries another palette revision".to_string(),
        ));
    }
    let template_sha = sha256_hex(template_bytes);
    if record.template.sha256 != template_sha {
        return Err(CarrierError::Drift("template digest differs".to_string()));
    }
    let output_sha = sha256_hex(output_bytes);
    if record.output.sha256 != output_sha {
        return Err(CarrierError::Drift("output digest differs".to_string()));
    }
    Ok(())
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// Lowercase SHA-256 hex digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut text = String::with_capacity(64);
    for byte in digest {
        text.push(HEX[usize::from(byte >> 4)] as char);
        text.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette_json() -> String {
        let groups = serde_json::json!({
            "version": 2,
            "groups": {
                "surface": {"base": {"hex": "#0a0c11"}},
                "text": {
                    "strong": {"hex": "#ffffff"},
                    "primary": {"hex": "#e6e6e6"},
                    "muted": {"hex": "#a6a6a6"},
                    "faint": {"hex": "#a6a6a6", "alpha": 0.55}
                },
                "accent": {"primary": {"hex": "#8ab5f7"}},
                "opacity": {"panel": {"alpha": 0.5}},
                "border": {"hairline": {"hex": "#ffffff", "alpha": 0.06}},
                "interaction": {
                    "wash": {"hex": "#ffffff", "alpha": 0.1},
                    "row-selected": {"hex": "#0a0c11", "alpha": 0.72},
                    "scrollbar-thumb": {"hex": "#ffffff", "alpha": 0.22},
                    "scrollbar-thumb-hover": {"hex": "#ffffff", "alpha": 0.3},
                    "scrollbar-thumb-active": {"hex": "#ffffff", "alpha": 0.45}
                }
            }
        });
        groups.to_string()
    }

    #[test]
    fn parses_hex_and_rgba_css_exactly() {
        let colour = Colour::hex("#0a0c11").unwrap();
        assert_eq!((colour.r, colour.g, colour.b, colour.a), (10, 12, 17, 1.0));
        assert_eq!(colour.to_hex(), "#0a0c11");
        assert_eq!(colour.to_rgba_css(), "rgba(10, 12, 17, 1)");
        let faint = Colour::hex_alpha("#a6a6a6", 0.55).unwrap();
        assert_eq!(faint.to_rgba_css(), "rgba(166, 166, 166, 0.55)");
        assert_eq!(
            Colour::hex("#fff").unwrap_err(),
            ThemeError::InvalidHex("#fff".into())
        );
        assert_eq!(
            Colour::hex_alpha("#ffffff", 1.5).unwrap_err(),
            ThemeError::InvalidAlpha(1.5)
        );
        assert_eq!(format_alpha(0.5), "0.5");
        assert_eq!(format_alpha(0.06), "0.06");
        assert_eq!(format_alpha(1.0), "1");
    }

    #[test]
    fn palette_builds_every_theme_token() {
        let palette = Palette::parse(&palette_json()).unwrap();
        let theme = Theme::from_palette(&palette).unwrap();
        assert_eq!(theme, Theme::builtin());
    }

    #[test]
    fn builtin_theme_matches_carrier_values() {
        let theme = Theme::builtin();
        assert_eq!(theme.font_family, "JetBrainsMono Nerd Font");
        assert_eq!(theme.ink.to_hex(), "#e6e6e6");
        assert_eq!(theme.ink_emphasis.to_hex(), "#ffffff");
        assert_eq!(theme.ink_muted.to_hex(), "#a6a6a6");
        assert_eq!(theme.ink_faint.to_rgba_css(), "rgba(166, 166, 166, 0.55)");
        assert_eq!(theme.accent.to_hex(), "#8ab5f7");
        assert_eq!(theme.surface.to_hex(), "#0a0c11");
        assert_eq!(theme.panel.to_rgba_css(), "rgba(10, 12, 17, 0.5)");
        assert_eq!(theme.wash.to_rgba_css(), "rgba(255, 255, 255, 0.1)");
        assert_eq!(theme.row_selected.to_rgba_css(), "rgba(10, 12, 17, 0.72)");
        assert_eq!(theme.hairline.to_rgba_css(), "rgba(255, 255, 255, 0.06)");
        assert_eq!(
            theme.scrollbar_thumb.to_rgba_css(),
            "rgba(255, 255, 255, 0.22)"
        );
        assert_eq!(
            theme.scrollbar_thumb_hover.to_rgba_css(),
            "rgba(255, 255, 255, 0.3)"
        );
        assert_eq!(
            theme.scrollbar_thumb_active.to_rgba_css(),
            "rgba(255, 255, 255, 0.45)"
        );
        assert_eq!(theme.panel_radius, 14.0);
        assert_eq!(theme.row_radius, 12.0);
        assert_eq!(theme.row_padding, (6.0, 12.0));
        assert_eq!(theme.blur, 20.0);
        assert_eq!(theme.font_size_body, 12.0);
        let css = theme.css_tokens();
        assert!(css.contains("--tinshell-panel: rgba(10, 12, 17, 0.5);\n"));
        assert!(css.contains("--tinshell-row-padding: 6px 12px;\n"));
    }

    #[test]
    fn missing_colour_or_alpha_is_reported_by_token_name() {
        let groups = serde_json::json!({
            "version": 2,
            "groups": {"surface": {"base": {"alpha": 0.5}}}
        });
        let palette = Palette::parse(&groups.to_string()).unwrap();
        assert_eq!(
            Theme::from_palette(&palette).unwrap_err(),
            ThemeError::MissingColour("text.primary".to_string())
        );
        let groups = serde_json::json!({
            "version": 2,
            "groups": {
                "text": {
                    "primary": {"hex": "#e6e6e6"},
                    "strong": {"hex": "#ffffff"},
                    "muted": {"hex": "#a6a6a6"},
                    "faint": {"hex": "#a6a6a6", "alpha": 0.55}
                },
                "accent": {"primary": {"hex": "#8ab5f7"}},
                "surface": {"base": {"hex": "#0a0c11"}}
            }
        });
        let palette = Palette::parse(&groups.to_string()).unwrap();
        assert_eq!(
            Theme::from_palette(&palette).unwrap_err(),
            ThemeError::MissingOpacity("opacity.panel".to_string())
        );
    }

    #[test]
    fn palette_version_and_json_errors_map_to_theme_errors() {
        assert_eq!(
            Palette::parse("{bad").unwrap_err(),
            ThemeError::PaletteJson(
                serde_json::from_str::<Value>("{bad")
                    .unwrap_err()
                    .to_string()
            )
        );
        assert_eq!(
            Palette::parse(r#"{"version":1,"groups":{}}"#).unwrap_err(),
            ThemeError::PaletteVersion(1)
        );
    }

    fn pin(sha: &str, revision: &str) -> PalettePin {
        PalettePin {
            renderer: RendererPin {
                package: "@tinoy/colourway".to_string(),
                version: "0.1.0".to_string(),
            },
            palette: PalettePinInfo {
                repository: "https://github.com/tinoy1336/dotfiles".to_string(),
                git_ref: "main".to_string(),
                path: ".config/colourway/palette.json".to_string(),
                revision: revision.to_string(),
                sha256: sha.to_string(),
            },
        }
    }

    #[test]
    fn carrier_check_accepts_current_render_and_reports_drift() {
        let palette = b"palette bytes";
        let palette_sha = sha256_hex(palette);
        let template = b"template bytes";
        let output = b"output bytes";
        let pin = pin(&palette_sha, "2575377");
        let record = CarrierRecord {
            version: 1,
            template: DigestRef {
                sha256: sha256_hex(template),
            },
            palette: PaletteDigestRef {
                sha256: palette_sha.clone(),
                revision: "2575377".to_string(),
            },
            output: DigestRef {
                sha256: sha256_hex(output),
            },
        };
        assert_eq!(
            check_carrier(&pin, &record, palette, template, output),
            Ok(())
        );

        let drift = check_carrier(&pin, &record, palette, template, b"other output").unwrap_err();
        assert!(matches!(drift, CarrierError::Drift(_)));
        assert_eq!(drift.exit_code(), 1);

        let mismatch =
            check_carrier(&pin, &record, b"other palette", template, output).unwrap_err();
        assert!(matches!(mismatch, CarrierError::PinMismatch(_)));
        assert_eq!(mismatch.exit_code(), 1);

        let failed = CarrierRecord::parse("{bad").unwrap_err();
        assert!(matches!(failed, CarrierError::RenderFailure(_)));
        assert_eq!(failed.exit_code(), 2);

        let unsupported = CarrierRecord::parse(
            r#"{"version":2,"template":{"sha256":"x"},"palette":{"sha256":"x","revision":"r"},"output":{"sha256":"x"}}"#,
        )
        .unwrap_err();
        assert_eq!(unsupported.exit_code(), 2);
    }

    #[test]
    fn pin_validates_digest_and_shape() {
        let palette = b"palette";
        let sha = sha256_hex(palette);
        let pin = pin(&sha, "2575377");
        assert_eq!(pin.validate_palette(palette), Ok(()));
        let err = pin.validate_palette(b"wrong").unwrap_err();
        assert!(matches!(err, CarrierError::PinMismatch(_)));

        let parsed = PalettePin::parse(
            r#"{"renderer":{"package":"@tinoy/colourway","version":"0.1.0"},"palette":{"repository":"r","ref":"main","path":"p","revision":"1","sha256":"short"}}"#,
        )
        .unwrap_err();
        assert_eq!(parsed.exit_code(), 2);
    }
}
