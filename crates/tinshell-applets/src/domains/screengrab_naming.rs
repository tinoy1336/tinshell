//! Capture file naming from strftime templates.

use std::env;
use std::path::Path;

use serde_json::Value;
use tinshell_ipc::applets::{AppletError, AppletErrorKind};

use super::fs::run_bounded;
use super::{Domain, unknown};

/// Expand a leading `~` to `$HOME`, leaving every other path untouched.
pub fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix('~') {
        let home = env::var("HOME").unwrap_or_default();
        return format!("{home}{rest}");
    }
    path.to_string()
}

/// Whether a template contains a strftime token.
pub fn has_strftime_tokens(template: &str) -> bool {
    let bytes = template.as_bytes();
    bytes
        .windows(2)
        .any(|pair| pair[0] == b'%' && pair[1].is_ascii_alphabetic())
}

/// Render a stem with the current local time through `date`.
pub fn render_current_stem(template: &str) -> String {
    let format_arg = format!("+{template}");
    let formatted = match run_bounded("date", &[format_arg.as_str()], 1000) {
        Ok(output) if output.success => Some(output.stdout),
        _ => None,
    };
    rendered_stem(template, formatted.as_deref())
}

/// Apply the empty-stem fallback to a formatted template.
pub fn rendered_stem(template: &str, formatted: Option<&str>) -> String {
    let value = formatted.unwrap_or(template).trim();
    if value.is_empty() {
        "capture".to_string()
    } else {
        value.to_string()
    }
}

/// Full path for the next capture using a precomputed stem.
pub fn render_capture_path_with(
    dir: &str,
    template: &str,
    ext: &str,
    stem: &str,
    exists: impl Fn(&str) -> bool,
) -> String {
    let base = expand_tilde(dir);
    if !has_strftime_tokens(template) {
        let suffix = if stem.to_lowercase().ends_with(&format!(".{ext}")) {
            String::new()
        } else {
            format!(".{ext}")
        };
        return format!("{base}/{stem}{suffix}");
    }
    let name = |index: usize| {
        if index == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{index}.{ext}")
        }
    };
    let mut file = format!("{base}/{}", name(0));
    let mut index = 1;
    while exists(&file) {
        file = format!("{base}/{}", name(index));
        index += 1;
    }
    file
}

/// Full path for the next capture using the current local time.
pub fn render_capture_path(dir: &str, template: &str, ext: &str) -> String {
    let stem = render_current_stem(template);
    render_capture_path_with(dir, template, ext, &stem, |file| Path::new(file).exists())
}

fn bad_arg(message: &str) -> AppletError {
    AppletError {
        kind: AppletErrorKind::BadArg,
        message: message.to_string(),
    }
}

pub struct ScreengrabNamingDomain;

impl Domain for ScreengrabNamingDomain {
    fn name(&self) -> &'static str {
        "screengrab-naming"
    }

    fn members(&self) -> &'static [&'static str] {
        &["renderCapturePath"]
    }

    fn needs_poll(&self) -> bool {
        false
    }

    fn call(&mut self, member: &str, args: &[Value]) -> Result<Value, AppletError> {
        if !self.members().contains(&member) {
            return unknown("screengrab-naming", member);
        }
        let dir = args
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| bad_arg("dir must be a string"))?;
        let template = args
            .get(1)
            .and_then(Value::as_str)
            .ok_or_else(|| bad_arg("template must be a string"))?;
        let ext = args
            .get(2)
            .and_then(Value::as_str)
            .ok_or_else(|| bad_arg("extension must be a string"))?;
        Ok(Value::String(render_capture_path(dir, template, ext)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn temp_dir() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("tinshell-naming-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fixed_template_overwrites_and_token_template_increments() {
        let dir = temp_dir();
        let path = dir.to_str().unwrap();
        let fixed = render_capture_path_with(path, "shot", "png", "shot", |_| true);
        assert_eq!(fixed, format!("{path}/shot.png"));
        let fixed_ext = render_capture_path_with(path, "shot.png", "png", "shot.png", |_| true);
        assert_eq!(fixed_ext, format!("{path}/shot.png"));
        let fixed_upper = render_capture_path_with(path, "SHOT", "PNG", "SHOT", |_| true);
        assert_eq!(fixed_upper, format!("{path}/SHOT.PNG"));

        let token = render_capture_path_with(path, "cap-%Y", "png", "cap-2026", |_| false);
        assert_eq!(token, format!("{path}/cap-2026.png"));
        let taken = render_capture_path_with(path, "cap-%Y", "png", "cap-2026", |file| {
            file.ends_with("cap-2026.png") || file.ends_with("cap-2026-1.png")
        });
        assert_eq!(taken, format!("{path}/cap-2026-2.png"));

        fs::write(dir.join("cap-2026.png"), b"x").unwrap();
        let on_disk = render_capture_path(path, "cap-%Y", "png");
        let stem = render_current_stem("cap-%Y");
        assert!(on_disk.ends_with(&format!("{stem}-1.png")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn token_detection_and_stem_fallback() {
        assert!(has_strftime_tokens("capture-%Y%m%d-%H%M%S"));
        assert!(has_strftime_tokens("%d"));
        assert!(!has_strftime_tokens("capture-100%"));
        assert!(!has_strftime_tokens("capture-100%_"));
        assert_eq!(rendered_stem("%Y", Some("  ")), "capture");
        assert_eq!(rendered_stem("%Y", Some("  fixed  ")), "fixed");
        assert_eq!(rendered_stem("%Y", None), "%Y");
    }

    #[test]
    fn tilde_expansion_only_touches_leading_tilde() {
        let home = env::var("HOME").unwrap_or_default();
        assert_eq!(expand_tilde("~/Pictures/x"), format!("{home}/Pictures/x"));
        assert_eq!(expand_tilde("/tmp/x"), "/tmp/x");
        assert_eq!(expand_tilde("relative/x"), "relative/x");
        assert_eq!(expand_tilde(""), "");
    }

    #[test]
    fn domain_validates_arguments_and_unknown_member() {
        let mut domain = ScreengrabNamingDomain;
        let dir = temp_dir();
        let path = domain
            .call(
                "renderCapturePath",
                &[json!(dir.to_string_lossy()), json!("fixed"), json!("png")],
            )
            .unwrap();
        assert!(path.as_str().unwrap().ends_with("/fixed.png"));
        assert_eq!(
            domain
                .call("renderCapturePath", &[json!("/tmp")])
                .unwrap_err()
                .kind,
            AppletErrorKind::BadArg
        );
        assert_eq!(
            domain.call("nope", &[]).unwrap_err().kind,
            AppletErrorKind::UnknownPath
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
