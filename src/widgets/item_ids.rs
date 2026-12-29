//! Collection-local lookup. A duplicate never resolves to an arbitrary first match.

use crate::ItemId;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

/// Condense what tells an item from its siblings. The result follows from the identity alone, so
/// it stays internal: a semantic ID mixes it with a secret first.
pub(crate) fn identity_hash(identity: impl Hash) -> u64 {
    let mut hasher = FxHasher::default();
    identity.hash(&mut hasher);
    hasher.finish()
}

/// Identities that more than one item has. They name none of them.
pub(crate) fn repeated_identities(identities: impl Iterator<Item = u64>) -> FxHashSet<u64> {
    let mut seen = FxHashSet::default();
    identities
        .filter(|&identity| !seen.insert(identity))
        .collect()
}

/// Build once per source, before filtering or inserting display-only rows.
/// Duplicate keys stay ambiguous even when only one occurrence is visible.
#[derive(Debug)]
pub(crate) struct IdIndex {
    pub(super) widget: &'static str,
    positions: FxHashMap<ItemId, Option<usize>>,
}

impl IdIndex {
    pub fn new<'a>(widget: &'static str, ids: impl Iterator<Item = Option<&'a ItemId>>) -> Self {
        Self::indexed(widget, ids.enumerate())
    }

    /// Keep absolute positions when only some of the rows are available.
    pub fn indexed<'a>(
        widget: &'static str,
        ids: impl Iterator<Item = (usize, Option<&'a ItemId>)>,
    ) -> Self {
        let mut positions = FxHashMap::default();
        for (index, id) in ids {
            if let Some(id) = id {
                positions
                    .entry(id.clone())
                    .and_modify(|previous: &mut Option<usize>| {
                        if let Some(first) = previous.take() {
                            crate::debug::internal_log!(
                                "{widget}: duplicate item ID at positions {first} and {index}"
                            );
                        }
                    })
                    .or_insert(Some(index));
            }
        }
        Self { widget, positions }
    }

    pub fn get(&self, id: &ItemId) -> Option<usize> {
        self.positions.get(id).copied().flatten()
    }
}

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
