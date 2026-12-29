//! Rows loaded on demand, and the storage a table reads either way.
use super::TableRow;
use crate::widgets::item_ids::IdIndex;
use crate::{Callback, ItemId, Style};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

/// Requests a table keeps open at once. Dragging the scrollbar over a remote collection
/// then asks for where the drag ends up, not for every page it crossed.
const MAX_IN_FLIGHT: usize = 2;

/// Rows a [`Table`](super::Table) needs from the application.
///
/// Pass it unchanged to [`TablePages::insert`] or [`TablePages::fail`]. Every request needs an
/// answer, because a table waits for open requests before it asks for more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TablePageRequest {
    generation: usize,
    rows: Range<usize>,
}

impl TablePageRequest {
    /// Zero-based row indices to load. They can reach past the end of a collection whose length
    /// is not known yet.
    pub fn rows(&self) -> Range<usize> {
        self.rows.clone()
    }
}

/// Application-owned cache of table rows that are fetched as they scroll into view.
///
/// Keep it in component state, pass it to [`Table::pages`](super::Table::pages) and answer
/// [`Table::on_load`](super::Table::on_load) with [`insert`](Self::insert).
///
/// It follows the viewport of one table. Give every table that is mounted at the same time a
/// cache of its own.
#[derive(Debug)]
pub struct TablePages {
    data: Rc<Data>,
    demand: Rc<RefCell<Demand>>,
    max_pages: usize,
}

/// An immutable view, so events always describe the rows that were painted.
#[derive(Clone, Debug)]
struct Data {
    generation: usize,
    page_size: usize,
    len: Option<usize>,
    pages: BTreeMap<usize, Rc<[TableRow]>>,
    row_ids: OnceCell<Arc<IdIndex>>,
}

/// What the mounted table last asked for. It changes while scrolling, without a new view.
#[derive(Debug, Default)]
struct Demand {
    /// Pages around the viewport. These are never evicted.
    window: Range<usize>,
    in_flight: Vec<Range<usize>>,
    failed: BTreeSet<usize>,
    /// Last known index of the selected record, or `None` if the application says it is gone.
    anchor: Option<(ItemId, Option<usize>)>,
}

impl Default for TablePages {
    fn default() -> Self {
        Self::new()
    }
}

impl TablePages {
    /// An empty cache of up to 16 pages with 128 rows each. The length is unknown until the
    /// first result arrives.
    pub fn new() -> Self {
        Self {
            data: Rc::new(Data {
                generation: crate::utils::next_generation(),
                page_size: 128,
                len: None,
                pages: BTreeMap::new(),
                row_ids: OnceCell::new(),
            }),
            demand: Rc::default(),
            max_pages: 16,
        }
    }

    /// Rows per page, at least one. Changing it discards loaded rows.
    pub fn page_size(mut self, rows: usize) -> Self {
        self.reset(self.data.len);
        Data::edit(&mut self.data).page_size = rows.max(1);
        self
    }

    /// Pages to retain. Pages near the viewport stay loaded even if they exceed this limit.
    pub fn max_pages(mut self, pages: usize) -> Self {
        self.max_pages = pages.max(1);
        self
    }

    /// Start a new query and ignore results that are still on their way.
    ///
    /// Pass `None` when the number of rows can change, such as for a new filter. The table then
    /// returns to the top. Pass [`len`](Self::len) to keep the scroll position across a sort.
    pub fn reset(&mut self, len: impl Into<Option<usize>>) {
        let data = Data::edit(&mut self.data);
        data.generation = crate::utils::next_generation();
        data.len = len.into();
        data.pages.clear();
        *self.demand.borrow_mut() = Demand::default();
    }

    /// Store the answer to a request, with the total number of rows in the collection.
    ///
    /// Returns `false` and changes nothing if the request came from an earlier query. Otherwise
    /// render the component to show the rows. A page with fewer rows than `total` promises counts
    /// as failed, like after [`fail`](Self::fail).
    pub fn insert(
        &mut self,
        request: &TablePageRequest,
        total: usize,
        rows: impl IntoIterator<Item = impl Into<TableRow>>,
    ) -> bool {
        if request.generation != self.data.generation {
            return false;
        }
        let data = Data::edit(&mut self.data);
        let mut demand = self.demand.borrow_mut();
        let size = data.page_size;
        let expected = |page: usize| total.saturating_sub(page * size).min(size);
        if data.len != Some(total) {
            data.len = Some(total);
            // Only a page cut short by the previous end can gain or lose rows.
            data.pages
                .retain(|page, rows| rows.len() == expected(*page));
            demand.failed.retain(|page| expected(*page) > 0);
        }
        let end = request.rows.end.min(total);
        let mut rows = rows.into_iter().map(Into::into);
        for page in data.page_range(&request.rows) {
            let start = page * size;
            if start >= end {
                break;
            }
            let requested = (end - start).min(size);
            let rows: Rc<[TableRow]> = rows.by_ref().take(requested).collect();
            if rows.len() == expected(page) {
                data.pages.insert(page, rows);
                demand.failed.remove(&page);
            } else if rows.len() < requested {
                demand.failed.insert(page);
            }
            // Otherwise the collection grew after the request, so the table asks for the page again.
        }
        demand.in_flight.retain(|open| *open != request.rows);
        // Drop the pages farthest from the viewport.
        let middle = (demand.window.start + demand.window.end) / 2;
        while data.pages.len() > self.max_pages {
            let farthest = [data.pages.keys().next(), data.pages.keys().next_back()]
                .into_iter()
                .flatten()
                .copied()
                .filter(|page| !demand.window.contains(page))
                .max_by_key(|page| page.abs_diff(middle));
            let Some(page) = farthest else { break };
            data.pages.remove(&page);
        }
        true
    }

    /// Record that a request failed. The rows keep their placeholder and are not requested again
    /// until [`retry`](Self::retry). Returns `false` for a request from an earlier query.
    pub fn fail(&mut self, request: &TablePageRequest) -> bool {
        if request.generation != self.data.generation {
            return false;
        }
        let mut demand = self.demand.borrow_mut();
        demand.in_flight.retain(|open| *open != request.rows);
        demand.failed.extend(self.data.page_range(&request.rows));
        true
    }

    /// Request failed rows again the next time the table renders with them in view.
    pub fn retry(&mut self) {
        self.demand.borrow_mut().failed.clear();
    }

    /// Tell the table where a record is, such as after a sort. `None` means it no longer exists.
    ///
    /// The table can then reveal a selected record before its page is loaded.
    pub fn locate(&mut self, id: impl Into<ItemId>, index: impl Into<Option<usize>>) {
        self.demand.borrow_mut().anchor = Some((id.into(), index.into()));
    }

    /// Replace a loaded row, such as after an edit. Returns `false` if it is not loaded.
    pub fn set_row(&mut self, index: usize, row: impl Into<TableRow>) -> bool {
        if self.data.get(index).is_none() {
            return false;
        }
        let data = Data::edit(&mut self.data);
        let size = data.page_size;
        let Some(page) = data.pages.get_mut(&(index / size)) else {
            return false;
        };
        Rc::make_mut(page)[index % size] = row.into();
        true
    }

    /// Absolute index of a unique loaded record. Missing or duplicate IDs return `None`.
    /// Shares a lookup with ID-based selection until the loaded rows change.
    pub fn position(&self, id: &ItemId) -> Option<usize> {
        self.data.id_index().get(id)
    }

    /// Number of rows in the collection, once known.
    pub fn len(&self) -> Option<usize> {
        self.data.len
    }

    /// Whether the collection is known to have no rows.
    pub fn is_empty(&self) -> bool {
        self.data.len == Some(0)
    }

    /// Number of pages held in memory.
    pub fn loaded_pages(&self) -> usize {
        self.data.pages.len()
    }

    /// Whether a request is waiting for its answer.
    pub fn is_loading(&self) -> bool {
        !self.demand.borrow().in_flight.is_empty()
    }

    /// Whether a request failed since the last [`retry`](Self::retry) or [`reset`](Self::reset).
    pub fn has_failed(&self) -> bool {
        !self.demand.borrow().failed.is_empty()
    }
}

impl Data {
    fn edit(data: &mut Rc<Self>) -> &mut Self {
        let data = Rc::make_mut(data);
        data.row_ids.take();
        data
    }

    fn id_index(&self) -> &Arc<IdIndex> {
        self.row_ids.get_or_init(|| {
            Arc::new(IdIndex::indexed(
                "Table rows",
                self.loaded().map(|(index, row)| (index, row.id.as_ref())),
            ))
        })
    }

    /// One page of placeholders stands in for a collection of unknown length.
    fn len(&self) -> usize {
        self.len.unwrap_or(self.page_size)
    }

    fn get(&self, index: usize) -> Option<&TableRow> {
        self.pages
            .get(&(index / self.page_size))?
            .get(index % self.page_size)
    }

    fn page_range(&self, rows: &Range<usize>) -> Range<usize> {
        rows.start / self.page_size..rows.end.div_ceil(self.page_size)
    }

    fn loaded(&self) -> impl Iterator<Item = (usize, &TableRow)> {
        self.pages.iter().flat_map(|(page, rows)| {
            let start = page * self.page_size;
            rows.iter()
                .enumerate()
                .map(move |(i, row)| (start + i, row))
        })
    }
}

/// The rows of one table, all in memory or loaded in pages.
#[derive(Clone)]
pub(crate) enum TableRows {
    Memory(Arc<[TableRow]>),
    Paged(PagedRows),
}

#[derive(Clone)]
pub(crate) struct PagedRows {
    data: Rc<Data>,
    demand: Rc<RefCell<Demand>>,
    placeholder: Rc<TableRow>,
    /// Applied over each row while painting, since loaded pages are shared.
    style: Style,
}

impl Default for TableRows {
    fn default() -> Self {
        Self::Memory(Arc::new([]))
    }
}

impl From<Vec<TableRow>> for TableRows {
    fn from(rows: Vec<TableRow>) -> Self {
        Self::Memory(rows.into())
    }
}

impl From<&TablePages> for TableRows {
    fn from(pages: &TablePages) -> Self {
        Self::Paged(PagedRows {
            data: pages.data.clone(),
            demand: pages.demand.clone(),
            placeholder: Rc::new(TableRow::new(std::iter::empty::<super::TableCell>())),
            style: Style::default(),
        })
    }
}

impl TableRows {
    pub(super) fn id_index(&self) -> Arc<IdIndex> {
        match self {
            Self::Memory(rows) => Arc::new(IdIndex::new(
                "Table rows",
                rows.iter().map(|row| row.id.as_ref()),
            )),
            Self::Paged(rows) => rows.data.id_index().clone(),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Memory(rows) => rows.len(),
            Self::Paged(rows) => rows.data.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_paged(&self) -> bool {
        matches!(self, Self::Paged(_))
    }

    /// A row that is in memory.
    pub fn get(&self, index: usize) -> Option<&TableRow> {
        match self {
            Self::Memory(rows) => rows.get(index),
            Self::Paged(rows) => rows.data.get(index).filter(|_| index < rows.data.len()),
        }
    }

    /// The row to lay out at an index within `len`, a placeholder while it loads.
    pub fn at(&self, index: usize) -> &TableRow {
        match self {
            Self::Memory(rows) => &rows[index],
            Self::Paged(rows) => rows.data.get(index).unwrap_or(&rows.placeholder),
        }
    }

    pub fn iter_from(&self, start: usize) -> impl Iterator<Item = (usize, &TableRow)> {
        (start..self.len()).map(|index| (index, self.at(index)))
    }

    /// Every row in memory, with its index.
    pub fn loaded(&self) -> impl Iterator<Item = (usize, &TableRow)> {
        let (memory, paged) = match self {
            Self::Memory(rows) => (Some(rows.iter().enumerate()), None),
            Self::Paged(rows) => (None, Some(rows.data.loaded())),
        };
        memory
            .into_iter()
            .flatten()
            .chain(paged.into_iter().flatten())
    }

    /// Whether both hold the same allocation, and so the same rows.
    pub fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Memory(a), Self::Memory(b)) => Arc::ptr_eq(a, b),
            // A placeholder can add columns.
            _ => false,
        }
    }

    /// Like [`same`](Self::same), but a different placeholder does not count.
    pub fn same_data(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Paged(a), Self::Paged(b)) => Rc::ptr_eq(&a.data, &b.data),
            _ => self.same(other),
        }
    }

    pub fn generation(&self) -> usize {
        match self {
            Self::Memory(_) => 0,
            Self::Paged(rows) => rows.data.generation,
        }
    }

    /// Whether a query has not reported its length yet.
    pub fn len_unknown(&self) -> bool {
        matches!(self, Self::Paged(rows) if rows.data.len.is_none())
    }

    pub fn patch_style(&mut self, style: Style) {
        match self {
            Self::Memory(rows) => {
                let mut patched = rows.to_vec();
                for row in &mut patched {
                    row.style = row.style.patch(style);
                }
                *self = patched.into();
            }
            Self::Paged(rows) => rows.style = rows.style.patch(style),
        }
    }

    pub fn paint_style(&self) -> Style {
        match self {
            Self::Memory(_) => Style::default(),
            Self::Paged(rows) => rows.style,
        }
    }

    /// The row drawn for missing ones, while any are missing.
    pub fn shown_placeholder(&self) -> Option<&TableRow> {
        match self {
            Self::Paged(rows) if rows.data.loaded().count() < rows.data.len() => {
                Some(&rows.placeholder)
            }
            _ => None,
        }
    }

    pub fn placeholder(&self) -> Option<&TableRow> {
        match self {
            Self::Memory(_) => None,
            Self::Paged(rows) => Some(&rows.placeholder),
        }
    }

    pub fn set_placeholder(&mut self, row: Rc<TableRow>) {
        if let Self::Paged(rows) = self {
            rows.placeholder = row;
        }
    }

    /// Resolve a record that `found` did not locate among the loaded rows. The last known index
    /// keeps a selection usable after its page was evicted.
    pub fn anchor(&self, id: &ItemId, found: Option<usize>) -> Option<usize> {
        let Self::Paged(rows) = self else {
            return found;
        };
        let mut demand = rows.demand.borrow_mut();
        if found.is_some() {
            demand.anchor = Some((id.clone(), found));
            return found;
        }
        let index = demand
            .anchor
            .as_ref()
            .filter(|(known, _)| known == id)
            .and_then(|(_, index)| *index)
            .filter(|&index| index < rows.data.len())?;
        // Another record loaded in its place, so the recorded index is out of date.
        if rows.data.get(index).is_some() {
            demand.anchor = None;
            return None;
        }
        Some(index)
    }

    /// Whether a selected record can still turn up in rows that have not arrived.
    pub fn may_load(&self, id: &ItemId) -> bool {
        let Self::Paged(rows) = self else {
            return false;
        };
        let demand = rows.demand.borrow();
        !rows
            .data
            .pages
            .values()
            .any(|page| page.iter().any(|row| row.id.as_ref() == Some(id)))
            && !demand
                .anchor
                .as_ref()
                .is_some_and(|(known, index)| known == id && index.is_none())
            && rows.data.loaded().count() < rows.data.len()
    }

    /// Request missing rows for a viewport and one more screen in each direction.
    pub fn request(
        &self,
        offset: usize,
        height: u16,
        on_load: Option<&Callback<TablePageRequest>>,
    ) {
        let Self::Paged(rows) = self else {
            return;
        };
        let height = usize::from(height);
        let len = rows.data.len();
        if height == 0 || len == 0 {
            return;
        }
        let data = &rows.data;
        let near = offset.saturating_sub(height)..offset.saturating_add(height * 2).min(len);
        let window = data.page_range(&near);
        let mut demand = rows.demand.borrow_mut();
        demand.window = window.clone();
        let Some(on_load) = on_load else {
            return;
        };
        let mut requests = Vec::new();
        let mut runs: Vec<Range<usize>> = Vec::new();
        for page in window {
            let start = page * data.page_size;
            let open = demand.in_flight.iter().any(|rows| rows.contains(&start));
            if open || data.pages.contains_key(&page) || demand.failed.contains(&page) {
                continue;
            }
            match runs.last_mut() {
                Some(run) if run.end == page => run.end += 1,
                _ => runs.push(page..page + 1),
            }
        }
        // What the user is looking at comes before what they may scroll to.
        let visible = data.page_range(&(offset..offset.saturating_add(height).min(len)));
        runs.sort_by_key(|run| run.end <= visible.start || run.start >= visible.end);
        for run in runs {
            if demand.in_flight.len() >= MAX_IN_FLIGHT {
                break;
            }
            let end = run.end * data.page_size;
            let range = run.start * data.page_size..data.len.map_or(end, |len| end.min(len));
            demand.in_flight.push(range.clone());
            requests.push(TablePageRequest {
                generation: data.generation,
                rows: range,
            });
        }
        // The callback may inspect the cache.
        drop(demand);
        for request in requests {
            on_load.emit(request);
        }
    }
}
