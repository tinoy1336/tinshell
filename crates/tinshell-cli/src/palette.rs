//! Palette gate over the pinned house palette and shipped theme tokens.

use std::fs;
use std::path::{Path, PathBuf};

use tinshell_theme::{
    CarrierError, CarrierRecord, DigestRef, Palette, PaletteDigestRef, PalettePin, Theme,
    sha256_hex,
};

/// Environment override for the palette carrier directory.
pub const CARRIER_DIR_ENV: &str = "TINSHELL_PALETTE_CARRIER_DIR";
const THEME_CARRIER: &str = "theme.css";
const TOKENS_CARRIER: &str = "tokens.rs";
const THEME_RECORD: &str = "theme.record.json";
const TOKENS_RECORD: &str = "tokens.record.json";
const THEME_TEMPLATE: &str =
    "/* Generated from the house palette at revision {revision}. */\n* {\n{tokens}}\n";
const TOKENS_TEMPLATE: &str = "// Generated from the house palette at revision {revision}.\npub const FONT_FAMILY: &str = \"{family}\";\npub const SURFACE: &str = \"{surface}\";\npub const INK: &str = \"{ink}\";\npub const INK_MUTED: &str = \"{muted}\";\npub const ACCENT: &str = \"{accent}\";\n";

fn usage() -> &'static str {
    "usage: tinshell-palette <check|write> --pin PATH"
}

/// Derive the theme tokens from a palette document after checking the pin
/// digest.
pub fn derive_theme(pin: &PalettePin, palette_bytes: &[u8]) -> Result<Theme, CarrierError> {
    pin.validate_palette(palette_bytes)?;
    let text = std::str::from_utf8(palette_bytes)
        .map_err(|error| CarrierError::RenderFailure(format!("palette is not UTF-8: {error}")))?;
    let palette =
        Palette::parse(text).map_err(|error| CarrierError::RenderFailure(error.to_string()))?;
    Theme::from_palette(&palette).map_err(|error| CarrierError::RenderFailure(error.to_string()))
}

/// Validate a palette document against a pin and the shipped theme tokens.
pub fn evaluate_palette(pin: &PalettePin, palette_bytes: &[u8]) -> Result<Theme, CarrierError> {
    let theme = derive_theme(pin, palette_bytes)?;
    if theme != Theme::builtin() {
        return Err(CarrierError::Drift(
            "palette tokens differ from the shipped theme tokens".to_string(),
        ));
    }
    Ok(theme)
}

/// Render the theme token carrier.
pub fn render_theme_carrier(theme: &Theme, revision: &str) -> String {
    let mut tokens = String::new();
    for line in theme.css_tokens().lines() {
        tokens.push_str("  ");
        tokens.push_str(line);
        tokens.push('\n');
    }
    format!("/* Generated from the house palette at revision {revision}. */\n* {{\n{tokens}}}\n")
}

/// Render the token module carrier.
pub fn render_tokens_carrier(theme: &Theme, revision: &str) -> String {
    format!(
        "// Generated from the house palette at revision {revision}.\npub const FONT_FAMILY: &str = \"{}\";\npub const SURFACE: &str = \"{}\";\npub const INK: &str = \"{}\";\npub const INK_MUTED: &str = \"{}\";\npub const ACCENT: &str = \"{}\";\n",
        theme.font_family,
        theme.surface.to_hex(),
        theme.ink.to_hex(),
        theme.ink_muted.to_hex(),
        theme.accent.to_hex(),
    )
}

fn carrier_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var(CARRIER_DIR_ENV)
        && !override_dir.is_empty()
    {
        return PathBuf::from(override_dir);
    }
    crate::common::tree_root().join("crates/tinshell-cli/assets/palette")
}

fn carrier_record(
    pin: &PalettePin,
    palette_bytes: &[u8],
    template: &str,
    output: &[u8],
) -> CarrierRecord {
    CarrierRecord {
        version: 1,
        template: DigestRef {
            sha256: sha256_hex(template.as_bytes()),
        },
        palette: PaletteDigestRef {
            sha256: sha256_hex(palette_bytes),
            revision: pin.palette.revision.clone(),
        },
        output: DigestRef {
            sha256: sha256_hex(output),
        },
    }
}

fn record_text(record: &CarrierRecord) -> String {
    let mut text = serde_json::to_string_pretty(record).unwrap_or_else(|_| "{}".to_string());
    text.push('\n');
    text
}

/// Render and write both carriers and their records into `dir`.
pub fn write_carriers(
    dir: &Path,
    pin: &PalettePin,
    theme: &Theme,
    palette_bytes: &[u8],
) -> Result<(PathBuf, PathBuf), CarrierError> {
    fs::create_dir_all(dir).map_err(|error| {
        CarrierError::RenderFailure(format!("carrier directory {}: {error}", dir.display()))
    })?;
    let theme_output = render_theme_carrier(theme, &pin.palette.revision);
    let tokens_output = render_tokens_carrier(theme, &pin.palette.revision);
    let theme_record = carrier_record(pin, palette_bytes, THEME_TEMPLATE, theme_output.as_bytes());
    let tokens_record = carrier_record(
        pin,
        palette_bytes,
        TOKENS_TEMPLATE,
        tokens_output.as_bytes(),
    );
    let theme_path = dir.join(THEME_CARRIER);
    let tokens_path = dir.join(TOKENS_CARRIER);
    let theme_record_path = dir.join(THEME_RECORD);
    let tokens_record_path = dir.join(TOKENS_RECORD);
    let theme_record_bytes = record_text(&theme_record);
    let tokens_record_bytes = record_text(&tokens_record);
    let writes: [(&Path, &[u8]); 4] = [
        (&theme_path, theme_output.as_bytes()),
        (&tokens_path, tokens_output.as_bytes()),
        (&theme_record_path, theme_record_bytes.as_bytes()),
        (&tokens_record_path, tokens_record_bytes.as_bytes()),
    ];
    for (path, bytes) in writes {
        tinshell_fs::write_atomic(path, bytes).map_err(|error| {
            CarrierError::RenderFailure(format!("write {}: {error}", path.display()))
        })?;
    }
    Ok((theme_path, tokens_path))
}

/// Check both committed carriers and their records against the palette.
pub fn verify_carriers(
    dir: &Path,
    pin: &PalettePin,
    theme: &Theme,
    palette_bytes: &[u8],
) -> Result<(), CarrierError> {
    let theme_expected = render_theme_carrier(theme, &pin.palette.revision);
    let tokens_expected = render_tokens_carrier(theme, &pin.palette.revision);
    let checks: [(&str, &str, &str, &str, &str); 2] = [
        (
            THEME_CARRIER,
            THEME_RECORD,
            THEME_TEMPLATE,
            &theme_expected,
            "theme",
        ),
        (
            TOKENS_CARRIER,
            TOKENS_RECORD,
            TOKENS_TEMPLATE,
            &tokens_expected,
            "tokens",
        ),
    ];
    for (output_name, record_name, template, expected, label) in checks {
        let output_path = dir.join(output_name);
        let record_path = dir.join(record_name);
        let output = fs::read(&output_path).map_err(|error| {
            CarrierError::Drift(format!(
                "{label} carrier missing at {}: {error}",
                output_path.display()
            ))
        })?;
        let record_text = fs::read_to_string(&record_path).map_err(|error| {
            CarrierError::Drift(format!(
                "{label} record missing at {}: {error}",
                record_path.display()
            ))
        })?;
        let record = CarrierRecord::parse(&record_text)?;
        if record.template.sha256 != sha256_hex(template.as_bytes()) {
            return Err(CarrierError::Drift(format!(
                "{label} carrier record names another template"
            )));
        }
        if record.output.sha256 != sha256_hex(&output) {
            return Err(CarrierError::Drift(format!(
                "{label} carrier record does not match the output digest"
            )));
        }
        pin.validate_palette(palette_bytes)?;
        if output != expected.as_bytes() {
            return Err(CarrierError::Drift(format!(
                "{label} carrier is stale: re-render with write"
            )));
        }
    }
    Ok(())
}

fn palette_path(home: Option<&Path>) -> Option<PathBuf> {
    if let Ok(value) = std::env::var("COLOURWAY_PALETTE")
        && !value.is_empty()
    {
        return Some(PathBuf::from(value));
    }
    home.map(|home| home.join(".config/colourway/palette.json"))
}

/// Run the palette CLI.
pub fn run(args: &[String]) -> i32 {
    let mut mode = None;
    let mut pin_path = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "check" | "write" => {
                mode = Some(args[index].clone());
                index += 1;
            }
            "--pin" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("palette: --pin needs a path");
                    return 2;
                };
                pin_path = Some(PathBuf::from(value));
                index += 2;
            }
            other if other.starts_with("--pin=") => {
                pin_path = Some(PathBuf::from(&other["--pin=".len()..]));
                index += 1;
            }
            "-h" | "--help" => {
                println!("{}", usage());
                return 0;
            }
            other => {
                eprintln!("palette: unexpected argument: {other}");
                eprintln!("{}", usage());
                return 2;
            }
        }
    }
    let Some(mode) = mode else {
        eprintln!("{}", usage());
        return 2;
    };
    let Some(pin_path) = pin_path else {
        eprintln!("palette: --pin is required");
        return 2;
    };
    let pin_text = match fs::read_to_string(&pin_path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("render-failed: {}: {error}", pin_path.display());
            return 2;
        }
    };
    let pin = match PalettePin::parse(&pin_text) {
        Ok(pin) => pin,
        Err(error) => {
            eprintln!("render-failed: {error}");
            return error.exit_code();
        }
    };
    let home = std::env::var("HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let Some(palette_path) = palette_path(home.as_deref()) else {
        eprintln!("render-failed: HOME is not set and COLOURWAY_PALETTE is absent");
        return 2;
    };
    let palette_bytes = match fs::read(&palette_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("render-failed: {}: {error}", palette_path.display());
            return 2;
        }
    };
    let theme = match derive_theme(&pin, &palette_bytes) {
        Ok(theme) => theme,
        Err(error) => {
            eprintln!("palette: {error}");
            return error.exit_code();
        }
    };
    if mode == "write" {
        match write_carriers(&carrier_dir(), &pin, &theme, &palette_bytes) {
            Ok(_) => {
                println!(
                    "wrote palette carriers from revision {}",
                    pin.palette.revision
                );
                0
            }
            Err(error) => {
                eprintln!("palette: {error}");
                error.exit_code()
            }
        }
    } else if !std::env::var(CARRIER_DIR_ENV).is_ok_and(|value| !value.is_empty())
        && theme != Theme::builtin()
    {
        let error =
            CarrierError::Drift("palette tokens differ from the shipped theme tokens".to_string());
        eprintln!("palette: {error}");
        error.exit_code()
    } else {
        match verify_carriers(&carrier_dir(), &pin, &theme, &palette_bytes) {
            Ok(()) => {
                println!(
                    "palette carriers current at revision {}",
                    pin.palette.revision
                );
                0
            }
            Err(error) => {
                eprintln!("palette: {error}");
                error.exit_code()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_theme::{PalettePinInfo, RendererPin, sha256_hex};

    fn builtin_palette_json() -> String {
        serde_json::json!({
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
        })
        .to_string()
    }

    fn pin_for(sha: &str) -> PalettePin {
        PalettePin {
            renderer: RendererPin {
                package: "@tinoy/colourway".to_string(),
                version: "0.1.0".to_string(),
            },
            palette: PalettePinInfo {
                repository: "https://github.com/tinoy1336/dotfiles".to_string(),
                git_ref: "main".to_string(),
                path: ".config/colourway/palette.json".to_string(),
                revision: "2575377".to_string(),
                sha256: sha.to_string(),
            },
        }
    }

    #[test]
    fn current_palette_matches_builtin_theme() {
        let palette = builtin_palette_json();
        let pin = pin_for(&sha256_hex(palette.as_bytes()));
        assert_eq!(
            evaluate_palette(&pin, palette.as_bytes()),
            Ok(Theme::builtin())
        );
    }

    #[test]
    fn mismatched_palette_digest_is_pin_mismatch_exit_one() {
        let pin = pin_for(&sha256_hex(b"other palette"));
        let error = evaluate_palette(&pin, builtin_palette_json().as_bytes()).unwrap_err();
        assert!(matches!(error, CarrierError::PinMismatch(_)));
        assert_eq!(error.exit_code(), 1);
    }

    #[test]
    fn palette_with_other_tokens_is_drift_exit_one() {
        let palette = builtin_palette_json().replace("#8ab5f7", "#ff0000");
        let pin = pin_for(&sha256_hex(palette.as_bytes()));
        let error = evaluate_palette(&pin, palette.as_bytes()).unwrap_err();
        assert!(matches!(error, CarrierError::Drift(_)));
        assert_eq!(error.exit_code(), 1);
    }

    #[test]
    fn unreadable_palette_content_is_render_failure_exit_two() {
        let pin = pin_for(&sha256_hex(b"not json"));
        let error = evaluate_palette(&pin, b"not json").unwrap_err();
        assert!(matches!(error, CarrierError::RenderFailure(_)));
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn palette_path_prefers_colourway_environment() {
        if std::env::var_os("COLOURWAY_PALETTE").is_none() {
            let path = palette_path(Some(Path::new("/tmp/home"))).unwrap();
            assert!(path.ends_with("palette.json"));
            assert_eq!(palette_path(None), None);
        }
    }
}
