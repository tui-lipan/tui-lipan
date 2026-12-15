//! Interned pens for the styled fast path.
//!
//! A pen id is a `u16` index into a table of `(flags, style)` cells. Only
//! the transition cache and one batch's scratch runs hold ids, so the
//! table is cleared between batches once it grows past `CAP`. Persistent
//! cells and history keep their `Rc<Style>`.
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::rc::Rc;

use super::Cell;

/// Longest SGR parameter string the id cache keys: eight bytes fit one
/// word, and parameter bytes are never zero, so padding is unambiguous.
pub(super) const SHORT: usize = 8;
const SLOTS: usize = 512;
const CAP: usize = 4096;
// Pens kept between reads: applications reuse a few hundred at most.
const KEEP: usize = 1024;
const EMPTY: u16 = u16::MAX;

#[derive(Clone, Copy)]
struct Trans {
    key: u64,
    from: u16,
    to: u16,
}

pub(super) struct Pens {
    cells: Vec<Cell>,
    ids: HashMap<(u16, usize), u16, BuildHasherDefault<WordHasher>>,
    // Allocated by the first cached transition.
    cache: Option<Box<[Trans; SLOTS]>>,
}

impl Default for Pens {
    fn default() -> Self {
        Self {
            cells: vec![Cell::default()],
            ids: HashMap::default(),
            cache: None,
        }
    }
}

// Keys are a flags word and a style address: one multiply per word is
// enough and SipHash showed in profiles of interning-heavy batches.
#[derive(Default)]
struct WordHasher(u64);

impl Hasher for WordHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(u64::from(b));
        }
    }
    fn write_u16(&mut self, n: u16) {
        self.write_u64(u64::from(n));
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

#[inline]
fn slot(from: u16, key: u64) -> usize {
    ((key ^ (u64::from(from) << 48)).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 55) as usize
}

impl Pens {
    /// Id 0 is the default pen. None when the table is full mid-batch.
    pub(super) fn id(&mut self, pen: &Cell) -> Option<u16> {
        let Some(style) = &pen.style else {
            if pen.flags == 0 {
                return Some(0);
            }
            return self.insert((pen.flags, 0), pen);
        };
        self.insert((pen.flags, Rc::as_ptr(style) as usize), pen)
    }

    fn insert(&mut self, key: (u16, usize), pen: &Cell) -> Option<u16> {
        if let Some(&id) = self.ids.get(&key) {
            return Some(id);
        }
        let id = u16::try_from(self.cells.len())
            .ok()
            .filter(|&id| id != EMPTY)?;
        // The table owns the style, so its address cannot be reused.
        self.cells.push(pen.clone());
        self.ids.insert(key, id);
        Some(id)
    }

    #[inline]
    pub(super) fn pen(&self, id: u16) -> &Cell {
        &self.cells[usize::from(id)]
    }

    #[inline]
    pub(super) fn get(&self, from: u16, key: u64) -> Option<u16> {
        let cache = self.cache.as_ref()?;
        let s = slot(from, key);
        [s, s ^ 1]
            .into_iter()
            .map(|i| cache[i])
            .find(|t| t.from == from && t.key == key)
            .map(|t| t.to)
    }

    pub(super) fn put(&mut self, from: u16, key: u64, to: u16) {
        let cache = self.cache.get_or_insert_with(|| {
            Box::new(
                [Trans {
                    key: 0,
                    from: EMPTY,
                    to: 0,
                }; SLOTS],
            )
        });
        let s = slot(from, key);
        cache.swap(s, s ^ 1);
        cache[s] = Trans { key, from, to };
    }

    /// Forget all ids once the table is past `CAP`, and say whether it
    /// did. Keeps the allocations for the rest of a read. Call only while
    /// no scratch run holds an id.
    pub(super) fn trim(&mut self) -> bool {
        let full = self.cells.len() > CAP;
        if full {
            self.cells.truncate(1);
            self.ids.clear();
            if let Some(cache) = &mut self.cache {
                cache.fill(Trans {
                    key: 0,
                    from: EMPTY,
                    to: 0,
                });
            }
        }
        full
    }

    /// Free the table at the end of a read once it holds more pens than
    /// output usually reuses, or a read grew it past `CAP`. An idle pane
    /// then keeps a small table at most.
    pub(super) fn release(&mut self) {
        if self.cells.len() > KEEP || self.ids.capacity() > 2 * CAP {
            *self = Self::default();
        }
    }

    /// Pens held and slots allocated.
    #[cfg(test)]
    pub(super) fn size(&self) -> (usize, usize) {
        (self.cells.len(), self.ids.capacity())
    }

    #[cfg(test)]
    pub(super) const KEEP: usize = KEEP;
}
