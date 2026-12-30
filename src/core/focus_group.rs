//! Arrow-key, Home/End, and type-to-search focus navigation for element containers.

use crate::core::element::Key;
use crate::{Callback, KeyBindings};

/// Navigation axis of a [`FocusGroup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusGroupAxis {
    Horizontal,
    Vertical,
}

/// Declarative keyboard navigation over the focusable descendants of a container.
///
/// Attach with [`Element::focus_group`](crate::Element::focus_group) (or
/// [`IntoElement::focus_group`](crate::IntoElement::focus_group)) as a last-in-chain modifier:
///
/// ```rust
/// use tui_lipan::prelude::*;
///
/// let row = HStack::new()
///     .gap(1)
///     .child(Button::new("Cancel").key("cancel"))
///     .child(Button::new("Confirm").key("confirm"))
///     .focus_group(FocusGroup::horizontal().wrap(true).single_tab_stop(false));
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct FocusGroup {
    pub(crate) axis: FocusGroupAxis,
    pub(crate) wrap: bool,
    pub(crate) previous_keys: KeyBindings,
    pub(crate) next_keys: KeyBindings,
    pub(crate) remember: bool,
    pub(crate) current_key: Option<Key>,
    pub(crate) single_tab_stop: bool,
    pub(crate) on_move: Option<Callback<Key>>,
    pub(crate) search_key: Option<Key>,
}

impl std::fmt::Debug for FocusGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusGroup")
            .field("axis", &self.axis)
            .field("wrap", &self.wrap)
            .field("previous_keys", &self.previous_keys)
            .field("next_keys", &self.next_keys)
            .field("remember", &self.remember)
            .field("current_key", &self.current_key)
            .field("single_tab_stop", &self.single_tab_stop)
            .field("search_key", &self.search_key)
            .field("on_move", &self.on_move.is_some())
            .finish()
    }
}

impl FocusGroup {
    /// Create a horizontal focus group navigated with Left and Right arrows.
    pub fn horizontal() -> Self {
        Self::new(FocusGroupAxis::Horizontal)
    }

    /// Create a vertical focus group navigated with Up and Down arrows.
    pub fn vertical() -> Self {
        Self::new(FocusGroupAxis::Vertical)
    }

    fn new(axis: FocusGroupAxis) -> Self {
        Self {
            axis,
            wrap: false,
            previous_keys: KeyBindings::default(),
            next_keys: KeyBindings::default(),
            remember: true,
            current_key: None,
            single_tab_stop: true,
            search_key: None,
            on_move: None,
        }
    }

    /// Additional shortcuts for moving to the previous item, alongside Left or Up.
    /// Only single keyboard steps match. Mouse and multi-step bindings are ignored.
    pub fn previous_keys(mut self, keys: KeyBindings) -> Self {
        self.previous_keys = keys;
        self
    }

    /// Additional shortcuts for moving to the next item, alongside Right or Down.
    /// Only single keyboard steps match. Mouse and multi-step bindings are ignored.
    pub fn next_keys(mut self, keys: KeyBindings) -> Self {
        self.next_keys = keys;
        self
    }

    /// Control whether arrows wrap past the first and last items. Default: `false`.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Control whether re-entering this group restores its last focused item. Default: `true`.
    pub fn remember(mut self, remember: bool) -> Self {
        self.remember = remember;
        self
    }

    /// Key of the currently selected item to focus when entering the group.
    pub fn current_key(mut self, key: impl Into<Option<Key>>) -> Self {
        self.current_key = key.into();
        self
    }

    /// Control whether the outermost group collapses into a single Tab stop. Default: `true`.
    ///
    /// Pass `false` to keep every member in the Tab ring (for example dialog button rows).
    pub fn single_tab_stop(mut self, single_tab_stop: bool) -> Self {
        self.single_tab_stop = single_tab_stop;
        self
    }

    /// Report the direct destination item's key after this group moves focus
    /// with a navigation key. A nested group contributes its own key.
    /// Unkeyed destinations and other focus changes emit nothing.
    pub fn on_move(mut self, callback: Callback<Key>) -> Self {
        self.on_move = Some(callback);
        self
    }

    /// Key of the search input to focus and append to when unhandled text or paste arrives.
    pub fn search_key(mut self, key: impl Into<Key>) -> Self {
        self.search_key = Some(key.into());
        self
    }
}
