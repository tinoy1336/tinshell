//! Shared login and lock wallpaper lookup, publication and awww query parsing.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Query command used before locking to learn the current wallpaper.
pub const AWWW_QUERY_COMMAND: [&str; 2] = ["awww", "query"];

/// Name of the default machine wallpaper under the greeter directory.
pub const DEFAULT_WALLPAPER_FILE: &str = "wallpaper.png";
/// Subdirectory holding per-user keyed wallpapers.
pub const USER_WALLPAPER_DIR: &str = "users";
/// Prefix awww uses before the displayed image path.
pub const AWWW_IMAGE_PREFIX: &str = "currently displaying: image: ";

/// How the wallpaper fills the greeter screen, matching awww's resize modes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WallpaperFit {
    #[default]
    Crop,
    Fit,
    Stretch,
    No,
}

impl WallpaperFit {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "crop" => Some(Self::Crop),
            "fit" => Some(Self::Fit),
            "stretch" => Some(Self::Stretch),
            "no" => Some(Self::No),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Crop => "crop",
            Self::Fit => "fit",
            Self::Stretch => "stretch",
            Self::No => "no",
        }
    }
}

/// One resolved wallpaper image and its fit mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallpaperSource {
    pub path: PathBuf,
    pub fit: WallpaperFit,
}

#[derive(Debug, Serialize, Deserialize)]
struct WallpaperMeta {
    fit: WallpaperFit,
}

/// Keep only safe user-file key characters so usernames cannot escape the
/// per-user wallpaper directory.
pub fn sanitize_user_key(username: &str) -> Option<String> {
    let trimmed = username.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.len() > 64 {
        return None;
    }
    trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
        .then(|| trimmed.to_string())
}

/// Directory holding per-user wallpapers under the greeter directory.
pub fn users_dir(greeter_dir: &Path) -> PathBuf {
    greeter_dir.join(USER_WALLPAPER_DIR)
}

/// Default machine wallpaper used as fallback and by the preview fixture.
pub fn default_wallpaper_path(greeter_dir: &Path) -> PathBuf {
    greeter_dir.join(DEFAULT_WALLPAPER_FILE)
}

pub fn user_wallpaper_path(greeter_dir: &Path, username: &str) -> Option<PathBuf> {
    let key = sanitize_user_key(username)?;
    Some(users_dir(greeter_dir).join(format!("{key}.png")))
}

pub fn user_meta_path(greeter_dir: &Path, username: &str) -> Option<PathBuf> {
    let key = sanitize_user_key(username)?;
    Some(users_dir(greeter_dir).join(format!("{key}.json")))
}

/// Read a user's published fit mode, defaulting to crop when absent.
pub fn read_user_fit(greeter_dir: &Path, username: &str) -> WallpaperFit {
    let Some(path) = user_meta_path(greeter_dir, username) else {
        return WallpaperFit::Crop;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return WallpaperFit::Crop;
    };
    serde_json::from_str::<WallpaperMeta>(&text)
        .map(|meta| meta.fit)
        .unwrap_or_default()
}

/// Resolve a username's wallpaper, falling back to the machine default and
/// then no image.
pub fn resolve_wallpaper(greeter_dir: &Path, username: Option<&str>) -> Option<WallpaperSource> {
    if let Some(username) = username
        && let Some(path) = user_wallpaper_path(greeter_dir, username)
        && path.is_file()
    {
        return Some(WallpaperSource {
            fit: read_user_fit(greeter_dir, username),
            path,
        });
    }
    let fallback = default_wallpaper_path(greeter_dir);
    fallback.is_file().then_some(WallpaperSource {
        path: fallback,
        fit: WallpaperFit::Crop,
    })
}

/// Atomically publish one user's wallpaper and fit sidecar.
pub fn publish_user_wallpaper(
    greeter_dir: &Path,
    username: &str,
    source: &Path,
    fit: Option<WallpaperFit>,
) -> io::Result<PathBuf> {
    let Some(destination) = user_wallpaper_path(greeter_dir, username) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid wallpaper username",
        ));
    };
    let Some(meta_path) = user_meta_path(greeter_dir, username) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid wallpaper username",
        ));
    };
    let bytes = std::fs::read(source)?;
    tinshell_fs::write_atomic_with_mode(&destination, &bytes, 0o644)?;
    let fit = fit.unwrap_or_else(|| read_user_fit(greeter_dir, username));
    let meta = serde_json::to_vec(&WallpaperMeta { fit })
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    tinshell_fs::write_atomic_with_mode(&meta_path, &meta, 0o644)?;
    Ok(destination)
}

/// Remove one user's published wallpaper and fit sidecar.
pub fn clear_user_wallpaper(greeter_dir: &Path, username: &str) {
    if let Some(path) = user_wallpaper_path(greeter_dir, username) {
        let _ = std::fs::remove_file(path);
    }
    if let Some(path) = user_meta_path(greeter_dir, username) {
        let _ = std::fs::remove_file(path);
    }
}

/// Parse the currently displayed image from `awww query` output. The image
/// path follows the prefix on an output line that starts with output metadata.
pub fn parse_awww_wallpaper(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|line| {
        let (_, rest) = line.split_once(AWWW_IMAGE_PREFIX)?;
        let path = rest.trim();
        (!path.is_empty()).then(|| path.to_string())
    })
}

/// Run the awww query through an injected command runner and parse its path.
pub fn query_awww_wallpaper_with(
    runner: &mut dyn FnMut(&[&str]) -> Option<String>,
) -> Option<String> {
    let output = runner(&AWWW_QUERY_COMMAND)?;
    parse_awww_wallpaper(&output)
}

/// Best-effort wallpaper query bounded to two seconds.
pub fn query_awww_wallpaper() -> Option<String> {
    let output = tinshell_applets::domains::fs::run_bounded(
        AWWW_QUERY_COMMAND[0],
        &AWWW_QUERY_COMMAND[1..],
        2000,
    )
    .ok()?;
    if !output.success {
        return None;
    }
    parse_awww_wallpaper(&output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-greeter-wallpaper-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn awww_query_parses_output_metadata_prefix_and_multiple_outputs() {
        let real = ": eDP-1: 1440x900, scale: 2, currently displaying: image: /tmp/wall one.png\n";
        assert_eq!(
            parse_awww_wallpaper(real).as_deref(),
            Some("/tmp/wall one.png")
        );
        let multi = "output: DP-1\n: HDMI-A-1: 1920x1080, scale: 1, currently displaying: image: /tmp/second.png\n";
        assert_eq!(
            parse_awww_wallpaper(multi).as_deref(),
            Some("/tmp/second.png")
        );
        assert_eq!(parse_awww_wallpaper("output: DP-1\n"), None);
        assert_eq!(
            parse_awww_wallpaper(": eDP-1: 1x1, currently displaying: image: \n"),
            None
        );
        let queried = query_awww_wallpaper_with(&mut |argv| {
            assert_eq!(argv, ["awww", "query"]);
            Some(real.into())
        });
        assert_eq!(queried.as_deref(), Some("/tmp/wall one.png"));
    }

    #[test]
    fn username_and_fit_resolution_falls_back_to_default_then_none() {
        assert_eq!(sanitize_user_key("tinoy").as_deref(), Some("tinoy"));
        assert_eq!(sanitize_user_key("a-b_c.1").as_deref(), Some("a-b_c.1"));
        assert_eq!(sanitize_user_key("../x"), None);
        assert_eq!(sanitize_user_key(""), None);
        let dir = scratch("resolve");
        assert!(resolve_wallpaper(&dir, Some("tinoy")).is_none());
        let default = default_wallpaper_path(&dir);
        std::fs::write(&default, b"default").unwrap();
        let source = resolve_wallpaper(&dir, Some("tinoy")).unwrap();
        assert_eq!(source.path, default);
        assert_eq!(source.fit, WallpaperFit::Crop);
        let user = dir.join("users").join("tinoy.png");
        std::fs::create_dir_all(user.parent().unwrap()).unwrap();
        std::fs::write(&user, b"user").unwrap();
        std::fs::write(dir.join("users").join("tinoy.json"), br#"{"fit":"fit"}"#).unwrap();
        let source = resolve_wallpaper(&dir, Some("tinoy")).unwrap();
        assert_eq!(source.path, user);
        assert_eq!(source.fit, WallpaperFit::Fit);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn publish_and_clear_write_atomic_user_files_and_metadata() {
        let dir = scratch("publish");
        let source = dir.join("source.png");
        std::fs::write(&source, b"image-bytes").unwrap();
        let published =
            publish_user_wallpaper(&dir, "tinoy", &source, Some(WallpaperFit::Stretch)).unwrap();
        assert_eq!(published, dir.join("users").join("tinoy.png"));
        assert_eq!(std::fs::read(&published).unwrap(), b"image-bytes");
        assert_eq!(read_user_fit(&dir, "tinoy"), WallpaperFit::Stretch);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(&published).unwrap();
            assert_eq!(meta.permissions().mode() & 0o777, 0o644);
            let sidecar = std::fs::metadata(dir.join("users").join("tinoy.json")).unwrap();
            assert_eq!(sidecar.permissions().mode() & 0o777, 0o644);
        }
        std::fs::write(&source, b"bytes2").unwrap();
        publish_user_wallpaper(&dir, "tinoy", &source, None).unwrap();
        assert_eq!(read_user_fit(&dir, "tinoy"), WallpaperFit::Stretch);
        clear_user_wallpaper(&dir, "tinoy");
        assert!(!published.exists());
        assert!(!dir.join("users").join("tinoy.json").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
