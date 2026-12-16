//! Clipboard app state, capture gate and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::capture::{
    CaptureBackend, CaptureClock, CaptureMachine, CaptureOutcome, CaptureSettings, LiveCapture,
};
use crate::commands;
use crate::config;
use crate::picker::PickerState;
use crate::store::ClipboardStore;
use crate::style::ClipboardStyle;
use crate::thumbs::ThumbnailStore;

/// One clipboard instance: config, store, capture loop and picker state.
pub struct ClipboardApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub store: ClipboardStore,
    pub thumbs: ThumbnailStore,
    pub picker: PickerState,
    pub capture: CaptureMachine,
    pub live_capture: Option<LiveCapture>,
    pub capture_enabled: bool,
}

impl ClipboardApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "clipboard accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let capture_enabled = config
            .get("capture")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(true);
        let store = ClipboardStore::new(&env.paths.clipboard_dir);
        let thumbs = ThumbnailStore::new(store.clone());
        Ok(Self {
            store,
            config,
            picker: PickerState::new(),
            capture: CaptureMachine::new(),
            live_capture: None,
            thumbs,
            env,
            capture_enabled,
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("clipboard");
        commands::register(&mut registry);
        register_config_commands(&mut registry, false);
        registry
    }

    /// Live config values read by capture at the moment of each probe.
    pub fn capture_settings(&self) -> CaptureSettings {
        let style = ClipboardStyle::from_config(&self.config);
        CaptureSettings {
            persist_images: style.persist_images,
            max_entries: style.max_entries,
        }
    }

    /// Rebuild picker rows from the store and drop textures for removed ids.
    pub fn refresh_picker(&mut self, preferred: Option<isize>) {
        let store = self.store.clone();
        self.picker.refresh_rows(&store, preferred);
        let live_ids: Vec<String> = self.store.all().into_iter().map(|entry| entry.id).collect();
        self.thumbs.prune_textures(&live_ids);
    }

    /// Run one capture probe through an injected backend. Tests use stubs; the
    /// live watcher calls the same machine through [`LiveCapture`].
    pub fn probe_capture(
        &mut self,
        backend: &mut dyn CaptureBackend,
        clock: CaptureClock,
        id: &str,
    ) -> CaptureOutcome {
        let settings = self.capture_settings();
        self.capture
            .handle_watch(backend, &self.store, settings, clock, id)
    }

    /// Start the live capture backend when `capture` was enabled at mount.
    /// Returns the orphan image count removed by the start-time sweep.
    pub fn start_capture(&mut self, clock: CaptureClock) -> usize {
        if !self.capture_enabled {
            return 0;
        }
        let capture = self.live_capture.get_or_insert_with(LiveCapture::new);
        capture.start(&self.store, clock)
    }

    /// Drain live watcher lines and respawn a dead watcher. Hosts call this
    /// from their event loop tick.
    pub fn poll_capture(&mut self, clock: CaptureClock) {
        let settings = self.capture_settings();
        if let Some(capture) = self.live_capture.as_mut() {
            capture.poll(&self.store, settings, clock);
        }
    }

    /// Build at most one missing thumbnail for image rows.
    pub fn backfill_step(&mut self) -> Option<String> {
        let entries = self.store.all();
        self.thumbs.backfill_step(&entries)
    }
}

impl ConfigApp for ClipboardApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::CaptureBackend;
    use crate::store::{ClipboardEntry, ImageExt};
    use tinshell_paths::{MapEnv, Paths};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinshell-clipboard-app-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn app_at(dir: &std::path::Path) -> ClipboardApp {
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
        ClipboardApp::mount(
            tinshell_app::AppEnv {
                identity: tinshell_app::AppIdentity::development("clipboard", "clipboard"),
                paths,
            },
            &[],
        )
        .unwrap()
    }

    struct Stub {
        text: Option<String>,
    }

    impl CaptureBackend for Stub {
        fn list_types(&mut self) -> Vec<String> {
            vec!["text/plain".to_string()]
        }

        fn read_text(&mut self) -> Option<String> {
            self.text.clone()
        }

        fn read_image(&mut self, _kind: ImageExt) -> Option<Vec<u8>> {
            None
        }

        fn claim_text(&mut self, _text: &str) {}

        fn claim_image(&mut self, _bytes: &[u8], _kind: ImageExt) {}
    }

    #[test]
    fn mount_rejects_startup_arguments_and_reads_capture_gate() {
        let dir = scratch("mount");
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
        let app_env = tinshell_app::AppEnv {
            identity: tinshell_app::AppIdentity::development("clipboard", "clipboard"),
            paths,
        };
        assert!(ClipboardApp::mount(app_env.clone(), &["extra".into()]).is_err());
        let app = ClipboardApp::mount(app_env, &[]).unwrap();
        assert!(app.capture_enabled);
        assert!(app.capture_settings().persist_images);
        assert_eq!(app.capture_settings().max_entries, 100);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn probe_capture_updates_store_and_capture_state() {
        let dir = scratch("probe");
        let mut app = app_at(&dir);
        let clock = CaptureClock {
            monotonic_us: 1_000_000,
            epoch_ms: 5000,
        };
        app.capture.start(&app.store, clock);
        let mut stub = Stub {
            text: Some("fixture".to_string()),
        };
        let outcome = app.probe_capture(&mut stub, clock, "id1");
        assert!(matches!(outcome, CaptureOutcome::Captured { .. }));
        assert_eq!(app.store.all()[0].text.as_deref(), Some("fixture"));
        assert!(app.capture.last_event().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backfill_step_builds_one_thumbnail_and_refresh_prunes() {
        let dir = scratch("backfill");
        let mut app = app_at(&dir);
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, 120, 60).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            let canvas = tinshell_draw::Canvas::new(&cr);
            canvas.fill_rect(
                tinshell_draw::Rect::new(0.0, 0.0, 120.0, 60.0),
                tinshell_draw::Paint::from_rgb8(10, 20, 30, 1.0),
            );
        }
        let mut bytes = Vec::new();
        surface.write_to_png(&mut bytes).unwrap();
        assert!(app.store.save_image("img1", &bytes, ImageExt::Png));
        assert!(
            app.store
                .append(
                    ClipboardEntry::image("img1", 1, ImageExt::Png, Some("h".into())),
                    10
                )
                .ok
        );
        assert_eq!(app.backfill_step(), Some("img1".to_string()));
        assert!(app.thumbs.has_thumb("img1"));
        assert!(app.backfill_step().is_none());
        app.refresh_picker(None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
