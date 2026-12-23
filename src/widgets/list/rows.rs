//! List rows in shared chunks. A producer that changes a few rows passes the other chunks on
//! as they are, and facts recorded per chunk answer questions about rows outside the viewport.
use std::cell::OnceCell;
use std::ops::Index;
use std::rc::Rc;

use rustc_hash::FxHashSet;

use super::ListItem;
use crate::widgets::item_ids::repeated_identities;

/// Rows per chunk for producers that build them. Small enough to rebuild on every change and
/// large enough to keep the chunk list short.
pub(crate) const CHUNK_ROWS: usize = 64;

/// What a set of rows contains. A flag can stay set after its last row left a shared chunk, so
/// a set flag means "look", while a clear one rules the content out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowFacts {
    /// Some row takes more or less than one line.
    pub uneven: bool,
    pub wraps: bool,
    pub spinners: bool,
    pub effects: bool,
    pub status: bool,
    pub gutter: bool,
    pub numbered: bool,
    pub ids: bool,
    pub content: bool,
}

impl RowFacts {
    fn of(item: &ListItem) -> Self {
        Self {
            uneven: item.line_count() != 1,
            wraps: item.has_wrap_markers(),
            spinners: item.has_animated_spinner(),
            effects: !item.effects.is_empty(),
            status: item.status.is_some(),
            gutter: item.gutter.is_some(),
            numbered: matches!(item.prefix_kind, super::ListItemPrefixKind::Numbered(_)),
            ids: item.id.is_some(),
            content: item.content.is_some(),
        }
    }

    fn or(self, other: Self) -> Self {
        Self {
            uneven: self.uneven | other.uneven,
            wraps: self.wraps | other.wraps,
            spinners: self.spinners | other.spinners,
            effects: self.effects | other.effects,
            status: self.status | other.status,
            gutter: self.gutter | other.gutter,
            numbered: self.numbered | other.numbered,
            ids: self.ids | other.ids,
            content: self.content | other.content,
        }
    }
}

/// Rows of a list, in one slice or in chunks.
pub(crate) trait ListRows {
    fn len(&self) -> usize;
    fn get(&self, index: usize) -> Option<&ListItem>;
    fn facts(&self) -> RowFacts;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn iter_from(&self, start: usize) -> impl Iterator<Item = &ListItem> {
        (start..self.len()).filter_map(|index| self.get(index))
    }
}

impl<T: AsRef<[ListItem]> + ?Sized> ListRows for T {
    fn len(&self) -> usize {
        self.as_ref().len()
    }

    fn get(&self, index: usize) -> Option<&ListItem> {
        self.as_ref().get(index)
    }

    fn facts(&self) -> RowFacts {
        self.as_ref()
            .iter()
            .fold(RowFacts::default(), |facts, item| {
                facts.or(RowFacts::of(item))
            })
    }
}

/// Rows that are built and shared as a unit.
#[derive(Debug)]
pub(crate) struct ListChunk {
    items: Rc<[ListItem]>,
    facts: OnceCell<RowFacts>,
    layout_hash: OnceCell<u64>,
}

impl ListChunk {
    pub fn new(items: Rc<[ListItem]>) -> Rc<Self> {
        Rc::new(Self {
            items,
            facts: OnceCell::new(),
            layout_hash: OnceCell::new(),
        })
    }

    fn facts(&self) -> RowFacts {
        *self.facts.get_or_init(|| ListRows::facts(&*self.items))
    }

    /// Hash of the content that affects layout, computed once by `hash`.
    pub fn layout_hash(&self, hash: impl FnOnce(&[ListItem]) -> u64) -> u64 {
        *self.layout_hash.get_or_init(|| hash(&self.items))
    }
}

#[derive(Clone, Debug)]
struct Segment {
    /// Index of the segment's first row.
    start: usize,
    /// Rows at the front of the chunk that are no longer part of the list.
    skip: usize,
    chunk: Rc<ListChunk>,
}

impl Segment {
    fn has_spinners(&self) -> bool {
        self.chunk.facts().spinners
            && self.chunk.items[self.skip..]
                .iter()
                .any(ListItem::has_animated_spinner)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ListItems {
    segments: Rc<[Segment]>,
    len: usize,
    /// Identities of more than one row, found when first asked for and shared by clones.
    repeated: Rc<OnceCell<FxHashSet<u64>>>,
}

impl Default for ListItems {
    fn default() -> Self {
        Self::from_chunks(std::iter::empty(), 0)
    }
}

impl From<Rc<[ListItem]>> for ListItems {
    fn from(items: Rc<[ListItem]>) -> Self {
        Self::from_chunks([ListChunk::new(items)], 0)
    }
}

impl FromIterator<ListItem> for ListItems {
    fn from_iter<I: IntoIterator<Item = ListItem>>(items: I) -> Self {
        Self::from(items.into_iter().collect::<Rc<[_]>>())
    }
}

impl ListItems {
    /// Join chunks in order, leaving out the first `skip` rows of the first one.
    pub fn from_chunks(chunks: impl IntoIterator<Item = Rc<ListChunk>>, skip: usize) -> Self {
        let mut len = 0;
        let mut skip = skip;
        let mut segments = Vec::new();
        for chunk in chunks {
            let dropped = skip.min(chunk.items.len());
            skip -= dropped;
            let count = chunk.items.len() - dropped;
            if count > 0 {
                segments.push(Segment {
                    start: len,
                    skip: dropped,
                    chunk,
                });
                len += count;
            }
        }
        Self {
            segments: segments.into(),
            len,
            repeated: Rc::default(),
        }
    }

    /// What makes `item`, a row of this list, the same item when the list changes. `None` if it
    /// shares its identity with another row or has none, so only its position tells it apart.
    pub fn identity(&self, item: &ListItem) -> Option<u64> {
        let identity = item.identity()?;
        let repeated = self
            .repeated
            .get_or_init(|| repeated_identities(self.iter().filter_map(ListItem::identity)));
        (!repeated.contains(&identity)).then_some(identity)
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn get(&self, index: usize) -> Option<&ListItem> {
        if index >= self.len {
            return None;
        }
        let segment = &self.segments[self.segment_at(index)];
        segment
            .chunk
            .items
            .get(segment.skip + index - segment.start)
    }

    pub fn facts(&self) -> RowFacts {
        self.segments
            .iter()
            .fold(RowFacts::default(), |facts, s| facts.or(s.chunk.facts()))
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = &ListItem> {
        self.slices().flatten()
    }

    fn slices(&self) -> impl Iterator<Item = &[ListItem]> {
        self.segments.iter().map(|s| &s.chunk.items[s.skip..])
    }

    /// Chunks with the number of rows left out of each.
    pub fn chunks(&self) -> impl Iterator<Item = (usize, &ListChunk)> {
        self.segments.iter().map(|s| (s.skip, &*s.chunk))
    }

    pub fn to_vec(&self) -> Vec<ListItem> {
        self.iter().cloned().collect()
    }

    /// Edit a row, copying only its chunk if it is shared.
    pub fn get_mut(&mut self, index: usize) -> &mut ListItem {
        assert!(index < self.len, "row {index} of {}", self.len);
        self.repeated = Rc::default();
        let at = self.segment_at(index);
        let segment = &mut Rc::make_mut(&mut self.segments)[at];
        if Rc::get_mut(&mut segment.chunk).is_none() {
            segment.chunk = ListChunk::new(segment.chunk.items.clone());
        }
        let row = segment.skip + index - segment.start;
        let chunk = Rc::get_mut(&mut segment.chunk).expect("chunk was just made unique");
        chunk.facts.take();
        chunk.layout_hash.take();
        &mut Rc::make_mut(&mut chunk.items)[row]
    }

    /// Whether a row has an animated spinner.
    pub fn has_spinners(&self) -> bool {
        self.segments.iter().any(Segment::has_spinners)
    }

    /// Advance the rows with animated spinners. A frame changes neither the facts nor the layout
    /// of a chunk, so `edit` must not change anything else.
    pub fn edit_spinners(&mut self, mut edit: impl FnMut(&mut ListItem)) {
        if !self.has_spinners() {
            return;
        }
        for segment in Rc::make_mut(&mut self.segments) {
            if !segment.has_spinners() {
                continue;
            }
            let shared = &segment.chunk;
            if Rc::strong_count(shared) > 1 {
                segment.chunk = Rc::new(ListChunk {
                    items: shared.items.clone(),
                    facts: shared.facts.clone(),
                    layout_hash: shared.layout_hash.clone(),
                });
            }
            let chunk = Rc::get_mut(&mut segment.chunk).expect("chunk was just made unique");
            Rc::make_mut(&mut chunk.items)[segment.skip..]
                .iter_mut()
                .filter(|item| item.has_animated_spinner())
                .for_each(&mut edit);
        }
    }

    fn segment_at(&self, index: usize) -> usize {
        self.segments.partition_point(|s| s.start <= index) - 1
    }
}

impl ListRows for ListItems {
    fn len(&self) -> usize {
        self.len
    }

    fn get(&self, index: usize) -> Option<&ListItem> {
        Self::get(self, index)
    }

    fn facts(&self) -> RowFacts {
        Self::facts(self)
    }

    fn iter_from(&self, start: usize) -> impl Iterator<Item = &ListItem> {
        let at = if start < self.len {
            self.segment_at(start)
        } else {
            self.segments.len()
        };
        self.segments[at..].iter().flat_map(move |s| {
            let from = s.skip + start.saturating_sub(s.start);
            &s.chunk.items[from..]
        })
    }
}

impl PartialEq for ListItems {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.segments, &other.segments)
            || (self.len == other.len && self.iter().eq(other.iter()))
    }
}

impl Index<usize> for ListItems {
    type Output = ListItem;

    fn index(&self, index: usize) -> &ListItem {
        self.get(index).expect("list row index in bounds")
    }
}
