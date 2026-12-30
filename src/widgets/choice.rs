//! Collection-local identity for controlled choices.

use std::sync::Arc;

use super::ListItem;
pub(crate) use super::item_ids::IdIndex;
use super::list::ListItemSemantic;
use crate::{ItemId, KeyCode};

/// An option shared by Select, ComboBox, MultiSelect, Radio and SegmentedControl.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub(crate) id: Option<ItemId>,
    pub(crate) label: Arc<str>,
    pub(crate) description: Option<Arc<str>>,
    pub(crate) disabled: bool,
}

impl Choice {
    /// Create an option with a stable collection-local ID.
    pub fn new(id: impl Into<ItemId>, label: impl Into<Arc<str>>) -> Self {
        Self {
            id: Some(id.into()),
            ..Self::plain(label)
        }
    }

    pub(crate) fn plain(label: impl Into<Arc<str>>) -> Self {
        Self {
            id: None,
            label: label.into(),
            description: None,
            disabled: false,
        }
    }

    /// Show additional detail alongside the label.
    pub fn description(mut self, description: impl Into<Arc<str>>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Keep a value visible while preventing new activation.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn list_item(&self) -> ListItem {
        let mut item = ListItem::new(self.label.clone()).disabled(self.disabled);
        if let Some(detail) = &self.description {
            item = item
                .description(detail.clone())
                .with_semantic(ListItemSemantic {
                    name: Some(self.label.clone()),
                    description: Some(detail.clone()),
                    ..Default::default()
                });
        }
        item.id = self.id.clone();
        item
    }

    pub(crate) fn event(&self, index: usize) -> ChoiceEvent {
        ChoiceEvent {
            id: self.id.clone(),
            index,
        }
    }
}

/// A row at its current source position. Plain string options have no ID.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChoiceEvent {
    /// The item's application ID, if supplied.
    pub id: Option<ItemId>,
    /// Current index in the source collection.
    pub index: usize,
}

/// Distinguish an explicit empty ID selection from an omitted builder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IdControl<T = Option<ItemId>> {
    pub by_id: Option<T>,
    pub index_set: bool,
}

impl<T> Default for IdControl<T> {
    fn default() -> Self {
        Self {
            by_id: None,
            index_set: false,
        }
    }
}

impl<T> IdControl<T> {
    pub fn check(&self, widget: &str) {
        if self.index_set && self.by_id.is_some() {
            crate::debug::internal_log!(
                "{widget}: both index and ID control supplied, using ID control"
            );
        }
    }
}

impl IdControl {
    pub fn resolve(&self, ids: &IdIndex, index: Option<usize>) -> Option<usize> {
        self.check(ids.widget);
        match &self.by_id {
            None => index,
            Some(id) => id.as_ref().and_then(|id| ids.get(id)),
        }
    }
}

impl IdIndex {
    pub fn choices(widget: &'static str, choices: &mut [Choice], controlled: bool) -> Self {
        let ids = Self::new(widget, choices.iter().map(|item| item.id.as_ref()));
        if controlled {
            for item in choices {
                item.disabled |= item.id.as_ref().and_then(|id| ids.get(id)).is_none();
            }
        }
        ids
    }
}

/// Roving focus enters on the current value or the first available alternative.
pub(super) fn active_index(options: &[Choice], selected: Option<usize>) -> Option<usize> {
    selected
        .filter(|&i| options.get(i).is_some_and(|o| !o.disabled))
        .or_else(|| options.iter().position(|o| !o.disabled))
}

/// Move among enabled choices, optionally wrapping at either end.
pub(super) fn navigate(
    options: &[Choice],
    current: usize,
    code: KeyCode,
    wrap: bool,
) -> Option<usize> {
    let len = options.len();
    let enabled = |&index: &usize| !options[index].disabled;
    match code {
        KeyCode::Up | KeyCode::Left => {
            let previous = (0..current).rfind(enabled);
            if wrap && previous.is_none() {
                (current..len).rfind(enabled)
            } else {
                previous
            }
        }
        KeyCode::Down | KeyCode::Right => {
            let next = (current + 1..len).find(enabled);
            if wrap && next.is_none() {
                (0..=current).find(enabled)
            } else {
                next
            }
        }
        KeyCode::Home => (0..len).find(enabled),
        KeyCode::End => (0..len).rfind(enabled),
        _ => None,
    }
}
