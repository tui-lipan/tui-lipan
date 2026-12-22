use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::style::{Length, Rect};
use crate::widgets::{Table, TableRow};

use super::layout::{derived_table_widths, measure_table};
use super::node::TableNode;

fn headers_have_same_cell_text(a: Option<&TableRow>, b: Option<&TableRow>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            a.cells.len() == b.cells.len()
                && a.cells
                    .iter()
                    .zip(b.cells.iter())
                    .all(|(x, y)| x.content == y.content)
        }
        _ => false,
    }
}

fn can_reuse_resolved_widths(old: &TableNode, table: &Table) -> bool {
    old.rows.same(&table.rows)
        && old.widths == table.widths
        && old.selection_symbol == table.selection_symbol
        && old.unselected_symbol == table.unselected_symbol
        && old.inspector == table.inspector
        && old.inspector_indent_size == table.inspector_indent_size
        && old.inspector_collapsed_symbol == table.inspector_collapsed_symbol
        && old.inspector_expanded_symbol == table.inspector_expanded_symbol
        && headers_have_same_cell_text(old.header.as_ref(), table.header.as_ref())
}

pub(crate) fn reconcile_table(
    tree: &mut NodeTree,
    id: NodeId,
    table: &Table,
    rect: Rect,
) -> NodeId {
    let mut rect = rect;
    if matches!(table.width, Length::Auto) || matches!(table.height, Length::Auto) {
        let (w, h) = measure_table(table);
        if matches!(table.width, Length::Auto) {
            rect.w = w.min(rect.w);
        }
        if matches!(table.height, Length::Auto) {
            rect.h = h.min(rect.h);
        }
    }

    let parent = tree.ancestor_frame_integrated_vscrollbar_x(tree.node(id).parent);
    {
        let node = tree.node_mut(id);

        let (mut old_offset, mut scroll_override, cached_resolved_widths) =
            if let NodeKind::Table(old) = &mut node.kind {
                let reusable = can_reuse_resolved_widths(old, table);
                (
                    old.offset,
                    old.scroll_override,
                    reusable.then(|| std::mem::take(&mut old.resolved_widths)),
                )
            } else {
                (0, None, None)
            };

        let inner = rect.inner(table.border, table.padding);
        let len = table.rows.len();
        let max_display = inner.h as usize;

        let header_h = crate::widgets::table::table_header_reserved_height(
            table.header.as_ref(),
            table.rows.len(),
            table.row_gap,
        );
        let available_h = max_display.saturating_sub(header_h as usize) as u16;
        let resolved_widths = cached_resolved_widths.unwrap_or_else(|| derived_table_widths(table));
        let mut value = table.clone();
        if value.grid.selected_id.is_some()
            && let NodeKind::Table(old) = &node.kind
            && old.rows.same_data(&value.rows)
        {
            value.grid.row_ids = old.grid.row_ids.clone();
        }
        let mut next = TableNode::from_table_with_resolved_widths(value, resolved_widths);
        if let NodeKind::Table(old) = &mut node.kind {
            // A query of unknown length starts at the top.
            if next.rows.len_unknown() && old.rows.generation() != next.rows.generation() {
                old_offset = 0;
                scroll_override = None;
            }
            next.offset = old_offset;
            // An event can describe the viewport before this pass updates it.
            next.top_indicator = old.top_indicator;
            next.bottom_indicator = old.bottom_indicator;
            // The application's own choice wins over a move that is still waiting. Following the
            // move before that one is not such a choice.
            let moved =
                old.controlled != next.controlled || old.grid.selected_id != next.grid.selected_id;
            if let Some(awaited) = old.awaiting.take().filter(|awaited| {
                !moved || (awaited.previous.is_some() && awaited.previous == next.selected)
            }) {
                next.resume_selection(awaited, rect, parent);
            }
        }
        // Selection changes own the viewport again after manual scrolling.
        let scroll_override = scroll_override.filter(|_| {
            matches!(&node.kind, NodeKind::Table(old)
                if old.selected == next.selected && old.grid.cursor == next.grid.cursor)
        });
        let visible = crate::widgets::table::visible_rows_for_height(
            &next.rows,
            old_offset.min(len.saturating_sub(1)),
            available_h,
            table.row_gap,
        );
        let reveal = next.selected.filter(|_| scroll_override.is_none());
        let target = match (scroll_override, reveal) {
            (Some(forced), _) => forced,
            (_, Some(selected)) if table.show_scroll_indicators => {
                crate::widgets::scroll::smart_list_offset_with_indicators(
                    old_offset, selected, len, visible,
                )
            }
            (_, Some(selected)) => {
                crate::widgets::scroll::smart_list_offset(old_offset, selected, len, visible as u16)
            }
            _ => old_offset,
        };
        next.update_window(target, available_h, reveal);
        next.scroll_override = scroll_override.map(|_| next.offset);

        let is_standalone = table.scrollbar
            && (!table.border
                || matches!(
                    table.scrollbar_config.variant,
                    crate::style::ScrollbarVariant::Standalone
                ));

        // Determine if we actually need a scrollbar (adaptive).
        if is_standalone {
            next.scrollbar = next.max_offset(available_h) > 0;
        }
        node.rect = rect;
        node.children.clear();
        node.kind.set_table(next);
    }

    tree.register_scrollbar_zone(id);

    id
}

#[cfg(test)]
mod tests {
    use super::reconcile_table;
    use crate::core::node::{NodeKind, NodeTree};
    use crate::style::Rect;
    use crate::widgets::{Table, TableRow};

    fn overflow_indicators(selected: Option<usize>) -> (bool, bool, usize) {
        let mut tree = NodeTree::new();
        let id = tree.alloc();
        let table = Table::new()
            .rows((0..30).map(|i| TableRow::new([format!("row {i}")])))
            .selected(selected)
            .show_scroll_indicators(true);

        reconcile_table(
            &mut tree,
            id,
            &table,
            Rect {
                x: 0,
                y: 0,
                w: 20,
                h: 10,
            },
        );

        let NodeKind::Table(node) = &tree.node(id).kind else {
            panic!("expected table node");
        };
        (node.top_indicator, node.bottom_indicator, node.bottom_count)
    }

    #[test]
    fn clipping_trailing_margin_does_not_hide_the_last_row_behind_an_indicator() {
        let mut tree = NodeTree::new();
        let id = tree.alloc();
        let table = Table::new()
            .rows([
                TableRow::new(["first"]),
                TableRow::new(["last"]).bottom_margin(1),
            ])
            .show_scroll_indicators(true)
            .selected(1);
        let rect = Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 2,
        };
        reconcile_table(&mut tree, id, &table, rect);
        let NodeKind::Table(node) = &tree.node(id).kind else {
            panic!("expected table node");
        };
        assert_eq!(node.item_at(0, 1, rect, None), Some(1));
        assert!(!node.bottom_indicator);
    }

    #[test]
    fn selected_none_still_reports_overflow_indicators() {
        // A read-only table must keep its "N more below" affordance; the
        // no-selection scroll branch used to hardcode the indicators off.
        let (top, bottom, bottom_count) = overflow_indicators(None);
        assert!(!top);
        assert!(bottom, "overflowing table should report a bottom indicator");
        assert!(bottom_count > 0, "bottom_count = {bottom_count}");

        // Matches what an equivalent selected table reports from the same offset.
        assert_eq!(overflow_indicators(Some(0)), (top, bottom, bottom_count));
    }

    #[test]
    fn reconcile_caches_resolved_widths_and_reuses_for_shared_rows() {
        use crate::widgets::ColumnWidth;
        use std::sync::Arc;

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let rows: Arc<[TableRow]> = Arc::from([
            TableRow::new(["1204", "lipan"]),
            TableRow::new(["2048", "cargo"]),
        ]);

        // 1. Explicit widths covering all columns stay None (zero allocation).
        let mut tree = NodeTree::new();
        let explicit_id = tree.alloc();
        let explicit_table = Table::new()
            .rows_arc(Arc::clone(&rows))
            .widths([ColumnWidth::Fixed(6), ColumnWidth::Fill(1)]);
        reconcile_table(&mut tree, explicit_id, &explicit_table, viewport);
        let NodeKind::Table(explicit_node) = &tree.node(explicit_id).kind else {
            panic!("expected table node");
        };
        assert!(explicit_node.resolved_widths.is_none());
        assert_eq!(
            explicit_node.effective_widths(),
            &[ColumnWidth::Fixed(6), ColumnWidth::Fill(1)]
        );

        // 2. Derived widths are cached on the node and moved without reallocation
        // when re-reconciling with shared rows_arc (e.g., on selection change).
        let derived_id = tree.alloc();
        let first = Table::new()
            .header(["PID", "Name"])
            .rows_arc(Arc::clone(&rows))
            .selected(Some(0));
        reconcile_table(&mut tree, derived_id, &first, viewport);
        let first_ptr = {
            let NodeKind::Table(node) = &tree.node(derived_id).kind else {
                panic!("expected table node");
            };
            assert_eq!(
                node.effective_widths(),
                &[ColumnWidth::Min(4), ColumnWidth::Min(5)]
            );
            node.resolved_widths
                .as_ref()
                .expect("derived widths cached")
                .as_ptr()
        };

        let second = Table::new()
            .header(["PID", "Name"])
            .rows_arc(Arc::clone(&rows))
            .selected(Some(1));
        reconcile_table(&mut tree, derived_id, &second, viewport);
        {
            let NodeKind::Table(node) = &tree.node(derived_id).kind else {
                panic!("expected table node");
            };
            assert_eq!(
                node.resolved_widths
                    .as_ref()
                    .expect("cached widths preserved")
                    .as_ptr(),
                first_ptr,
                "reconciling shared rows_arc should reuse cached resolved_widths without recomputing"
            );
        }

        // 3. Changing selection_symbol invalidates and recomputes resolved_widths.
        let third = Table::new()
            .header(["PID", "Name"])
            .rows_arc(Arc::clone(&rows))
            .selection_symbol(Some("> "))
            .selected(Some(1));
        reconcile_table(&mut tree, derived_id, &third, viewport);
        let NodeKind::Table(node) = &tree.node(derived_id).kind else {
            panic!("expected table node");
        };
        assert_eq!(
            node.effective_widths(),
            &[ColumnWidth::Min(6), ColumnWidth::Min(5)]
        );
    }
}
