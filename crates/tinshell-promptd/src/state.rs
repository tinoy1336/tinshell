//! Dialog state machine and approval flow orchestration.

use std::cell::RefCell;
use std::path::PathBuf;

use tinshell_ui::{
    Key, Modifiers, SystemTextClipboard, TextClipboard, TextEditCapabilities, TextEditCommand,
    TextEditMenuState, TextInput, scroll::FlickScroll,
};

use crate::render::DialogLayout;

use crate::dialog::{
    ApproveCommand, ApprovePayload, ApproveResult, ChoicePayload, ConfirmPayload, FormPayload,
    InputMode, PromptRequest,
};
use crate::path::{PathAutofill, is_path_shaped};
use crate::system::{
    CACHE_EXPIRED_NOTE, CACHE_NOTE, CACHE_PROBE_TIMEOUT_MS, CACHE_WATCH_INTERVAL_MS,
    VALIDATION_TIMEOUT_ERROR, VALIDATION_TIMEOUT_MS, ValidationResult, write_password_file,
};
use crate::worker::{SystemDispatcher, WorkerResult};

/// One full validation spinner revolution.
pub const SPINNER_PERIOD_MS: u64 = 2500;
/// Upright ease-back after the spinner stops.
pub const SPINNER_EASE_BACK_MS: u64 = 250;
/// Spinner frame interval.
pub const SPINNER_FRAME_MS: u64 = 16;

fn ease_out_cubic(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn spinner_frame_deadline(origin_ms: u64, now_ms: u64, end_ms: u64) -> Option<u64> {
    if now_ms >= end_ms {
        return None;
    }
    if now_ms < origin_ms {
        return Some(origin_ms.min(end_ms));
    }
    let steps = now_ms.saturating_sub(origin_ms) / SPINNER_FRAME_MS + 1;
    Some(
        origin_ms
            .saturating_add(steps.saturating_mul(SPINNER_FRAME_MS))
            .min(end_ms),
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SpinnerMode {
    Stopped,
    Spinning { started_ms: u64, from: f64 },
    Easing { started_ms: u64, from: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PromptSpinner {
    mode: SpinnerMode,
    angle: f64,
}

impl PromptSpinner {
    fn new() -> Self {
        Self {
            mode: SpinnerMode::Stopped,
            angle: 0.0,
        }
    }

    fn angle(&self) -> f64 {
        self.angle
    }

    fn reset(&mut self) {
        self.mode = SpinnerMode::Stopped;
        self.angle = 0.0;
    }

    fn advance(&mut self, active: bool, now_ms: u64) -> bool {
        let tau = std::f64::consts::TAU;
        match self.mode {
            SpinnerMode::Stopped => {
                if active {
                    self.mode = SpinnerMode::Spinning {
                        started_ms: now_ms,
                        from: self.angle,
                    };
                    true
                } else {
                    false
                }
            }
            SpinnerMode::Spinning { started_ms, from } => {
                let angle = from
                    + (now_ms.saturating_sub(started_ms) as f64 / SPINNER_PERIOD_MS as f64) * tau;
                self.angle = angle;
                if active {
                    true
                } else if angle.abs() < 0.005 {
                    self.angle = 0.0;
                    self.mode = SpinnerMode::Stopped;
                    true
                } else {
                    self.mode = SpinnerMode::Easing {
                        started_ms: now_ms,
                        from: angle,
                    };
                    true
                }
            }
            SpinnerMode::Easing { started_ms, from } => {
                let t = ((now_ms.saturating_sub(started_ms) as f64) / SPINNER_EASE_BACK_MS as f64)
                    .clamp(0.0, 1.0);
                let angle = from * (1.0 - ease_out_cubic(t));
                if active {
                    self.angle = angle;
                    self.mode = SpinnerMode::Spinning {
                        started_ms: now_ms,
                        from: angle,
                    };
                    true
                } else {
                    self.angle = angle;
                    if t >= 1.0 {
                        self.angle = 0.0;
                        self.mode = SpinnerMode::Stopped;
                    }
                    true
                }
            }
        }
    }

    fn next_deadline_ms(&self, now_ms: u64, active: bool) -> Option<u64> {
        let aligned = match (active, self.mode) {
            (true, SpinnerMode::Spinning { .. }) => true,
            (true, SpinnerMode::Stopped | SpinnerMode::Easing { .. }) => false,
            (false, SpinnerMode::Spinning { .. }) => false,
            (false, SpinnerMode::Stopped | SpinnerMode::Easing { .. }) => true,
        };
        if !aligned {
            return Some(now_ms);
        }
        match self.mode {
            SpinnerMode::Stopped => None,
            SpinnerMode::Spinning { .. } => Some(now_ms.saturating_add(SPINNER_FRAME_MS)),
            SpinnerMode::Easing { started_ms, .. } => spinner_frame_deadline(
                started_ms,
                now_ms,
                started_ms.saturating_add(SPINNER_EASE_BACK_MS),
            ),
        }
    }
}

/// Active dialog kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Ask,
    Approve,
    Confirm,
    Choice,
    Form,
}

/// Note line under the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLine {
    pub text: String,
    pub warn: bool,
}

/// Focus owner inside the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusTarget {
    #[default]
    None,
    Entry,
    FormField(usize),
}

/// Purpose of a sudo cache probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheProbePurpose {
    Initial,
    Submit,
    Watch,
}

/// Settled prompt outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptOutcome {
    Text(String),
    Confirmed,
    Choice(String),
    Form(Vec<(String, String)>),
    Approve(ApproveResult),
    Cancelled,
}

impl PromptOutcome {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, PromptOutcome::Cancelled)
            || matches!(self, PromptOutcome::Approve(ApproveResult::Deny))
    }
}

/// One form field's editable state.
#[derive(Debug, Clone)]
pub struct FormFieldState {
    pub key: String,
    pub label: String,
    pub masked: bool,
    pub input: TextInput,
    pub autofill: PathAutofill,
    pub selection: Option<(usize, usize)>,
}

impl FormFieldState {
    pub fn new(key: String, label: String, masked: bool, home: PathBuf) -> Self {
        let mut input = TextInput::new();
        input.masked = masked;
        input.mask_char = '*';
        let mut autofill = PathAutofill::new(home);
        autofill.set_enabled(!masked);
        Self {
            key,
            label,
            masked,
            input,
            autofill,
            selection: None,
        }
    }

    pub fn text(&self) -> &str {
        self.input.text()
    }
}

/// Failure to open a prompt or run one interaction step.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PromptFailure {
    #[error("busy: another prompt is open")]
    Busy,
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Unavailable(String),
    #[error("{0}")]
    Internal(String),
}

/// Action requested from the dialog driver after one state transition.
#[derive(PartialEq, Eq)]
pub enum StateStep {
    None,
    Finished(PromptOutcome),
    ValidatePassword { id: u64, password: String },
    ProbeCache { id: u64, purpose: CacheProbePurpose },
    ApprovedNeedsPasswordFile { id: u64 },
}

impl std::fmt::Debug for StateStep {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StateStep::None => formatter.write_str("None"),
            StateStep::Finished(outcome) => {
                formatter.debug_tuple("Finished").field(outcome).finish()
            }
            StateStep::ValidatePassword { id, .. } => formatter
                .debug_struct("ValidatePassword")
                .field("id", id)
                .field("password", &"<redacted>")
                .finish(),
            StateStep::ProbeCache { id, purpose } => formatter
                .debug_struct("ProbeCache")
                .field("id", id)
                .field("purpose", purpose)
                .finish(),
            StateStep::ApprovedNeedsPasswordFile { id } => formatter
                .debug_struct("ApprovedNeedsPasswordFile")
                .field("id", id)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    Ask { id: u64, mode: InputMode },
    Approve { id: u64 },
    Confirm { id: u64 },
    Choice { id: u64 },
    Form { id: u64 },
}

impl Pending {
    fn id(&self) -> u64 {
        match self {
            Pending::Ask { id, .. }
            | Pending::Approve { id }
            | Pending::Confirm { id }
            | Pending::Choice { id }
            | Pending::Form { id } => *id,
        }
    }
}

/// Text field with an active pointer selection drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDragTarget {
    Entry,
    FormField(usize),
}

/// Reused dialog state for every prompt kind.
pub struct DialogState {
    pub kind: Option<DialogKind>,
    pub title: String,
    pub body: Option<String>,
    pub approve_error: Option<String>,
    pub note: Option<NoteLine>,
    pub commands: Vec<ApproveCommand>,
    pub choice_options: Vec<String>,
    pub choice_selected: usize,
    pub choice_scroll: f64,
    pub(crate) choice_flick: FlickScroll,
    pub form_fields: Vec<FormFieldState>,
    pub entry: TextInput,
    pub entry_visible: bool,
    pub entry_masked: bool,
    pub entry_red_error: bool,
    pub placeholder: String,
    pub eye_visible: bool,
    pub ok_label: Option<String>,
    pub cancel_label: Option<String>,
    pub validating: bool,
    pub spinner_visible: bool,
    pub locked: bool,
    pub focus: FocusTarget,
    pub visible: bool,
    pub cache_mode: bool,
    pub cache_trusted: bool,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub hovered_action: Option<u64>,
    pub selection: Option<(usize, usize)>,
    pub text_drag: Option<TextDragTarget>,
    pub context_menu: Option<TextEditMenuState>,
    pub clipboard: Box<dyn TextClipboard>,
    pub path_autofill: PathAutofill,
    pub home: PathBuf,
    spinner: PromptSpinner,
    pending: Option<Pending>,
    reservation: Option<u64>,
    next_id: u64,
    validation_deadline: Option<u64>,
    probe_deadline: Option<u64>,
    cache_watch_deadline: Option<u64>,
    pending_probe: Option<CacheProbePurpose>,
    finishing: bool,
    pub(crate) layout_cache: RefCell<Option<(u64, DialogLayout)>>,
}

impl Default for DialogState {
    fn default() -> Self {
        Self::new()
    }
}

impl DialogState {
    pub fn new() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        Self::with_home(home)
    }

    pub fn with_home(home: PathBuf) -> Self {
        let mut path_autofill = PathAutofill::new(home.clone());
        path_autofill.set_enabled(false);
        Self {
            kind: None,
            title: String::new(),
            body: None,
            approve_error: None,
            note: None,
            commands: Vec::new(),
            choice_options: Vec::new(),
            choice_selected: 0,
            choice_scroll: 0.0,
            choice_flick: FlickScroll::new(),
            form_fields: Vec::new(),
            entry: {
                let mut entry = TextInput::new();
                entry.mask_char = '*';
                entry
            },
            entry_visible: false,
            entry_masked: false,
            entry_red_error: false,
            placeholder: String::new(),
            eye_visible: false,
            ok_label: None,
            cancel_label: None,
            validating: false,
            spinner_visible: false,
            locked: false,
            focus: FocusTarget::None,
            visible: false,
            cache_mode: false,
            cache_trusted: false,
            attempts: 0,
            last_error: None,
            hovered_action: None,
            selection: None,
            text_drag: None,
            context_menu: None,
            clipboard: Box::new(SystemTextClipboard),
            path_autofill,
            home,
            spinner: PromptSpinner::new(),
            pending: None,
            reservation: None,
            next_id: 0,
            validation_deadline: None,
            probe_deadline: None,
            cache_watch_deadline: None,
            pending_probe: None,
            finishing: false,
            layout_cache: RefCell::new(None),
        }
    }

    pub fn set_home(&mut self, home: PathBuf) {
        self.home = home.clone();
        self.path_autofill.set_home(home);
    }

    pub fn is_busy(&self) -> bool {
        self.pending.is_some() || self.reservation.is_some()
    }

    pub fn is_idle(&self) -> bool {
        !self.is_busy()
    }

    pub fn active_id(&self) -> Option<u64> {
        self.pending.as_ref().map(Pending::id).or(self.reservation)
    }

    pub fn ask_mode(&self) -> Option<InputMode> {
        match self.pending {
            Some(Pending::Ask { mode, .. }) => Some(mode),
            _ => None,
        }
    }

    pub fn input_mode(&self) -> Option<InputMode> {
        self.ask_mode()
    }

    pub fn is_validating(&self) -> bool {
        self.validating
    }

    pub fn is_finishing(&self) -> bool {
        self.finishing
    }

    pub fn cache_watch_deadline(&self) -> Option<u64> {
        self.cache_watch_deadline
    }

    pub fn validation_deadline(&self) -> Option<u64> {
        self.validation_deadline
    }

    pub fn probe_deadline(&self) -> Option<u64> {
        self.probe_deadline
    }

    pub fn pending_probe(&self) -> Option<CacheProbePurpose> {
        self.pending_probe
    }

    /// Current validation spinner rotation in radians.
    pub fn spinner_angle(&self) -> f64 {
        self.spinner.angle()
    }

    /// Earliest active dialog timer or spinner frame deadline.
    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let timer = [
            self.validation_deadline,
            self.probe_deadline,
            self.cache_watch_deadline,
        ]
        .into_iter()
        .flatten()
        .min();
        let spinner = self
            .spinner
            .next_deadline_ms(now_ms, self.validating || self.spinner_visible);
        let flick = self.flick_deadline_ms(now_ms);
        [timer, spinner, flick].into_iter().flatten().min()
    }

    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn reset_common(&mut self) {
        self.approve_error = None;
        self.note = None;
        self.commands.clear();
        self.choice_options.clear();
        self.choice_selected = 0;
        self.choice_scroll = 0.0;
        self.choice_flick.cancel();
        self.form_fields.clear();
        self.entry.clear();
        self.entry.masked = false;
        self.entry_visible = false;
        self.entry_masked = false;
        self.entry_red_error = false;
        self.placeholder.clear();
        self.eye_visible = false;
        self.ok_label = None;
        self.cancel_label = None;
        self.validating = false;
        self.spinner_visible = false;
        self.spinner.reset();
        self.locked = false;
        self.focus = FocusTarget::None;
        self.visible = false;
        self.cache_mode = false;
        self.cache_trusted = false;
        self.attempts = 0;
        self.last_error = None;
        self.hovered_action = None;
        self.selection = None;
        self.text_drag = None;
        self.context_menu = None;
        self.path_autofill.set_enabled(false);
        self.path_autofill.reset();
        self.validation_deadline = None;
        self.probe_deadline = None;
        self.cache_watch_deadline = None;
        self.pending_probe = None;
        self.finishing = false;
    }

    fn cleanup(&mut self) {
        self.pending = None;
        self.reservation = None;
        self.kind = None;
        self.visible = false;
        self.validating = false;
        self.spinner_visible = false;
        self.spinner.reset();
        self.locked = false;
        self.approve_error = None;
        self.note = None;
        self.commands.clear();
        self.choice_options.clear();
        self.choice_scroll = 0.0;
        self.choice_flick.cancel();
        self.form_fields.clear();
        self.entry_red_error = false;
        self.path_autofill.reset();
        self.path_autofill.set_enabled(false);
        self.validation_deadline = None;
        self.probe_deadline = None;
        self.cache_watch_deadline = None;
        self.pending_probe = None;
        self.finishing = false;
        self.cache_mode = false;
        self.cache_trusted = false;
        self.selection = None;
        self.text_drag = None;
        self.hovered_action = None;
        self.context_menu = None;
        self.focus = FocusTarget::None;
    }

    fn finish(&mut self, outcome: PromptOutcome) -> StateStep {
        self.entry.clear();
        self.cleanup();
        StateStep::Finished(outcome)
    }

    fn begin(&mut self, kind: DialogKind) -> Result<(), PromptFailure> {
        if self.is_busy() {
            return Err(PromptFailure::Busy);
        }
        self.reset_common();
        self.kind = Some(kind);
        self.visible = true;
        Ok(())
    }

    pub fn open_ask(&mut self, request: PromptRequest, _now_ms: u64) -> Result<(), PromptFailure> {
        self.begin(DialogKind::Ask)?;
        let id = self.next_id();
        self.pending = Some(Pending::Ask {
            id,
            mode: request.mode,
        });
        self.title = request.title;
        self.body = request.body.filter(|text| !text.is_empty());
        let masked = request.mode == InputMode::Masked;
        self.entry_masked = masked;
        self.entry.masked = masked;
        self.entry.mask_char = '*';
        self.entry_visible = true;
        self.eye_visible = masked;
        let declared = request.placeholder.unwrap_or_default();
        self.placeholder = declared.clone();
        let seed = if request.mode == InputMode::Text && is_path_shaped(&declared) {
            declared.clone()
        } else {
            String::new()
        };
        self.path_autofill
            .set_enabled(request.mode == InputMode::Text);
        self.path_autofill.reset();
        if seed.is_empty() {
            self.entry.clear();
        } else {
            self.entry.set_text(seed);
        }
        self.focus = FocusTarget::Entry;
        Ok(())
    }

    pub fn open_confirm(
        &mut self,
        payload: ConfirmPayload,
        _now_ms: u64,
    ) -> Result<(), PromptFailure> {
        self.begin(DialogKind::Confirm)?;
        let id = self.next_id();
        self.pending = Some(Pending::Confirm { id });
        self.title = payload.title;
        self.body = payload.body.filter(|text| !text.is_empty());
        self.ok_label = payload.ok_label;
        self.cancel_label = payload.cancel_label;
        Ok(())
    }

    pub fn open_choice(
        &mut self,
        payload: ChoicePayload,
        _now_ms: u64,
    ) -> Result<(), PromptFailure> {
        self.begin(DialogKind::Choice)?;
        let id = self.next_id();
        self.pending = Some(Pending::Choice { id });
        self.title = payload.title;
        self.body = payload.body.filter(|text| !text.is_empty());
        self.choice_options = payload.options;
        self.choice_selected = 0;
        self.choice_scroll = 0.0;
        self.choice_flick.cancel();
        Ok(())
    }

    pub fn open_form(&mut self, payload: FormPayload, _now_ms: u64) -> Result<(), PromptFailure> {
        self.begin(DialogKind::Form)?;
        let id = self.next_id();
        self.pending = Some(Pending::Form { id });
        self.title = payload.title;
        self.body = payload.body.filter(|text| !text.is_empty());
        self.form_fields = payload
            .fields
            .into_iter()
            .map(|field| {
                FormFieldState::new(field.key, field.label, field.masked, self.home.clone())
            })
            .collect();
        if !self.form_fields.is_empty() {
            self.focus = FocusTarget::FormField(0);
        }
        Ok(())
    }

    pub fn open_approve(
        &mut self,
        payload: ApprovePayload,
        now_ms: u64,
    ) -> Result<StateStep, PromptFailure> {
        if self.is_busy() {
            return Err(PromptFailure::Busy);
        }
        self.reset_common();
        let id = self.next_id();
        self.kind = Some(DialogKind::Approve);
        self.title = payload
            .title
            .clone()
            .unwrap_or_else(|| "Approve as root?".to_string());
        self.body = payload
            .justification
            .clone()
            .filter(|text| !text.is_empty());
        self.approve_error = payload.error.clone().filter(|text| !text.is_empty());
        self.commands = payload.commands.clone();
        self.attempts = 0;
        self.entry_masked = true;
        self.entry.masked = true;
        self.entry.mask_char = '*';
        self.placeholder = "Password".to_string();
        match payload.cache_valid {
            Some(cached) => {
                self.cache_trusted = true;
                self.cache_mode = cached;
                self.pending = Some(Pending::Approve { id });
                self.visible = true;
                self.configure_approve_ui();
                Ok(StateStep::None)
            }
            None => {
                self.reservation = Some(id);
                self.probe_deadline = Some(now_ms + CACHE_PROBE_TIMEOUT_MS);
                Ok(StateStep::ProbeCache {
                    id,
                    purpose: CacheProbePurpose::Initial,
                })
            }
        }
    }

    fn configure_approve_ui(&mut self) {
        if self.cache_mode {
            self.entry_visible = false;
            self.eye_visible = false;
            self.note = Some(NoteLine {
                text: CACHE_NOTE.to_string(),
                warn: false,
            });
            self.focus = FocusTarget::None;
            self.entry.clear();
        } else {
            self.entry_visible = true;
            self.entry_masked = true;
            self.entry.masked = true;
            self.entry.mask_char = '*';
            self.placeholder = "Password".to_string();
            self.eye_visible = true;
            self.note = None;
            self.focus = FocusTarget::Entry;
        }
        self.validating = false;
        self.spinner_visible = false;
        self.spinner.reset();
        self.locked = false;
    }

    pub fn finish_cache_probe(
        &mut self,
        id: u64,
        purpose: CacheProbePurpose,
        valid: bool,
        now_ms: u64,
    ) -> StateStep {
        match purpose {
            CacheProbePurpose::Initial => {
                if self.reservation != Some(id) {
                    return StateStep::None;
                }
                self.reservation = None;
                self.probe_deadline = None;
                self.pending = Some(Pending::Approve { id });
                self.visible = true;
                self.cache_trusted = false;
                self.cache_mode = valid;
                self.configure_approve_ui();
                if self.cache_mode {
                    self.cache_watch_deadline = Some(now_ms + CACHE_WATCH_INTERVAL_MS);
                }
                StateStep::None
            }
            CacheProbePurpose::Submit => {
                if self.pending != Some(Pending::Approve { id })
                    || self.pending_probe != Some(CacheProbePurpose::Submit)
                {
                    return StateStep::None;
                }
                self.pending_probe = None;
                self.probe_deadline = None;
                self.validating = false;
                self.spinner_visible = false;
                self.spinner.advance(false, now_ms);
                self.locked = false;
                if valid {
                    self.cache_watch_deadline = None;
                    return self.finish(PromptOutcome::Approve(ApproveResult::Approve {
                        password_file: None,
                    }));
                }
                self.enter_password_mode(CACHE_EXPIRED_NOTE);
                StateStep::None
            }
            CacheProbePurpose::Watch => {
                if self.pending != Some(Pending::Approve { id })
                    || self.pending_probe != Some(CacheProbePurpose::Watch)
                {
                    return StateStep::None;
                }
                self.pending_probe = None;
                self.probe_deadline = None;
                if !self.cache_mode {
                    return StateStep::None;
                }
                if valid {
                    self.cache_watch_deadline = Some(now_ms + CACHE_WATCH_INTERVAL_MS);
                } else {
                    self.enter_password_mode(CACHE_EXPIRED_NOTE);
                }
                StateStep::None
            }
        }
    }

    fn enter_password_mode(&mut self, note: &str) {
        if !self.cache_mode || !matches!(self.pending, Some(Pending::Approve { .. })) {
            return;
        }
        self.cache_mode = false;
        self.cache_trusted = false;
        self.cache_watch_deadline = None;
        self.pending_probe = None;
        self.probe_deadline = None;
        self.validating = false;
        self.spinner_visible = false;
        self.spinner.reset();
        self.locked = false;
        self.entry_visible = true;
        self.entry_masked = true;
        self.entry.masked = true;
        self.entry.mask_char = '*';
        self.placeholder = "Password".to_string();
        self.eye_visible = true;
        self.note = Some(NoteLine {
            text: note.to_string(),
            warn: true,
        });
        self.entry_red_error = false;
        self.focus = FocusTarget::Entry;
    }

    pub fn toggle_eye(&mut self) {
        if !self.entry_visible || !self.eye_visible || self.validating || self.locked {
            return;
        }
        self.entry_masked = !self.entry_masked;
        self.entry.masked = self.entry_masked;
    }

    pub fn select_choice(&mut self, index: usize) {
        if self.kind != Some(DialogKind::Choice) {
            return;
        }
        if index < self.choice_options.len() {
            self.choice_selected = index;
        }
    }

    fn active_edit_target(&mut self) -> Option<EditTarget> {
        if self.validating || self.locked {
            return None;
        }
        match self.focus {
            FocusTarget::Entry if self.entry_visible => Some(EditTarget::Entry),
            FocusTarget::FormField(index) if index < self.form_fields.len() => {
                Some(EditTarget::Field(index))
            }
            _ => None,
        }
    }

    fn edit_text(&mut self, edit: impl FnOnce(&mut TextInput) -> bool) -> bool {
        let target = self.active_edit_target();
        match target {
            Some(EditTarget::Entry) => {
                let changed = edit(&mut self.entry);
                if changed {
                    self.entry_red_error = false;
                    self.selection = None;
                    if self.kind == Some(DialogKind::Ask) {
                        let text = self.entry.text().to_string();
                        self.path_autofill.on_input(&text);
                    }
                }
                changed
            }
            Some(EditTarget::Field(index)) => {
                let field = &mut self.form_fields[index];
                let changed = edit(&mut field.input);
                if changed {
                    field.selection = None;
                    if !field.masked {
                        let text = field.input.text().to_string();
                        field.autofill.on_input(&text);
                    }
                }
                changed
            }
            None => false,
        }
    }

    fn edit_key(&mut self, key: &Key, modifiers: Modifiers) -> bool {
        let target = self.active_edit_target();
        match target {
            Some(EditTarget::Entry) => {
                let changed =
                    self.entry
                        .handle_key_with_clipboard(key, &modifiers, &mut *self.clipboard);
                if changed {
                    self.entry_red_error = false;
                    self.selection = None;
                    if self.kind == Some(DialogKind::Ask) {
                        let text = self.entry.text().to_string();
                        self.path_autofill.on_input(&text);
                    }
                }
                changed
            }
            Some(EditTarget::Field(index)) => {
                let field = &mut self.form_fields[index];
                let changed =
                    field
                        .input
                        .handle_key_with_clipboard(key, &modifiers, &mut *self.clipboard);
                if changed {
                    field.selection = None;
                    if !field.masked {
                        let text = field.input.text().to_string();
                        field.autofill.on_input(&text);
                    }
                }
                changed
            }
            None => false,
        }
    }

    pub fn insert_char(&mut self, ch: char) -> bool {
        self.edit_text(|input| {
            input.insert_char(ch);
            true
        })
    }

    pub fn backspace(&mut self) -> bool {
        self.edit_text(TextInput::backspace)
    }

    pub fn delete(&mut self) -> bool {
        self.edit_text(TextInput::delete)
    }

    pub fn move_left(&mut self) -> bool {
        self.edit_text(TextInput::move_left)
    }

    pub fn move_right(&mut self) -> bool {
        self.edit_text(TextInput::move_right)
    }

    pub fn move_home(&mut self) -> bool {
        self.edit_text(TextInput::move_home)
    }

    pub fn move_end(&mut self) -> bool {
        self.edit_text(TextInput::move_end)
    }

    fn autofill_for_focus(&mut self) -> Option<AutofillFocus> {
        match self.focus {
            FocusTarget::Entry
                if self.entry_visible
                    && self.kind == Some(DialogKind::Ask)
                    && self.ask_mode() == Some(InputMode::Text) =>
            {
                Some(AutofillFocus::Entry)
            }
            FocusTarget::FormField(index) if index < self.form_fields.len() => {
                Some(AutofillFocus::Field(index))
            }
            _ => None,
        }
    }

    fn apply_autofill_tab(&mut self, shift: bool) -> Option<()> {
        match self.autofill_for_focus()? {
            AutofillFocus::Entry => {
                let text = self.entry.text().to_string();
                let result = self.path_autofill.on_tab(&text, shift)?;
                let len = result.text.chars().count();
                self.entry.set_text(result.text);
                self.selection = Some((result.committed_len, len));
                Some(())
            }
            AutofillFocus::Field(index) => {
                let field = &mut self.form_fields[index];
                if field.masked {
                    return None;
                }
                let text = field.input.text().to_string();
                let result = field.autofill.on_tab(&text, shift)?;
                let len = result.text.chars().count();
                field.input.set_text(result.text);
                field.selection = Some((result.committed_len, len));
                Some(())
            }
        }
    }

    fn apply_autofill_accept(&mut self) -> Option<()> {
        match self.autofill_for_focus()? {
            AutofillFocus::Entry => {
                let text = self.entry.text().to_string();
                let result = self.path_autofill.on_accept(&text)?;
                self.entry.set_text(result.text);
                self.selection = None;
                Some(())
            }
            AutofillFocus::Field(index) => {
                let field = &mut self.form_fields[index];
                if field.masked {
                    return None;
                }
                let text = field.input.text().to_string();
                let result = field.autofill.on_accept(&text)?;
                field.input.set_text(result.text);
                field.selection = None;
                Some(())
            }
        }
    }

    fn move_form_focus(&mut self, shift: bool) {
        if self.kind != Some(DialogKind::Form) || self.form_fields.is_empty() {
            return;
        }
        let current = match self.focus {
            FocusTarget::FormField(index) => index,
            _ => 0,
        };
        let len = self.form_fields.len();
        let next = if shift {
            (current + len - 1) % len
        } else {
            (current + 1) % len
        };
        self.focus = FocusTarget::FormField(next);
    }

    /// Replace the clipboard transport for edit menu tests.
    pub fn set_clipboard(&mut self, clipboard: Box<dyn TextClipboard>) {
        self.clipboard = clipboard;
    }

    /// Current text input for a focus target, when editable.
    fn focused_input(&self) -> Option<&TextInput> {
        if self.validating || self.locked {
            return None;
        }
        match self.focus {
            FocusTarget::Entry if self.entry_visible => Some(&self.entry),
            FocusTarget::FormField(index) => self.form_fields.get(index).map(|field| &field.input),
            _ => None,
        }
    }

    fn focused_input_mut(&mut self) -> Option<&mut TextInput> {
        if self.validating || self.locked {
            return None;
        }
        match self.focus {
            FocusTarget::Entry if self.entry_visible => Some(&mut self.entry),
            FocusTarget::FormField(index) => self
                .form_fields
                .get_mut(index)
                .map(|field| &mut field.input),
            _ => None,
        }
    }

    /// Edit menu capabilities for the focused text input.
    pub fn context_menu_capabilities(&self, can_paste: bool) -> Option<TextEditCapabilities> {
        let input = self.focused_input()?;
        Some(TextEditCapabilities::from_text(
            input.selection().is_some(),
            input.char_count() > 0,
            true,
            can_paste,
        ))
    }

    /// Open the text edit context menu at a point for the focused entry.
    pub fn open_context_menu(&mut self, point: tinshell_draw::Point) -> bool {
        if !self.visible || self.validating || self.locked || self.finishing {
            return false;
        }
        let Some(input) = self.focused_input() else {
            return false;
        };
        if !matches!(self.focus, FocusTarget::Entry | FocusTarget::FormField(_)) {
            return false;
        }
        let has_selection = input.selection().is_some();
        let has_text = input.char_count() > 0;
        let can_paste = self.clipboard.read_text().is_some();
        let capabilities =
            TextEditCapabilities::from_text(has_selection, has_text, true, can_paste);
        self.context_menu = Some(TextEditMenuState::new(point, capabilities));
        true
    }

    pub fn close_context_menu(&mut self) {
        self.context_menu = None;
    }

    /// Apply one edit menu command to the focused input.
    pub fn apply_context_command(&mut self, command: TextEditCommand, _now_ms: u64) -> bool {
        let mut changed = false;
        match command {
            TextEditCommand::Copy => {
                if let Some(text) = self.focused_input().and_then(TextInput::selected_text) {
                    self.clipboard.write_text(&text);
                }
            }
            TextEditCommand::Cut => {
                if let Some(text) = self.focused_input().and_then(TextInput::selected_text) {
                    self.clipboard.write_text(&text);
                    changed = self.edit_text(TextInput::delete_selection);
                }
            }
            TextEditCommand::Paste => {
                if let Some(text) = self.clipboard.read_text()
                    && !text.is_empty()
                {
                    changed = self.edit_text(|input| {
                        input.insert_text(&text);
                        true
                    });
                }
            }
            TextEditCommand::Delete => {
                changed = self.edit_text(TextInput::delete_selection);
            }
            TextEditCommand::SelectAll => {
                if let Some(input) = self.focused_input_mut() {
                    let before = (input.cursor(), input.selection());
                    input.select_all();
                    changed = before != (input.cursor(), input.selection());
                }
            }
        }
        self.context_menu = None;
        changed
    }

    /// Route one key press through the dialog.
    pub fn key(&mut self, key: Key, modifiers: Modifiers, now_ms: u64) -> StateStep {
        self.choice_flick.cancel();
        if self.pending.is_none() || !self.visible || self.finishing {
            return StateStep::None;
        }
        if self.validating || self.locked {
            return StateStep::None;
        }
        if self.context_menu.is_some() {
            match key {
                Key::Escape => {
                    self.context_menu = None;
                    return StateStep::None;
                }
                Key::Up | Key::Down | Key::Enter => {
                    let hovered = self.context_menu.as_ref().and_then(|menu| menu.hovered);
                    if key == Key::Enter {
                        if let Some(command) = hovered {
                            self.apply_context_command(command, now_ms);
                        } else {
                            self.context_menu = None;
                        }
                    } else if let Some(caps) = self.context_menu.as_ref().map(|m| m.capabilities) {
                        let enabled: Vec<TextEditCommand> = TextEditCommand::ALL
                            .into_iter()
                            .filter(|command| caps.enabled(*command))
                            .collect();
                        if !enabled.is_empty() {
                            let current =
                                hovered.and_then(|item| enabled.iter().position(|c| *c == item));
                            let next = match (key, current) {
                                (Key::Down, Some(index)) => (index + 1) % enabled.len(),
                                (Key::Down, None) => 0,
                                (Key::Up, Some(index)) => {
                                    (index + enabled.len() - 1) % enabled.len()
                                }
                                (Key::Up, None) => enabled.len() - 1,
                                _ => 0,
                            };
                            if let Some(menu) = self.context_menu.as_mut() {
                                menu.hovered = Some(enabled[next]);
                            }
                        }
                    }
                    return StateStep::None;
                }
                _ => {
                    self.context_menu = None;
                }
            }
        }
        match key {
            Key::Escape => return self.cancel(now_ms),
            Key::Enter => return self.submit(now_ms),
            Key::Tab => {
                if self.apply_autofill_tab(modifiers.shift).is_some() {
                    return StateStep::None;
                }
                if self.kind == Some(DialogKind::Form) {
                    self.move_form_focus(modifiers.shift);
                }
                return StateStep::None;
            }
            Key::Right => {
                if self.apply_autofill_accept().is_some() {
                    return StateStep::None;
                }
                self.edit_key(&key, modifiers);
                return StateStep::None;
            }
            Key::Character(_) | Key::Backspace | Key::Delete | Key::Left | Key::Home | Key::End => {
                self.edit_key(&key, modifiers);
                return StateStep::None;
            }
            _ => {}
        }
        StateStep::None
    }

    pub fn type_text(&mut self, text: &str) -> bool {
        let mut changed = false;
        for ch in text.chars() {
            changed |= self.insert_char(ch);
        }
        changed
    }

    pub fn submit(&mut self, now_ms: u64) -> StateStep {
        let Some(pending) = self.pending.clone() else {
            return StateStep::None;
        };
        if self.validating || self.locked || self.finishing {
            return StateStep::None;
        }
        match pending {
            Pending::Ask { id: _, mode } => {
                if mode == InputMode::Number {
                    let text = self.entry.text().to_string();
                    if !valid_number(&text) {
                        self.focus = FocusTarget::Entry;
                        return StateStep::None;
                    }
                }
                let text = self.entry.text().to_string();
                self.finish(PromptOutcome::Text(text))
            }
            Pending::Approve { id } => {
                if self.cache_mode {
                    if self.cache_trusted {
                        self.cache_watch_deadline = None;
                        return self.finish(PromptOutcome::Approve(ApproveResult::Approve {
                            password_file: None,
                        }));
                    }
                    self.validating = true;
                    self.spinner_visible = true;
                    self.spinner.advance(true, now_ms);
                    self.locked = true;
                    self.pending_probe = Some(CacheProbePurpose::Submit);
                    self.probe_deadline = Some(now_ms + CACHE_PROBE_TIMEOUT_MS);
                    return StateStep::ProbeCache {
                        id,
                        purpose: CacheProbePurpose::Submit,
                    };
                }
                if self.entry.text().is_empty() {
                    self.focus = FocusTarget::Entry;
                    return StateStep::None;
                }
                self.validating = true;
                self.spinner_visible = true;
                self.spinner.advance(true, now_ms);
                self.locked = true;
                self.validation_deadline = Some(now_ms + VALIDATION_TIMEOUT_MS);
                StateStep::ValidatePassword {
                    id,
                    password: self.entry.text().to_string(),
                }
            }
            Pending::Confirm { id: _ } => self.finish(PromptOutcome::Confirmed),
            Pending::Choice { id: _ } => {
                let selected = self
                    .choice_options
                    .get(self.choice_selected)
                    .cloned()
                    .unwrap_or_default();
                self.finish(PromptOutcome::Choice(selected))
            }
            Pending::Form { id: _ } => {
                let values = self
                    .form_fields
                    .iter()
                    .map(|field| (field.key.clone(), field.text().to_string()))
                    .collect();
                self.finish(PromptOutcome::Form(values))
            }
        }
    }

    /// Apply a validation result for an in-flight approve attempt.
    pub fn finish_validation(
        &mut self,
        id: u64,
        result: ValidationResult,
        now_ms: u64,
    ) -> StateStep {
        if self.pending != Some(Pending::Approve { id })
            || !self.validating
            || self.validation_deadline.is_none()
        {
            return StateStep::None;
        }
        self.validation_deadline = None;
        self.validating = false;
        self.spinner_visible = false;
        self.spinner.advance(false, now_ms);
        self.locked = false;
        if result.ok {
            self.finishing = true;
            self.locked = true;
            return StateStep::ApprovedNeedsPasswordFile { id };
        }
        self.last_error = Some(result.error);
        self.attempts += 1;
        if self.attempts >= 3 {
            let error = self.last_error.clone().unwrap_or_default();
            let attempts = self.attempts;
            return self.finish(PromptOutcome::Approve(ApproveResult::AuthFailed {
                error,
                attempts,
            }));
        }
        self.entry_red_error = true;
        self.focus = FocusTarget::Entry;
        StateStep::None
    }

    /// Complete an approved password attempt after its file is written.
    pub fn complete_approval(&mut self, id: u64, password_file: String) -> StateStep {
        if self.pending != Some(Pending::Approve { id }) || !self.finishing {
            return StateStep::None;
        }
        self.finish(PromptOutcome::Approve(ApproveResult::Approve {
            password_file: Some(password_file),
        }))
    }

    /// Drop a finishing approval when the password file cannot be written.
    pub fn abandon_approval(&mut self) {
        self.entry.clear();
        self.cleanup();
    }

    pub fn cancel(&mut self, _now_ms: u64) -> StateStep {
        if self.reservation.is_some() {
            return StateStep::None;
        }
        let Some(pending) = self.pending.clone() else {
            return StateStep::None;
        };
        if self.validating || self.locked || self.finishing {
            return StateStep::None;
        }
        match pending {
            Pending::Approve { id: _ } => self.finish(PromptOutcome::Approve(ApproveResult::Deny)),
            _ => self.finish(PromptOutcome::Cancelled),
        }
    }

    /// Advance time-based checks and timers.
    pub fn tick(&mut self, now_ms: u64) -> StateStep {
        self.advance_choice_flick(now_ms);
        self.spinner
            .advance(self.validating || self.spinner_visible, now_ms);
        if let Some(id) = self.reservation
            && self
                .probe_deadline
                .is_some_and(|deadline| now_ms >= deadline)
        {
            self.finish_cache_probe(id, CacheProbePurpose::Initial, false, now_ms);
            return StateStep::None;
        }
        if let Some(id) = self
            .pending
            .as_ref()
            .filter(|pending| matches!(pending, Pending::Approve { .. }))
            .map(Pending::id)
        {
            if let Some(purpose) = self.pending_probe
                && self
                    .probe_deadline
                    .is_some_and(|deadline| now_ms >= deadline)
            {
                return self.finish_cache_probe(id, purpose, false, now_ms);
            }
            if self.validating
                && self
                    .validation_deadline
                    .is_some_and(|deadline| now_ms >= deadline)
            {
                return self.finish_validation(
                    id,
                    ValidationResult::failure(VALIDATION_TIMEOUT_ERROR),
                    now_ms,
                );
            }
            if self.cache_mode
                && self.pending_probe.is_none()
                && !self.validating
                && self
                    .cache_watch_deadline
                    .is_some_and(|deadline| now_ms >= deadline)
            {
                self.cache_watch_deadline = None;
                self.pending_probe = Some(CacheProbePurpose::Watch);
                self.probe_deadline = Some(now_ms + CACHE_PROBE_TIMEOUT_MS);
                return StateStep::ProbeCache {
                    id,
                    purpose: CacheProbePurpose::Watch,
                };
            }
        }
        StateStep::None
    }

    /// Visual selection range for the entry, including the autofill suffix.
    pub fn entry_selection(&self) -> Option<(usize, usize)> {
        self.entry.selection().or(self.selection)
    }

    /// Visual selection range for one form field.
    pub fn field_visual_selection(&self, index: usize) -> Option<(usize, usize)> {
        let field = self.form_fields.get(index)?;
        field.input.selection().or(field.selection)
    }

    pub fn entry_display(&self) -> String {
        if self.entry_masked {
            "*".repeat(self.entry.char_count())
        } else {
            self.entry.text().to_string()
        }
    }

    pub fn field_display(&self, index: usize) -> String {
        let Some(field) = self.form_fields.get(index) else {
            return String::new();
        };
        if field.masked {
            "*".repeat(field.input.char_count())
        } else {
            field.input.text().to_string()
        }
    }
}

enum EditTarget {
    Entry,
    Field(usize),
}

enum AutofillFocus {
    Entry,
    Field(usize),
}

fn valid_number(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "nan" || lower == "+nan" || lower == "-nan" {
        return false;
    }
    if lower == "inf" || lower == "+inf" || lower == "-inf" {
        return false;
    }
    match trimmed.parse::<f64>() {
        Ok(value) => !value.is_nan(),
        Err(_) => false,
    }
}

/// Complete prompt driver over a state machine and an off-loop system dispatcher.
pub struct DialogController {
    state: DialogState,
    dispatcher: Box<dyn SystemDispatcher>,
    password_dir: PathBuf,
    outcome: Option<PromptOutcome>,
    next_seq: u64,
    pending_validation: Option<(u64, u64)>,
}

impl DialogController {
    pub fn new(
        state: DialogState,
        dispatcher: Box<dyn SystemDispatcher>,
        password_dir: PathBuf,
    ) -> Self {
        Self {
            state,
            dispatcher,
            password_dir,
            outcome: None,
            next_seq: 0,
            pending_validation: None,
        }
    }

    pub fn state(&self) -> &DialogState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut DialogState {
        &mut self.state
    }

    pub fn outcome(&self) -> Option<&PromptOutcome> {
        self.outcome.as_ref()
    }

    pub fn take_outcome(&mut self) -> Option<PromptOutcome> {
        self.outcome.take()
    }

    pub fn clear_outcome(&mut self) {
        self.outcome = None;
    }

    fn next_seq(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    fn prune_pending(&mut self) {
        if self.pending_validation.is_some_and(|(_, id)| {
            !self.state.is_validating() || self.state.active_id() != Some(id)
        }) {
            self.pending_validation = None;
        }
    }

    /// Dispatch system work off the loop and apply any results already ready.
    fn advance(&mut self, mut step: StateStep, now_ms: u64) -> Result<(), PromptFailure> {
        loop {
            match step {
                StateStep::None => {
                    self.prune_pending();
                    return Ok(());
                }
                StateStep::Finished(outcome) => {
                    self.pending_validation = None;
                    self.outcome = Some(outcome);
                    return Ok(());
                }
                StateStep::ProbeCache { id, purpose } => {
                    let seq = self.next_seq();
                    self.dispatcher.probe_cache(seq, id, purpose);
                    return self.drain_ready(now_ms);
                }
                StateStep::ValidatePassword { id, password } => {
                    let seq = self.next_seq();
                    self.pending_validation = Some((seq, id));
                    self.dispatcher.validate_password(seq, id, password);
                    return self.drain_ready(now_ms);
                }
                StateStep::ApprovedNeedsPasswordFile { id } => {
                    let password = self.state.entry.text().to_string();
                    match write_password_file(&self.password_dir, &password) {
                        Ok(path) => {
                            step = self
                                .state
                                .complete_approval(id, path.to_string_lossy().into_owned());
                        }
                        Err(error) => {
                            self.state.abandon_approval();
                            return Err(PromptFailure::Internal(format!(
                                "could not write password file: {error}"
                            )));
                        }
                    }
                }
            }
        }
    }

    fn drain_ready(&mut self, now_ms: u64) -> Result<(), PromptFailure> {
        loop {
            let results = self.dispatcher.try_results();
            if results.is_empty() {
                self.prune_pending();
                return Ok(());
            }
            for result in results {
                let step = match result {
                    WorkerResult::Probed {
                        id, purpose, valid, ..
                    } => self.state.finish_cache_probe(id, purpose, valid, now_ms),
                    WorkerResult::Validated { seq, id, result } => {
                        if self.pending_validation != Some((seq, id)) {
                            StateStep::None
                        } else {
                            self.pending_validation = None;
                            self.state.finish_validation(id, result, now_ms)
                        }
                    }
                };
                self.advance(step, now_ms)?;
            }
        }
    }

    /// Earliest dialog timer or spinner frame deadline.
    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        self.state.next_deadline_ms(now_ms)
    }

    pub fn open_ask(&mut self, request: PromptRequest, now_ms: u64) -> Result<(), PromptFailure> {
        self.outcome = None;
        self.state.open_ask(request, now_ms)
    }

    pub fn open_confirm(
        &mut self,
        payload: ConfirmPayload,
        now_ms: u64,
    ) -> Result<(), PromptFailure> {
        self.outcome = None;
        self.state.open_confirm(payload, now_ms)
    }

    pub fn open_choice(
        &mut self,
        payload: ChoicePayload,
        now_ms: u64,
    ) -> Result<(), PromptFailure> {
        self.outcome = None;
        self.state.open_choice(payload, now_ms)
    }

    pub fn open_form(&mut self, payload: FormPayload, now_ms: u64) -> Result<(), PromptFailure> {
        self.outcome = None;
        self.state.open_form(payload, now_ms)
    }

    pub fn open_approve(
        &mut self,
        payload: ApprovePayload,
        now_ms: u64,
    ) -> Result<(), PromptFailure> {
        self.outcome = None;
        let step = self.state.open_approve(payload, now_ms)?;
        self.advance(step, now_ms)
    }

    pub fn submit(&mut self, now_ms: u64) -> Result<(), PromptFailure> {
        let step = self.state.submit(now_ms);
        self.advance(step, now_ms)
    }

    pub fn tick(&mut self, now_ms: u64) -> Result<(), PromptFailure> {
        self.drain_ready(now_ms)?;
        let step = self.state.tick(now_ms);
        self.prune_pending();
        self.advance(step, now_ms)?;
        self.drain_ready(now_ms)
    }

    pub fn cancel(&mut self, now_ms: u64) -> Result<(), PromptFailure> {
        let step = self.state.cancel(now_ms);
        self.advance(step, now_ms)
    }

    pub fn pointer_move(&mut self, point: tinshell_draw::Point) {
        self.state.pointer_move(point);
    }

    pub fn pointer_leave(&mut self) {
        self.state.pointer_leave();
    }

    pub fn click(&mut self, point: tinshell_draw::Point, now_ms: u64) -> Result<(), PromptFailure> {
        let step = self.state.click(point, now_ms);
        self.advance(step, now_ms)
    }

    pub fn scroll(&mut self, point: tinshell_draw::Point, dy: f64) -> bool {
        self.state.scroll(point, dy)
    }

    pub fn key(
        &mut self,
        key: Key,
        modifiers: Modifiers,
        now_ms: u64,
    ) -> Result<(), PromptFailure> {
        let step = self.state.key(key, modifiers, now_ms);
        self.advance(step, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base64;
    use crate::system::{PasswordValidator, SudoProbe};
    use serde_json::json;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn scratch() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tinshell-promptd-state-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ask(mode: InputMode, placeholder: Option<&str>) -> PromptRequest {
        PromptRequest {
            mode,
            title: "Input".into(),
            body: Some("Body".into()),
            placeholder: placeholder.map(ToString::to_string),
        }
    }

    fn approve(cache: Option<bool>) -> ApprovePayload {
        ApprovePayload {
            title: None,
            commands: vec![ApproveCommand {
                command: "echo ok".into(),
                justification: Some("test".into()),
            }],
            justification: Some("Run test".into()),
            error: None,
            cache_valid: cache,
        }
    }

    #[derive(Clone)]
    struct FakeProbe {
        result: Rc<RefCell<bool>>,
        calls: Rc<RefCell<usize>>,
    }

    impl FakeProbe {
        fn new(result: bool) -> Self {
            Self {
                result: Rc::new(RefCell::new(result)),
                calls: Rc::new(RefCell::new(0)),
            }
        }
    }

    impl SudoProbe for FakeProbe {
        fn cache_valid(&mut self) -> bool {
            *self.calls.borrow_mut() += 1;
            *self.result.borrow()
        }
    }

    #[derive(Clone)]
    struct FakeValidator {
        results: Rc<RefCell<Vec<ValidationResult>>>,
        seen: Rc<RefCell<Vec<String>>>,
    }

    impl FakeValidator {
        fn ok() -> Self {
            Self::sequence(vec![ValidationResult::success()])
        }
        fn sequence(results: Vec<ValidationResult>) -> Self {
            Self {
                results: Rc::new(RefCell::new(results)),
                seen: Rc::new(RefCell::new(Vec::new())),
            }
        }
    }

    impl PasswordValidator for FakeValidator {
        fn validate(&mut self, password: &str) -> ValidationResult {
            self.seen.borrow_mut().push(password.to_string());
            let mut results = self.results.borrow_mut();
            if results.len() > 1 {
                results.remove(0)
            } else {
                results
                    .first()
                    .cloned()
                    .unwrap_or_else(|| ValidationResult::failure("Authentication failure"))
            }
        }
    }

    struct InlineDispatcher {
        prober: Box<dyn SudoProbe>,
        validator: Box<dyn PasswordValidator>,
        results: Vec<WorkerResult>,
    }

    impl SystemDispatcher for InlineDispatcher {
        fn probe_cache(&mut self, seq: u64, id: u64, purpose: CacheProbePurpose) {
            let valid = self.prober.cache_valid();
            self.results.push(WorkerResult::Probed {
                seq,
                id,
                purpose,
                valid,
            });
        }

        fn validate_password(&mut self, seq: u64, id: u64, password: String) {
            let result = self.validator.validate(&password);
            self.results
                .push(WorkerResult::Validated { seq, id, result });
        }

        fn try_results(&mut self) -> Vec<WorkerResult> {
            std::mem::take(&mut self.results)
        }
    }

    fn controller(
        home: PathBuf,
        probe: FakeProbe,
        validator: FakeValidator,
    ) -> (DialogController, PathBuf) {
        let dir = scratch();
        (
            DialogController::new(
                DialogState::with_home(home),
                Box::new(InlineDispatcher {
                    prober: Box::new(probe),
                    validator: Box::new(validator),
                    results: Vec::new(),
                }),
                dir.clone(),
            ),
            dir,
        )
    }

    #[test]
    fn ask_modes_validate_submit_and_mask() {
        let (mut ctrl, dir) = controller(
            PathBuf::from("/tmp"),
            FakeProbe::new(false),
            FakeValidator::ok(),
        );
        ctrl.open_ask(ask(InputMode::Masked, None), 0).unwrap();
        assert!(ctrl.state().entry_masked);
        assert!(ctrl.state().eye_visible);
        ctrl.state_mut().type_text("fixture-pass");
        assert_eq!(ctrl.state().entry_display(), "************");
        ctrl.state_mut().toggle_eye();
        assert_eq!(ctrl.state().entry_display(), "fixture-pass");
        ctrl.submit(0).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Text("fixture-pass".into()))
        );

        ctrl.open_ask(ask(InputMode::Number, None), 10).unwrap();
        ctrl.state_mut().type_text("abc");
        ctrl.submit(10).unwrap();
        assert_eq!(ctrl.take_outcome(), None);
        ctrl.state_mut().entry.set_text("12.5");
        ctrl.submit(10).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Text("12.5".into()))
        );
        ctrl.open_ask(ask(InputMode::Number, None), 20).unwrap();
        ctrl.submit(20).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Text(String::new()))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn path_placeholder_seeds_text_mode_only() {
        let root = scratch();
        let (mut ctrl, dir) = controller(root.clone(), FakeProbe::new(false), FakeValidator::ok());
        ctrl.open_ask(ask(InputMode::Text, Some("/tmp/demo")), 0)
            .unwrap();
        assert_eq!(ctrl.state().entry.text(), "/tmp/demo");
        ctrl.cancel(0).unwrap();
        assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Cancelled));
        ctrl.open_ask(ask(InputMode::Masked, Some("/tmp/demo")), 0)
            .unwrap();
        assert_eq!(ctrl.state().entry.text(), "");
        ctrl.cancel(0).unwrap();
        ctrl.open_ask(ask(InputMode::Number, Some("/tmp/demo")), 0)
            .unwrap();
        assert_eq!(ctrl.state().entry.text(), "");
        ctrl.cancel(0).unwrap();
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn approve_payload_error_is_kept_and_cleared_between_dialogs() {
        let mut state = DialogState::with_home(PathBuf::from("/tmp"));
        let mut payload = approve(Some(false));
        payload.error = Some("Previous approval failed".into());
        state.open_approve(payload, 0).unwrap();
        assert_eq!(
            state.approve_error.as_deref(),
            Some("Previous approval failed")
        );
        state.cancel(0);
        assert!(state.approve_error.is_none());
        state
            .open_confirm(
                ConfirmPayload {
                    title: "Next".into(),
                    body: None,
                    ok_label: None,
                    cancel_label: None,
                },
                10,
            )
            .unwrap();
        assert!(state.approve_error.is_none());
    }

    #[test]
    fn confirm_choice_and_form_return_expected_outcomes() {
        let (mut ctrl, dir) = controller(
            PathBuf::from("/tmp"),
            FakeProbe::new(false),
            FakeValidator::ok(),
        );
        ctrl.open_confirm(
            ConfirmPayload {
                title: "Continue?".into(),
                body: None,
                ok_label: Some("Yes".into()),
                cancel_label: Some("No".into()),
            },
            0,
        )
        .unwrap();
        ctrl.submit(0).unwrap();
        assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Confirmed));

        ctrl.open_choice(
            ChoicePayload {
                title: "Pick".into(),
                body: None,
                options: vec!["one".into(), "two".into()],
            },
            0,
        )
        .unwrap();
        ctrl.state_mut().select_choice(1);
        ctrl.submit(0).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Choice("two".into()))
        );

        ctrl.open_form(
            FormPayload {
                title: "Details".into(),
                body: Some("Fill".into()),
                fields: vec![
                    crate::dialog::FormField {
                        key: "name".into(),
                        label: "Name".into(),
                        masked: false,
                    },
                    crate::dialog::FormField {
                        key: "secret".into(),
                        label: "Secret".into(),
                        masked: true,
                    },
                ],
            },
            0,
        )
        .unwrap();
        ctrl.state_mut().type_text("Ada");
        ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
        ctrl.state_mut().type_text("fixture-pass");
        assert_eq!(ctrl.state().field_display(1), "************");
        ctrl.submit(0).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Form(vec![
                ("name".into(), "Ada".into()),
                ("secret".into(), "fixture-pass".into())
            ]))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn busy_rejects_a_second_prompt_and_cancel_is_deny_for_approve() {
        let (mut ctrl, dir) = controller(
            PathBuf::from("/tmp"),
            FakeProbe::new(false),
            FakeValidator::ok(),
        );
        ctrl.open_ask(ask(InputMode::Text, None), 0).unwrap();
        assert_eq!(
            ctrl.open_confirm(
                ConfirmPayload {
                    title: "x".into(),
                    body: None,
                    ok_label: None,
                    cancel_label: None,
                },
                0
            ),
            Err(PromptFailure::Busy)
        );
        ctrl.cancel(0).unwrap();
        assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Cancelled));
        ctrl.state_mut()
            .open_approve(approve(Some(true)), 0)
            .unwrap();
        ctrl.cancel(0).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Approve(ApproveResult::Deny))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_valid_trusted_approval_commits_without_password() {
        let (mut ctrl, dir) = controller(
            PathBuf::from("/tmp"),
            FakeProbe::new(false),
            FakeValidator::ok(),
        );
        ctrl.open_approve(approve(Some(true)), 0).unwrap();
        assert!(ctrl.state().cache_mode);
        assert!(!ctrl.state().entry_visible);
        assert_eq!(
            ctrl.state().note.as_ref().map(|line| line.text.as_str()),
            Some(CACHE_NOTE)
        );
        assert_eq!(ctrl.state().cache_watch_deadline(), None);
        ctrl.submit(0).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Approve(ApproveResult::Approve {
                password_file: None
            }))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_invalid_uses_password_and_writes_private_file() {
        let (mut ctrl, dir) = controller(
            PathBuf::from("/tmp"),
            FakeProbe::new(false),
            FakeValidator::ok(),
        );
        ctrl.open_approve(approve(Some(false)), 0).unwrap();
        assert!(!ctrl.state().cache_mode);
        assert!(ctrl.state().entry_visible);
        ctrl.submit(0).unwrap();
        assert_eq!(ctrl.take_outcome(), None);
        ctrl.state_mut().type_text("fixture-pass");
        ctrl.submit(0).unwrap();
        let Some(PromptOutcome::Approve(ApproveResult::Approve {
            password_file: Some(path),
        })) = ctrl.take_outcome()
        else {
            panic!("expected approve with password file");
        };
        let path = PathBuf::from(path);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"fixture-pass\n");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(dir);
    }

    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn wrong_password_retries_red_then_fails_on_third_attempt() {
        let validator = FakeValidator::sequence(vec![
            ValidationResult::failure("Authentication failure"),
            ValidationResult::failure("Authentication failure"),
            ValidationResult::failure("Authentication failure"),
        ]);
        let (mut ctrl, dir) = controller(PathBuf::from("/tmp"), FakeProbe::new(false), validator);
        ctrl.open_approve(approve(Some(false)), 0).unwrap();
        ctrl.state_mut().type_text("fixture-pass");
        ctrl.submit(10).unwrap();
        assert_eq!(ctrl.take_outcome(), None);
        assert!(ctrl.state().entry_red_error);
        assert_eq!(ctrl.state().attempts, 1);
        ctrl.state_mut().insert_char('x');
        assert!(!ctrl.state().entry_red_error);
        ctrl.submit(20).unwrap();
        assert_eq!(ctrl.state().attempts, 2);
        assert_eq!(ctrl.take_outcome(), None);
        ctrl.submit(30).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Approve(ApproveResult::AuthFailed {
                error: "Authentication failure".into(),
                attempts: 3
            }))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn validation_locks_input_and_times_out_at_eight_seconds() {
        let mut state = DialogState::with_home(PathBuf::from("/tmp"));
        state.open_approve(approve(Some(false)), 0).unwrap();
        state.type_text("fixture-pass");
        let step = state.submit(100);
        assert!(matches!(step, StateStep::ValidatePassword { .. }));
        assert!(state.validating);
        assert!(state.locked);
        assert!(state.spinner_visible);
        assert!(!state.insert_char('x'));
        assert!(matches!(state.cancel(100), StateStep::None));
        assert_eq!(
            state.key(Key::Escape, Modifiers::default(), 100),
            StateStep::None
        );
        assert_eq!(state.tick(8099), StateStep::None);
        let step = state.tick(8100);
        assert!(matches!(step, StateStep::None));
        assert!(!state.validating);
        assert!(state.entry_red_error);
        assert_eq!(state.attempts, 1);
        assert_eq!(state.last_error.as_deref(), Some(VALIDATION_TIMEOUT_ERROR));
    }

    #[test]
    fn validation_spinner_rotates_on_frame_deadline_and_eases_to_stop() {
        let mut state = DialogState::with_home(PathBuf::from("/tmp"));
        state.open_approve(approve(Some(false)), 0).unwrap();
        state.type_text("fixture-pass");
        let step = state.submit(100);
        let StateStep::ValidatePassword { id, .. } = step else {
            panic!("expected validation step");
        };
        assert!(state.validating);
        assert_eq!(state.next_deadline_ms(100), Some(116));
        state.tick(116);
        let first = state.spinner_angle();
        assert!(first > 0.0);
        assert_eq!(state.next_deadline_ms(116), Some(132));
        state.tick(132);
        let second = state.spinner_angle();
        assert!(second > first);
        let _ = state.finish_validation(id, ValidationResult::failure("denied"), 132);
        assert!(!state.validating);
        assert!(!state.spinner_visible);
        let mut now = 132;
        let mut previous = second;
        while let Some(deadline) = state.next_deadline_ms(now) {
            assert!(deadline > now);
            now = deadline;
            state.tick(now);
            let angle = state.spinner_angle();
            assert!(angle <= previous + 1e-9);
            previous = angle;
            assert!(now <= 132 + SPINNER_EASE_BACK_MS);
        }
        assert_eq!(now, 132 + SPINNER_EASE_BACK_MS);
        assert!(previous.abs() < 1e-9);
        assert_eq!(state.next_deadline_ms(now), None);
    }

    #[test]
    fn absent_cache_valid_uses_local_probe_and_watch() {
        let probe = FakeProbe::new(false);
        let (mut ctrl, dir) = controller(PathBuf::from("/tmp"), probe.clone(), FakeValidator::ok());
        ctrl.open_approve(approve(None), 0).unwrap();
        assert_eq!(*probe.calls.borrow(), 1);
        assert!(!ctrl.state().cache_mode);
        assert!(ctrl.state().entry_visible);
        ctrl.cancel(0).unwrap();
        assert_eq!(
            ctrl.take_outcome(),
            Some(PromptOutcome::Approve(ApproveResult::Deny))
        );

        *probe.result.borrow_mut() = true;
        ctrl.open_approve(approve(None), 1000).unwrap();
        assert_eq!(*probe.calls.borrow(), 2);
        assert!(ctrl.state().cache_mode);
        assert_eq!(ctrl.state().cache_watch_deadline(), Some(21000));

        *probe.result.borrow_mut() = false;
        ctrl.tick(21000).unwrap();
        assert_eq!(*probe.calls.borrow(), 3);
        assert!(!ctrl.state().cache_mode);
        assert!(ctrl.state().entry_visible);
        let note = ctrl.state().note.clone().unwrap();
        assert_eq!(note.text, CACHE_EXPIRED_NOTE);
        assert!(note.warn);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_watch_reprobes_before_approval_and_expires_to_password() {
        let probe = FakeProbe::new(true);
        let (mut ctrl, dir) = controller(PathBuf::from("/tmp"), probe.clone(), FakeValidator::ok());
        ctrl.open_approve(approve(None), 0).unwrap();
        assert!(ctrl.state().cache_mode);
        *probe.result.borrow_mut() = false;
        ctrl.submit(100).unwrap();
        assert_eq!(ctrl.take_outcome(), None);
        assert!(!ctrl.state().cache_mode);
        assert!(ctrl.state().entry_visible);
        assert!(ctrl.state().note.as_ref().unwrap().warn);
        assert_eq!(ctrl.state().note.as_ref().unwrap().text, CACHE_EXPIRED_NOTE);
        assert_eq!(*probe.calls.borrow(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cache_recheck_locks_dialog_and_blocks_escape() {
        let mut state = DialogState::with_home(PathBuf::from("/tmp"));
        let step = state.open_approve(approve(None), 0).unwrap();
        let StateStep::ProbeCache { id, purpose } = step else {
            panic!("expected initial cache probe");
        };
        state.finish_cache_probe(id, purpose, true, 0);
        assert!(state.cache_mode);
        let step = state.submit(100);
        let StateStep::ProbeCache { id, purpose } = step else {
            panic!("expected submit cache probe");
        };
        assert_eq!(purpose, CacheProbePurpose::Submit);
        assert!(state.validating);
        assert!(state.locked);
        assert!(state.spinner_visible);
        assert_eq!(
            state.key(Key::Escape, Modifiers::default(), 100),
            StateStep::None
        );
        assert_eq!(state.cancel(100), StateStep::None);
        assert_eq!(
            state.finish_cache_probe(id, purpose, true, 100),
            StateStep::Finished(PromptOutcome::Approve(ApproveResult::Approve {
                password_file: None
            }))
        );
    }

    #[test]
    fn initial_probe_timeout_opens_password_mode() {
        let mut state = DialogState::with_home(PathBuf::from("/tmp"));
        let step = state.open_approve(approve(None), 0).unwrap();
        assert!(matches!(
            step,
            StateStep::ProbeCache {
                purpose: CacheProbePurpose::Initial,
                ..
            }
        ));
        assert!(!state.visible);
        assert!(state.is_busy());
        assert_eq!(state.cancel(100), StateStep::None);
        assert!(!state.visible);
        state.tick(8000);
        assert!(state.visible);
        assert!(state.entry_visible);
        assert!(!state.cache_mode);
    }

    #[test]
    fn validation_success_locks_window_until_file_and_resets_next_placement() {
        let (mut ctrl, dir) = controller(
            PathBuf::from("/tmp"),
            FakeProbe::new(false),
            FakeValidator::ok(),
        );
        ctrl.open_approve(approve(Some(false)), 0).unwrap();
        ctrl.state_mut().type_text("fixture-pass");
        ctrl.submit(0).unwrap();
        assert!(!ctrl.state().visible);
        let _ = ctrl.take_outcome().unwrap();
        ctrl.open_confirm(
            ConfirmPayload {
                title: "Next".into(),
                body: None,
                ok_label: None,
                cancel_label: None,
            },
            10,
        )
        .unwrap();
        assert!(!ctrl.state().validating);
        assert!(!ctrl.state().spinner_visible);
        assert!(!ctrl.state().locked);
        assert!(ctrl.state().note.is_none());
        assert_eq!(ctrl.state().title, "Next");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn key_routing_handles_escape_enter_eye_and_choice_clicks() {
        let (mut ctrl, dir) = controller(
            PathBuf::from("/tmp"),
            FakeProbe::new(false),
            FakeValidator::ok(),
        );
        ctrl.open_ask(ask(InputMode::Text, None), 0).unwrap();
        ctrl.key(Key::Character('a'), Modifiers::default(), 0)
            .unwrap();
        ctrl.key(Key::Escape, Modifiers::default(), 0).unwrap();
        assert!(ctrl.take_outcome().unwrap().is_cancelled());
        ctrl.open_choice(
            ChoicePayload {
                title: "Pick".into(),
                body: None,
                options: vec!["a".into(), "b".into()],
            },
            0,
        )
        .unwrap();
        ctrl.state_mut().select_choice(1);
        ctrl.key(Key::Enter, Modifiers::default(), 0).unwrap();
        assert_eq!(ctrl.take_outcome(), Some(PromptOutcome::Choice("b".into())));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn form_fields_move_focus_and_keep_independent_autofill() {
        let root = scratch();
        std::fs::create_dir_all(root.join("Alpha")).unwrap();
        std::fs::create_dir_all(root.join("Beta")).unwrap();
        let (mut ctrl, dir) = controller(root.clone(), FakeProbe::new(false), FakeValidator::ok());
        ctrl.open_form(
            FormPayload {
                title: "Paths".into(),
                body: None,
                fields: vec![
                    crate::dialog::FormField {
                        key: "one".into(),
                        label: "One".into(),
                        masked: false,
                    },
                    crate::dialog::FormField {
                        key: "two".into(),
                        label: "Two".into(),
                        masked: false,
                    },
                ],
            },
            0,
        )
        .unwrap();
        ctrl.state_mut().type_text(&format!("{}/", root.display()));
        ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
        assert!(ctrl.state().form_fields[0].text().ends_with("Alpha/"));
        ctrl.key(Key::Right, Modifiers::default(), 0).unwrap();
        ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
        assert_eq!(ctrl.state().focus, FocusTarget::FormField(1));
        assert_eq!(ctrl.state().form_fields[1].text(), "");
        ctrl.state_mut().type_text(&format!("{}/", root.display()));
        ctrl.key(Key::Tab, Modifiers::default(), 0).unwrap();
        assert!(ctrl.state().form_fields[1].text().ends_with("Alpha/"));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn json_form_values_preserve_order_and_payload_errors() {
        let values = vec![
            ("b".to_string(), "2".to_string()),
            ("a".to_string(), "1".to_string()),
        ];
        assert_eq!(
            crate::dialog::form_values_to_json(&values),
            json!({"b": "2", "a": "1"})
        );
        assert_eq!(base64::encode(b"{}"), "e30=");
    }
}
