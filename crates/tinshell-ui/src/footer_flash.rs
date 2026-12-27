//! Shared footer status message and transient flash state used by Files,
//! Portal and other footer-bearing windows.

/// Transient footer flash lifetime shared by app status strips.
pub const FOOTER_FLASH_DURATION_MS: u64 = 1500;

/// Kind of footer message; persistent errors replace status text, flashes
/// append to the current footer status until their deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FooterMessageKind {
    Error,
    Flash,
}

/// Shared footer message state: persistent error or timed flash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FooterFlash {
    message: Option<String>,
    kind: Option<FooterMessageKind>,
    deadline_ms: Option<u64>,
}

/// Normalize one house-convention status message: lowercase first letter and
/// strip trailing sentence punctuation, leaving paths and payloads intact.
pub fn house_message(message: String) -> String {
    let trimmed = message.trim_end_matches(['.', '!', '?', ';']).trim_end();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(trimmed.len());
    out.extend(first.to_lowercase());
    out.push_str(chars.as_str());
    out
}

impl FooterFlash {
    /// Show a persistent error line in the footer.
    pub fn set_error(&mut self, message: impl Into<String>) {
        self.message = Some(house_message(message.into()));
        self.kind = Some(FooterMessageKind::Error);
        self.deadline_ms = None;
    }

    /// Show a transient flash message appended to the footer status.
    pub fn set_flash(&mut self, message: impl Into<String>, now_ms: u64) {
        self.message = Some(house_message(message.into()));
        self.kind = Some(FooterMessageKind::Flash);
        self.deadline_ms = Some(now_ms.saturating_add(FOOTER_FLASH_DURATION_MS));
    }

    pub fn clear(&mut self) {
        self.message = None;
        self.kind = None;
        self.deadline_ms = None;
    }

    /// Clear an expired flash. Returns true when the visible message changed.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        if let Some(deadline) = self.deadline_ms
            && now_ms >= deadline
        {
            self.clear();
            return true;
        }
        false
    }

    pub fn kind(&self) -> Option<FooterMessageKind> {
        self.kind
    }

    /// Active message at `now_ms`, including its kind.
    pub fn active(&self, now_ms: u64) -> Option<(&str, FooterMessageKind)> {
        let message = self.message.as_deref()?;
        match self.kind? {
            FooterMessageKind::Error => Some((message, FooterMessageKind::Error)),
            FooterMessageKind::Flash => {
                if self.deadline_ms.is_none_or(|deadline| now_ms < deadline) {
                    Some((message, FooterMessageKind::Flash))
                } else {
                    None
                }
            }
        }
    }

    pub fn message(&self, now_ms: u64) -> Option<&str> {
        self.active(now_ms).map(|(message, _)| message)
    }

    /// Next frame deadline for a transient flash.
    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        if self.kind == Some(FooterMessageKind::Flash) {
            self.deadline_ms.filter(|deadline| *deadline > now_ms)
        } else {
            None
        }
    }

    /// Format the footer status text with the active message. Errors replace
    /// the base with `error: ...`; flashes append after the shared separator.
    pub fn format_status(&self, base: &str, now_ms: u64, separator: &str) -> String {
        match self.active(now_ms) {
            Some((message, FooterMessageKind::Error)) => format!("error: {message}"),
            Some((message, FooterMessageKind::Flash)) => {
                if base.is_empty() {
                    message.to_string()
                } else {
                    format!("{base}{separator}{message}")
                }
            }
            None => base.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_replaces_and_flash_appends_until_deadline() {
        let mut flash = FooterFlash::default();
        assert_eq!(flash.format_status("3 items", 0, " · "), "3 items");
        flash.set_flash("Please select a file.", 100);
        assert_eq!(
            flash.format_status("3 items", 100, " · "),
            "3 items · please select a file"
        );
        assert_eq!(
            flash.next_deadline_ms(100),
            Some(100 + FOOTER_FLASH_DURATION_MS)
        );
        assert!(!flash.tick(100 + FOOTER_FLASH_DURATION_MS - 1));
        assert!(flash.tick(100 + FOOTER_FLASH_DURATION_MS));
        assert_eq!(flash.format_status("3 items", 2000, " · "), "3 items");
        flash.set_error("No such file or directory.");
        assert_eq!(
            flash.format_status("3 items", 2000, " · "),
            "error: no such file or directory"
        );
        flash.set_error("no such file");
        assert_eq!(
            flash.format_status("3 items", 2000, " · "),
            "error: no such file"
        );
        assert_eq!(flash.next_deadline_ms(2000), None);
    }
}
