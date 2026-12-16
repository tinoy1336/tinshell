//! Window-level card key bindings with tri-state modifiers.

use crate::input::{Key, Modifiers};

/// One window-level binding. A modifier left as `None` is not tested.
#[derive(Debug, Clone, PartialEq)]
pub struct CardKeyBinding<A> {
    pub key: Key,
    pub ctrl: Option<bool>,
    pub alt: Option<bool>,
    pub shift: Option<bool>,
    pub action: A,
}

impl<A> CardKeyBinding<A> {
    pub fn new(key: Key, action: A) -> Self {
        Self {
            key,
            ctrl: None,
            alt: None,
            shift: None,
            action,
        }
    }

    pub fn ctrl(mut self, required: bool) -> Self {
        self.ctrl = Some(required);
        self
    }

    pub fn alt(mut self, required: bool) -> Self {
        self.alt = Some(required);
        self
    }

    pub fn shift(mut self, required: bool) -> Self {
        self.shift = Some(required);
        self
    }

    fn matches(&self, key: Key, modifiers: Modifiers) -> bool {
        if self.key != key {
            return false;
        }
        if let Some(ctrl) = self.ctrl
            && ctrl != modifiers.ctrl
        {
            return false;
        }
        if let Some(alt) = self.alt
            && alt != modifiers.alt
        {
            return false;
        }
        if let Some(shift) = self.shift
            && shift != modifiers.shift
        {
            return false;
        }
        true
    }
}

/// Card-level key backstop: Escape policy and ordered bindings.
#[derive(Debug, Clone, PartialEq)]
pub struct CardKeys<A> {
    pub escape: Option<A>,
    pub bindings: Vec<CardKeyBinding<A>>,
}

impl<A> Default for CardKeys<A> {
    fn default() -> Self {
        Self {
            escape: None,
            bindings: Vec::new(),
        }
    }
}

impl<A> CardKeys<A> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn escape(mut self, action: A) -> Self {
        self.escape = Some(action);
        self
    }

    pub fn bind(mut self, binding: CardKeyBinding<A>) -> Self {
        self.bindings.push(binding);
        self
    }

    /// Resolve one press. Escape runs before the bindings; the first matching
    /// binding wins.
    pub fn dispatch(&self, key: Key, modifiers: Modifiers) -> Option<&A> {
        if key == Key::Escape {
            return self.escape.as_ref();
        }
        self.bindings
            .iter()
            .find(|binding| binding.matches(key, modifiers))
            .map(|binding| &binding.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tri_state_modifiers_and_first_match_win() {
        let keys = CardKeys::new()
            .escape("clear")
            .bind(
                CardKeyBinding::new(Key::Character('n'), "new")
                    .ctrl(true)
                    .shift(false)
                    .alt(false),
            )
            .bind(
                CardKeyBinding::new(Key::Character('n'), "new-window")
                    .ctrl(true)
                    .shift(true)
                    .alt(false),
            )
            .bind(CardKeyBinding::new(Key::Character('r'), "reload").ctrl(true));
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        assert_eq!(keys.dispatch(Key::Character('n'), ctrl), Some(&"new"));
        let ctrl_shift = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(
            keys.dispatch(Key::Character('n'), ctrl_shift),
            Some(&"new-window")
        );
        assert_eq!(keys.dispatch(Key::Character('N'), ctrl_shift), None);
        let ctrl_alt = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        };
        assert_eq!(
            keys.dispatch(Key::Character('r'), ctrl_alt),
            Some(&"reload")
        );
        assert_eq!(keys.dispatch(Key::Escape, ctrl), Some(&"clear"));
        assert_eq!(
            keys.dispatch(Key::Character('r'), Modifiers::default()),
            None
        );
    }

    #[test]
    fn escape_is_unhandled_when_no_policy_is_set() {
        let keys = CardKeys::new().bind(CardKeyBinding::new(Key::Escape, "bound"));
        assert_eq!(keys.dispatch(Key::Escape, Modifiers::default()), None);
    }
}
