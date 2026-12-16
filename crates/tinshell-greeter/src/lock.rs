//! Lock surface fallback planning. The compositor holds the lock when these
//! surfaces are built, so a card failure still assigns a minimal surface.

/// Marker class carried by the minimal lock surface.
pub const LOCK_FALLBACK_CLASS: &str = "greeter-lock-fallback";
pub const LOCK_MINIMAL_TITLE: &str = "Locked";
pub const LOCK_MINIMAL_HINT: &str = "The lock screen failed to load.";

/// What a lock surface can build from its card and strip parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockSurfacePlan {
    Full,
    CardOnly,
    Minimal { reason: String },
}

impl LockSurfacePlan {
    pub fn is_minimal(&self) -> bool {
        matches!(self, LockSurfacePlan::Minimal { .. })
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            LockSurfacePlan::Minimal { reason } => Some(reason),
            _ => None,
        }
    }
}

/// Decide the surface composition for one monitor. A failing card yields the
/// minimal surface; a failing strip only drops the strip.
pub fn lock_surface_plan(card: Result<(), String>, strip: Result<(), String>) -> LockSurfacePlan {
    if let Err(reason) = card {
        return LockSurfacePlan::Minimal {
            reason: format!("login card: {reason}"),
        };
    }
    match strip {
        Ok(()) => LockSurfacePlan::Full,
        Err(_) => LockSurfacePlan::CardOnly,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_failure_uses_minimal_surface_and_strip_failure_keeps_card() {
        assert_eq!(lock_surface_plan(Ok(()), Ok(())), LockSurfacePlan::Full);
        assert_eq!(
            lock_surface_plan(Ok(()), Err("strip broken".into())),
            LockSurfacePlan::CardOnly
        );
        let plan = lock_surface_plan(Err("card broken".into()), Ok(()));
        assert_eq!(
            plan,
            LockSurfacePlan::Minimal {
                reason: "login card: card broken".into()
            }
        );
        assert!(plan.is_minimal());
        assert_eq!(plan.error(), Some("login card: card broken"));
        assert_eq!(LOCK_FALLBACK_CLASS, "greeter-lock-fallback");
    }
}
