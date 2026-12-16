//! Notes app state and mount entry.

use tinshell_app::{AppEnv, AppError, CommandRegistry, ConfigApp, register_config_commands};
use tinshell_config::ConfigStore;

use crate::commands;
use crate::config;
use crate::notes::NoteRegistry;
use crate::session::SessionTracker;
use crate::state::NotesState;

/// One notes instance: config, session state and open-note registry.
pub struct NotesApp {
    pub env: AppEnv,
    pub config: ConfigStore,
    pub state: NotesState,
    pub session: SessionTracker,
    pub notes: NoteRegistry,
}

impl NotesApp {
    pub fn mount(env: AppEnv, args: &[String]) -> Result<Self, AppError> {
        if !args.is_empty() {
            return Err(AppError::Config(format!(
                "notes accepts no startup arguments: {}",
                args.join(" ")
            )));
        }
        let config = config::open(&env.paths);
        let state = NotesState::for_paths(&env.paths);
        Ok(Self {
            env,
            config,
            state,
            session: SessionTracker::new(),
            notes: NoteRegistry::new(),
        })
    }

    pub fn register_commands(&mut self) -> CommandRegistry<Self> {
        let mut registry = CommandRegistry::new("notes");
        commands::register(&mut registry);
        register_config_commands(&mut registry, true);
        registry
    }

    /// True when session state records open notes for restore.
    pub fn restore_signal(&self) -> bool {
        self.state.restore_signal()
    }

    /// Lazy mount hook placeholder for resident hosts.
    pub fn mount_lazy(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Lazy unmount hook: close every open note and clear in-process state.
    pub fn unmount_lazy(&mut self) {
        self.notes.clear();
        self.session.reset();
    }
}

impl ConfigApp for NotesApp {
    fn config_store(&self) -> &ConfigStore {
        &self.config
    }

    fn config_store_mut(&mut self) -> &mut ConfigStore {
        &mut self.config
    }
}
