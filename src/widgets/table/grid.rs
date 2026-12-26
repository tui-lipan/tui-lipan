//! Optional controlled row identity, column headers, resizing and cell navigation.
use super::{ColumnWidth, Table, TableEvent, TableNode, TableRow, TableRows};
use crate::style::StyleSlot;
use crate::{Callback, ItemId, Rect, Style};
use std::sync::Arc;

/// A named column. The ID stays with the column when the application changes its order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableColumn {
    /// Application identity.
    pub id: ItemId,
    /// Header text.
    pub label: Arc<str>,
    /// Preferred width.
    pub width: ColumnWidth,
    /// Minimum width, including any selection marker.
    pub min_width: u16,
    /// Upper bound for resizing and layout.
    pub max_width: u16,
    /// Whether header activation can request a sort.
    pub sortable: bool,
    /// Whether keyboard and pointer resizing are enabled.
    pub resizable: bool,
}

impl TableColumn {
    /// A flexible column with a one-cell minimum.
    pub fn new(id: impl Into<ItemId>, label: impl Into<Arc<str>>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            width: ColumnWidth::Fill(1),
            min_width: 1,
            max_width: u16::MAX,
            sortable: false,
            resizable: false,
        }
    }
    /// Set the preferred width. Fixed and minimum requests survive horizontal overflow.
    pub fn width(mut self, width: ColumnWidth) -> Self {
        self.width = width;
        self
    }
    /// Set a lower bound. At least one cell is reserved.
    pub fn min_width(mut self, value: u16) -> Self {
        self.min_width = value.max(1);
        self
    }
    /// Set an upper bound. The lower bound wins if the bounds conflict.
    pub fn max_width(mut self, value: u16) -> Self {
        self.max_width = value;
        self
    }
    /// Offer a sort direction on header activation.
    pub fn sortable(mut self, enabled: bool) -> Self {
        self.sortable = enabled;
        self
    }
    /// Allow a resize request through the header handle or the keyboard.
    pub fn resizable(mut self, enabled: bool) -> Self {
        self.resizable = enabled;
        self
    }
    pub(crate) fn clamp(&self, width: u16) -> u16 {
        let min = self.min_width.max(1);
        width.clamp(min, self.max_width.max(min))
    }
}

/// Direction of an application-owned table sort.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TableSortDirection {
    /// Lowest first.
    Ascending,
    /// Highest first.
    Descending,
}

/// A controlled sort indicator. The application supplies rows in the desired order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableSort {
    /// Column being sorted.
    pub column_id: ItemId,
    /// Current direction.
    pub direction: TableSortDirection,
}

impl TableSort {
    /// Describe the current ordering.
    pub fn new(column_id: impl Into<ItemId>, direction: TableSortDirection) -> Self {
        Self {
            column_id: column_id.into(),
            direction,
        }
    }
}

/// A header was clicked or activated from the keyboard.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TableHeaderEvent {
    /// Current column index.
    pub column: usize,
    /// Column identity.
    pub column_id: ItemId,
    /// Proposed ordering for a sortable column.
    pub sort: Option<TableSort>,
}

/// The user requested a new column width.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TableResizeEvent {
    /// Current column index.
    pub column: usize,
    /// Column identity.
    pub column_id: ItemId,
    /// Proposed width in terminal cells, clamped to the column's bounds.
    pub width: u16,
}

/// A row was selected or activated.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TableRowEvent {
    /// Current index in the supplied rows.
    pub index: usize,
    /// Application identity, if supplied.
    pub id: Option<ItemId>,
}

/// A cell was selected or activated.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TableCellEvent {
    /// Current row position and identity.
    pub row: TableRowEvent,
    /// Current column index.
    pub column: usize,
    /// Column identity.
    pub column_id: ItemId,
    /// Cell content when the event occurred.
    pub value: Arc<str>,
    /// Visible portion within the current table viewport, before any pending reveal.
    pub bounds: Rect,
}

#[derive(Clone, Default)]
pub(crate) struct Grid {
    pub(super) row_ids: Option<Arc<IdIndex>>,
    column_ids: Option<Arc<IdIndex>>,
    pub columns: Arc<[TableColumn]>,
    pub sort: Option<TableSort>,
    pub pinned: usize,
    pub selected_id: Option<Option<ItemId>>,
    pub index_controlled: bool,
    pub cursor: Option<ItemId>,
    pub cursor_style: StyleSlot,
    pub on_header: Option<Callback<TableHeaderEvent>>,
    pub on_resize: Option<Callback<TableResizeEvent>>,
    pub on_select: Option<Callback<TableRowEvent>>,
    pub on_activate: Option<Callback<TableRowEvent>>,
    pub on_cell_select: Option<Callback<TableCellEvent>>,
    pub on_cell_activate: Option<Callback<TableCellEvent>>,
}

impl TableRow {
    /// Set the business identity of this row.
    pub fn id(mut self, id: impl Into<ItemId>) -> Self {
        self.id = Some(id.into());
        self
    }
    /// Disabled rows remain visible but cannot be selected or activated by the user.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Table {
    /// Supply named columns, replacing the header labels and width constraints.
    pub fn columns(mut self, columns: impl IntoIterator<Item = TableColumn>) -> Self {
        let cols: Arc<[TableColumn]> = columns.into_iter().collect();
        let style = self.header.as_ref().map(|h| h.style).unwrap_or_default();
        self.header = Some(TableRow::new(cols.iter().map(|c| c.label.clone())).style(style));
        // Feed hard constraints into the shared solver so flexible peers can
        // give up space before horizontal reveal becomes necessary.
        self.widths = cols
            .iter()
            .map(|c| match c.width {
                ColumnWidth::Fixed(w) => ColumnWidth::Fixed(c.clamp(w)),
                ColumnWidth::Min(w) => ColumnWidth::Min(c.clamp(w)),
                ColumnWidth::Fill(1) if c.min_width > 1 => ColumnWidth::Min(c.min_width),
                width => width,
            })
            .collect();
        self.grid.column_ids = Some(Arc::new(IdIndex::new(
            "columns",
            cols.iter().map(|c| Some(&c.id)).enumerate(),
        )));
        self.grid.columns = cols;
        self
    }
    /// Keep a prefix visible during horizontal reveal.
    pub fn pinned_columns(mut self, count: usize) -> Self {
        self.grid.pinned = count;
        self
    }
    /// Show a sort marker on a named column. Sorting is controlled by the app.
    pub fn sort(mut self, sort: impl Into<Option<TableSort>>) -> Self {
        self.grid.sort = sort.into();
        self
    }
    /// Select by identity. This takes precedence over index selection, including explicit None.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.grid.selected_id = Some(id.into());
        self
    }
    /// Enable cell navigation and reveal the named column. The selected row supplies the other axis.
    pub fn cursor_column(mut self, column: impl Into<ItemId>) -> Self {
        self.grid.cursor = Some(column.into());
        self
    }
    /// Replace the current cell's underline overlay. Row selection still applies.
    pub fn cursor_style(mut self, style: Style) -> Self {
        self.grid.cursor_style = StyleSlot::Replace(style);
        self
    }
    /// Add to the current cell's underline overlay.
    pub fn extend_cursor_style(mut self, style: Style) -> Self {
        self.grid.cursor_style = StyleSlot::Extend(style);
        self
    }
    /// Restore the default underline over the selected row.
    pub fn inherit_cursor_style(mut self) -> Self {
        self.grid.cursor_style = StyleSlot::Inherit;
        self
    }
    /// Set the cursor cell style slot directly.
    pub fn cursor_style_slot(mut self, slot: StyleSlot) -> Self {
        self.grid.cursor_style = slot;
        self
    }
    /// Request header activation on click or Ctrl+Enter.
    pub fn on_header_activate(mut self, cb: Callback<TableHeaderEvent>) -> Self {
        self.grid.on_header = Some(cb);
        self
    }
    /// Request a width on header handle drag or Ctrl+Left/Right.
    pub fn on_column_resize(mut self, cb: Callback<TableResizeEvent>) -> Self {
        self.grid.on_resize = Some(cb);
        self
    }
    /// Report a selection with row identity.
    pub fn on_select_id(mut self, cb: Callback<TableRowEvent>) -> Self {
        self.grid.on_select = Some(cb);
        self
    }
    /// Report an activation with row identity.
    pub fn on_activate_id(mut self, cb: Callback<TableRowEvent>) -> Self {
        self.grid.on_activate = Some(cb);
        self
    }
    /// Request a new cursor cell on arrow navigation or click.
    pub fn on_cell_select(mut self, cb: Callback<TableCellEvent>) -> Self {
        self.grid.on_cell_select = Some(cb);
        self
    }
    /// Activate a cell on Enter or double click.
    pub fn on_cell_activate(mut self, cb: Callback<TableCellEvent>) -> Self {
        self.grid.on_cell_activate = Some(cb);
        self
    }
}

impl Grid {
    pub(super) fn resolve(&mut self, rows: &TableRows, index: Option<usize>) -> Option<usize> {
        let Some(selection) = &self.selected_id else {
            return index;
        };
        if self.index_controlled {
            crate::debug::internal_log!(
                "Table: both index and ID control supplied, using ID control"
            );
        }
        let ids = self.row_ids.get_or_insert_with(|| {
            Arc::new(IdIndex::new(
                "rows",
                rows.loaded().map(|(index, row)| (index, row.id.as_ref())),
            ))
        });
        let id = selection.as_ref()?;
        rows.anchor(id, ids.get(id))
    }
    pub fn column_index(&self, id: &ItemId) -> Option<usize> {
        self.column_ids.as_ref()?.get(id)
    }
    pub fn cursor(&self) -> Option<usize> {
        self.column_index(self.cursor.as_ref()?)
    }
    pub fn direction(&self, index: usize) -> Option<TableSortDirection> {
        let sort = self.sort.as_ref()?;
        (self.column_index(&sort.column_id) == Some(index)).then_some(sort.direction)
    }
    pub fn resize_enabled(&self, index: usize) -> bool {
        self.on_resize.is_some()
            && self
                .columns
                .get(index)
                .is_some_and(|c| c.resizable && self.column_index(&c.id) == Some(index))
    }
    pub fn header(&self, index: usize) -> bool {
        let Some(col) = self.columns.get(index) else {
            return false;
        };
        let Some(cb) = &self.on_header else {
            return false;
        };
        if self.column_index(&col.id) != Some(index) {
            return false;
        }
        let sort = col.sortable.then(|| {
            TableSort::new(
                col.id.clone(),
                match self.direction(index) {
                    Some(TableSortDirection::Ascending) => TableSortDirection::Descending,
                    _ => TableSortDirection::Ascending,
                },
            )
        });
        cb.emit(TableHeaderEvent {
            column: index,
            column_id: col.id.clone(),
            sort,
        });
        true
    }
    pub fn resize(&self, index: usize, old: u16, width: u16) -> bool {
        if !self.resize_enabled(index) {
            return false;
        }
        let col = &self.columns[index];
        let width = col.clamp(width);
        if width != old
            && let Some(cb) = &self.on_resize
        {
            cb.emit(TableResizeEvent {
                column: index,
                column_id: col.id.clone(),
                width,
            });
        }
        true
    }
}

/// Keep duplicate IDs ambiguous and report the two conflicting positions.
#[derive(Default)]
pub(super) struct IdIndex(rustc_hash::FxHashMap<ItemId, Option<usize>>);

impl IdIndex {
    fn new<'a>(kind: &str, ids: impl Iterator<Item = (usize, Option<&'a ItemId>)>) -> Self {
        let mut positions = Self::default();
        for (index, id) in ids {
            if let Some(id) = id {
                positions
                    .0
                    .entry(id.clone())
                    .and_modify(|previous| {
                        if let Some(first) = previous.take() {
                            crate::debug::internal_log!(
                                "Table {kind}: duplicate ID at positions {first} and {index}"
                            );
                        }
                    })
                    .or_insert(Some(index));
            }
        }
        positions
    }
    fn get(&self, id: &ItemId) -> Option<usize> {
        self.0.get(id).copied().flatten()
    }
}

impl TableNode {
    pub(crate) fn row_enabled(&self, index: usize) -> bool {
        self.rows.get(index).is_some_and(|r| {
            !r.disabled
                && self
                    .grid
                    .row_ids
                    .as_ref()
                    .is_none_or(|ids| r.id.as_ref().and_then(|id| ids.get(id)) == Some(index))
        })
    }

    pub(crate) fn can_select(&self) -> bool {
        self.on_select.is_some()
            || self.grid.on_select.is_some()
            || self.grid.on_cell_select.is_some()
    }
    pub(crate) fn can_activate(&self) -> bool {
        self.on_activate.is_some()
            || self.grid.on_activate.is_some()
            || self.grid.on_cell_activate.is_some()
    }
    pub(crate) fn can_interact(&self) -> bool {
        self.can_select()
            || self.can_activate()
            || self.grid.on_header.is_some()
            || self.grid.on_resize.is_some()
    }
    pub(crate) fn emit_row(&self, index: usize, activate: bool) {
        let Some(row) = self.rows.get(index).filter(|r| !r.disabled) else {
            return;
        };
        let (legacy, identified) = if activate {
            (&self.on_activate, &self.grid.on_activate)
        } else {
            (&self.on_select, &self.grid.on_select)
        };
        if let Some(cb) = legacy {
            cb.emit(TableEvent { index });
        }
        if let Some(cb) = identified {
            cb.emit(TableRowEvent {
                index,
                id: row.id.clone(),
            });
        }
    }
    pub(crate) fn emit_cell(
        &self,
        index: usize,
        column: usize,
        bounds: Rect,
        activate: bool,
    ) -> bool {
        let callback = if activate {
            &self.grid.on_cell_activate
        } else {
            &self.grid.on_cell_select
        };
        let Some(cb) = callback else {
            return false;
        };
        let Some(row) = self
            .rows
            .get(index)
            .filter(|r| !r.disabled && r.role == super::TableRowRole::Normal)
        else {
            return false;
        };
        let Some(cell) = row.cells.get(column) else {
            return false;
        };
        let Some(col) = self.grid.columns.get(column) else {
            return false;
        };
        if self.grid.column_index(&col.id) != Some(column) {
            return false;
        }
        cb.emit(TableCellEvent {
            row: TableRowEvent {
                index,
                id: row.id.clone(),
            },
            column,
            column_id: col.id.clone(),
            value: cell.content.clone(),
            bounds,
        });
        true
    }
}
