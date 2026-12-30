//! Arrow-key, Home/End, and type-to-search focus navigation for element containers.

use crate::core::element::Key;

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusGroup {
    pub(crate) axis: FocusGroupAxis,
    pub(crate) wrap: bool,
    pub(crate) remember: bool,
    pub(crate) current_key: Option<Key>,
    pub(crate) single_tab_stop: bool,
    pub(crate) search_key: Option<Key>,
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
            remember: true,
            current_key: None,
            single_tab_stop: true,
            search_key: None,
        }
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

    /// Key of the search input to focus and append to when unhandled text or paste arrives.
    pub fn search_key(mut self, key: impl Into<Key>) -> Self {
        self.search_key = Some(key.into());
        self
    }
}
