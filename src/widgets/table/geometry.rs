//! Shared cell geometry. All coordinates here are signed terminal coordinates.
use super::{
    ColumnWidth, TableNode, TableRow, resolved_row_height, resolved_row_total_height,
    table_header_reserved_height,
};
use crate::Rect;

pub(crate) struct TableGeometry {
    pub content: Rect,
    pub header: Rect,
    pub body: Rect,
    columns: Vec<ColumnGeometry>,
}

struct ColumnGeometry {
    x: i16,
    /// Painted width after clipping to the table and pinned region.
    visible: u16,
    /// Resolved width before clipping, used for incremental resizing.
    width: u16,
}

impl TableNode {
    pub(crate) fn geometry(&self, rect: Rect, parent_border_x: Option<i16>) -> TableGeometry {
        let content = self.content_rect(rect, parent_border_x);
        let top = u16::from(self.show_scroll_indicators && self.top_indicator);
        let bottom = u16::from(self.show_scroll_indicators && self.bottom_indicator);
        let reserved =
            table_header_reserved_height(self.header.as_ref(), self.rows.len(), self.row_gap);
        let header = Rect {
            y: content.y.saturating_add_unsigned(top),
            h: self
                .header
                .as_ref()
                .map(resolved_row_height)
                .unwrap_or_default()
                .min(content.h.saturating_sub(top + bottom)),
            ..content
        };
        let body = Rect {
            y: header.y.saturating_add_unsigned(reserved),
            h: content
                .h
                .saturating_sub(reserved)
                .saturating_sub(top + bottom),
            ..content
        };
        let columns = self.layout_columns(content);
        TableGeometry {
            content,
            header,
            body,
            columns,
        }
    }

    fn layout_columns(&self, content: Rect) -> Vec<ColumnGeometry> {
        let widths = self.effective_widths();
        let gap = self.column_spacing;
        let area = crate::render::layout::Rect::new(0, 0, content.w, 1);
        let mut sizes = crate::render::columns::resolve(widths, gap, area);
        // Keep the original fit-to-width policy until the application supplies descriptors.
        if self.grid.columns.is_empty() {
            return sizes
                .into_iter()
                .map(|col| ColumnGeometry {
                    x: content.x.saturating_add_unsigned(col.x),
                    visible: col.width,
                    width: col.width,
                })
                .collect();
        }
        for ((size, width), descriptor) in
            sizes.iter_mut().zip(widths).zip(self.grid.columns.iter())
        {
            let preferred = match width {
                ColumnWidth::Fixed(n) => *n,
                ColumnWidth::Min(n) => size.width.max(*n),
                _ => size.width,
            };
            size.width = descriptor.clamp(preferred);
        }
        // Scroll by whole columns, leaving the leading columns fixed. When the pins
        // alone would obscure the cursor, give the active column room first.
        let target = self.grid.cursor().filter(|i| *i < sizes.len()).unwrap_or(0);
        let pinned = self.grid.pinned.min(target);
        let mut start = pinned;
        let mut pin_limit = content.w;
        if let Some(active) = sizes.get(target) {
            let pin_width = sizes[..pinned]
                .iter()
                .fold(0u16, |w, c| w.saturating_add(c.width).saturating_add(gap));
            pin_limit = pin_width.min(content.w.saturating_sub(active.width));
            let mut used = active.width;
            start = target;
            while start > pinned {
                let next =
                    usize::from(used) + usize::from(gap) + usize::from(sizes[start - 1].width);
                if next > usize::from(content.w - pin_limit) {
                    break;
                }
                start -= 1;
                used = next as u16;
            }
        }
        let mut offset = 0u16;
        sizes
            .into_iter()
            .enumerate()
            .map(|(i, size)| {
                let end = if i < pinned { pin_limit } else { content.w };
                let hidden = i >= pinned && i < start;
                let w = if hidden {
                    0
                } else {
                    size.width.min(end.saturating_sub(offset))
                };
                let col = ColumnGeometry {
                    x: content.x.saturating_add_unsigned(offset),
                    visible: w,
                    width: size.width,
                };
                if !hidden {
                    offset = offset.saturating_add(w).saturating_add(gap).min(end);
                }
                col
            })
            .collect()
    }
}

impl TableGeometry {
    pub fn column_width(&self, index: usize) -> Option<u16> {
        self.columns.get(index).map(|col| col.width)
    }

    pub fn column_at(&self, x: i16) -> Option<usize> {
        self.columns.iter().position(|col| {
            let offset = i32::from(x) - i32::from(col.x);
            (0..i32::from(col.visible)).contains(&offset)
        })
    }
    pub fn resize_handle(&self, table: &TableNode, i: usize) -> Option<Rect> {
        let col = self.columns.get(i)?;
        if col.visible == 0 || !table.grid.resize_enabled(i) {
            return None;
        }
        let edge = col.x.saturating_add_unsigned(col.visible);
        let gap = table.column_spacing > 0
            && self.header.contains(edge, self.header.y)
            && self.columns.get(i + 1).is_none_or(|next| next.x != edge);
        let x = if gap {
            edge
        } else if col.visible > 2 || table.grid.on_header.is_none() {
            edge.saturating_sub(1)
        } else {
            // Keep at least the center of a narrow header available for activation.
            return None;
        };
        Some(Rect {
            x,
            w: 1,
            ..self.header
        })
    }

    pub fn handle_at(&self, table: &TableNode, x: i16, y: i16) -> Option<(usize, u16)> {
        if !self.header.contains(x, y) {
            return None;
        }
        self.columns.iter().enumerate().find_map(|(i, col)| {
            self.resize_handle(table, i)?
                .contains(x, y)
                .then_some((i, col.width))
        })
    }

    pub fn rows<'a>(
        &self,
        table: &'a TableNode,
    ) -> impl Iterator<Item = (usize, &'a TableRow, Rect)> + use<'a> {
        let mut bounds = self.body;
        table.rows.iter_from(table.offset).map(move |(i, row)| {
            bounds.h = resolved_row_height(row);
            let current = bounds;
            bounds.y = bounds
                .y
                .saturating_add_unsigned(resolved_row_total_height(row))
                .saturating_add_unsigned(table.row_gap);
            (i, row, current)
        })
    }
    pub fn visible_rows<'a>(
        &self,
        table: &'a TableNode,
    ) -> impl Iterator<Item = (usize, &'a TableRow, Rect)> + use<'a> {
        let end = i32::from(self.body.y) + i32::from(self.body.h);
        self.rows(table)
            .take_while(move |(_, _, r)| i32::from(r.y) < end)
    }
    pub fn row_at(&self, table: &TableNode, x: i16, y: i16) -> Option<usize> {
        if !self.body.contains(x, y) {
            return None;
        }
        let row = super::row_index_at_visual_offset(
            &table.rows,
            table.offset,
            (i32::from(y) - i32::from(self.body.y)) as u16,
            table.row_gap,
        )?;
        table.row_enabled(row).then_some(row)
    }
    pub fn cell(&self, row: Rect, column: usize) -> Rect {
        let Some(col) = self.columns.get(column) else {
            return Rect::default();
        };
        Rect {
            x: col.x,
            w: col.visible,
            ..row
        }
    }
    pub fn visible_cell(&self, table: &TableNode, index: usize, column: usize) -> Rect {
        self.visible_rows(table)
            .find_map(|(i, _, r)| {
                (i == index).then(|| self.cell(r, column).intersection(&self.body))
            })
            .unwrap_or_default()
    }
}

impl TableNode {
    /// Walk backward from an anchor. This bounds work by the viewport even
    /// after a jump across a large collection of unequal-height rows.
    fn start_for(&self, end: usize, height: u16) -> usize {
        if self.rows.is_empty() || height == 0 {
            return 0;
        }
        let indicators = self.show_scroll_indicators;
        let mut start = end.min(self.rows.len() - 1);
        let mut used = usize::from(resolved_row_height(self.rows.at(start)));
        let bottom = usize::from(indicators && start + 1 < self.rows.len() && height > 2);
        while start > 0 {
            let previous = self.rows.at(start - 1);
            let next =
                used + usize::from(resolved_row_total_height(previous)) + usize::from(self.row_gap);
            let top = usize::from(indicators && start > 1 && height > 1);
            if next + top + bottom > usize::from(height) {
                break;
            }
            used = next;
            start -= 1;
        }
        start
    }

    pub(crate) fn max_offset(&self, height: u16) -> usize {
        if super::visible_rows_for_height(&self.rows, 0, height, self.row_gap) == self.rows.len() {
            return 0;
        }
        self.start_for(self.rows.len().saturating_sub(1), height)
    }

    pub(crate) fn update_window(&mut self, offset: usize, height: u16, reveal: Option<usize>) {
        let max = self.max_offset(height);
        let mut offset = offset.min(max);
        if let Some(selected) = reveal.filter(|&s| s < self.rows.len()) {
            offset = offset
                .min(selected)
                .max(self.start_for(selected, height))
                .min(max);
        }
        self.offset = offset;
        self.top_indicator = self.show_scroll_indicators && offset > 0 && height > 1;
        let available = height.saturating_sub(u16::from(self.top_indicator));
        let remaining = self.rows.len().saturating_sub(offset);
        let visible = super::visible_rows_for_height(&self.rows, offset, available, self.row_gap);
        self.bottom_indicator = self.show_scroll_indicators && available > 1 && remaining > visible;
        self.bottom_count = if self.bottom_indicator {
            remaining.saturating_sub(super::visible_rows_for_height(
                &self.rows,
                offset,
                available - 1,
                self.row_gap,
            ))
        } else {
            0
        };
        self.rows.request(offset, height, self.on_load.as_ref());
    }

    /// Move the viewport without moving the selection, and report it.
    pub(crate) fn scroll_to(&mut self, offset: usize, height: u16) {
        let old = self.offset;
        if let Some(awaited) = self.awaiting.take() {
            self.selected = awaited.previous;
        }
        self.update_window(offset, height, None);
        self.scroll_override = Some(self.offset);
        if self.offset != old
            && let Some(cb) = &self.on_scroll_to
        {
            cb.emit(self.offset);
        }
    }

    /// The nearest row the selection can move to, or the first one that is not loaded yet.
    pub(crate) fn next_target(
        &self,
        start: usize,
        forward: bool,
        cell: Option<usize>,
    ) -> Option<usize> {
        let valid = |index: &usize| {
            self.rows.get(*index).is_none_or(|row| {
                self.row_enabled(*index)
                    && cell.is_none_or(|column| {
                        column < row.cells.len() && row.role == super::TableRowRole::Normal
                    })
            })
        };
        if forward {
            (start..self.rows.len()).find(valid)
        } else {
            (0..=start).rev().find(valid)
        }
    }

    /// Move the selection and report it, or wait for the row if it is not loaded.
    pub(crate) fn select(
        &mut self,
        index: usize,
        forward: bool,
        column: Option<usize>,
        rect: Rect,
        parent_border_x: Option<i16>,
    ) {
        if self.rows.get(index).is_none() {
            let previous = match &self.awaiting {
                Some(awaited) => awaited.previous,
                None => self.selected,
            };
            self.awaiting = Some(super::node::AwaitedRow {
                generation: self.rows.generation(),
                index,
                forward,
                column,
                previous,
            });
            self.selected = Some(index);
            let height = self.body_rect(rect).h;
            self.update_window(self.offset, height, Some(index));
            self.scroll_override = None;
            return;
        }
        self.awaiting = None;
        self.emit_row(index, false);
        if let Some(column) = column {
            let bounds = self
                .geometry(rect, parent_border_x)
                .visible_cell(self, index, column);
            self.emit_cell(index, column, bounds, false);
        }
        self.scroll_override = None;
    }

    /// Continue a move that was waiting for its row.
    pub(crate) fn resume_selection(
        &mut self,
        awaited: super::node::AwaitedRow,
        rect: Rect,
        parent_border_x: Option<i16>,
    ) {
        if awaited.generation != self.rows.generation() || awaited.index >= self.rows.len() {
            return;
        }
        let Some(index) = self.next_target(awaited.index, awaited.forward, awaited.column) else {
            return;
        };
        if self.rows.get(index).is_some() {
            let (forward, column) = (awaited.forward, awaited.column);
            self.select(index, forward, column, rect, parent_border_x);
        } else {
            self.awaiting = Some(super::node::AwaitedRow { index, ..awaited });
        }
        // Show the move now. The application confirms it in its next view.
        self.selected = Some(index);
    }

    /// Whether the selected record is in rows that have not arrived.
    pub(crate) fn selection_is_loading(&self) -> bool {
        match (&self.grid.selected_id, self.selected) {
            (Some(Some(id)), _) => self.rows.may_load(id),
            (None, Some(index)) => index < self.rows.len() && self.rows.get(index).is_none(),
            _ => false,
        }
    }
}
