use super::layout::{terminal_content_layout, terminal_lines};
use super::mod_private::Terminal;
use super::node::TerminalNode;
use super::screen::TerminalViewport;
use super::selection::{ScrollbackLineage, rebase_selection};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::style::{LayoutConstraints, Rect, ScrollbarVariant};

pub(crate) fn reconcile_terminal(
    tree: &mut NodeTree,
    id: NodeId,
    terminal: &Terminal,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    // A live screen stands in for the snapshot the caller would otherwise have passed, so layout,
    // the scrollbar and the scroll rules below all keep working off one code path. The pre-draw
    // refresh then only has to catch output that arrived since this pass.
    let live = terminal.screen.as_ref().map(|screen| {
        if let Some(style) = tree.host_cursor_style {
            screen.set_host_cursor_style(style);
        }
        let snapshot = screen.snapshot();
        if terminal.decorations.is_empty() {
            snapshot
        } else {
            snapshot.decorated(&terminal.decorations)
        }
    });
    let lines = match &live {
        Some(snapshot) => snapshot.color_lines.clone(),
        None => terminal
            .color_lines
            .clone()
            .unwrap_or_else(|| terminal_lines(terminal.content.as_ref())),
    };
    let text = live.as_ref().map_or_else(
        || terminal.content.clone(),
        |snapshot| snapshot.text.clone(),
    );
    let wrapped_rows = live.as_ref().map_or_else(
        || terminal.wrapped_rows.clone(),
        |snapshot| snapshot.wrapped_rows.clone(),
    );
    let hyperlinks = live.as_ref().map_or_else(
        || terminal.hyperlinks.clone(),
        |snapshot| snapshot.hyperlinks.clone(),
    );
    let underlines = live.as_ref().map_or_else(
        || terminal.underlines.clone(),
        |snapshot| snapshot.underlines.clone(),
    );
    let total_scrollback_rows = live
        .as_ref()
        .map_or(terminal.total_scrollback_rows, |snapshot| {
            snapshot.total_scrollback_rows
        });
    let snapshot_scrollback_offset = live
        .as_ref()
        .map_or(terminal.scrollback_offset, |snapshot| {
            snapshot.scrollback_offset
        });

    let avail_w = rect.w;
    let avail_h = rect.h;
    let mut rect = rect;
    let parent_v_edge = tree.parent_frame_integrated_v_edge(id).unwrap_or(false);
    let scrollbar_visible = terminal.scrollbar && total_scrollback_rows > 0;
    let scrollbar_integrated = scrollbar_visible
        && matches!(terminal.scrollbar_variant, ScrollbarVariant::Integrated)
        && (terminal.border || parent_v_edge);
    let _scrollbar_cols = if scrollbar_visible && !scrollbar_integrated {
        1
    } else {
        0
    };

    // Note: Terminal builder should already have handled Length::Auto via measure_terminal,
    // but we ensure constraints are applied here without exceeding the parent slot.
    rect.w = constraints.clamp_width(rect.w, avail_w).min(avail_w);
    rect.h = constraints.clamp_height(rect.h, avail_h).min(avail_h);

    // Compute viewport rows (inner area height).
    let inner = rect.inner(terminal.border, terminal.padding);
    let layout = terminal_content_layout(
        inner,
        terminal.border,
        terminal.scrollbar,
        terminal.scrollbar_variant,
        terminal.scrollbar_gap,
        total_scrollback_rows,
        parent_v_edge,
    );
    let viewport_rows = layout.content_rect.h as usize;
    let viewport_cols = layout.content_rect.w as usize;

    // Read previous scroll state from existing node to persist across frames.
    let (
        old_scroll_override,
        old_snapshot_scrollback_offset,
        old_selection,
        old_lineage,
        old_reported_viewport,
        old_link_hover,
    ) = if let NodeKind::Terminal(old) = &tree.node(id).kind {
        (
            old.scroll_override,
            old.snapshot_scrollback_offset,
            old.selection,
            old.lineage,
            old.reported_viewport,
            if (terminal.on_link_activate.is_some() || terminal.on_link_hover.is_some())
                && old.link_activation_mods == terminal.link_activation_mods
                && old.text == text
                && old.wrapped_rows == wrapped_rows
                && old.hyperlinks == hyperlinks
            {
                // A path or custom link stays hovered only while the current filter/patterns still
                // recognize it.
                old.link_hover.clone().filter(|hover| match hover.kind {
                    crate::widgets::TerminalLinkKind::Path => terminal
                        .link_paths
                        .as_ref()
                        .is_some_and(|filter| filter.accepts(&hover.uri)),
                    crate::widgets::TerminalLinkKind::Custom(tag) => {
                        old.link_patterns == terminal.link_patterns
                            || (terminal
                                .link_patterns
                                .iter()
                                .any(|pattern| pattern.tag() == tag)
                                && hover.spans.first().is_some_and(|span| {
                                    crate::app::input::handlers::terminal::terminal_link_at_parts(
                                        &text,
                                        &wrapped_rows,
                                        &hyperlinks,
                                        viewport_cols,
                                        terminal.link_paths.as_ref(),
                                        &terminal.link_patterns,
                                        span.row,
                                        span.start_col,
                                    )
                                    .is_some_and(
                                        |(uri, kind, spans)| {
                                            uri == hover.uri
                                                && kind == hover.kind
                                                && spans == hover.spans
                                        },
                                    )
                                }))
                    }
                    _ => true,
                })
            } else {
                None
            },
        )
    } else {
        (
            None,
            snapshot_scrollback_offset,
            None,
            ScrollbackLineage::default(),
            None,
            None,
        )
    };

    // Determine effective scrollback offset:
    // - Preserve an input-driven override while the parent snapshot is unchanged.
    // - A changed snapshot is authoritative and clears the override.
    let snapshot_offset_changed = snapshot_scrollback_offset != old_snapshot_scrollback_offset;
    let scroll_override = if snapshot_offset_changed {
        None
    } else {
        old_scroll_override
    };
    let scrollback_offset = scroll_override.unwrap_or(snapshot_scrollback_offset);
    let snapshot_lineage = live
        .as_ref()
        .map_or(ScrollbackLineage::default(), |snapshot| ScrollbackLineage {
            evicted_lines: snapshot.evicted_lines,
            history_epoch: snapshot.history_epoch,
        });
    let selection = {
        let candidate = if terminal.selection_controlled {
            terminal.selection
        } else {
            old_selection.or(terminal.selection)
        };
        rebase_selection(candidate, old_lineage, snapshot_lineage)
    };

    let next_viewport = TerminalViewport {
        cols: viewport_cols.max(1).min(u16::MAX as usize) as u16,
        rows: viewport_rows.max(1).min(u16::MAX as usize) as u16,
    };
    let (reported_viewport, deferred_resize) =
        if viewport_cols == 0 && viewport_rows == 0 && old_reported_viewport.is_none() {
            (None, false)
        } else if Some(next_viewport) != old_reported_viewport {
            if old_reported_viewport.is_some() && tree.has_animating_motion_ancestor(id) {
                // Keep the PTY at its pre-motion size until the ancestor `Animated` motion settles.
                (old_reported_viewport, true)
            } else {
                if let Some(cb) = terminal.on_resize.as_ref() {
                    cb.emit(next_viewport);
                }
                (Some(next_viewport), false)
            }
        } else {
            (old_reported_viewport, false)
        };

    let node = tree.node_mut(id);
    node.rect = rect;
    node.children.clear();
    node.kind = NodeKind::Terminal(TerminalNode {
        text,
        lines,
        wrapped_rows,
        hyperlinks,
        underlines,
        link_hover: old_link_hover,
        cursor_row: match (terminal.cursor_position_override, live.as_ref()) {
            (Some((row, _)), _) => row,
            (None, live) => live.map_or(terminal.cursor_row, |s| s.cursor_row),
        },
        cursor_col: match (terminal.cursor_position_override, live.as_ref()) {
            (Some((_, col)), _) => col,
            (None, live) => live.map_or(terminal.cursor_col, |s| s.cursor_col),
        },
        // A live screen reports what the child program wants; `show_cursor` is what the app allows.
        // An app-placed caret shows whatever the child wants.
        cursor_visible: live.as_ref().map_or(terminal.show_cursor, |s| {
            (s.cursor_visible || terminal.cursor_position_override.is_some())
                && terminal.show_cursor
        }),
        pointer_shape: live
            .as_ref()
            .map_or(terminal.pointer_shape, |s| s.pointer_shape),
        cursor_shape: live
            .as_ref()
            .map_or(terminal.cursor_shape, |s| s.cursor_shape),
        cursor_blinking: terminal.cursor_blinking_override.unwrap_or_else(|| {
            live.as_ref()
                .map_or(terminal.cursor_blinking, |s| s.cursor_blinking)
        }),
        cursor_blinking_override: terminal.cursor_blinking_override,
        cursor_position_override: terminal.cursor_position_override,
        caret_color: terminal.caret_color,
        selection,
        selection_controlled: terminal.selection_controlled,
        lineage: snapshot_lineage,
        selection_style: terminal.selection_style,
        mouse_mode: live.as_ref().map_or(terminal.mouse_mode, |s| s.mouse_mode),
        key_modes: live.as_ref().map_or(terminal.key_modes, |s| s.key_modes),
        #[cfg(feature = "terminal-images")]
        images: live
            .as_ref()
            .map_or_else(|| terminal.images.clone(), |s| s.images.clone()),
        screen: terminal.screen.clone(),
        decorations: terminal.decorations.clone(),
        live_sequence: live.as_ref().map(|s| s.sequence),
        live_cell_generation: live.as_ref().map_or(0, |s| s.cell_generation),
        live_graphics_generation: live.as_ref().map_or(0, |s| s.graphics_generation),
        presentation: live.as_ref().and_then(|s| s.presentation),
        show_cursor_requested: terminal.show_cursor,
        paste_shortcut_behavior: terminal.paste_shortcut_behavior,
        on_selection: terminal.on_selection.clone(),
        mouse_input_target: terminal.mouse_input_target.clone(),
        on_mouse_forward: terminal.on_mouse_forward.clone(),
        context_menu_policy: terminal.context_menu_policy,
        on_context_menu: terminal.on_context_menu.clone(),
        link_activation_mods: terminal.link_activation_mods,
        link_hover_style: terminal.link_hover_style,
        on_link_activate: terminal.on_link_activate.clone(),
        on_link_hover: terminal.on_link_hover.clone(),
        link_paths: terminal.link_paths.clone(),
        link_patterns: terminal.link_patterns.clone(),
        style: terminal.style,
        hover_style: terminal.hover_style,
        focus_style: terminal.focus_style,
        focus_content_style: terminal.focus_content_style,
        border: terminal.border,
        border_style: terminal.border_style,
        padding: terminal.padding,
        scrollback_offset,
        snapshot_scrollback_offset,
        total_scrollback_rows,
        viewport_rows,
        viewport_cols,
        reported_viewport,
        deferred_resize,
        scroll_wheel: terminal.scroll_wheel,
        scroll_wheel_multiplier: terminal.scroll_wheel_multiplier,
        scroll_override,
        scrollbar: terminal.scrollbar,
        scrollbar_variant: terminal.scrollbar_variant,
        scrollbar_gap: terminal.scrollbar_gap,
        scrollbar_thumb: terminal.scrollbar_thumb,
        scrollbar_thumb_style: terminal.scrollbar_thumb_style,
        scrollbar_thumb_focus_style: terminal.scrollbar_thumb_focus_style,
        scrollbar_track_style: terminal.scrollbar_track_style,
        on_scroll: terminal.on_scroll.clone(),
        on_scroll_to: terminal.on_scroll_to.clone(),
        focusable: terminal.focusable,
        tab_stop: terminal.tab_stop,
        on_focus: terminal.on_focus.clone(),
        on_blur: terminal.on_blur.clone(),
        on_key: terminal.on_key.clone(),
        on_input: terminal.on_input.clone(),
        on_paste: terminal.on_paste.clone(),
    });

    tree.register_scrollbar_zone(id);

    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Element;
    use crate::layout::LayoutEngine;
    use crate::widgets::{Terminal, TerminalRenderSnapshot};

    fn reconcile(tree: &mut NodeTree, scrollback_offset: usize) {
        let terminal: Element = Terminal::new()
            .snapshot(TerminalRenderSnapshot {
                scrollback_offset,
                total_scrollback_rows: 100,
                ..TerminalRenderSnapshot::default()
            })
            .into();
        LayoutEngine::reconcile_with_focus(
            tree,
            &terminal,
            Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
            None,
        );
    }

    #[test]
    fn changed_snapshot_offset_clears_mouse_scroll_override() {
        let mut tree = NodeTree::new();
        reconcile(&mut tree, 10);

        let NodeKind::Terminal(node) = &mut tree.node_mut(tree.root).kind else {
            panic!("expected terminal root");
        };
        node.scrollback_offset = 20;
        node.scroll_override = Some(20);

        reconcile(&mut tree, 0);

        let NodeKind::Terminal(node) = &tree.node(tree.root).kind else {
            panic!("expected terminal root");
        };
        assert_eq!(node.scrollback_offset, 0);
        assert_eq!(node.scroll_override, None);
        assert_eq!(node.snapshot_scrollback_offset, 0);
    }

    #[test]
    fn unchanged_snapshot_preserves_pending_mouse_scroll_override() {
        let mut tree = NodeTree::new();
        reconcile(&mut tree, 10);

        let NodeKind::Terminal(node) = &mut tree.node_mut(tree.root).kind else {
            panic!("expected terminal root");
        };
        node.scrollback_offset = 20;
        node.scroll_override = Some(20);

        reconcile(&mut tree, 10);

        let NodeKind::Terminal(node) = &tree.node(tree.root).kind else {
            panic!("expected terminal root");
        };
        assert_eq!(node.scrollback_offset, 20);
        assert_eq!(node.scroll_override, Some(20));
    }
}
