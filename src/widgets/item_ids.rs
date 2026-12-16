//! Collection-local lookup. A duplicate never resolves to an arbitrary first match.

use crate::ItemId;
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(super) struct ItemIds(Rc<[Option<ItemId>]>);

impl ItemIds {
    pub fn new<'a>(ids: impl Iterator<Item = Option<&'a ItemId>> + Clone) -> Self {
        if ids.clone().all(|id| id.is_none()) {
            return Self::default();
        }
        let mut counts = HashMap::new();
        for id in ids.clone().flatten() {
            let count = counts.entry(id).or_insert(0);
            *count += 1;
            if *count == 2 {
                crate::debug::internal_log!("[tui-lipan] duplicate ItemId {id:?} in collection");
            }
        }
        Self(
            ids.map(|id| id.filter(|id| counts[id] == 1).cloned())
                .collect(),
        )
    }

    pub fn get(&self, index: usize) -> Option<&ItemId> {
        self.0.get(index)?.as_ref()
    }

    pub fn index(&self, id: &ItemId) -> Option<usize> {
        self.0.iter().position(|item| item.as_ref() == Some(id))
    }
}
