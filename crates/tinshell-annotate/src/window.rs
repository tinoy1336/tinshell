//! Editor window descriptor, target resolution and path expansion.

use std::path::{Component, Path, PathBuf};

use tinshell_window::{WindowAppId, WindowIdentity, WindowSizeRules, WindowSpec};

/// Down-right step between cascaded editor windows in logical pixels.
pub const CASCADE_STEP: f64 = 30.0;

/// One editor window's image path and configured map size.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotateWindowSpec {
    pub image_path: String,
    pub width: f64,
    pub height: f64,
}

impl AnnotateWindowSpec {
    pub fn new(image_path: impl Into<String>, width: f64, height: f64) -> Self {
        Self {
            image_path: image_path.into(),
            width,
            height,
        }
    }

    pub fn window_spec(&self, identity: &WindowIdentity) -> WindowSpec {
        WindowSpec::xdg(
            identity.app_id(WindowAppId::Annotate),
            "annotate",
            WindowSizeRules::pinned(
                self.width.round().max(1.0) as u32,
                self.height.round().max(1.0) as u32,
            ),
        )
    }
}

/// Expand a typed path: trim, empty means the home directory, a leading tilde
/// maps to home, and relative paths resolve against the working directory.
pub fn expand_path(input: &str, home: &Path, cwd: &Path) -> PathBuf {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return normalize(home);
    }
    if let Some(rest) = trimmed.strip_prefix('~') {
        let joined = format!("{}{rest}", home.display());
        return normalize(Path::new(&joined));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        normalize(path)
    } else {
        normalize(&cwd.join(path))
    }
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// Resolve a request's image path and return the refusal reason when it is not
/// a decodable still image file.
pub fn resolve_target(target: &str, home: &Path, cwd: &Path) -> Result<PathBuf, String> {
    let path = expand_path(target, home, cwd);
    let display = path.display();
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("no such file or directory: {display}"));
        }
        Err(error) => return Err(format!("cannot read {display}: {error}")),
    };
    if metadata.is_dir() {
        return Err(format!("is a directory: {display}"));
    }
    if !metadata.is_file() {
        return Err(format!("not a regular file: {display}"));
    }
    let text = path.to_string_lossy();
    if !tinshell_media::is_still_image(&text) {
        return Err(format!("not a still image: {display}"));
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ShortTempDir;
    use tinshell_window::WindowKind;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-annotate-window-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn window_uses_annotate_app_id_and_pinned_size() {
        let window = AnnotateWindowSpec::new("/tmp/shot.png", 630.0, 450.0);
        let spec = window.window_spec(&WindowIdentity::production());
        match spec.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.annotate");
                assert_eq!(title, "annotate");
                assert_eq!(size.resolve(None, None), (630, 450));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
        let dev = AnnotateWindowSpec::new("/tmp/shot.png", 630.0, 450.0)
            .window_spec(&WindowIdentity::development("annotate"));
        match dev.kind {
            WindowKind::Xdg { app_id, .. } => {
                assert_eq!(app_id, "io.Astal.annotate.v2dev.annotate");
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
    }

    #[test]
    fn expand_path_trims_tilde_and_normalizes_relative_segments() {
        let home = Path::new("/tmp/tester");
        let cwd = Path::new("/work/dir");
        assert_eq!(expand_path("  ", home, cwd), PathBuf::from("/tmp/tester"));
        assert_eq!(expand_path("~", home, cwd), PathBuf::from("/tmp/tester"));
        assert_eq!(
            expand_path("~/shots/a.png", home, cwd),
            PathBuf::from("/tmp/tester/shots/a.png")
        );
        assert_eq!(
            expand_path("shot.png", home, cwd),
            PathBuf::from("/work/dir/shot.png")
        );
        assert_eq!(
            expand_path("../shots/./a.png", home, cwd),
            PathBuf::from("/work/shots/a.png")
        );
        assert_eq!(
            expand_path("/tmp//a/../b.png", home, cwd),
            PathBuf::from("/tmp/b.png")
        );
    }

    #[test]
    fn resolve_target_refuses_missing_directory_special_and_non_image_paths() {
        let dir = scratch("target");
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let missing = dir.join("missing.png");
        assert_eq!(
            resolve_target(&missing.to_string_lossy(), &home, &dir).unwrap_err(),
            format!("no such file or directory: {}", missing.display())
        );
        let folder = dir.join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            resolve_target(&folder.to_string_lossy(), &home, &dir).unwrap_err(),
            format!("is a directory: {}", folder.display())
        );
        let text = dir.join("notes.txt");
        std::fs::write(&text, "hello").unwrap();
        assert_eq!(
            resolve_target(&text.to_string_lossy(), &home, &dir).unwrap_err(),
            format!("not a still image: {}", text.display())
        );
        let png = dir.join("shot.png");
        std::fs::write(&png, b"fixture").unwrap();
        assert_eq!(resolve_target("shot.png", &home, &dir), Ok(png));
        #[cfg(unix)]
        {
            use std::os::unix::net::UnixListener;
            let sockets = ShortTempDir::new("window-target");
            let socket_path = sockets.join("sock.png");
            let _listener = UnixListener::bind(&socket_path).unwrap();
            assert_eq!(
                resolve_target(&socket_path.to_string_lossy(), &home, &dir).unwrap_err(),
                format!("not a regular file: {}", socket_path.display())
            );
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
