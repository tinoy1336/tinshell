//! Window and layer-shell specifications for tinshell v2.
//! Holds shared descriptors, input-region arithmetic, sizing rules and protocol
//! names. Production names match compositor rules; development names carry a tag.

use tinshell_paths::Deployment;

pub use wayland_protocols::ext::session_lock::v1::client as session_lock_protocol;
pub use wayland_protocols_wlr::layer_shell::v1::client as layer_shell_protocol;

use layer_shell_protocol::zwlr_layer_shell_v1::Layer as WlrLayer;
use layer_shell_protocol::zwlr_layer_surface_v1::Anchor as WlrAnchor;
use layer_shell_protocol::zwlr_layer_surface_v1::KeyboardInteractivity as WlrKeyboard;

/// Device source of a pointer scroll axis event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AxisSource {
    #[default]
    Unknown,
    Wheel,
    Finger,
    Continuous,
}

impl AxisSource {
    /// True for touchpad and continuous axis sources that carry pixel deltas
    /// suitable for kinetic scrolling.
    pub fn is_touchpad(self) -> bool {
        matches!(self, Self::Finger | Self::Continuous)
    }
}

/// Modifier state delivered with a key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub super_key: bool,
    pub caps_lock: bool,
    pub num_lock: bool,
}

/// Layer-shell namespaces owned by shell windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerNamespace {
    DockPill,
    DockMenu,
    DockMenuScrim,
    DockCorner,
    Launcher,
    NotificationsCentre,
    NotificationsPopup,
    KeyboardMain,
    ClipboardPicker,
    Promptd,
    Greeter,
    SessionOverlay,
}

impl LayerNamespace {
    pub const ALL: [LayerNamespace; 12] = [
        LayerNamespace::DockPill,
        LayerNamespace::DockMenu,
        LayerNamespace::DockMenuScrim,
        LayerNamespace::DockCorner,
        LayerNamespace::Launcher,
        LayerNamespace::NotificationsCentre,
        LayerNamespace::NotificationsPopup,
        LayerNamespace::KeyboardMain,
        LayerNamespace::ClipboardPicker,
        LayerNamespace::Promptd,
        LayerNamespace::Greeter,
        LayerNamespace::SessionOverlay,
    ];

    /// Production namespace used by compositor rules.
    pub const fn production_name(self) -> &'static str {
        match self {
            LayerNamespace::DockPill => "dock-pill",
            LayerNamespace::DockMenu => "dock-menu",
            LayerNamespace::DockMenuScrim => "dock-menu-scrim",
            LayerNamespace::DockCorner => "dock-corner",
            LayerNamespace::Launcher => "launcher",
            LayerNamespace::NotificationsCentre => "notifications-centre",
            LayerNamespace::NotificationsPopup => "notifications-popup",
            LayerNamespace::KeyboardMain => "keyboard-main",
            LayerNamespace::ClipboardPicker => "clipboard-picker",
            LayerNamespace::Promptd => "promptd",
            LayerNamespace::Greeter => "greeter",
            LayerNamespace::SessionOverlay => "session-overlay",
        }
    }
}

/// XDG toplevel app ids owned by shell apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowAppId {
    Notes,
    Files,
    Annotate,
    Media,
    Portal,
}

impl WindowAppId {
    pub const ALL: [WindowAppId; 5] = [
        WindowAppId::Notes,
        WindowAppId::Files,
        WindowAppId::Annotate,
        WindowAppId::Media,
        WindowAppId::Portal,
    ];

    /// Production app id used by compositor rules.
    pub const fn production_id(self) -> &'static str {
        match self {
            WindowAppId::Notes => "io.Astal.notes",
            WindowAppId::Files => "io.Astal.files",
            WindowAppId::Annotate => "io.Astal.annotate",
            WindowAppId::Media => "io.Astal.media",
            WindowAppId::Portal => "io.Astal.portal",
        }
    }
}

/// Window class used by the promptd external fallback dialog.
pub const PROMPTD_FALLBACK_CLASS: &str = "yad";

/// Pointer cursor role requested for a hit region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorRole {
    #[default]
    Default,
    Pointer,
    Text,
    EwResize,
    NsResize,
    Grab,
    Grabbing,
}

/// Production greeter namespace used by the greeter compositor rule.
pub const GREETER_NAMESPACE: &str = "greeter";

/// Name source for one deployment instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowIdentity {
    deployment: Deployment,
    instance: String,
}

impl WindowIdentity {
    /// Production names matching compositor rules.
    pub fn production() -> Self {
        Self {
            deployment: Deployment::Production,
            instance: "shell".to_string(),
        }
    }

    /// Development names distinct from every production name.
    pub fn development(instance: impl Into<String>) -> Self {
        Self {
            deployment: Deployment::Development,
            instance: instance.into(),
        }
    }

    pub fn deployment(&self) -> Deployment {
        self.deployment
    }

    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// Layer namespace for a role in this deployment.
    pub fn layer_namespace(&self, role: LayerNamespace) -> String {
        match self.deployment {
            Deployment::Production => role.production_name().to_string(),
            Deployment::Development => format!(
                "tinshell-v2-dev-{}-{}",
                self.instance,
                role.production_name()
            ),
        }
    }

    /// App id for an XDG toplevel in this deployment.
    pub fn app_id(&self, app: WindowAppId) -> String {
        match self.deployment {
            Deployment::Production => app.production_id().to_string(),
            Deployment::Development => {
                format!("{}.v2dev.{}", app.production_id(), self.instance)
            }
        }
    }
}

/// Layer-shell stacking layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Background,
    Bottom,
    Top,
    Overlay,
}

impl Layer {
    pub fn to_wlr(self) -> WlrLayer {
        match self {
            Layer::Background => WlrLayer::Background,
            Layer::Bottom => WlrLayer::Bottom,
            Layer::Top => WlrLayer::Top,
            Layer::Overlay => WlrLayer::Overlay,
        }
    }
}

/// Layer-surface edge anchors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Anchors(u8);

impl Anchors {
    pub const NONE: Self = Self(0);
    pub const TOP: Self = Self(1);
    pub const BOTTOM: Self = Self(2);
    pub const LEFT: Self = Self(4);
    pub const RIGHT: Self = Self(8);
    pub const FULLSCREEN: Self = Self(1 | 2 | 4 | 8);

    pub const fn bits(self) -> u8 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Layer-shell anchor bits for the wire request.
    pub fn to_wlr(self) -> WlrAnchor {
        let mut anchor = WlrAnchor::empty();
        if self.contains(Self::TOP) {
            anchor |= WlrAnchor::Top;
        }
        if self.contains(Self::BOTTOM) {
            anchor |= WlrAnchor::Bottom;
        }
        if self.contains(Self::LEFT) {
            anchor |= WlrAnchor::Left;
        }
        if self.contains(Self::RIGHT) {
            anchor |= WlrAnchor::Right;
        }
        anchor
    }
}

/// Layer-shell keyboard mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyboardInteractivity {
    None,
    OnDemand,
    Exclusive,
}

impl KeyboardInteractivity {
    pub fn to_wlr(self) -> WlrKeyboard {
        match self {
            KeyboardInteractivity::None => WlrKeyboard::None,
            KeyboardInteractivity::OnDemand => WlrKeyboard::OnDemand,
            KeyboardInteractivity::Exclusive => WlrKeyboard::Exclusive,
        }
    }
}

/// Layer-shell surface width or height constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceDimension {
    Auto,
    Px(u32),
}

impl SurfaceDimension {
    /// Value sent on the wire; 0 asks the compositor to size the axis.
    pub const fn wire_value(self) -> u32 {
        match self {
            SurfaceDimension::Auto => 0,
            SurfaceDimension::Px(value) => value,
        }
    }
}

/// Content-derived logical extent for a content-sized surface.
/// A `None` axis leaves the declared layer dimension unchanged, so a
/// full-width surface can report only its content height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ContentExtent {
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl ContentExtent {
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width: Some(width),
            height: Some(height),
        }
    }

    pub const fn axes(width: Option<u32>, height: Option<u32>) -> Self {
        Self { width, height }
    }

    pub const fn height(height: u32) -> Self {
        Self {
            width: None,
            height: Some(height),
        }
    }

    pub const fn width(width: u32) -> Self {
        Self {
            width: Some(width),
            height: None,
        }
    }

    /// Whole logical pixel axis, ignoring zero and non-positive values.
    fn dimension(current: SurfaceDimension, desired: Option<u32>) -> SurfaceDimension {
        match desired {
            Some(value) if value > 0 => SurfaceDimension::Px(value),
            _ => current,
        }
    }

    /// Reconcile this extent into a layer surface's declared dimensions.
    pub fn apply_to_layer(&self, layer: &mut LayerSurfaceSpec) {
        layer.width = Self::dimension(layer.width, self.width);
        layer.height = Self::dimension(layer.height, self.height);
    }
}

/// Layer-shell margins in surface pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Margins {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

impl Margins {
    pub const fn all(value: i32) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }
}

/// Complete layer-surface descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSurfaceSpec {
    pub namespace: String,
    pub layer: Layer,
    pub anchors: Anchors,
    pub exclusive_zone: i32,
    pub margins: Margins,
    pub keyboard: KeyboardInteractivity,
    pub width: SurfaceDimension,
    pub height: SurfaceDimension,
    /// Compositor blur region in surface-local logical pixels. Empty leaves
    /// the surface without a background effect.
    pub blur_region: InputRegion,
}

impl LayerSurfaceSpec {
    pub fn new(namespace: impl Into<String>, layer: Layer) -> Self {
        Self {
            namespace: namespace.into(),
            layer,
            anchors: Anchors::NONE,
            exclusive_zone: 0,
            margins: Margins::default(),
            keyboard: KeyboardInteractivity::None,
            width: SurfaceDimension::Auto,
            height: SurfaceDimension::Auto,
            blur_region: InputRegion::new(),
        }
    }

    pub fn anchors(mut self, anchors: Anchors) -> Self {
        self.anchors = anchors;
        self
    }

    pub fn keyboard(mut self, keyboard: KeyboardInteractivity) -> Self {
        self.keyboard = keyboard;
        self
    }

    pub fn size(mut self, width: SurfaceDimension, height: SurfaceDimension) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    pub fn margins(mut self, margins: Margins) -> Self {
        self.margins = margins;
        self
    }

    pub fn exclusive_zone(mut self, zone: i32) -> Self {
        self.exclusive_zone = zone;
        self
    }

    /// Limit the compositor background blur to these surface rectangles.
    pub fn blur_region(mut self, region: InputRegion) -> Self {
        self.blur_region = region;
        self
    }

    /// Wire values for the configure `.set_size(width, height)` call.
    pub const fn wire_size(&self) -> (u32, u32) {
        (self.width.wire_value(), self.height.wire_value())
    }
}

/// Integer surface rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Half-open containment: left and top edges included, right and bottom
    /// edges excluded.
    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }

    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }
}

/// Input region made of axis-aligned rectangles.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputRegion {
    rects: Vec<RectI>,
}

impl InputRegion {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a rectangle, ignoring empty ones.
    pub fn add(&mut self, rect: RectI) {
        if !rect.is_empty() {
            self.rects.push(rect);
        }
    }

    /// Add every rectangle of another region.
    pub fn union(&mut self, other: &InputRegion) {
        for rect in &other.rects {
            self.add(*rect);
        }
    }

    /// True when the point falls inside any rectangle.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.rects.iter().any(|rect| rect.contains(x, y))
    }

    /// True when the region accepts no pointer input.
    pub fn is_empty(&self) -> bool {
        self.rects.is_empty()
    }

    pub fn rects(&self) -> &[RectI] {
        &self.rects
    }
}

/// One axis sizing rule for a floating window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeRule {
    /// Pins the size regardless of a compositor configure hint.
    Fixed(u32),
    /// Uses the configure hint clamped between minimum and maximum, falling
    /// back to the preferred size when no hint exists.
    Clamped { min: u32, max: u32, preferred: u32 },
}

impl SizeRule {
    pub fn resolve(self, hint: Option<u32>) -> u32 {
        match self {
            SizeRule::Fixed(value) => value,
            SizeRule::Clamped {
                min,
                max,
                preferred,
            } => hint.unwrap_or(preferred).clamp(min, max),
        }
    }
}

/// Floating window sizing rules on both axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSizeRules {
    pub width: SizeRule,
    pub height: SizeRule,
}

impl WindowSizeRules {
    /// Pinned width and height, used by compositor rule matching and fresh
    /// floats that would otherwise receive the compositor default configure.
    pub const fn pinned(width: u32, height: u32) -> Self {
        Self {
            width: SizeRule::Fixed(width),
            height: SizeRule::Fixed(height),
        }
    }

    pub const fn clamped(min: u32, max: u32, preferred_width: u32, preferred_height: u32) -> Self {
        Self {
            width: SizeRule::Clamped {
                min,
                max,
                preferred: preferred_width,
            },
            height: SizeRule::Clamped {
                min,
                max,
                preferred: preferred_height,
            },
        }
    }

    pub fn resolve(&self, width_hint: Option<u32>, height_hint: Option<u32>) -> (u32, u32) {
        (
            self.width.resolve(width_hint),
            self.height.resolve(height_hint),
        )
    }
}

/// Read a configured size, falling back to the shipped default.
pub fn resolve_configured_size(configured: Option<u32>, default: u32) -> u32 {
    configured.unwrap_or(default)
}

/// Purpose of an input-panel surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputPanelPurpose {
    TextInput,
    OnScreenKeyboard,
}

/// Input-panel descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputPanelSpec {
    pub purpose: InputPanelPurpose,
    pub namespace: String,
    pub grab: bool,
}

impl InputPanelSpec {
    pub fn new(purpose: InputPanelPurpose, namespace: impl Into<String>) -> Self {
        Self {
            purpose,
            namespace: namespace.into(),
            grab: false,
        }
    }
}

/// Session-lock descriptor for `ext-session-lock-v1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLockSpec {
    pub app_id: String,
    pub outputs: Vec<String>,
}

impl SessionLockSpec {
    pub fn new(app_id: impl Into<String>, outputs: Vec<String>) -> Self {
        Self {
            app_id: app_id.into(),
            outputs,
        }
    }
}

/// Window role reconciled with its Wayland protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowKind {
    Layer(LayerSurfaceSpec),
    Xdg {
        app_id: String,
        title: String,
        size: WindowSizeRules,
    },
    SessionLock(SessionLockSpec),
    InputPanel {
        app_id: String,
        panel: InputPanelSpec,
    },
}

/// Full window descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSpec {
    pub kind: WindowKind,
}

impl WindowSpec {
    pub fn layer(spec: LayerSurfaceSpec) -> Self {
        Self {
            kind: WindowKind::Layer(spec),
        }
    }

    pub fn xdg(app_id: impl Into<String>, title: impl Into<String>, size: WindowSizeRules) -> Self {
        Self {
            kind: WindowKind::Xdg {
                app_id: app_id.into(),
                title: title.into(),
                size,
            },
        }
    }

    pub fn session_lock(lock: SessionLockSpec) -> Self {
        Self {
            kind: WindowKind::SessionLock(lock),
        }
    }

    pub fn input_panel(app_id: impl Into<String>, panel: InputPanelSpec) -> Self {
        Self {
            kind: WindowKind::InputPanel {
                app_id: app_id.into(),
                panel,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_names_match_compositor_rules() {
        let identity = WindowIdentity::production();
        assert_eq!(
            identity.layer_namespace(LayerNamespace::DockPill),
            "dock-pill"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::DockMenu),
            "dock-menu"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::DockMenuScrim),
            "dock-menu-scrim"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::DockCorner),
            "dock-corner"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::Launcher),
            "launcher"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::NotificationsCentre),
            "notifications-centre"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::NotificationsPopup),
            "notifications-popup"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::KeyboardMain),
            "keyboard-main"
        );
        assert_eq!(
            identity.layer_namespace(LayerNamespace::ClipboardPicker),
            "clipboard-picker"
        );
        assert_eq!(identity.layer_namespace(LayerNamespace::Promptd), "promptd");
        assert_eq!(identity.layer_namespace(LayerNamespace::Greeter), "greeter");
        assert_eq!(
            identity.layer_namespace(LayerNamespace::SessionOverlay),
            "session-overlay"
        );
        assert_eq!(identity.app_id(WindowAppId::Notes), "io.Astal.notes");
        assert_eq!(identity.app_id(WindowAppId::Files), "io.Astal.files");
        assert_eq!(identity.app_id(WindowAppId::Annotate), "io.Astal.annotate");
        assert_eq!(identity.app_id(WindowAppId::Media), "io.Astal.media");
        assert_eq!(identity.app_id(WindowAppId::Portal), "io.Astal.portal");
        assert_eq!(PROMPTD_FALLBACK_CLASS, "yad");
    }

    #[test]
    fn development_names_are_distinct_from_production_names() {
        let production = WindowIdentity::production();
        let development = WindowIdentity::development("dock");
        for role in LayerNamespace::ALL {
            let name = development.layer_namespace(role);
            assert_ne!(name, production.layer_namespace(role));
            assert!(name.starts_with("tinshell-v2-dev-dock-"));
        }
        for app in WindowAppId::ALL {
            let id = development.app_id(app);
            assert_ne!(id, production.app_id(app));
            assert!(id.ends_with(".v2dev.dock"));
        }
        let other = WindowIdentity::development("notes");
        assert_ne!(
            development.layer_namespace(LayerNamespace::DockPill),
            other.layer_namespace(LayerNamespace::DockPill)
        );
    }

    #[test]
    fn layer_surface_wire_values_use_zero_for_auto() {
        let spec = LayerSurfaceSpec::new("dock-pill", Layer::Top)
            .anchors(Anchors::TOP.union(Anchors::LEFT))
            .keyboard(KeyboardInteractivity::None)
            .size(SurfaceDimension::Auto, SurfaceDimension::Px(40))
            .margins(Margins::all(8))
            .exclusive_zone(48);
        assert!(spec.blur_region.is_empty());
        assert_eq!(spec.wire_size(), (0, 40));
        assert_eq!(spec.layer.to_wlr(), WlrLayer::Top);
        assert_eq!(spec.keyboard.to_wlr(), WlrKeyboard::None);
        assert!(spec.anchors.contains(Anchors::TOP));
        assert!(!spec.anchors.contains(Anchors::BOTTOM));
        let wlr = spec.anchors.to_wlr();
        assert!(wlr.contains(WlrAnchor::Top));
        assert!(wlr.contains(WlrAnchor::Left));
        assert!(!wlr.contains(WlrAnchor::Right));
        assert_eq!(Anchors::FULLSCREEN.to_wlr().bits(), 15);
        assert_eq!(Anchors::FULLSCREEN.bits(), 15);
        assert_eq!(spec.margins, Margins::all(8));
        assert_eq!(spec.exclusive_zone, 48);
    }

    #[test]
    fn content_extent_reconciles_only_declared_axes_into_layer_spec() {
        let mut layer = LayerSurfaceSpec::new("notifications-popup", Layer::Overlay)
            .size(SurfaceDimension::Auto, SurfaceDimension::Px(40));
        ContentExtent::height(96).apply_to_layer(&mut layer);
        assert_eq!(layer.wire_size(), (0, 96));
        ContentExtent::new(420, 0).apply_to_layer(&mut layer);
        assert_eq!(layer.wire_size(), (420, 96));
        ContentExtent::axes(Some(0), None).apply_to_layer(&mut layer);
        assert_eq!(layer.wire_size(), (420, 96));
        ContentExtent::width(320).apply_to_layer(&mut layer);
        assert_eq!(layer.wire_size(), (320, 96));
    }

    #[test]
    fn layer_surface_blur_region_is_carried_in_the_spec() {
        let mut blur = InputRegion::new();
        blur.add(RectI::new(10, 20, 30, 40));
        let spec = LayerSurfaceSpec::new("notifications-popup", Layer::Overlay)
            .anchors(Anchors::TOP)
            .blur_region(blur.clone());
        assert_eq!(spec.blur_region, blur);
        let plain = LayerSurfaceSpec::new("notifications-popup", Layer::Overlay);
        assert!(plain.blur_region.is_empty());
    }

    #[test]
    fn input_region_is_half_open_and_ignores_empty_rects() {
        let mut region = InputRegion::new();
        assert!(region.is_empty());
        region.add(RectI::new(0, 0, 0, 10));
        assert!(region.is_empty());
        region.add(RectI::new(10, 20, 30, 40));
        assert_eq!(region.rects(), &[RectI::new(10, 20, 30, 40)]);
        assert!(region.contains(10, 20));
        assert!(region.contains(39, 59));
        assert!(!region.contains(40, 59));
        assert!(!region.contains(39, 60));
        assert!(!region.contains(9, 20));
    }

    #[test]
    fn input_region_union_combines_rectangles() {
        let mut left = InputRegion::new();
        left.add(RectI::new(0, 0, 10, 10));
        let mut right = InputRegion::new();
        right.add(RectI::new(20, 0, 10, 10));
        left.union(&right);
        assert_eq!(left.rects().len(), 2);
        assert!(left.contains(5, 5));
        assert!(left.contains(25, 5));
        assert!(!left.contains(15, 5));
    }

    #[test]
    fn pinned_size_ignores_compositor_default_configure() {
        let rules = WindowSizeRules::pinned(720, 480);
        assert_eq!(rules.resolve(Some(1440), Some(1800)), (720, 480));
        assert_eq!(rules.resolve(None, None), (720, 480));
        assert_eq!(resolve_configured_size(Some(900), 720), 900);
        assert_eq!(resolve_configured_size(None, 720), 720);
    }

    #[test]
    fn clamped_size_uses_hint_or_preferred_and_respects_bounds() {
        let rules = WindowSizeRules::clamped(220, 600, 320, 320);
        assert_eq!(rules.resolve(Some(500), Some(100)), (500, 220));
        assert_eq!(rules.resolve(Some(900), Some(700)), (600, 600));
        assert_eq!(rules.resolve(None, None), (320, 320));
    }

    #[test]
    fn window_specs_carry_deployment_identity() {
        let identity = WindowIdentity::development("files");
        let spec = WindowSpec::xdg(
            identity.app_id(WindowAppId::Files),
            "files",
            WindowSizeRules::pinned(800, 500),
        );
        match spec.kind {
            WindowKind::Xdg {
                app_id,
                title,
                size,
            } => {
                assert_eq!(app_id, "io.Astal.files.v2dev.files");
                assert_eq!(title, "files");
                assert_eq!(size.resolve(None, None), (800, 500));
            }
            _ => panic!("expected xdg window"),
        }
        let panel = WindowSpec::input_panel(
            "io.Astal.keyboard",
            InputPanelSpec::new(
                InputPanelPurpose::OnScreenKeyboard,
                identity.layer_namespace(LayerNamespace::KeyboardMain),
            ),
        );
        assert!(matches!(panel.kind, WindowKind::InputPanel { .. }));
    }
}
