use super::*;
use crate::widgets::internal::TableNode;
use crate::{ItemId, TableRowRole, TableSortDirection};

/// Logical table position, independent of scrolling and viewport clipping.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SemanticTable {
    /// Number of body rows.
    pub row_count: usize,
    /// Number of logical columns.
    pub column_count: usize,
    /// Zero-based row index, absent for headers and the table itself.
    pub row: Option<usize>,
    /// Zero-based column index on cells and column headers.
    pub column: Option<usize>,
    /// Business identity of this row.
    pub row_id: Option<ItemId>,
    /// Business identity of this column.
    pub column_id: Option<ItemId>,
    /// Current ordering on a sorted header.
    pub sort: Option<TableSortDirection>,
}

impl SemanticTable {
    pub(super) fn for_table(table: &TableNode) -> Self {
        Self {
            row_count: table.rows.len(),
            column_count: table.effective_widths().len(),
            ..Self::default()
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn project(
    node: &Node,
    table: &TableNode,
    parent_border_x: Option<i16>,
    clip: Rect,
    viewport: Rect,
    enabled: bool,
    overlay_order: Option<u64>,
    used: &mut HashSet<u64>,
    windowed: bool,
) -> Vec<SemanticNode> {
    let layout = table.geometry(node.rect, parent_border_x);
    let cursor = table.grid.cursor();
    let mut output = Vec::new();
    // A collection that loads on demand can be too large to describe in full.
    let windowed = windowed || table.rows.is_paged();
    let mut append = |index: Option<usize>,
                      row: &crate::TableRow,
                      row_key: ItemKey,
                      bounds: Rect| {
        let header = index.is_none();
        let row_clip = clip.intersection(if header { &layout.header } else { &layout.body });
        let active = index.is_some() && index == table.selected;
        if windowed && !active && bounds.intersection(&row_clip).is_empty() {
            return;
        }
        let info = SemanticTable {
            row: index,
            row_id: row.id.clone(),
            ..SemanticTable::for_table(table)
        };
        let enabled = enabled && index.is_none_or(|index| table.row_enabled(index));
        let mut cells = Vec::new();
        for (i, cell) in row.cells.iter().enumerate() {
            let cell_bounds = if !header && row.role == TableRowRole::Section {
                bounds
            } else {
                layout.cell(bounds, i)
            };
            let current = active && cursor == Some(i);
            if windowed && !current && cell_bounds.intersection(&row_clip).is_empty() {
                continue;
            }
            let col = table.grid.columns.get(i);
            let col_id = col.map(|c| c.id.clone());
            let col_identity = col_id
                .as_ref()
                .filter(|id| table.grid.column_index(id) == Some(i));
            let col_key = ItemKey::new(i, col_identity.map(identity_hash));
            let (tag, role) = if header {
                (SYNTHETIC_TABLE_HEADER_CELL, SemanticRole::ColumnHeader)
            } else {
                (SYNTHETIC_TABLE_CELL, SemanticRole::Cell)
            };
            let id = synthetic_semantic_id(node.id, tag, row_key, col_key, used);
            let actions = if !enabled {
                Vec::new()
            } else if header {
                let mut actions = semantic_actions(node);
                actions.retain(|a| *a != SemanticAction::Click);
                if col.is_some_and(|c| table.grid.column_index(&c.id) == Some(i))
                    && table.grid.on_header.is_some()
                {
                    actions.push(SemanticAction::Click);
                }
                actions
            } else {
                semantic_actions(node)
            };
            let mut projected = synthetic_node(
                id,
                role,
                Some(cell.content.to_string()),
                (!header && cursor.is_some()).then_some(current),
                cell_bounds,
                row_clip,
                viewport,
                enabled,
                actions,
                node.id,
                overlay_order,
                Vec::new(),
            );
            projected.table = Some(Box::new(SemanticTable {
                column: Some(i),
                column_id: col_id,
                sort: if header {
                    table.grid.direction(i)
                } else {
                    None
                },
                ..info.clone()
            }));
            let handle = if header && enabled {
                layout.resize_handle(table, i)
            } else {
                None
            };
            cells.push(projected);
            if let Some(bounds) = handle
                && (!windowed || !bounds.intersection(&row_clip).is_empty())
            {
                let mut handle = synthetic_node(
                    synthetic_semantic_id(node.id, SYNTHETIC_TABLE_RESIZE, row_key, col_key, used),
                    SemanticRole::Separator,
                    Some(format!("Resize {}", cell.content)),
                    None,
                    bounds,
                    row_clip,
                    viewport,
                    true,
                    vec![SemanticAction::Drag],
                    node.id,
                    overlay_order,
                    Vec::new(),
                );
                handle.table = Some(Box::new(SemanticTable {
                    column: Some(i),
                    column_id: col.map(|c| c.id.clone()),
                    ..info.clone()
                }));
                cells.push(handle);
            }
        }
        let row_tag = if header {
            SYNTHETIC_TABLE_HEADER_ROW
        } else {
            SYNTHETIC_TABLE_ROW
        };
        let row_id = synthetic_semantic_id(node.id, row_tag, row_key, ItemKey::At(0), used);
        let mut projected = synthetic_node(
            row_id,
            SemanticRole::Row,
            None,
            index.and_then(|i| table.selected.map(|s| s == i)),
            bounds,
            row_clip,
            viewport,
            enabled,
            if header || !enabled {
                Vec::new()
            } else {
                semantic_actions(node)
            },
            node.id,
            overlay_order,
            cells,
        );
        projected.busy = index.is_some_and(|index| table.rows.get(index).is_none());
        projected.table = Some(Box::new(info));
        output.push(projected);
    };
    if let Some(header) = &table.header {
        append(None, header, ItemKey::At(0), layout.header);
    }
    let rows: Vec<_> = if windowed {
        let mut rows: Vec<_> = layout.visible_rows(table).collect();
        if let Some(i) = table.selected
            && i < table.rows.len()
            && !rows.iter().any(|(row, ..)| *row == i)
        {
            rows.push((i, table.rows.at(i), Rect::default()));
        }
        rows
    } else {
        layout.rows(table).collect()
    };
    // A row that is still loading shows a placeholder and has no ID yet.
    let identities = sibling_identities(
        rows.iter()
            .map(|(i, ..)| table.rows.get(*i).and_then(|row| row.id.as_ref())),
    );
    for ((i, row, bounds), identity) in rows.into_iter().zip(identities) {
        append(Some(i), row, ItemKey::new(i, identity), bounds);
    }
    output
}
