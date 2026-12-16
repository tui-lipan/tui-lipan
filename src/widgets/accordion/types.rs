//! Accordion types.

use crate::ItemId;
use crate::core::element::Element;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Application-controlled set of expanded sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccordionExpansion {
    /// At most one open section.
    Single(Option<ItemId>),
    /// Independently open sections.
    Multi(BTreeSet<ItemId>),
}

impl AccordionExpansion {
    pub(super) fn contains(&self, id: &ItemId) -> bool {
        match self {
            Self::Single(open) => open.as_ref() == Some(id),
            Self::Multi(open) => open.contains(id),
        }
    }

    pub(super) fn toggled(&self, id: &ItemId) -> Self {
        match self {
            Self::Single(_) => Self::Single((!self.contains(id)).then(|| id.clone())),
            Self::Multi(open) => {
                let mut next = open.clone();
                if !next.remove(id) {
                    next.insert(id.clone());
                }
                Self::Multi(next)
            }
        }
    }
}

/// Proposed expansion after activating a section header.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AccordionExpansionEvent {
    /// Activated section.
    pub id: ItemId,
    /// Position in the displayed order.
    pub index: usize,
    /// Proposed controlled value. Pass it back to commit the change.
    pub next: AccordionExpansion,
}

/// An accordion section.
#[derive(Clone)]
pub struct AccordionItem {
    pub(crate) title: Arc<str>,
    pub(crate) content: Element,
    pub(crate) expanded: Option<bool>,
    pub(crate) id: Option<ItemId>,
    pub(crate) disabled: bool,
}

impl AccordionItem {
    /// Create a new accordion item.
    pub fn new(title: impl Into<Arc<str>>, content: impl Into<Element>) -> Self {
        Self {
            title: title.into(),
            content: content.into(),
            expanded: None,
            id: None,
            disabled: false,
        }
    }

    /// Set the stable identity for controlled expansion and retained section state.
    pub fn id(mut self, id: impl Into<ItemId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Set content element.
    pub fn content(mut self, content: impl Into<crate::core::element::Element>) -> Self {
        self.content = content.into();
        self
    }

    /// Set expanded state.
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}
