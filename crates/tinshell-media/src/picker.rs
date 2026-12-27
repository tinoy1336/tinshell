//! Portal FileChooser prompt for a media window.
//!
//! Runs on a worker thread and delivers the picked path through a channel so
//! the shared host loop never blocks on the portal.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;

use tinshell_app::RuntimeWake;
use tinshell_services::portal::{
    FileChooserError, FileFilter, FileFilterRule, OpenFileOutcome, OpenFileRequest,
    PortalFileChooser,
};

/// Filters offered by the media file chooser.
pub fn media_filters() -> Vec<FileFilter> {
    vec![FileFilter {
        name: "Media".to_string(),
        rules: vec![
            FileFilterRule::Mime("image/*".to_string()),
            FileFilterRule::Mime("audio/*".to_string()),
            FileFilterRule::Mime("video/*".to_string()),
        ],
    }]
}

fn open_request() -> OpenFileRequest {
    // The media window is a Wayland XDG toplevel without an xdg-foreign
    // export handle, so the portal call carries no parent window id.
    OpenFileRequest::new("", "Open media", media_filters())
}

fn run_prompt(address: Option<String>, cancel: &AtomicBool) -> Option<String> {
    let client = PortalFileChooser::new(address);
    match client.open_file(&open_request(), cancel) {
        Ok(OpenFileOutcome::Selected(path)) => Some(path),
        Ok(OpenFileOutcome::Cancelled) => None,
        Err(FileChooserError::Cancelled) => None,
        Err(error) => {
            eprintln!("media: file prompt failed: {error}");
            None
        }
    }
}

/// Start one portal prompt off the event loop.
pub fn spawn_picker(
    address: Option<String>,
    wake: Option<RuntimeWake>,
) -> (Receiver<Option<String>>, Arc<AtomicBool>) {
    let (sender, receiver) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&cancel);
    let _ = thread::Builder::new()
        .name("tinshell-media-picker".to_string())
        .spawn(move || {
            let picked = run_prompt(address, &flag);
            let _ = sender.send(picked);
            if let Some(wake) = wake {
                wake.wake();
            }
        });
    (receiver, cancel)
}

/// Cancel one running picker worker.
pub fn cancel_picker(cancel: &AtomicBool) {
    cancel.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_filter_lists_mime_wildcards() {
        let filters = media_filters();
        assert_eq!(filters.len(), 1);
        assert_eq!(filters[0].name, "Media");
        let patterns: Vec<&str> = filters[0]
            .rules
            .iter()
            .map(|rule| match rule {
                FileFilterRule::Mime(pattern) => pattern.as_str(),
                FileFilterRule::Glob(pattern) => pattern.as_str(),
            })
            .collect();
        assert_eq!(patterns, vec!["image/*", "audio/*", "video/*"]);
        assert!(
            filters[0]
                .rules
                .iter()
                .all(|rule| matches!(rule, FileFilterRule::Mime(_)))
        );
    }
}
