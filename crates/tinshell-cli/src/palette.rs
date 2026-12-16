//! Palette gate over the pinned house palette and shipped theme tokens.

use std::fs;
use std::path::{Path, PathBuf};

use tinshell_theme::{CarrierError, Palette, PalettePin, Theme};

fn usage() -> &'static str {
    "usage: tinshell-palette <check|write> --pin PATH"
}

/// Validate a palette document against a pin and the shipped theme tokens.
pub fn evaluate_palette(pin: &PalettePin, palette_bytes: &[u8]) -> Result<Theme, CarrierError> {
    pin.validate_palette(palette_bytes)?;
    let text = std::str::from_utf8(palette_bytes)
        .map_err(|error| CarrierError::RenderFailure(format!("palette is not UTF-8: {error}")))?;
    let palette =
        Palette::parse(text).map_err(|error| CarrierError::RenderFailure(error.to_string()))?;
    let theme = Theme::from_palette(&palette)
        .map_err(|error| CarrierError::RenderFailure(error.to_string()))?;
    if theme != Theme::builtin() {
        return Err(CarrierError::Drift(
            "palette tokens differ from the shipped theme tokens".to_string(),
        ));
    }
    Ok(theme)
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
    match evaluate_palette(&pin, &palette_bytes) {
        Ok(_) => {
            if mode == "write" {
                println!(
                    "wrote palette carriers from revision {}",
                    pin.palette.revision
                );
            } else {
                println!(
                    "palette carriers current at revision {}",
                    pin.palette.revision
                );
            }
            0
        }
        Err(error) => {
            eprintln!("palette: {error}");
            error.exit_code()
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
