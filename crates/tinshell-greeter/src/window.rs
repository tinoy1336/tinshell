//! Greeter window descriptors: login layer window, lock windows and the
//! preview window.

use tinshell_paths::{Deployment, Paths};
use tinshell_window::{
    Anchors, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, SessionLockSpec,
    WindowIdentity, WindowSizeRules, WindowSpec,
};

/// Production greeter app id.
pub const GREETER_APP_ID: &str = "io.Astal.greeter";
/// Preview window title.
pub const PREVIEW_TITLE: &str = "tinshell greeter (preview)";
/// Deployed greeter wallpaper file name.
pub const WALLPAPER_FILE_NAME: &str = "wallpaper.png";

/// Resolved app id for the deployment.
pub fn greeter_app_id(identity: &WindowIdentity) -> String {
    match identity.deployment() {
        Deployment::Production => GREETER_APP_ID.to_string(),
        Deployment::Development => format!("{GREETER_APP_ID}.v2dev.{}", identity.instance()),
    }
}

/// Deployed wallpaper path under the greeter directory.
pub fn greeter_wallpaper_path(paths: &Paths) -> std::path::PathBuf {
    paths.greeter_dir.join(WALLPAPER_FILE_NAME)
}

/// Fullscreen layer window for the login screen.
pub fn login_window_spec(identity: &WindowIdentity) -> WindowSpec {
    login_window_spec_with_blur(identity, tinshell_window::InputRegion::new())
}

/// Login window with the strip's pill-shaped blur region, matching the dock
/// layer's per-pill frost instead of blurring the whole transparent surface.
pub fn login_window_spec_with_blur(
    identity: &WindowIdentity,
    blur_region: tinshell_window::InputRegion,
) -> WindowSpec {
    let namespace = identity.layer_namespace(LayerNamespace::Greeter);
    let spec = LayerSurfaceSpec::new(namespace, Layer::Overlay)
        .anchors(Anchors::FULLSCREEN)
        .keyboard(KeyboardInteractivity::Exclusive)
        .exclusive_zone(-1)
        .blur_region(blur_region);
    WindowSpec::layer(spec)
}

/// Session-lock descriptor for one output.
pub fn lock_window_spec(identity: &WindowIdentity, outputs: Vec<String>) -> WindowSpec {
    WindowSpec::session_lock(SessionLockSpec {
        app_id: greeter_app_id(identity),
        outputs,
    })
}

/// Session-lock descriptors, one per output in the given order.
pub fn lock_window_specs(identity: &WindowIdentity, outputs: &[String]) -> Vec<WindowSpec> {
    outputs
        .iter()
        .map(|output| lock_window_spec(identity, vec![output.clone()]))
        .collect()
}

/// Plain XDG window for preview mode.
pub fn preview_window_spec(identity: &WindowIdentity, width: f64, height: f64) -> WindowSpec {
    WindowSpec::xdg(
        greeter_app_id(identity),
        PREVIEW_TITLE,
        WindowSizeRules::pinned(
            width.round().max(1.0) as u32,
            height.round().max(1.0) as u32,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_paths::MapEnv;
    use tinshell_window::WindowKind;

    #[test]
    fn login_layer_uses_greeter_namespace_overlay_and_exclusive_keyboard() {
        let spec = login_window_spec(&WindowIdentity::production());
        match spec.kind {
            WindowKind::Layer(layer) => {
                assert_eq!(layer.namespace, "greeter");
                assert_eq!(layer.layer, Layer::Overlay);
                assert_eq!(layer.anchors, Anchors::FULLSCREEN);
                assert_eq!(layer.keyboard, KeyboardInteractivity::Exclusive);
                assert_eq!(layer.exclusive_zone, -1);
            }
            other => panic!("expected layer window, got {other:?}"),
        }
        let dev = login_window_spec(&WindowIdentity::development("greeter"));
        match dev.kind {
            WindowKind::Layer(layer) => assert!(layer.namespace.starts_with("tinshell-v2-dev-")),
            other => panic!("expected layer window, got {other:?}"),
        }
    }

    #[test]
    fn lock_and_preview_descriptors_use_greeter_app_id() {
        let lock = lock_window_spec(&WindowIdentity::production(), vec!["DP-1".into()]);
        assert_eq!(
            lock.kind,
            WindowKind::SessionLock(SessionLockSpec {
                app_id: "io.Astal.greeter".into(),
                outputs: vec!["DP-1".into()],
            })
        );
        let specs = lock_window_specs(
            &WindowIdentity::development("lockdev"),
            &["DP-1".into(), "HDMI-A-1".into()],
        );
        assert_eq!(specs.len(), 2);
        match &specs[1].kind {
            WindowKind::SessionLock(lock) => {
                assert_eq!(lock.app_id, "io.Astal.greeter.v2dev.lockdev");
                assert_eq!(lock.outputs, vec!["HDMI-A-1".to_string()]);
            }
            other => panic!("expected session lock, got {other:?}"),
        }
        let preview = preview_window_spec(&WindowIdentity::development("preview"), 440.0, 600.0);
        match preview.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.greeter.v2dev.preview");
                assert_eq!(title, PREVIEW_TITLE);
                assert_eq!(size.resolve(None, None), (440, 600));
            }
            other => panic!("expected xdg window, got {other:?}"),
        }
    }

    #[test]
    fn wallpaper_path_uses_greeter_directory() {
        let dir =
            std::env::temp_dir().join(format!("tinshell-greeter-window-{}", std::process::id()));
        let env = MapEnv::new()
            .with("HOME", dir.join("home").to_string_lossy())
            .with("XDG_CONFIG_HOME", dir.join("config").to_string_lossy())
            .with("XDG_STATE_HOME", dir.join("state").to_string_lossy())
            .with("XDG_DATA_HOME", dir.join("data").to_string_lossy())
            .with("XDG_CACHE_HOME", dir.join("cache").to_string_lossy())
            .with("XDG_RUNTIME_DIR", dir.join("runtime").to_string_lossy())
            .with("TINSHELL_DEV", "1")
            .with("TINSHELL_VAR_DIR", dir.join("var").to_string_lossy())
            .with("TINSHELL_RUN_DIR", dir.join("run").to_string_lossy())
            .with(
                "TINSHELL_GREETER_DIR",
                dir.join("greeter").to_string_lossy(),
            )
            .with("TINSHELL_SPLASH_DIR", dir.join("splash").to_string_lossy())
            .with(
                "TINSHELL_CRASH_LOG",
                dir.join("crash.log").to_string_lossy(),
            );
        let paths = Paths::resolve(&env).unwrap();
        assert_eq!(
            greeter_wallpaper_path(&paths),
            dir.join("greeter").join("wallpaper.png")
        );
    }
}
