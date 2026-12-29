//! FileChooser request lifecycle and deferred replies.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use tinshell_paths::Paths;
use tinshell_services::ServiceNames;

use crate::chooser::{ChooserMode, ChooserOptions};
use crate::config::PortalSettings;
use crate::dbus::DbusValue;
use crate::state::PortalState;
use crate::window::ChooserWindow;

/// Backend error reported through the connection layer.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("request failed: {0}")]
    Failed(String),
}

/// Notifier callback that wakes the host event loop.
pub type WakeNotifier = Arc<dyn Fn() + Send + Sync>;
/// Compositor focus callback for duplicate chooser requests.
pub type FocusHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Parent window and title supplied by one portal request.
pub struct RequestWindow {
    pub parent_window: String,
    pub title: String,
}

/// Destination and serial of one D-Bus method call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyTarget {
    pub destination: String,
    pub reply_serial: u32,
}

/// One queued method reply to send on the bus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedReply {
    pub destination: String,
    pub reply_serial: u32,
    pub code: u32,
    pub uris: Option<Vec<String>>,
}

/// One active FileChooser method call.
pub struct ActiveRequest {
    pub mode: ChooserMode,
    pub handle: String,
    pub app_id: String,
    pub parent_window: String,
    pub destination: String,
    pub reply_serial: u32,
    pub window: ChooserWindow,
}

/// Active requests and queued replies for the portal backend.
pub struct PortalBackend {
    names: ServiceNames,
    paths: Paths,
    active: BTreeMap<String, ActiveRequest>,
    replies: Vec<QueuedReply>,
    preview_wake: Arc<Mutex<Option<WakeNotifier>>>,
    focus_hook: Option<FocusHook>,
    state: PortalState,
}

impl PortalBackend {
    /// Create a backend for one resolved environment.
    pub fn new(names: ServiceNames, paths: Paths) -> Self {
        let state = PortalState::for_paths(&paths);
        Self {
            names,
            paths,
            active: BTreeMap::new(),
            replies: Vec::new(),
            preview_wake: Arc::new(Mutex::new(None)),
            focus_hook: None,
            state,
        }
    }

    /// Replace the compositor focus callback used when a duplicate chooser
    /// request targets an already open shell window.
    pub fn set_focus_hook(&mut self, hook: FocusHook) {
        self.focus_hook = Some(hook);
    }

    /// Wake the host when the shared preview store changes.
    pub fn attach_preview_wake(&mut self, notifier: WakeNotifier) {
        *self.preview_wake.lock().expect("preview wake lock") = Some(Arc::clone(&notifier));
        for request in self.active.values() {
            let notifier = Arc::clone(&notifier);
            request.window.preview_store.subscribe(move |_| notifier());
        }
    }

    fn subscribe_preview_wake(&self, window: &ChooserWindow) {
        let notifier = self.preview_wake.lock().expect("preview wake lock").clone();
        if let Some(notifier) = notifier {
            window.preview_store.subscribe(move |_| notifier());
        }
    }

    pub fn names(&self) -> &ServiceNames {
        &self.names
    }

    /// Read the current config for a new dialog, so a reload takes effect
    /// without restarting the backend.
    pub fn settings(&self) -> PortalSettings {
        PortalSettings::from_store(&crate::config::open(&self.paths))
    }

    pub fn paths(&self) -> &Paths {
        &self.paths
    }

    pub fn active_handles(&self) -> Vec<String> {
        self.active.keys().cloned().collect()
    }

    pub fn has_active_handles(&self) -> bool {
        !self.active.is_empty()
    }

    pub fn request(&self, handle: &str) -> Option<&ActiveRequest> {
        self.active.get(handle)
    }

    pub fn window(&self, handle: &str) -> Option<&ChooserWindow> {
        self.active.get(handle).map(|request| &request.window)
    }

    pub fn window_mut(&mut self, handle: &str) -> Option<&mut ChooserWindow> {
        self.active
            .get_mut(handle)
            .map(|request| &mut request.window)
    }

    /// Start one FileChooser request. A duplicate or invalid handle answers
    /// code 2 immediately, like a failed Request object registration.
    pub fn start_request(
        &mut self,
        mode: ChooserMode,
        handle: String,
        app_id: String,
        window_info: RequestWindow,
        options: &BTreeMap<String, DbusValue>,
        target: ReplyTarget,
    ) -> Result<(), BackendError> {
        let RequestWindow {
            parent_window,
            title,
        } = window_info;
        let ReplyTarget {
            destination,
            reply_serial,
        } = target;
        if !valid_object_path(&handle) || self.active.contains_key(&handle) {
            self.replies.push(QueuedReply {
                destination,
                reply_serial,
                code: 2,
                uris: None,
            });
            return Ok(());
        }
        if let Some(existing) = self
            .active
            .values()
            .find(|request| request.app_id == app_id && request.parent_window == parent_window)
        {
            if let Some(hook) = &self.focus_hook {
                hook(existing.window.title());
            }
            self.replies.push(QueuedReply {
                destination,
                reply_serial,
                code: 2,
                uris: None,
            });
            return Ok(());
        }
        let mut parsed = match ChooserOptions::parse(mode, options) {
            Ok(parsed) => parsed,
            Err(_) => {
                self.replies.push(QueuedReply {
                    destination,
                    reply_serial,
                    code: 2,
                    uris: None,
                });
                return Ok(());
            }
        };
        if !title.is_empty() {
            parsed.title = title;
        }
        let mut window = ChooserWindow::new(mode, parsed, self.settings(), &self.paths);
        window.column_widths = self.state.column_widths();
        self.subscribe_preview_wake(&window);
        self.active.insert(
            handle.clone(),
            ActiveRequest {
                mode,
                handle,
                app_id,
                parent_window,
                destination,
                reply_serial,
                window,
            },
        );
        Ok(())
    }

    /// Answer a `Close()` call by cancelling the matching dialog.
    pub fn close_handle(&mut self, handle: &str) -> bool {
        let Some(request) = self.active.get_mut(handle) else {
            return false;
        };
        if request.window.response().is_none() {
            request.window.close();
        }
        self.sync_handle(handle);
        true
    }

    /// Run the accept action and queue any reply it produced.
    pub fn accept(&mut self, handle: &str) -> bool {
        let Some(request) = self.active.get_mut(handle) else {
            return false;
        };
        let _ = request.window.try_accept();
        self.sync_handle(handle);
        true
    }

    /// Queue a reply if the window has responded, and remove the request.
    pub fn sync_handle(&mut self, handle: &str) {
        let Some(request) = self.active.get(handle) else {
            return;
        };
        let Some(response) = request.window.response() else {
            return;
        };
        let reply = QueuedReply {
            destination: request.destination.clone(),
            reply_serial: request.reply_serial,
            code: response.code,
            uris: (response.code == 0).then(|| response.uris.clone()),
        };
        self.active.remove(handle);
        self.replies.push(reply);
    }

    /// Persist the window's current listing column widths.
    pub fn persist_column_widths(&mut self, handle: &str) -> bool {
        let Some(widths) = self.window(handle).map(|window| window.column_widths) else {
            return false;
        };
        self.state.set_column_widths(widths)
    }

    /// Destroy a dialog through the teardown backstop.
    pub fn destroy_window(&mut self, handle: &str) -> bool {
        let Some(request) = self.active.get_mut(handle) else {
            return false;
        };
        request.window.destroy();
        self.sync_handle(handle);
        true
    }

    /// Remove queued replies for transmission.
    pub fn take_replies(&mut self) -> Vec<QueuedReply> {
        std::mem::take(&mut self.replies)
    }
}

fn valid_object_path(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    if rest.is_empty() || rest.ends_with('/') {
        return false;
    }
    rest.split('/').all(|segment| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn backend(name: &str) -> (PortalBackend, std::path::PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tinshell-portal-request-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let paths = Paths::resolve(
            &tinshell_paths::MapEnv::new()
                .with("HOME", home.to_string_lossy())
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
                ),
        )
        .unwrap();
        (
            PortalBackend::new(ServiceNames::development("portal"), paths),
            dir,
        )
    }

    fn options(folder: &str) -> BTreeMap<String, DbusValue> {
        let mut map = BTreeMap::new();
        map.insert(
            "current_folder".to_string(),
            DbusValue::Array(folder.bytes().map(DbusValue::Byte).collect()),
        );
        map
    }

    const HANDLE: &str = "/org/freedesktop/portal/desktop/request/1_2/token";

    #[test]
    fn request_is_deferred_until_accept_and_replies_once() {
        let (mut backend, dir) = backend("deferred");
        let home = backend.paths().home.to_string_lossy().into_owned();
        std::fs::write(backend.paths().home.join("pick.txt"), b"x").unwrap();
        backend
            .start_request(
                ChooserMode::OpenFile,
                HANDLE.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: "".to_string(),

                    title: "Pick a file".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 41,
                },
            )
            .unwrap();
        assert!(backend.take_replies().is_empty());
        assert_eq!(backend.active_handles(), vec![HANDLE.to_string()]);
        let request = backend.request(HANDLE).unwrap();
        assert_eq!(request.app_id, "app");
        assert_eq!(request.destination, ":1.9");
        assert_eq!(request.reply_serial, 41);
        assert_eq!(request.window.title(), "Pick a file");

        {
            let window = backend.window_mut(HANDLE).unwrap();
            let index = window
                .visible_entries()
                .iter()
                .position(|entry| entry.name == "pick.txt")
                .unwrap();
            window.select_row(index, false, false);
        }
        backend.accept(HANDLE);
        let replies = backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].destination, ":1.9");
        assert_eq!(replies[0].reply_serial, 41);
        assert_eq!(replies[0].code, 0);
        assert!(replies[0].uris.as_ref().unwrap()[0].ends_with("/pick.txt"));
        assert!(backend.active_handles().is_empty());
        // A late second accept has no request to answer.
        assert!(!backend.accept(HANDLE));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn close_cancels_with_code_one_and_unknown_close_is_ignored() {
        let (mut backend, dir) = backend("close");
        let home = backend.paths().home.to_string_lossy().into_owned();
        backend
            .start_request(
                ChooserMode::OpenFile,
                HANDLE.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: "".to_string(),

                    title: "".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.7".to_string(),
                    reply_serial: 12,
                },
            )
            .unwrap();
        assert!(backend.close_handle(HANDLE));
        let replies = backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].code, 1);
        assert!(replies[0].uris.is_none());
        assert!(backend.active_handles().is_empty());
        assert!(!backend.close_handle("/unknown"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_and_malformed_handles_answer_code_two() {
        let (mut backend, dir) = backend("duplicate");
        let home = backend.paths().home.to_string_lossy().into_owned();
        for handle in [HANDLE, "not-a-path", "/bad//path"] {
            backend
                .start_request(
                    ChooserMode::OpenFile,
                    handle.to_string(),
                    "app".to_string(),
                    crate::request::RequestWindow {
                        parent_window: "".to_string(),

                        title: "".to_string(),
                    },
                    &options(&home),
                    ReplyTarget {
                        destination: ":1.3".to_string(),
                        reply_serial: 5,
                    },
                )
                .unwrap();
        }
        let replies = backend.take_replies();
        assert_eq!(replies.len(), 2);
        assert!(
            replies
                .iter()
                .all(|reply| reply.code == 2 && reply.uris.is_none())
        );
        // A duplicate active handle also answers code 2 and leaves the first one.
        backend
            .start_request(
                ChooserMode::SaveFile,
                HANDLE.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: "".to_string(),

                    title: "".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.3".to_string(),
                    reply_serial: 6,
                },
            )
            .unwrap();
        let replies = backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].code, 2);
        assert_eq!(backend.active_handles().len(), 1);
        backend.close_handle(HANDLE);
        assert_eq!(backend.take_replies()[0].code, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn new_dialogs_read_the_live_config() {
        let (mut backend, dir) = backend("settings");
        let config_file = backend.paths().config_file("portal");
        std::fs::create_dir_all(config_file.parent().unwrap()).unwrap();
        std::fs::write(&config_file, r#"{"window":{"defaultWidth":700}}"#).unwrap();
        let home = backend.paths().home.to_string_lossy().into_owned();
        let handle = "/org/freedesktop/portal/desktop/request/1_2/token_cfg";
        backend
            .start_request(
                ChooserMode::OpenFile,
                handle.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: "".to_string(),

                    title: "".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.1".to_string(),
                    reply_serial: 2,
                },
            )
            .unwrap();
        let window = backend.window(handle).unwrap();
        assert_eq!(window.settings.window.default_width, 700.0);
        assert_eq!(window.settings.window.default_height, 420.0);
        let rendered = crate::render::ChooserLayout::compute(window);
        assert_eq!(rendered.surface.width, 700.0);
        backend.close_handle(handle);
        let _ = backend.take_replies();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn title_argument_overrides_options_and_destroy_answers_code_two() {
        let (mut backend, dir) = backend("title");
        let home = backend.paths().home.to_string_lossy().into_owned();
        let mut opts = options(&home);
        opts.insert(
            "title".to_string(),
            DbusValue::String("from options".to_string()),
        );
        opts.insert("directory".to_string(), DbusValue::Bool(true));
        backend
            .start_request(
                ChooserMode::OpenFile,
                HANDLE.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: "".to_string(),

                    title: "from argument".to_string(),
                },
                &opts,
                ReplyTarget {
                    destination: ":1.1".to_string(),
                    reply_serial: 2,
                },
            )
            .unwrap();
        let window = backend.window(HANDLE).unwrap();
        assert_eq!(window.title(), "from argument");
        assert!(window.select_folder());
        assert!(backend.destroy_window(HANDLE));
        let replies = backend.take_replies();
        assert_eq!(replies[0].code, 2);
        assert!(replies[0].uris.is_none());
        let _ = json!(null);
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn request_close_closes_an_open_overwrite_modal_and_persists_column_widths() {
        let (mut backend, dir) = backend("modal-close");
        let home = backend.paths().home.to_string_lossy().into_owned();
        std::fs::write(backend.paths().home.join("exists.txt"), b"old").unwrap();
        let handle = "/org/freedesktop/portal/desktop/request/1_2/modal";
        let mut opts = options(&home);
        opts.insert(
            "current_name".to_string(),
            DbusValue::String("exists.txt".to_string()),
        );
        backend
            .start_request(
                ChooserMode::SaveFile,
                handle.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),

                    title: "Save File".to_string(),
                },
                &opts,
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 41,
                },
            )
            .unwrap();
        assert!(backend.window_mut(handle).unwrap().try_accept());
        assert!(backend.window(handle).unwrap().modal.is_some());
        assert!(backend.close_handle(handle));
        let replies = backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].code, 1);
        assert!(backend.active_handles().is_empty());

        backend
            .start_request(
                ChooserMode::OpenFile,
                "/org/freedesktop/portal/desktop/request/1_2/columns".to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),

                    title: "Open File".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 42,
                },
            )
            .unwrap();
        let opened = "/org/freedesktop/portal/desktop/request/1_2/columns";
        if let Some(window) = backend.window_mut(opened) {
            window.column_widths.size = Some(140.0);
            window.column_widths.modified = Some(120.0);
        }
        assert!(backend.persist_column_widths(opened));
        backend.close_handle(opened);
        let _ = backend.take_replies();
        backend
            .start_request(
                ChooserMode::OpenFile,
                "/org/freedesktop/portal/desktop/request/1_2/columns2".to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),

                    title: "Open File".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 43,
                },
            )
            .unwrap();
        let reopened = backend
            .window("/org/freedesktop/portal/desktop/request/1_2/columns2")
            .unwrap();
        assert_eq!(reopened.column_widths.size, Some(140.0));
        assert_eq!(reopened.column_widths.modified, Some(120.0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_request_focuses_existing_chooser_without_opening_another() {
        let (mut backend, dir) = backend("duplicate-focus");
        let home = backend.paths().home.to_string_lossy().into_owned();
        let focused = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured = Arc::clone(&focused);
        backend.set_focus_hook(Arc::new(move |title| {
            captured.lock().unwrap().push(title.to_string());
        }));
        backend
            .start_request(
                ChooserMode::OpenFile,
                HANDLE.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),

                    title: "Open media".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 41,
                },
            )
            .unwrap();
        backend
            .start_request(
                ChooserMode::OpenFile,
                "/org/freedesktop/portal/desktop/request/1_2/token2".to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),

                    title: "Open media".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 42,
                },
            )
            .unwrap();
        assert_eq!(backend.active_handles(), vec![HANDLE.to_string()]);
        assert_eq!(*focused.lock().unwrap(), vec!["Open media".to_string()]);
        let replies = backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].reply_serial, 42);
        assert_eq!(replies[0].code, 2);
        backend
            .start_request(
                ChooserMode::SaveFile,
                "/org/freedesktop/portal/desktop/request/1_2/token3".to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),

                    title: "Save File".to_string(),
                },
                &options(&home),
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 43,
                },
            )
            .unwrap();
        assert_eq!(backend.active_handles(), vec![HANDLE.to_string()]);
        assert_eq!(
            *focused.lock().unwrap(),
            vec!["Open media".to_string(), "Open media".to_string()]
        );
        let replies = backend.take_replies();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].reply_serial, 43);
        assert_eq!(replies[0].code, 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dbus_save_requests_reject_non_normal_names() {
        let (mut backend, dir) = backend("save-validation");
        let home = backend.paths().home.to_string_lossy().into_owned();
        for bad in [
            &b""[..],
            b".",
            b"..",
            b"folder/file.txt",
            b"../escape.txt",
            b"nul\0name",
            b"line\nbreak",
        ] {
            let mut opts = options(&home);
            opts.insert(
                "files".to_string(),
                DbusValue::Array(vec![DbusValue::Array(
                    bad.iter().copied().map(DbusValue::Byte).collect(),
                )]),
            );
            backend
                .start_request(
                    ChooserMode::SaveFiles,
                    HANDLE.to_string(),
                    "app".to_string(),
                    crate::request::RequestWindow {
                        parent_window: String::new(),
                        title: "Save Files".to_string(),
                    },
                    &opts,
                    ReplyTarget {
                        destination: ":1.9".to_string(),
                        reply_serial: 44,
                    },
                )
                .unwrap();
            let replies = backend.take_replies();
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].code, 2);
            assert!(replies[0].uris.is_none());
            assert!(backend.active_handles().is_empty());
        }

        let mut opts = options(&home);
        opts.insert(
            "current_name".to_string(),
            DbusValue::String("../escape.txt".to_string()),
        );
        backend
            .start_request(
                ChooserMode::SaveFile,
                HANDLE.to_string(),
                "app".to_string(),
                crate::request::RequestWindow {
                    parent_window: String::new(),
                    title: "Save File".to_string(),
                },
                &opts,
                ReplyTarget {
                    destination: ":1.9".to_string(),
                    reply_serial: 45,
                },
            )
            .unwrap();
        let window = backend.window_mut(HANDLE).unwrap();
        assert!(window.save_target_path().is_none());
        assert!(!window.try_accept());
        assert!(window.response().is_none());
        backend.close_handle(HANDLE);
        assert_eq!(backend.take_replies()[0].code, 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
