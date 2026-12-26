//! Picker preview action: open one image entry in its own media window.

/// Host callbacks the preview action needs. Nothing in this module reaches the
/// command registry or a window directly.
pub trait PreviewHost {
    /// True when media is lazy hosted and not yet loaded.
    fn media_needs_load(&self) -> bool {
        false
    }

    /// Load the media app. Returns false when it cannot be loaded.
    fn ensure_media_loaded(&mut self) -> bool {
        true
    }

    /// Dispatch one in-process request and return its text reply.
    fn dispatch(&mut self, tokens: &[String]) -> String;

    /// Open one image in annotate. Default test hosts record the request as a
    /// normal dispatch; production hosts spawn the routed command.
    fn open_annotate(&mut self, path: &str) -> Result<(), String> {
        let reply = self.dispatch(&annotate_tokens(path));
        if reply == "ok" { Ok(()) } else { Err(reply) }
    }

    /// Write one `[clipboard]` log line.
    fn log(&mut self, message: &str);

    /// Dismiss the picker.
    fn hide(&mut self);
}

/// Request tokens for one preview: media's spawning verb plus the absolute
/// image path. `new` opens another window instead of retargeting an existing
/// one.
pub fn preview_tokens(path: &str) -> Vec<String> {
    vec!["media".to_string(), "new".to_string(), path.to_string()]
}

/// Request tokens for opening one image in annotate.
pub fn annotate_tokens(path: &str) -> Vec<String> {
    vec!["annotate".to_string(), "open".to_string(), path.to_string()]
}

/// Router argv for opening one image in annotate.
pub fn annotate_router_argv(router: &str, path: &str) -> Vec<String> {
    let mut argv = Vec::with_capacity(4);
    argv.push(router.to_string());
    argv.extend(annotate_tokens(path));
    argv
}

/// Show the still at `path` in its own media window and dismiss the picker.
/// Returns the tokens sent.
pub fn preview_entry(path: &str, host: &mut dyn PreviewHost) -> Vec<String> {
    let tokens = preview_tokens(path);
    if host.media_needs_load() && !host.ensure_media_loaded() {
        host.log("picker preview: media failed to load");
        host.hide();
        return tokens;
    }
    let reply = host.dispatch(&tokens);
    if reply != "ok" {
        host.log(&format!("picker preview failed for {path}: {reply}"));
    }
    host.hide();
    tokens
}

/// Open `path` in annotate and dismiss the picker. Returns the tokens sent.
pub fn annotate_entry(path: &str, host: &mut dyn PreviewHost) -> Vec<String> {
    let tokens = annotate_tokens(path);
    if let Err(reply) = host.open_annotate(path) {
        host.log(&format!("picker annotate failed for {path}: {reply}"));
    }
    host.hide();
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    struct StubHost {
        sent: Vec<Vec<String>>,
        replies: Vec<String>,
        logs: Vec<String>,
        hides: usize,
        needs_load: bool,
        loads_ok: bool,
        loads: usize,
    }

    impl StubHost {
        fn new() -> Self {
            Self {
                sent: Vec::new(),
                replies: Vec::new(),
                logs: Vec::new(),
                hides: 0,
                needs_load: false,
                loads_ok: true,
                loads: 0,
            }
        }
    }

    impl PreviewHost for StubHost {
        fn media_needs_load(&self) -> bool {
            self.needs_load
        }

        fn ensure_media_loaded(&mut self) -> bool {
            self.loads += 1;
            self.loads_ok
        }

        fn dispatch(&mut self, tokens: &[String]) -> String {
            self.sent.push(tokens.to_vec());
            self.replies.pop().unwrap_or_else(|| "ok".to_string())
        }

        fn log(&mut self, message: &str) {
            self.logs.push(message.to_string());
        }

        fn hide(&mut self) {
            self.hides += 1;
        }
    }

    #[test]
    fn preview_uses_media_spawn_verb_and_hides_picker() {
        let mut host = StubHost::new();
        let path = "/tmp/clipboard-preview-fixture/img/entry-a.png";
        let tokens = preview_entry(path, &mut host);
        assert_eq!(tokens, preview_tokens(path));
        assert_eq!(
            host.sent,
            vec![vec![
                "media".to_string(),
                "new".to_string(),
                path.to_string()
            ]]
        );
        assert_eq!(host.hides, 1);
        assert!(host.logs.is_empty());
    }

    #[test]
    fn second_preview_sends_its_own_file() {
        let mut host = StubHost::new();
        preview_entry("/tmp/a.png", &mut host);
        preview_entry("/tmp/b.png", &mut host);
        assert_eq!(host.sent.len(), 2);
        assert_ne!(host.sent[0], host.sent[1]);
        assert_eq!(host.sent[1][2], "/tmp/b.png");
        assert_eq!(host.hides, 2);
    }

    #[test]
    fn refused_spawn_logs_the_file_and_reply() {
        let mut host = StubHost::new();
        host.replies
            .push("error: no such file or directory: /tmp/gone.png".to_string());
        preview_entry("/tmp/gone.png", &mut host);
        assert_eq!(host.logs.len(), 1);
        assert!(host.logs[0].starts_with("picker preview failed"));
        assert!(host.logs[0].contains("/tmp/gone.png"));
        assert_eq!(host.hides, 1);
    }

    #[test]
    fn annotate_tokens_and_router_argv_keep_the_exact_image_path() {
        let path = "/tmp/clipboard-preview-fixture/img/entry-a.png";
        assert_eq!(
            annotate_tokens(path),
            vec!["annotate".to_string(), "open".to_string(), path.to_string()]
        );
        assert_eq!(
            annotate_router_argv("tinshell-route", path),
            vec![
                "tinshell-route".to_string(),
                "annotate".to_string(),
                "open".to_string(),
                path.to_string()
            ]
        );
    }

    #[test]
    fn annotate_entry_dispatches_open_and_hides_picker() {
        let mut host = StubHost::new();
        let path = "/tmp/clipboard-preview-fixture/img/entry-a.png";
        let tokens = annotate_entry(path, &mut host);
        assert_eq!(tokens, annotate_tokens(path));
        assert_eq!(host.sent, vec![annotate_tokens(path)]);
        assert_eq!(host.hides, 1);
        assert!(host.logs.is_empty());
    }

    #[test]
    fn refused_annotate_logs_the_file_and_reply() {
        let mut host = StubHost::new();
        host.replies.push("error: annotate unavailable".to_string());
        annotate_entry("/tmp/gone.png", &mut host);
        assert_eq!(host.logs.len(), 1);
        assert!(host.logs[0].starts_with("picker annotate failed"));
        assert!(host.logs[0].contains("/tmp/gone.png"));
        assert_eq!(host.hides, 1);
    }

    #[test]
    fn lazy_media_failure_logs_and_still_hides() {
        let mut host = StubHost::new();
        host.needs_load = true;
        host.loads_ok = false;
        preview_entry("/tmp/a.png", &mut host);
        assert_eq!(host.loads, 1);
        assert!(host.sent.is_empty());
        assert_eq!(host.logs, vec!["picker preview: media failed to load"]);
        assert_eq!(host.hides, 1);
    }
}
