use crate::callback::Callback;
use crate::style::{Style, StyleSlot, Theme, ThemeRole};

/// A diagram is a single tab stop. Its cursor is a domain identity, never
/// a screen position, so relayout and panning cannot change the active item.
#[derive(Clone, PartialEq)]
pub(crate) struct DiagramFocus<K, E> {
    pub enabled: bool,
    pub tab_stop: bool,
    pub target: Option<K>,
    pub style: StyleSlot,
    pub on_move: Option<Callback<E>>,
    pub on_activate: Option<Callback<E>>,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
}

impl<K, E> Default for DiagramFocus<K, E> {
    fn default() -> Self {
        Self {
            enabled: false,
            tab_stop: true,
            target: None,
            style: StyleSlot::Inherit,
            on_move: None,
            on_activate: None,
            on_focus: None,
            on_blur: None,
        }
    }
}

impl<K: PartialEq, E> DiagramFocus<K, E> {
    pub fn focusable(&self) -> bool {
        self.target.is_some()
            && (self.enabled || self.on_move.is_some() || self.on_activate.is_some())
    }

    pub fn move_to(&mut self, target: K, event: E) -> bool {
        if self.target.as_ref() == Some(&target) {
            return false;
        }
        self.target = Some(target);
        if let Some(cb) = &self.on_move {
            cb.emit(event);
        }
        true
    }

    pub fn activate(&self, event: E) -> bool {
        if let Some(cb) = &self.on_activate {
            cb.emit(event);
            true
        } else {
            false
        }
    }

    pub fn overlay(&self, theme: &Theme, focused: bool, key: &K) -> Style {
        if focused && self.target.as_ref() == Some(key) {
            crate::style::resolve::resolve_slot(theme, ThemeRole::Focus, &self.style)
        } else {
            Style::default()
        }
    }
}
