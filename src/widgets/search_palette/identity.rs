//! Which item is which when an application replaces the items, as it does after each keystroke of
//! a search it runs itself.

use std::collections::HashMap;

use super::{SearchItem, SearchItemKey};

/// A number for each source item that stays with it. Until the first replacement it is the index.
#[derive(Debug, Default)]
pub(super) struct ItemSources {
    numbers: Option<Vec<u64>>,
    /// First number not given out yet, once there are `numbers`.
    next: u64,
}

impl ItemSources {
    pub fn get(&self, index: usize) -> u64 {
        match &self.numbers {
            Some(numbers) => numbers[index],
            None => index as u64,
        }
    }

    /// Hand the numbers on to the same items in `new`, and new numbers to the others.
    pub fn replace<T: PartialEq>(
        &mut self,
        old: &[SearchItem<T>],
        new: &[SearchItem<T>],
        key: Option<SearchItemKey<T>>,
    ) {
        let mut next = match self.numbers {
            Some(_) => self.next,
            None => old.len() as u64,
        };
        let origins = match key {
            Some(key) => origins_by_key(old, new, key),
            None => origins_by_value(old, new),
        };
        let numbers = origins
            .into_iter()
            .map(|origin| match origin {
                Some(index) => self.get(index),
                None => {
                    next += 1;
                    next - 1
                }
            })
            .collect();
        *self = Self {
            numbers: Some(numbers),
            next,
        };
    }
}

fn origins_by_key<T>(
    old: &[SearchItem<T>],
    new: &[SearchItem<T>],
    key: SearchItemKey<T>,
) -> Vec<Option<usize>> {
    let mut indices = HashMap::with_capacity(old.len());
    for (index, item) in old.iter().enumerate() {
        indices.entry(key(item)).or_insert(index);
    }
    new.iter().map(|item| indices.remove(&key(item))).collect()
}

/// Match items with the same value. Values may repeat, so the label decides between them first,
/// and an item whose label changed is matched after that.
fn origins_by_value<T: PartialEq>(
    old: &[SearchItem<T>],
    new: &[SearchItem<T>],
) -> Vec<Option<usize>> {
    let mut pairs = Pairs {
        origins: vec![None; new.len()],
        taken: vec![false; old.len()],
    };
    pairs.join(old, new, |a, b| a.value == b.value && a.label == b.label);
    pairs.join(old, new, |a, b| a.value == b.value);
    pairs.origins
}

struct Pairs {
    /// Old index of each new item.
    origins: Vec<Option<usize>>,
    /// Old items that have a new place.
    taken: Vec<bool>,
}

impl Pairs {
    fn join<T>(
        &mut self,
        old: &[SearchItem<T>],
        new: &[SearchItem<T>],
        same: impl Fn(&SearchItem<T>, &SearchItem<T>) -> bool,
    ) {
        for index in 0..old.len().min(new.len()) {
            self.try_pair(index, index, old, new, &same);
        }
        let free: Vec<usize> = (0..old.len()).filter(|&index| !self.taken[index]).collect();
        // Values can only be compared, not looked up. The search goes on from the last match, so
        // items that keep their order take one pass. Give up on a large list with little in
        // common: its remaining items count as new.
        let mut budget = 10_000 + 32 * (old.len() + new.len());
        let mut from = 0;
        for index in 0..new.len() {
            if self.origins[index].is_some() {
                continue;
            }
            for step in 0..free.len() {
                if budget == 0 {
                    return;
                }
                budget -= 1;
                let at = (from + step) % free.len();
                if self.try_pair(free[at], index, old, new, &same) {
                    from = at + 1;
                    break;
                }
            }
        }
    }

    fn try_pair<T>(
        &mut self,
        before: usize,
        after: usize,
        old: &[SearchItem<T>],
        new: &[SearchItem<T>],
        same: &impl Fn(&SearchItem<T>, &SearchItem<T>) -> bool,
    ) -> bool {
        let free = !self.taken[before] && self.origins[after].is_none();
        let paired = free && same(&old[before], &new[after]);
        if paired {
            self.origins[after] = Some(before);
            self.taken[before] = true;
        }
        paired
    }
}
