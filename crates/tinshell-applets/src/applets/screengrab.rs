//! Screengrab applet: capture steps, recording blink and settings rows.

use tinshell_draw::{Paint, TextStyleWeight};

use crate::applet::{Applet, AppletIcon};
use crate::domains::screengrab_naming::{expand_tilde, has_strftime_tokens};

pub const CAPTURE_KIND: &str = "screengrab-capture";
pub const SETTINGS_KIND: &str = "screengrab-settings";

use super::{DISC_COLOUR, GLYPH_SIZE, LABEL_SIZE, SHADOW};
const GLYPH_COLOUR: Paint = Paint::new(0.94, 0.94, 0.94, 0.92);
const RECORDING_COLOUR: Paint = Paint::new(0.92, 0.25, 0.25, 0.95);
use super::PCT_TEXT;
const STILL_GLYPH: &str = "\u{f030}";
const VIDEO_GLYPH: &str = "\u{f03d}";
const FILES_GLYPH: &str = "\u{f07c}";
const SETTINGS_GLYPH: &str = "\u{f013}";
const RECORDING_GLYPH: &str = "\u{f04d}";
const IDLE_GLYPH: &str = "\u{f0e51}";
const STORAGE_ICON: &str = "Save folder";

/// Capture geometry mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    Fullscreen,
    Window,
    Select,
}

impl CaptureMode {
    pub fn as_str(self) -> &'static str {
        match self {
            CaptureMode::Fullscreen => "fullscreen",
            CaptureMode::Window => "window",
            CaptureMode::Select => "select",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fullscreen" => Some(CaptureMode::Fullscreen),
            "window" => Some(CaptureMode::Window),
            "select" => Some(CaptureMode::Select),
            _ => None,
        }
    }
}

/// Still image format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StillFormat {
    Png,
    Jpg,
}

impl StillFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            StillFormat::Png => "png",
            StillFormat::Jpg => "jpg",
        }
    }
}

/// Video codec choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
    Vp9,
    Av1,
}

impl VideoCodec {
    pub fn as_str(self) -> &'static str {
        match self {
            VideoCodec::H264 => "h264",
            VideoCodec::Vp9 => "vp9",
            VideoCodec::Av1 => "av1",
        }
    }
}

/// Video quality tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoQuality {
    Low,
    Medium,
    High,
}

impl VideoQuality {
    pub fn as_str(self) -> &'static str {
        match self {
            VideoQuality::Low => "low",
            VideoQuality::Medium => "medium",
            VideoQuality::High => "high",
        }
    }
}

/// Overlay edge placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayPos {
    Top,
    Bottom,
}

/// ScreenGrab settings root with shipped defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreengrabSettings {
    pub dir: String,
    pub format: StillFormat,
    pub jpeg_quality: f64,
    pub codec: VideoCodec,
    pub framerate: f64,
    pub video_quality: VideoQuality,
    pub name_template: String,
    pub audio: bool,
    pub cursor: bool,
    pub notify: bool,
    pub show_dock: bool,
    pub overlay_pos: OverlayPos,
    pub overlay_offset: f64,
    pub capture_mode: CaptureMode,
    pub hw_encode: bool,
    pub vaapi_device: String,
}

impl Default for ScreengrabSettings {
    fn default() -> Self {
        Self {
            dir: "~/Pictures/ScreenCaptures".to_string(),
            format: StillFormat::Png,
            jpeg_quality: 80.0,
            codec: VideoCodec::H264,
            framerate: 60.0,
            video_quality: VideoQuality::Medium,
            name_template: "capture-%Y%m%d-%H%M%S".to_string(),
            audio: false,
            cursor: false,
            notify: true,
            show_dock: true,
            overlay_pos: OverlayPos::Top,
            overlay_offset: 40.0,
            capture_mode: CaptureMode::Select,
            hw_encode: true,
            vaapi_device: "/dev/dri/renderD128".to_string(),
        }
    }
}

/// Row behaviour in the settings menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsAction {
    StoragePath,
    StillFormat,
    JpegQuality,
    VideoCodec,
    FrameRate,
    VideoQuality,
    RecordAudio,
    HardwareEncode,
    NameTemplate,
    CaptureCursor,
    NotifyOnCapture,
    ShowDock,
    ResetDefaults,
    None,
}

/// One settings menu row.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsRow {
    Entry {
        emoji: Option<&'static str>,
        label: Option<&'static str>,
        value: String,
        placeholder: &'static str,
        path_autofill: bool,
        action: SettingsAction,
    },
    Cycle {
        label: &'static str,
        status: &'static str,
        options: &'static [&'static str],
        action: SettingsAction,
    },
    Toggle {
        label: &'static str,
        value: bool,
        status: &'static str,
        action: SettingsAction,
    },
    Info {
        text: String,
        muted: bool,
    },
    Action {
        label: &'static str,
        danger: bool,
        action: SettingsAction,
    },
}

/// Cycle still format and return the new setting.
pub fn next_format(current: StillFormat) -> StillFormat {
    match current {
        StillFormat::Png => StillFormat::Jpg,
        StillFormat::Jpg => StillFormat::Png,
    }
}

/// Cycle video codec and return the new setting.
pub fn next_codec(current: VideoCodec) -> VideoCodec {
    match current {
        VideoCodec::H264 => VideoCodec::Vp9,
        VideoCodec::Vp9 => VideoCodec::Av1,
        VideoCodec::Av1 => VideoCodec::H264,
    }
}

/// Cycle video quality and return the new setting.
pub fn next_video_quality(current: VideoQuality) -> VideoQuality {
    match current {
        VideoQuality::Low => VideoQuality::Medium,
        VideoQuality::Medium => VideoQuality::High,
        VideoQuality::High => VideoQuality::Low,
    }
}

/// Display label for the still format row.
pub fn format_label(format: StillFormat) -> &'static str {
    match format {
        StillFormat::Png => "PNG",
        StillFormat::Jpg => "JPEG",
    }
}

/// Display label for the video codec row.
pub fn codec_label(codec: VideoCodec) -> &'static str {
    match codec {
        VideoCodec::H264 => "H.264 (.mp4)",
        VideoCodec::Vp9 => "VP9 (.webm)",
        VideoCodec::Av1 => "AV1 (.mp4)",
    }
}

/// Display label for the video quality row.
pub fn quality_label(quality: VideoQuality) -> &'static str {
    match quality {
        VideoQuality::Low => "Low",
        VideoQuality::Medium => "Medium",
        VideoQuality::High => "High",
    }
}

/// Parse and clamp a JPEG quality entry.
pub fn parse_jpeg_quality(input: &str) -> Option<f64> {
    let value = parse_leading_int(input)?;
    Some(value.clamp(1.0, 100.0))
}

/// Parse and clamp a framerate entry.
pub fn parse_framerate(input: &str) -> Option<f64> {
    let value = parse_leading_int(input)?;
    Some(value.clamp(1.0, 240.0))
}

fn parse_leading_int(input: &str) -> Option<f64> {
    let trimmed = input.trim();
    let bytes = trimmed.as_bytes();
    let mut end = 0;
    if matches!(bytes.first(), Some(b'-' | b'+')) {
        end = 1;
    }
    let digits_start = end;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == digits_start {
        return None;
    }
    trimmed[..end].parse::<f64>().ok()
}

/// Trimmed storage path when the entry is not blank.
pub fn apply_storage_path(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Trimmed naming template when the entry is not blank.
pub fn apply_name_template(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Example filename line shown under the naming template row.
pub fn example_text(settings: &ScreengrabSettings, stem: &str) -> String {
    let stem = if stem.is_empty() { "capture" } else { stem };
    let ext = match settings.format {
        StillFormat::Jpg => "jpg",
        StillFormat::Png => "png",
    };
    let suffix = if stem.to_lowercase().ends_with(&format!(".{ext}")) {
        ""
    } else {
        match settings.format {
            StillFormat::Jpg => ".jpg",
            StillFormat::Png => ".png",
        }
    };
    let fixed = if has_strftime_tokens(&settings.name_template) {
        ""
    } else {
        " (fixed name — overwrites)"
    };
    format!("Example: {stem}{suffix}{fixed}")
}

/// Build the settings menu rows in display order.
pub fn settings_rows(settings: &ScreengrabSettings, stem: &str) -> Vec<SettingsRow> {
    let mut rows = vec![
        SettingsRow::Entry {
            emoji: Some(STORAGE_ICON),
            label: None,
            value: settings.dir.clone(),
            placeholder: "~/Pictures/ScreenCaptures",
            path_autofill: true,
            action: SettingsAction::StoragePath,
        },
        SettingsRow::Cycle {
            label: "Still format",
            status: format_label(settings.format),
            options: &["PNG", "JPEG"],
            action: SettingsAction::StillFormat,
        },
    ];
    if settings.format == StillFormat::Jpg {
        rows.push(SettingsRow::Entry {
            emoji: None,
            label: Some("JPEG quality"),
            value: format!("{}", settings.jpeg_quality.round() as i64),
            placeholder: "1-100",
            path_autofill: false,
            action: SettingsAction::JpegQuality,
        });
    }
    rows.extend([
        SettingsRow::Cycle {
            label: "Video codec",
            status: codec_label(settings.codec),
            options: &["H.264 (.mp4)", "VP9 (.webm)", "AV1 (.mp4)"],
            action: SettingsAction::VideoCodec,
        },
        SettingsRow::Entry {
            emoji: None,
            label: Some("Frame rate"),
            value: format!("{}", settings.framerate.round() as i64),
            placeholder: "fps",
            path_autofill: false,
            action: SettingsAction::FrameRate,
        },
        SettingsRow::Cycle {
            label: "Video quality",
            status: quality_label(settings.video_quality),
            options: &["Low", "Medium", "High"],
            action: SettingsAction::VideoQuality,
        },
        SettingsRow::Toggle {
            label: "Record audio",
            value: settings.audio,
            status: if settings.audio { "On" } else { "Off" },
            action: SettingsAction::RecordAudio,
        },
        SettingsRow::Toggle {
            label: "Hardware encode (VAAPI)",
            value: settings.hw_encode,
            status: if settings.hw_encode { "On" } else { "Off" },
            action: SettingsAction::HardwareEncode,
        },
        SettingsRow::Info {
            text: "H.264/VP9/AV1 encode on the AMD iGPU; CPU fallback if the device fails"
                .to_string(),
            muted: true,
        },
        SettingsRow::Entry {
            emoji: None,
            label: Some("Filename"),
            value: settings.name_template.clone(),
            placeholder: "capture-%Y%m%d-%H%M%S",
            path_autofill: false,
            action: SettingsAction::NameTemplate,
        },
        SettingsRow::Info {
            text: example_text(settings, stem),
            muted: false,
        },
        SettingsRow::Toggle {
            label: "Capture cursor (stills)",
            value: settings.cursor,
            status: if settings.cursor { "On" } else { "Off" },
            action: SettingsAction::CaptureCursor,
        },
        SettingsRow::Info {
            text: "Cursor is stills-only — wf-recorder 0.6 has no cursor capture".to_string(),
            muted: true,
        },
        SettingsRow::Toggle {
            label: "Notify on capture",
            value: settings.notify,
            status: if settings.notify { "On" } else { "Off" },
            action: SettingsAction::NotifyOnCapture,
        },
        SettingsRow::Toggle {
            label: "Show dock",
            value: settings.show_dock,
            status: if settings.show_dock { "On" } else { "Off" },
            action: SettingsAction::ShowDock,
        },
        SettingsRow::Action {
            label: "Reset to defaults",
            danger: true,
            action: SettingsAction::ResetDefaults,
        },
    ]);
    rows
}

/// Applet step labels.
pub const STEP_LABELS: [&str; 4] = ["Still", "Video", "Files", "Settings"];

/// Step glyphs for the current recording state.
pub fn step_glyphs(recording: bool) -> [&'static str; 4] {
    [
        STILL_GLYPH,
        if recording {
            RECORDING_GLYPH
        } else {
            VIDEO_GLYPH
        },
        FILES_GLYPH,
        SETTINGS_GLYPH,
    ]
}

/// Shipped step colours in panel order.
pub fn step_colours() -> [Paint; 4] {
    [
        Paint::new(0.3, 0.6, 0.95, 0.9),
        Paint::new(0.85, 0.25, 0.25, 0.9),
        Paint::new(0.2, 0.8, 0.2, 0.9),
        Paint::new(0.92, 0.92, 0.92, 0.8),
    ]
}

/// Recording duration text as `m:ss`.
pub fn recording_elapsed(start_us: Option<i64>, now_us: i64) -> String {
    let seconds = match start_us {
        Some(start) if start != 0 => {
            ((now_us - start) as f64 / 1_000_000.0).floor().max(0.0) as i64
        }
        _ => 0,
    };
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// Alpha of the pulsing recording glyph.
pub fn recording_pulse_alpha(ring_fill: f64, attention: f64) -> f64 {
    let fill = tinshell_draw::clamp01(ring_fill);
    GLYPH_COLOUR.a * fill * (0.3 + 0.7 * attention.clamp(0.0, 1.0))
}

/// Capture overlay mode opened by a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    Still,
    Video,
}

/// Action selected by one applet step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreengrabAction {
    CloseMenu,
    OpenCapture(OverlayMode),
    StopRecording,
    OpenFilesDir,
    OpenSettings,
}

/// Step selection result for the current menu and recording state.
pub fn step_action(
    step: usize,
    recording: bool,
    overlay_mode: Option<OverlayMode>,
    menu_kind: Option<&str>,
) -> ScreengrabAction {
    let overlay_open = if menu_kind == Some(CAPTURE_KIND) {
        overlay_mode
    } else {
        None
    };
    match step {
        0 => {
            if overlay_open == Some(OverlayMode::Still) {
                ScreengrabAction::CloseMenu
            } else {
                ScreengrabAction::OpenCapture(OverlayMode::Still)
            }
        }
        1 => {
            if recording {
                ScreengrabAction::StopRecording
            } else if overlay_open == Some(OverlayMode::Video) {
                ScreengrabAction::CloseMenu
            } else {
                ScreengrabAction::OpenCapture(OverlayMode::Video)
            }
        }
        2 => ScreengrabAction::OpenFilesDir,
        3 => {
            if menu_kind == Some(SETTINGS_KIND) {
                ScreengrabAction::CloseMenu
            } else {
                ScreengrabAction::OpenSettings
            }
        }
        _ => ScreengrabAction::CloseMenu,
    }
}

/// Choose the capture output extension.
pub fn capture_extension(video: bool, format: StillFormat, codec: VideoCodec) -> &'static str {
    if video {
        match codec {
            VideoCodec::Vp9 => "webm",
            VideoCodec::H264 | VideoCodec::Av1 => "mp4",
        }
    } else {
        match format {
            StillFormat::Png => "png",
            StillFormat::Jpg => "jpg",
        }
    }
}

/// Validate the `dock screengrab capture` arguments.
pub fn capture_command_usage(args: &[String]) -> Result<(bool, CaptureMode), String> {
    let mode = args.first().map(String::as_str);
    let geo = args.get(1).and_then(|value| CaptureMode::parse(value));
    match (mode, geo) {
        (Some("still"), Some(geo)) => Ok((false, geo)),
        (Some("video"), Some(geo)) => Ok((true, geo)),
        _ => Err(
            "error: usage: dock screengrab capture <still|video> <fullscreen|window|select>"
                .to_string(),
        ),
    }
}

/// Reply line for one capture outcome.
pub fn capture_command_reply(ok: bool, file: &str) -> String {
    if file.is_empty() {
        "cancelled".to_string()
    } else if ok {
        format!("saved: {file}")
    } else {
        format!("error: capture failed: {file}")
    }
}

/// Notification message for a capture.
pub fn capture_notification(summary: &str, body: &str) -> (String, String) {
    (summary.to_string(), body.to_string())
}

/// Notification summary when a window capture falls back to the monitor.
pub fn window_fallback_notice() -> &'static str {
    "No focused window — captured the monitor"
}

/// Applet state.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreengrabAppletState {
    pub settings: ScreengrabSettings,
    pub recording: bool,
    pub recording_start_us: Option<i64>,
    pub attention: f64,
    pub overlay_mode: Option<OverlayMode>,
    pub menu_kind: Option<&'static str>,
    pub ring_fill: f64,
    pub now_us: i64,
}

impl Default for ScreengrabAppletState {
    fn default() -> Self {
        Self {
            settings: ScreengrabSettings::default(),
            recording: false,
            recording_start_us: None,
            attention: 0.0,
            overlay_mode: None,
            menu_kind: None,
            ring_fill: 1.0,
            now_us: 0,
        }
    }
}

impl ScreengrabAppletState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_recording(&mut self, start_us: Option<i64>) {
        self.recording = start_us.is_some();
        self.recording_start_us = start_us;
    }

    pub fn glyphs(&self) -> [&'static str; 4] {
        step_glyphs(self.recording)
    }

    pub fn elapsed(&self) -> String {
        recording_elapsed(self.recording_start_us, self.now_us)
    }

    pub fn settings_rows(&self) -> Vec<SettingsRow> {
        settings_rows(&self.settings, &self.settings.name_template)
    }

    pub fn expanded_dir(&self) -> String {
        expand_tilde(&self.settings.dir)
    }
}

/// Draw one screengrab icon from its state.
pub fn draw_screengrab_icon(icon: &AppletIcon<'_>, state: &ScreengrabAppletState) {
    let fill = tinshell_draw::clamp01(state.ring_fill);
    let diameter = icon.size;
    let (cx, cy) = icon.center;
    icon.canvas.fill_circle(cx, cy, diameter / 2.0, DISC_COLOUR);
    if state.recording {
        let alpha = recording_pulse_alpha(fill, state.attention);
        let colour = RECORDING_COLOUR.with_alpha(alpha);
        let shadow = SHADOW.with_alpha(SHADOW.a * fill);
        let _ = icon.canvas.draw_glyph(
            cx,
            cy,
            RECORDING_GLYPH,
            &tinshell_draw::GlyphStyle {
                family: &icon.style.font_family,
                size_px: GLYPH_SIZE,
                colour,
                weight: TextStyleWeight::Normal,
                shadow: Some((shadow, 1.0)),
            },
        );
        let text = recording_elapsed(state.recording_start_us, state.now_us);
        let text_colour = PCT_TEXT.with_alpha(PCT_TEXT.a * fill);
        let _ = icon.canvas.draw_glyph(
            cx,
            cy + diameter / 2.0 - 5.0,
            &text,
            &tinshell_draw::GlyphStyle {
                family: &icon.style.font_family,
                size_px: LABEL_SIZE,
                colour: text_colour,
                weight: TextStyleWeight::Normal,
                shadow: None,
            },
        );
    } else {
        let glyph = icon.glyph.unwrap_or(IDLE_GLYPH);
        let colour = GLYPH_COLOUR.with_alpha(GLYPH_COLOUR.a * fill);
        let shadow = SHADOW.with_alpha(SHADOW.a * fill);
        let _ = icon.canvas.draw_glyph(
            cx,
            cy,
            glyph,
            &tinshell_draw::GlyphStyle {
                family: &icon.style.font_family,
                size_px: GLYPH_SIZE,
                colour,
                weight: TextStyleWeight::Normal,
                shadow: Some((shadow, 1.0)),
            },
        );
    }
}

pub struct ScreengrabApplet {
    state: ScreengrabAppletState,
}

impl ScreengrabApplet {
    pub fn new() -> Self {
        Self {
            state: ScreengrabAppletState::new(),
        }
    }

    pub fn with_state(state: ScreengrabAppletState) -> Self {
        Self { state }
    }

    pub fn state(&self) -> &ScreengrabAppletState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut ScreengrabAppletState {
        &mut self.state
    }

    pub fn set_state(&mut self, state: ScreengrabAppletState) {
        self.state = state;
    }

    pub fn draw(&self, icon: &AppletIcon<'_>) {
        draw_screengrab_icon(icon, &self.state);
    }
}

impl Default for ScreengrabApplet {
    fn default() -> Self {
        Self::new()
    }
}

impl Applet for ScreengrabApplet {
    fn key(&self) -> &'static str {
        "screengrab"
    }

    fn draw_icon(&self, icon: &AppletIcon<'_>) {
        draw_screengrab_icon(icon, &self.state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tinshell_ui::{HeadlessSurface, RenderTarget, UiStyle};

    fn render(applet: &ScreengrabApplet) -> Vec<u8> {
        let style = UiStyle::builtin();
        HeadlessSurface::render_png(RenderTarget::new(34.0, 34.0, 2.0), |canvas| {
            let icon = AppletIcon {
                canvas,
                style: &style,
                center: (17.0, 17.0),
                size: 34.0,
                colour: GLYPH_COLOUR,
                glyph: None,
            };
            applet.draw(&icon);
        })
        .unwrap()
    }

    #[test]
    fn settings_defaults_match_the_shipped_config() {
        let settings = ScreengrabSettings::default();
        assert_eq!(settings.dir, "~/Pictures/ScreenCaptures");
        assert_eq!(settings.format, StillFormat::Png);
        assert_eq!(settings.jpeg_quality, 80.0);
        assert_eq!(settings.codec, VideoCodec::H264);
        assert_eq!(settings.framerate, 60.0);
        assert_eq!(settings.video_quality, VideoQuality::Medium);
        assert_eq!(settings.name_template, "capture-%Y%m%d-%H%M%S");
        assert!(!settings.audio);
        assert!(!settings.cursor);
        assert!(settings.notify);
        assert!(settings.show_dock);
        assert_eq!(settings.overlay_pos, OverlayPos::Top);
        assert_eq!(settings.overlay_offset, 40.0);
        assert_eq!(settings.capture_mode, CaptureMode::Select);
        assert!(settings.hw_encode);
        assert_eq!(settings.vaapi_device, "/dev/dri/renderD128");
    }

    #[test]
    fn cycles_wrap_and_parse_clamps_entries() {
        assert_eq!(next_format(StillFormat::Png), StillFormat::Jpg);
        assert_eq!(next_format(StillFormat::Jpg), StillFormat::Png);
        assert_eq!(next_codec(VideoCodec::H264), VideoCodec::Vp9);
        assert_eq!(next_codec(VideoCodec::Vp9), VideoCodec::Av1);
        assert_eq!(next_codec(VideoCodec::Av1), VideoCodec::H264);
        assert_eq!(next_video_quality(VideoQuality::Low), VideoQuality::Medium);
        assert_eq!(next_video_quality(VideoQuality::High), VideoQuality::Low);
        assert_eq!(parse_jpeg_quality("150"), Some(100.0));
        assert_eq!(parse_jpeg_quality("0"), Some(1.0));
        assert_eq!(parse_jpeg_quality("nope"), None);
        assert_eq!(parse_framerate("999"), Some(240.0));
        assert_eq!(parse_framerate("0"), Some(1.0));
        assert_eq!(parse_framerate("-5"), Some(1.0));
        assert_eq!(apply_storage_path("  ~/x  "), Some("~/x".to_string()));
        assert_eq!(apply_storage_path("   "), None);
        assert_eq!(apply_name_template(" shot "), Some("shot".to_string()));
        assert_eq!(apply_name_template(""), None);
    }

    #[test]
    fn settings_rows_order_status_and_conditional_quality() {
        let settings = ScreengrabSettings::default();
        let rows = settings_rows(&settings, "capture-20260101");
        assert_eq!(rows.len(), 15);
        assert!(matches!(
            &rows[0],
            SettingsRow::Entry {
                emoji: Some("Save folder"),
                placeholder: "~/Pictures/ScreenCaptures",
                path_autofill: true,
                action: SettingsAction::StoragePath,
                ..
            }
        ));
        assert!(matches!(
            &rows[1],
            SettingsRow::Cycle {
                label: "Still format",
                status: "PNG",
                ..
            }
        ));
        assert!(matches!(
            &rows[2],
            SettingsRow::Cycle {
                label: "Video codec",
                status: "H.264 (.mp4)",
                ..
            }
        ));
        assert!(matches!(
            &rows[5],
            SettingsRow::Toggle {
                label: "Record audio",
                value: false,
                status: "Off",
                ..
            }
        ));
        assert!(matches!(
            &rows[6],
            SettingsRow::Toggle {
                label: "Hardware encode (VAAPI)",
                value: true,
                status: "On",
                ..
            }
        ));
        assert!(matches!(&rows[7], SettingsRow::Info { muted: true, .. }));
        assert!(matches!(
            &rows[9],
            SettingsRow::Info { text, muted: false } if text == "Example: capture-20260101.png"
        ));
        assert!(matches!(
            &rows[14],
            SettingsRow::Action {
                label: "Reset to defaults",
                danger: true,
                action: SettingsAction::ResetDefaults
            }
        ));

        let mut jpg = settings.clone();
        jpg.format = StillFormat::Jpg;
        let rows = settings_rows(&jpg, "shot.jpg");
        assert_eq!(rows.len(), 16);
        assert!(matches!(
            &rows[2],
            SettingsRow::Entry {
                label: Some("JPEG quality"),
                value,
                ..
            } if value == "80"
        ));
        assert!(matches!(
            &rows[10],
            SettingsRow::Info { text, .. } if text == "Example: shot.jpg"
        ));
        let mut fixed = settings;
        fixed.name_template = "shot".to_string();
        let fixed_rows = settings_rows(&fixed, "shot");
        assert!(matches!(
            &fixed_rows[9],
            SettingsRow::Info { text, .. } if text == "Example: shot.png (fixed name — overwrites)"
        ));
    }

    #[test]
    fn recording_elapsed_and_pulse_alpha() {
        assert_eq!(recording_elapsed(Some(1_000_000), 1_000_000), "0:00");
        assert_eq!(recording_elapsed(Some(1_000_000), 62_000_000), "1:01");
        assert_eq!(recording_elapsed(Some(1_000_000), 3_723_000_000), "62:02");
        assert_eq!(recording_elapsed(None, 99), "0:00");
        assert_eq!(recording_elapsed(Some(0), 99_000_000), "0:00");
        let alpha = recording_pulse_alpha(1.0, 1.0);
        assert!((alpha - 0.92).abs() < 1e-9);
        let low = recording_pulse_alpha(1.0, 0.0);
        assert!((low - 0.276).abs() < 1e-9);
        assert_eq!(recording_pulse_alpha(0.0, 1.0), 0.0);
    }

    #[test]
    fn step_glyphs_and_actions_follow_overlay_and_menu_state() {
        let idle = step_glyphs(false);
        assert_eq!(idle[1], VIDEO_GLYPH);
        assert_eq!(step_glyphs(true)[1], RECORDING_GLYPH);
        assert_eq!(STEP_LABELS[3], "Settings");
        assert_eq!(
            step_action(0, false, None, None),
            ScreengrabAction::OpenCapture(OverlayMode::Still)
        );
        assert_eq!(
            step_action(0, false, Some(OverlayMode::Still), Some(CAPTURE_KIND)),
            ScreengrabAction::CloseMenu
        );
        assert_eq!(
            step_action(0, false, Some(OverlayMode::Video), Some(CAPTURE_KIND)),
            ScreengrabAction::OpenCapture(OverlayMode::Still)
        );
        assert_eq!(
            step_action(1, false, Some(OverlayMode::Video), Some(CAPTURE_KIND)),
            ScreengrabAction::CloseMenu
        );
        assert_eq!(
            step_action(1, true, None, None),
            ScreengrabAction::StopRecording
        );
        assert_eq!(
            step_action(2, false, None, None),
            ScreengrabAction::OpenFilesDir
        );
        assert_eq!(
            step_action(3, false, None, Some(SETTINGS_KIND)),
            ScreengrabAction::CloseMenu
        );
        assert_eq!(
            step_action(3, false, None, None),
            ScreengrabAction::OpenSettings
        );
    }

    #[test]
    fn capture_extensions_usage_and_replies() {
        assert_eq!(
            capture_extension(false, StillFormat::Png, VideoCodec::H264),
            "png"
        );
        assert_eq!(
            capture_extension(false, StillFormat::Jpg, VideoCodec::H264),
            "jpg"
        );
        assert_eq!(
            capture_extension(true, StillFormat::Png, VideoCodec::Vp9),
            "webm"
        );
        assert_eq!(
            capture_extension(true, StillFormat::Png, VideoCodec::Av1),
            "mp4"
        );
        assert_eq!(
            capture_extension(true, StillFormat::Png, VideoCodec::H264),
            "mp4"
        );

        let args = vec!["still".to_string(), "select".to_string()];
        assert_eq!(
            capture_command_usage(&args),
            Ok((false, CaptureMode::Select))
        );
        let args = vec!["video".to_string(), "window".to_string()];
        assert_eq!(
            capture_command_usage(&args),
            Ok((true, CaptureMode::Window))
        );
        assert!(capture_command_usage(&["audio".to_string(), "select".to_string()]).is_err());
        assert!(capture_command_usage(&[]).is_err());

        assert_eq!(
            capture_command_reply(true, "/tmp/a.png"),
            "saved: /tmp/a.png"
        );
        assert_eq!(capture_command_reply(false, ""), "cancelled");
        assert_eq!(
            capture_command_reply(false, "/tmp/a.png"),
            "error: capture failed: /tmp/a.png"
        );
        assert_eq!(
            capture_notification("Screenshot saved", "/tmp/a.png"),
            ("Screenshot saved".to_string(), "/tmp/a.png".to_string())
        );
        assert_eq!(
            window_fallback_notice(),
            "No focused window — captured the monitor"
        );
    }

    #[test]
    fn render_is_deterministic_and_recording_reflects_attention() {
        let mut applet = ScreengrabApplet::new();
        let idle = render(&applet);
        applet.state_mut().set_recording(Some(1_000_000));
        applet.state_mut().now_us = 5_000_000;
        applet.state_mut().attention = 0.0;
        let dim = render(&applet);
        assert_eq!(dim, render(&applet));
        assert_ne!(idle, dim);
        applet.state_mut().attention = 1.0;
        let bright = render(&applet);
        assert_ne!(dim, bright);
    }
}
