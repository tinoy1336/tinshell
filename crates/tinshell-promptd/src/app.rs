//! Promptd app state, deferred command replies and host loop hooks.

use std::time::Instant;

use cairo::ImageSurface;
use tinshell_app::{
    AppEnv, AppError, CommandRegistry, CommandResponder, CommandResult, ConfigApp, Service,
    ServiceError, ServiceHooks, WindowApplication, WindowBinding, WindowEvent,
    register_config_commands,
};
use tinshell_config::ConfigStore;
use tinshell_ipc::{ErrorKind, Reply};
use tinshell_window::{
    Anchors, KeyboardInteractivity, Layer, LayerNamespace, LayerSurfaceSpec, SurfaceDimension,
    WindowSpec,
};

use crate::backend::{BackendStep, LivePromptBackend, PromptAnswer, PromptBackend};
use crate::commands;
use crate::config;
use crate::dialog::form_values_to_json;
use crate::state::{DialogState, PromptFailure};

/// Command family that owns one pending responder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogCommandKind {
    Askpass,
    Input,
    Approve,
    Confirm,
    Choice,
    Form,
}

/// Dialog command waiting for a late reply.
pub struct PendingReply {
    pub kind: DialogCommandKind,
    pub responder: CommandResponder,
}

struct CachedFrame {
    key: (u64, u64),
    frame: crate::render::RenderedFrame,
}

/// One promptd instance with its reused dialog frontend.
pub struct PromptdApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub backend: Box<dyn PromptBackend>,
    pub now_ms: u64,
    pub pending_reply: Option<PendingReply>,
    render_cache: Option<CachedFrame>,
    tick_anchor: Option<(u64, Instant)>,
    #[cfg(test)]
    render_builds: u64,
}

impl PromptdApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "promptd accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let home = env.paths.home.clone();
        let password_dir = env.paths.runtime_dir.clone();
        crate::system::prepare_password_dir(&password_dir).map_err(|error| {
            AppError::Runtime(format!("could not prepare password directory: {error}"))
        })?;
        crate::system::cleanup_stale_password_files(&password_dir).map_err(|error| {
            AppError::Runtime(format!("could not clean stale password files: {error}"))
        })?;
        if env.paths.deployment == tinshell_paths::Deployment::Production {
            // Legacy files lived in the shared temporary directory; a read or
            // permission failure there must not block startup.
            let _ = crate::system::cleanup_stale_password_files(&std::env::temp_dir());
        }
        let backend = LivePromptBackend::new(home, password_dir);
        Ok(Self {
            config: config::open(&env.paths),
            env,
            backend: Box::new(backend),
            now_ms: 0,
            pending_reply: None,
            render_cache: None,
            tick_anchor: None,
            #[cfg(test)]
            render_builds: 0,
        })
    }

    /// Replace the dialog frontend.
    pub fn set_backend(&mut self, backend: impl PromptBackend + 'static) {
        self.pending_reply = None;
        self.render_cache = None;
        self.backend = Box::new(backend);
    }

    #[cfg(test)]
    pub(crate) fn render_builds(&self) -> u64 {
        self.render_builds
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("promptd");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    /// Attach deadline and tick callbacks to the shared service loop.
    pub fn host_hooks() -> ServiceHooks<Self> {
        ServiceHooks::new()
            .with_deadline(|app: &Self| app.backend.next_deadline_ms())
            .with_tick(|app, now_ms| app.tick(now_ms))
    }

    /// Wrap the app in the shared service loop.
    pub fn service(mut self) -> Result<Service<Self>, ServiceError> {
        let registry = self.register_commands();
        let mut service = Service::new(self, registry)?;
        service.set_hooks(Self::host_hooks());
        Ok(service)
    }

    /// Live dialog state when the attached backend owns a window.
    pub fn dialog_state(&self) -> Option<&DialogState> {
        self.backend.window_state()
    }

    pub fn dialog_state_mut(&mut self) -> Option<&mut DialogState> {
        self.backend.window_state_mut()
    }

    /// Store a pending responder or answer immediately.
    pub fn start_command(
        &mut self,
        kind: DialogCommandKind,
        result: Result<BackendStep, PromptFailure>,
        responder: CommandResponder,
    ) -> CommandResult {
        if self.pending_reply.is_some() {
            return CommandResult::Reply(commands::failure_reply(PromptFailure::Busy));
        }
        match result {
            Ok(BackendStep::Ready(answer)) => CommandResult::Reply(answer_reply(kind, answer)),
            Ok(BackendStep::Pending) => {
                self.pending_reply = Some(PendingReply { kind, responder });
                CommandResult::Deferred
            }
            Err(failure) => CommandResult::Reply(commands::failure_reply(failure)),
        }
    }

    fn finish_pending(&mut self, answer: Result<PromptAnswer, PromptFailure>) {
        let Some(pending) = self.pending_reply.take() else {
            return;
        };
        let reply = match answer {
            Ok(answer) => answer_reply(pending.kind, answer),
            Err(failure) => commands::failure_reply(failure),
        };
        let _ = pending.responder.respond_reply(reply);
    }

    /// Deliver any late backend answer to its waiting responder.
    pub fn drain_backend(&mut self) {
        while let Some(answer) = self.backend.take_answer() {
            self.finish_pending(answer);
        }
    }

    /// Advance dialog timers and reply when the dialog settles.
    pub fn tick(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        self.tick_anchor = Some((now_ms, Instant::now()));
        self.backend.set_now_ms(now_ms);
        if let Err(error) = self.backend.tick(now_ms) {
            self.finish_pending(Err(error));
        }
        self.drain_backend();
    }

    /// Route one window event into the live dialog and drain any answer.
    pub fn handle_window_event(&mut self, event: &WindowEvent, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        self.backend.set_now_ms(now_ms);
        let changed = self.backend.handle_window_event(event, now_ms);
        self.drain_backend();
        changed
    }

    /// Cancel the open dialog and notify its waiting caller.
    pub fn cancel_dialog(&mut self) {
        self.backend.cancel();
        self.drain_backend();
    }
}

fn extrapolated_now_ms(anchor: Option<(u64, Instant)>, fallback: u64) -> u64 {
    let Some((base, instant)) = anchor else {
        return fallback;
    };
    let elapsed = instant.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    base.saturating_add(elapsed)
}

fn answer_reply(kind: DialogCommandKind, answer: PromptAnswer) -> Reply {
    match (kind, answer) {
        (DialogCommandKind::Askpass | DialogCommandKind::Input, PromptAnswer::Text(text)) => {
            Reply::text(text)
        }
        (DialogCommandKind::Approve, PromptAnswer::Approved(result)) => {
            match serde_json::to_value(&result) {
                Ok(value) => Reply::json(value),
                Err(error) => Reply::error(ErrorKind::Internal, error.to_string()),
            }
        }
        (DialogCommandKind::Confirm, PromptAnswer::Confirmed) => Reply::text("ok"),
        (DialogCommandKind::Choice, PromptAnswer::Choice(option)) => Reply::text(option),
        (DialogCommandKind::Form, PromptAnswer::Form(values)) => {
            Reply::json(form_values_to_json(&values))
        }
        _ => Reply::error(
            ErrorKind::Internal,
            "dialog returned an answer for a different command",
        ),
    }
}

impl WindowApplication for PromptdApp {
    fn window_bindings(&self) -> Vec<WindowBinding> {
        let Some(state) = self.backend.window_state() else {
            return Vec::new();
        };
        if !state.visible {
            return Vec::new();
        }
        let (width, height) = crate::ui::dialog_surface_size(state);
        let width = width.round().max(1.0) as u32;
        let height = height.round().max(1.0) as u32;
        let layout = crate::render::dialog_layout(state);
        let input_region = crate::ui::dialog_input_region(state, &layout);
        let spec = WindowSpec::layer(
            LayerSurfaceSpec::new(
                self.env.identity.layer_namespace(LayerNamespace::Promptd),
                Layer::Overlay,
            )
            .anchors(Anchors::NONE)
            .keyboard(KeyboardInteractivity::Exclusive)
            .size(SurfaceDimension::Px(width), SurfaceDimension::Px(height)),
        );
        vec![WindowBinding::new("dialog", spec).input_region(input_region)]
    }

    fn window_event(&mut self, key: &str, event: &WindowEvent) {
        if key != "dialog" {
            return;
        }
        let now_ms = extrapolated_now_ms(self.tick_anchor, self.now_ms);
        let _ = self.handle_window_event(event, now_ms);
    }

    fn pointer_cursor(&self, key: &str, x: f64, y: f64) -> tinshell_ui::CursorRole {
        if key != "dialog" {
            return tinshell_ui::CursorRole::Default;
        }
        let Some(state) = self.backend.window_state() else {
            return tinshell_ui::CursorRole::Default;
        };
        let layout = crate::render::dialog_layout(state);
        layout.hit_map().cursor_at(tinshell_draw::Point::new(x, y))
    }

    fn render_window(
        &mut self,
        key: &str,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> Result<ImageSurface, String> {
        if key != "dialog" {
            return Err(format!("unknown promptd window '{key}'"));
        }
        let Some(state) = self.backend.window_state() else {
            return Err("promptd dialog is not open".to_string());
        };
        let key = (crate::render::visual_fingerprint(state), scale.to_bits());
        if let Some(cache) = &self.render_cache
            && cache.key == key
        {
            let surface = crate::render::surface_from_frame(&cache.frame)?;
            self.backend.note_rendered();
            return Ok(surface);
        }
        #[cfg(test)]
        {
            self.render_builds += 1;
        }
        let frame = crate::render::render_dialog_frame(state, scale)?;
        let surface = crate::render::surface_from_frame(&frame)?;
        self.render_cache = Some(CachedFrame { key, frame });
        self.backend.note_rendered();
        Ok(surface)
    }
}

impl ConfigApp for PromptdApp {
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

    #[test]
    fn event_timestamp_extrapolates_from_the_last_tick_anchor() {
        let anchor = Some((100, Instant::now() - std::time::Duration::from_secs(1)));
        let now = extrapolated_now_ms(anchor, 999);
        assert!(now >= 1_100, "extrapolated timestamp was {now}");
        assert_eq!(extrapolated_now_ms(None, 999), 999);
    }
}
