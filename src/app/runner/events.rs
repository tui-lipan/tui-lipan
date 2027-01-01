use crate::app::input::focus;
use crate::app::input::mouse;
use crate::app::interaction_state::{HoverPaintTarget, MouseRegionHoverState};
use crate::app::mouse_dispatch;
use crate::core::component::Component;
use crate::core::event::{KeyEvent, MouseEvent};
#[cfg(feature = "terminal")]
use crate::core::event::{MouseButton, MouseKind};
use crate::core::node::{NodeId, NodeKind};
use crate::runtime::BubbleKeyResult;
use crate::style::ThemeRole;
#[cfg(feature = "terminal")]
use crate::widgets::ForwardedMouseEvent;
#[cfg(feature = "terminal")]
use crate::widgets::internal::terminal_mouse_content_rect;
use std::sync::Arc;

use super::AppRunner;
use super::inspector::AppInput;
use super::mouse_commands::MouseCommand;

#[cfg(feature = "diff-view")]
fn node_has_diff_context_separator_hover(kind: &NodeKind) -> bool {
    match kind {
        NodeKind::TextArea(text_area) => text_area
            .diff_context_separator_click
            .as_ref()
            .and_then(|config| config.hover_style)
            .is_some_and(|style| !style.is_empty()),
        NodeKind::DocumentView(document_view) => document_view
            .diff_context_separator_click
            .as_ref()
            .and_then(|config| config.hover_style)
            .is_some_and(|style| !style.is_empty()),
        _ => false,
    }
}

#[cfg(feature = "diff-view")]
fn diff_context_separator_hover_source_line(kind: &NodeKind, source_line: usize) -> Option<usize> {
    let config = match kind {
        NodeKind::TextArea(text_area) => text_area.diff_context_separator_click.as_ref()?,
        NodeKind::DocumentView(document_view) => {
            document_view.diff_context_separator_click.as_ref()?
        }
        _ => return None,
    };
    config.events_by_source_line.get(source_line)?.as_ref()?;
    config
        .hover_style
        .is_some_and(|style| !style.is_empty())
        .then_some(source_line)
}

#[cfg(not(feature = "diff-view"))]
fn node_has_diff_context_separator_hover(_kind: &NodeKind) -> bool {
    false
}

#[cfg(not(feature = "diff-view"))]
fn diff_context_separator_hover_source_line(
    _kind: &NodeKind,
    _source_line: usize,
) -> Option<usize> {
    None
}

fn sequence_item_hover_key(path: &crate::widgets::SequenceItemPath) -> usize {
    match path {
        crate::widgets::SequenceItemPath::Message(index) => *index,
        crate::widgets::SequenceItemPath::SelfMessage(index) => {
            1_000_000usize.saturating_add(*index)
        }
        crate::widgets::SequenceItemPath::Participant(index) => {
            2_000_000usize.saturating_add(*index)
        }
        crate::widgets::SequenceItemPath::Note(index) => 3_000_000usize.saturating_add(*index),
        crate::widgets::SequenceItemPath::Fragment(index) => 4_000_000usize.saturating_add(*index),
        crate::widgets::SequenceItemPath::Divider(index) => 5_000_000usize.saturating_add(*index),
    }
}

#[derive(Clone)]
pub(crate) enum SelectionOwner {
    Node(NodeId),
    DocumentShared {
        scroll_view_id: NodeId,
        shared_selection_id: Arc<str>,
    },
}

fn hover_paint_nodes(tree: &crate::core::node::NodeTree, hovered: Option<NodeId>) -> Vec<NodeId> {
    let mut nodes = Vec::new();
    let Some(mut current) = hovered.filter(|id| tree.is_valid(*id)) else {
        return nodes;
    };
    loop {
        let node = tree.node(current);
        if (Some(current) == hovered || matches!(node.kind, NodeKind::Frame(_)))
            && node.hover_affects_paint()
        {
            nodes.push(current);
        }
        let Some(parent) = node.parent.filter(|id| tree.is_valid(*id)) else {
            break;
        };
        current = parent;
    }
    nodes
}

impl<C: Component> AppRunner<C> {
    /// What the current hover position costs, and the bookkeeping to make that price real.
    ///
    /// A crossing no view asked about is a repaint. One that changes a recorded hover answer needs
    /// those views to run — but only those, so this marks them and asks for a layout pass rather
    /// than a rebuild of the whole tree. Marking is what makes the layout pass legal:
    /// `render_layout_only` refreshes the scopes recorded here and falls back to a full render if it
    /// cannot, so returning `LayoutOnly` with nothing marked would leave a stale tree on screen.
    pub(super) fn motion_hover_dirty_level(&mut self) -> super::DirtyLevel {
        let scopes = self.core.hover_change_scopes(self.mouse.hovered);
        if scopes.is_empty() {
            return super::DirtyLevel::PaintOnly;
        }
        for scope in scopes {
            self.mark_dirty_scope(scope);
        }
        super::DirtyLevel::LayoutOnly
    }

    fn update_graph_node_hover(&mut self, id: NodeId, x: u16, y: u16) -> bool {
        let Some((index, event, cb)) = (|| {
            let node = self.core.tree.node(id);
            let NodeKind::Graph(graph) = &node.kind else {
                return None;
            };
            let (local_x, local_y) = graph.local_content_point(node.rect, x as i16, y as i16)?;
            let (index, graph_node) = graph.hit_test(local_x, local_y)?;
            Some((
                index,
                crate::widgets::GraphNodeEvent {
                    path: graph_node.path.clone(),
                    label: graph_node.label.clone(),
                },
                graph.on_node_hover.clone(),
            ))
        })() else {
            return self.mouse.hovered_item_index.take().is_some();
        };

        if self.mouse.hovered_item_index == Some(index) {
            return false;
        }
        self.mouse.hovered_item_index = Some(index);
        if let Some(cb) = cb {
            cb.emit(event);
        }
        true
    }

    fn update_sequence_item_hover(&mut self, id: NodeId, x: u16, y: u16) -> bool {
        let Some((hover_key, event, cb)) = (|| {
            let node = self.core.tree.node(id);
            let NodeKind::SequenceDiagram(sequence) = &node.kind else {
                return None;
            };
            let (local_x, local_y) = sequence.local_content_point(node.rect, x as i16, y as i16)?;
            let path = sequence.hit_test(local_x, local_y)?;
            let event = sequence.item_event(path.clone())?;
            Some((
                sequence_item_hover_key(&path),
                event,
                sequence.on_item_hover.clone(),
            ))
        })() else {
            return self.mouse.hovered_item_index.take().is_some();
        };

        if self.mouse.hovered_item_index == Some(hover_key) {
            return false;
        }
        self.mouse.hovered_item_index = Some(hover_key);
        if let Some(cb) = cb {
            cb.emit(event);
        }
        true
    }

    fn update_flowchart_item_hover(&mut self, id: NodeId, x: u16, y: u16) -> bool {
        let Some((hover_key, event, node_cb, edge_cb, subgraph_cb)) = (|| {
            let node = self.core.tree.node(id);
            let NodeKind::Flowchart(flowchart) = &node.kind else {
                return None;
            };
            let (local_x, local_y) =
                flowchart.local_content_point(node.rect, x as i16, y as i16)?;
            let (hover_key, path) = flowchart.hit_test(local_x, local_y)?;
            let event = flowchart.item_event(&path)?;
            Some((
                hover_key,
                event,
                flowchart.on_node_hover.clone(),
                flowchart.on_edge_hover.clone(),
                flowchart.on_subgraph_hover.clone(),
            ))
        })() else {
            return self.mouse.hovered_item_index.take().is_some();
        };

        if self.mouse.hovered_item_index == Some(hover_key) {
            return false;
        }
        self.mouse.hovered_item_index = Some(hover_key);
        match event {
            crate::widgets::internal::FlowchartItemEvent::Node(event) => {
                if let Some(cb) = node_cb {
                    cb.emit(event);
                }
            }
            crate::widgets::internal::FlowchartItemEvent::Edge(event) => {
                if let Some(cb) = edge_cb {
                    cb.emit(event);
                }
            }
            crate::widgets::internal::FlowchartItemEvent::Subgraph(event) => {
                if let Some(cb) = subgraph_cb {
                    cb.emit(event);
                }
            }
        }
        true
    }

    /// Which tab of a `Tabs` node the pointer is over, matching what the renderer highlights.
    ///
    /// The strip paints its hover from the pointer column itself (`hovered_x` in the tabs renderer),
    /// so this exists only to tell *movement between tabs* from movement within one — the former
    /// changes what is painted, the latter does not.
    fn tabs_hover_index(&self, id: NodeId, x: u16, y: u16) -> Option<usize> {
        let node = self.core.tree.node(id);
        let NodeKind::Tabs(tabs) = &node.kind else {
            return None;
        };
        if tabs.disabled || tabs.tabs.is_empty() {
            return None;
        }
        let inner = node.rect.inner(tabs.border, tabs.padding);
        // One row high, matching the renderer: a tab strip highlights on `inner.y`.
        if y as i16 != inner.y || !inner.contains(x as i16, y as i16) {
            return None;
        }
        let col = (x as i32).saturating_sub(inner.x as i32).max(0) as usize;
        crate::widgets::Tabs::index_at_col(
            &tabs.tabs,
            tabs.divider,
            tabs.overflow,
            inner.w as usize,
            col,
        )
    }

    /// Renderer-level hover target for a draggable tab strip.
    fn draggable_tab_bar_hover_target(
        &self,
        id: NodeId,
        x: u16,
        y: u16,
    ) -> Option<HoverPaintTarget> {
        let node = self.core.tree.node(id);
        let NodeKind::DraggableTabBar(tabs) = &node.kind else {
            return None;
        };
        (tabs.dispatch.hover_target)(node, tabs, x, y)
    }

    fn text_area_hover_target(&self, id: NodeId, x: u16, y: u16) -> Option<HoverPaintTarget> {
        let node = self.core.tree.node(id);
        let NodeKind::TextArea(text_area) = &node.kind else {
            return None;
        };
        if text_area.disabled {
            return None;
        }

        let metrics = text_area.metrics(node.rect);
        if !metrics.content_rect.contains(x as i16, y as i16) {
            return None;
        }
        let visual_lines = text_area.visual_cache.latest_lines()?;
        let visual_idx = text_area
            .scroll_offset
            .saturating_add((y as i16).saturating_sub(metrics.inner_rect.y) as usize);
        let visual_line = visual_lines.get(visual_idx)?;

        let sentinel_info = crate::widgets::sentinel_info_for(
            text_area.image_mode,
            text_area.images.len(),
            &text_area.image_placeholder,
            &text_area.sentinels,
        );
        let scrollbar_over_border = text_area.scrollbar
            && matches!(
                text_area.scrollbar_variant,
                crate::style::ScrollbarVariant::Integrated
            )
            && (text_area.border
                || self
                    .core
                    .tree
                    .parent_frame_integrated_v_edge(id)
                    .unwrap_or(false));
        let h_scrollbar_over_border = text_area.h_scrollbar
            && matches!(
                text_area.h_scrollbar_variant,
                crate::style::ScrollbarVariant::Integrated
            )
            && (text_area.border
                || self
                    .core
                    .tree
                    .parent_frame_integrated_h_edge(id)
                    .unwrap_or(false));
        let hovered_byte = (text_area.dispatch.cursor_from_coords)(
            crate::app::input::text::TextAreaCursorParams {
                value: &text_area.value,
                current_cursor: text_area.cursor,
                coords: crate::app::input::text::TextAreaCursorCoords {
                    x,
                    y,
                    inner: metrics.inner_rect,
                    clamp_to_inner: false,
                },
                layout: crate::app::input::text::TextAreaCursorLayout {
                    line_numbers: text_area.line_numbers,
                    min_line_number_width: text_area.min_line_number_width,
                    wrap: text_area.wrap,
                    scroll_offset: text_area.scroll_offset,
                    scrollbar: text_area.scrollbar,
                    scrollbar_variant: text_area.scrollbar_variant,
                    scrollbar_gap: text_area.scrollbar_gap,
                    scrollbar_over_border,
                    h_scrollbar: text_area.h_scrollbar,
                    h_scrollbar_variant: text_area.h_scrollbar_variant,
                    h_scrollbar_over_border,
                    max_line_width: text_area.max_line_width,
                    h_scroll_offset: text_area.h_scroll_offset,
                    tab_stop: text_area.tab_display_width as usize,
                    gutter_col_width: text_area.gutter_col_width,
                    gutter_gap: text_area.gutter_gap,
                    logical_lines_count: text_area.geometry.total_logical_lines,
                },
                read_only: text_area.read_only,
                sentinel: sentinel_info,
                visual_lines: Some(visual_lines),
                virtual_texts: &text_area.virtual_texts,
            },
        );

        let sentinel_byte = text_area
            .value
            .get(hovered_byte..)
            .and_then(|tail| tail.chars().next())
            .and_then(|ch| {
                let cp = ch as u32;
                let image_index = cp.checked_sub(crate::widgets::IMAGE_SENTINEL_BASE as u32);
                if text_area.image_mode == crate::widgets::TextAreaImageMode::Inline
                    && image_index.is_some_and(|index| index < text_area.images.len() as u32)
                    && !text_area.image_placeholder_hover_style.is_empty()
                {
                    return Some(hovered_byte);
                }
                let custom_index = cp.checked_sub(crate::widgets::SENTINEL_BASE as u32)? as usize;
                text_area
                    .sentinels
                    .get(custom_index)
                    .and_then(|sentinel| sentinel.hover_style)
                    .is_some_and(|style| !style.is_empty())
                    .then_some(hovered_byte)
            });
        let diff_separator_source_line = diff_context_separator_hover_source_line(
            &node.kind,
            visual_line.line_num.saturating_sub(1),
        );

        (sentinel_byte.is_some() || diff_separator_source_line.is_some()).then_some(
            HoverPaintTarget::TextArea {
                sentinel_byte,
                diff_separator_source_line,
            },
        )
    }

    fn document_view_hover_target(&self, id: NodeId, x: u16, y: u16) -> Option<HoverPaintTarget> {
        let node = self.core.tree.node(id);
        let NodeKind::DocumentView(document_view) = &node.kind else {
            return None;
        };
        let inner = node.rect.inner(document_view.border, document_view.padding);
        let content = document_view.content_layout(inner);
        let content_rect = crate::style::Rect {
            x: content.content_x,
            y: content.content_y,
            w: content.content_width,
            h: content.content_height,
        };
        if !content_rect.contains(x as i16, y as i16) {
            return None;
        }
        let visual_idx = document_view
            .scroll_offset
            .saturating_add((y as i16).saturating_sub(inner.y) as usize);
        let source_line = document_view
            .visual_cache
            .source_line_map
            .get(visual_idx)
            .copied()?;
        diff_context_separator_hover_source_line(&node.kind, source_line)
            .map(|source_line| HoverPaintTarget::DocumentViewDiffSeparator { source_line })
    }

    fn frame_label_hover_target(&self, id: NodeId, x: u16, y: u16) -> Option<HoverPaintTarget> {
        let node = self.core.tree.node(id);
        let NodeKind::Frame(frame) = &node.kind else {
            return None;
        };
        crate::widgets::internal::frame_label_hover_paint_target_at(
            frame, node.rect, x as i16, y as i16,
        )
        .map(HoverPaintTarget::FrameLabel)
    }

    fn hover_paint_target(&self, id: NodeId, x: u16, y: u16) -> Option<HoverPaintTarget> {
        match self.core.tree.node(id).kind {
            NodeKind::DraggableTabBar(_) => self.draggable_tab_bar_hover_target(id, x, y),
            NodeKind::Frame(_) => self.frame_label_hover_target(id, x, y),
            NodeKind::TextArea(_) => self.text_area_hover_target(id, x, y),
            NodeKind::DocumentView(_) => self.document_view_hover_target(id, x, y),
            _ => None,
        }
    }

    pub(crate) fn selection_owner_for_node(&self, start: NodeId) -> Option<SelectionOwner> {
        let mut cur = Some(start);
        while let Some(id) = cur {
            if !self.core.tree.is_valid(id) {
                break;
            }
            let node = self.core.tree.node(id);
            match &node.kind {
                NodeKind::Input(_) | NodeKind::TextArea(_) | NodeKind::HexArea(_) => {
                    return Some(SelectionOwner::Node(id));
                }
                NodeKind::DocumentView(doc) => {
                    if let Some(shared_selection_id) = doc.shared_selection_id.clone()
                        && let Some(scroll_view_id) = self.nearest_ancestor_scroll_view(id)
                    {
                        return Some(SelectionOwner::DocumentShared {
                            scroll_view_id,
                            shared_selection_id,
                        });
                    }
                    return Some(SelectionOwner::Node(id));
                }
                #[cfg(feature = "terminal")]
                NodeKind::Terminal(_) => return Some(SelectionOwner::Node(id)),
                _ => {
                    cur = node.parent;
                }
            }
        }
        None
    }

    fn selection_owner_matches_node(&self, owner: &SelectionOwner, id: NodeId) -> bool {
        if !self.core.tree.is_valid(id) {
            return false;
        }
        match owner {
            SelectionOwner::Node(keep_id) => *keep_id == id,
            SelectionOwner::DocumentShared {
                scroll_view_id,
                shared_selection_id,
            } => {
                let node = self.core.tree.node(id);
                let NodeKind::DocumentView(doc) = &node.kind else {
                    return false;
                };
                if !crate::app::input::drag::shared_selection_id_matches(
                    doc.shared_selection_id.as_deref(),
                    shared_selection_id.as_ref(),
                ) {
                    return false;
                }
                self.nearest_ancestor_scroll_view(id) == Some(*scroll_view_id)
            }
        }
    }

    pub(crate) fn clear_selectable_widget_selections(
        &mut self,
        keep: Option<SelectionOwner>,
    ) -> bool {
        let keep = keep.filter(|owner| match owner {
            SelectionOwner::Node(id) => self.core.tree.is_valid(*id),
            SelectionOwner::DocumentShared { scroll_view_id, .. } => {
                self.core.tree.is_valid(*scroll_view_id)
            }
        });
        let mut dirty = false;

        let before = self.widgets.read_only_selection.len();
        if let Some(SelectionOwner::Node(keep_id)) = keep.as_ref() {
            self.widgets
                .read_only_selection
                .retain(|id, _| *id == *keep_id);
        } else {
            self.widgets.read_only_selection.clear();
        }
        if self.widgets.read_only_selection.len() != before {
            dirty = true;
        }

        let ids: Vec<NodeId> = self.core.tree.iter().map(|node| node.id).collect();
        for id in ids {
            if !self.core.tree.is_valid(id) {
                continue;
            }
            if keep
                .as_ref()
                .is_some_and(|owner| self.selection_owner_matches_node(owner, id))
            {
                continue;
            }

            dirty |= crate::app::selection_clear::clear_node_selection(&mut self.core.tree, id);
        }

        // Also clear offscreen stashed DocumentView selections in ScrollView
        // nodes, so that scrolling a cleared selection back into view doesn't
        // resurrect it.
        for id in self.core.tree.iter().map(|n| n.id).collect::<Vec<_>>() {
            if !self.core.tree.is_valid(id) {
                continue;
            }
            if let NodeKind::ScrollView(sv) = &mut self.core.tree.node_mut(id).kind
                && !sv.offscreen_doc_selections.is_empty()
            {
                match &keep {
                    Some(SelectionOwner::DocumentShared { scroll_view_id, .. })
                        if *scroll_view_id == id =>
                    {
                        // This ScrollView hosts the preserved shared group -
                        // keep all stashed offscreen selections so they
                        // survive scrolling back into view.
                    }
                    _ => {
                        sv.offscreen_doc_selections.clear();
                        dirty = true;
                    }
                }
            }
        }

        dirty
    }

    pub(crate) fn ensure_draggable_tab_bar_tab_visible(
        &mut self,
        id: NodeId,
        tab_index: usize,
    ) -> bool {
        if !self.core.tree.is_valid(id) {
            return false;
        }
        let dispatch = match &self.core.tree.node(id).kind {
            NodeKind::DraggableTabBar(node_tabs) => node_tabs.dispatch,
            _ => return false,
        };
        (dispatch.ensure_tab_visible)(&mut self.core.tree, id, tab_index)
    }

    fn ensure_draggable_tab_bar_active_visible(&mut self, id: NodeId) -> bool {
        if !self.core.tree.is_valid(id) {
            return false;
        }
        let Some(selected) = (match &self.core.tree.node(id).kind {
            NodeKind::DraggableTabBar(node_tabs) => node_tabs.selected,
            _ => None,
        }) else {
            return false;
        };
        self.ensure_draggable_tab_bar_tab_visible(id, selected)
    }

    pub(crate) fn focus_for_node(&mut self, id: NodeId) -> bool {
        if self.focus.policy == crate::FocusPolicy::Manual {
            return false;
        }
        if !self.core.tree.is_valid(id) {
            return false;
        }
        if !self.core.tree.allows_pointer_focus(id) {
            return false;
        }
        if focus::in_excluded_scope(&self.core.tree, id) {
            return false;
        }
        let Some(target) = focus::pointer_focus_target(&self.core.tree, id) else {
            return false;
        };
        if self.focus.focused == Some(target) {
            return false;
        }
        self.set_focus(target);
        crate::app::focus_service::release_closing_saves(
            &self.core.tree,
            &mut self.focus.focus_stack,
        );
        self.ensure_draggable_tab_bar_active_visible(target);
        true
    }

    #[allow(dead_code)]
    pub(crate) fn bubble_key(&mut self, key: KeyEvent) -> BubbleKeyResult {
        self.core
            .bubble_key(self.focus.focused, self.focus.focused_key.as_ref(), key)
    }

    pub(crate) fn dispatch_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.pick_mouse(mouse) {
            return false;
        }
        if let MouseCommand::Taken { repaint } = self.dispatch_mouse_command(mouse) {
            return repaint;
        }
        #[cfg(all(feature = "terminal", feature = "native-pane"))]
        {
            if self.presentation.grab_pointer(
                mouse,
                self.mouse.sub_cell.get(),
                self.mouse.pointer_outside.get(),
                self.mouse.text_hit,
            ) {
                // Capture skips shared dispatch. Preserve host release semantics
                // without forwarding the event to the underlying terminal again.
                self.mouse
                    .last_mouse
                    .set(Some(self.to_content_coords(mouse.x, mouse.y)));
                self.mouse.last_pointer_mods = mouse.mods;
                if matches!(mouse.kind, MouseKind::Up(_)) {
                    self.reset_command_chord();
                    self.revalidate_terminal_link_hover();
                }
                return true;
            }
            self.presentation.leave_other_panes(mouse.x, mouse.y);
        }
        let trace = self.trace_input(AppInput::Mouse(mouse));
        if !matches!(mouse.kind, crate::core::event::MouseKind::Moved) {
            self.mouse.dismissed_hover = None;
        }
        let handled = self.route_mouse(mouse);
        self.finish_target_trace(trace, handled);
        handled
    }

    fn route_mouse(&mut self, mouse: MouseEvent) -> bool {
        self.note_pointer_for_trail(mouse);
        let cancelled = matches!(mouse.kind, crate::core::event::MouseKind::Down(_))
            && self.drag.cancel_keyboard_drag(&mut self.core.tree);
        let before = self.core.tree.hidden_focus;
        let handled = mouse_dispatch::dispatch_mouse_runner(self, mouse) || cancelled;
        self.notify_focus_change();
        handled || before != self.core.tree.hidden_focus
    }

    /// Use the dispatcher's actual hit. A press on a container can focus its first
    /// descendant, but that does not mean the user pressed that control.
    pub(crate) fn hide_pressed_focus(&mut self, hit: NodeId) {
        let Some(id) = self.focus.focused else {
            return;
        };
        let tree = &mut self.core.tree;
        if self.focus_visibility == crate::FocusVisibility::Always
            || tree.hidden_focus == Some(id)
            || !(tree.is_descendant(id, hit) || tree.shares_roving_focus(id, hit))
        {
            return;
        }
        let node = tree.node(id);
        if node.focus_cursor
            || !matches!(
                node.kind,
                NodeKind::Button(_)
                    | NodeKind::Checkbox(_)
                    | NodeKind::Slider(_)
                    | NodeKind::ProgressBar(_)
                    | NodeKind::Tabs(_)
                    | NodeKind::DraggableTabBar(_)
                    | NodeKind::Splitter(_)
                    | NodeKind::DragSource(_)
                    | NodeKind::CustomWidget(_)
            )
        {
            return;
        }
        tree.hidden_focus = Some(id);
    }

    /// Tell the cursor trail about pointer input before it is dispatched, while the focused widget
    /// is still the one the caret is in: a caret the pointer moves inside its widget draws no jump
    /// trail.
    fn note_pointer_for_trail(&mut self, mouse: MouseEvent) {
        if matches!(mouse.kind, crate::core::event::MouseKind::Moved) {
            return;
        }
        let at = self.to_content_coords(mouse.x, mouse.y);
        let owner = self.caret_owner();
        let now = self.core.ctx.env().now();
        self.cursor_trail.note_pointer(now, owner, at, mouse.kind);
    }

    #[cfg(feature = "terminal")]
    pub(crate) fn forward_terminal_mouse(&mut self, mouse: MouseEvent) -> bool {
        self.forward_terminal_mouse_ticks(mouse, 1)
    }

    #[cfg(feature = "terminal")]
    pub(crate) fn forward_terminal_mouse_at(&mut self, hit: NodeId, mouse: MouseEvent) -> bool {
        if consume_terminal_focus_gesture(&mut self.mouse, mouse.kind) {
            return true;
        }
        let Some(plan) = terminal_mouse_forward_plan_for_hit(
            &self.core.tree,
            hit,
            mouse,
            self.mouse.sub_cell.get(),
        ) else {
            return false;
        };
        self.apply_terminal_mouse_forward(plan, mouse, 1)
    }

    /// Forward a mouse event to a tracking terminal, replaying it `ticks` times.
    ///
    /// Only wheel events arrive with `ticks > 1`: the runner coalesces a burst of same-direction
    /// wheel events into one dispatch, so a tracking child must still be handed one wheel sequence
    /// per raw tick or it scrolls a fraction of what the host terminal actually reported. Hosts
    /// that emit several wheel events per physical notch make that shortfall permanent rather than
    /// merely bursty.
    ///
    /// The app-level `scroll_wheel_multiplier` stays out of this deliberately - forwarding is a
    /// passthrough of what the host sent, and the child program applies its own scroll step.
    #[cfg(feature = "terminal")]
    pub(crate) fn forward_terminal_mouse_ticks(&mut self, mouse: MouseEvent, ticks: u16) -> bool {
        if consume_terminal_focus_gesture(&mut self.mouse, mouse.kind) {
            return true;
        }
        let Some(plan) =
            terminal_mouse_forward_plan(&self.core.tree, mouse, self.mouse.sub_cell.get())
        else {
            return false;
        };
        self.apply_terminal_mouse_forward(plan, mouse, ticks)
    }

    #[cfg(feature = "terminal")]
    fn apply_terminal_mouse_forward(
        &mut self,
        plan: TerminalMouseForward,
        mouse: MouseEvent,
        ticks: u16,
    ) -> bool {
        // A press the child gets is a click on the terminal, so it ends a Shift+drag selection
        // there as a host terminal's does; otherwise only Esc would clear it.
        if matches!(mouse.kind, MouseKind::Down(_)) {
            crate::app::selection_clear::clear_node_selection(&mut self.core.tree, plan.hit);
        }
        let focus_changed = plan.focus && self.focus_for_node(plan.hit);
        if focus_changed && matches!(mouse.kind, MouseKind::Down(MouseButton::Left)) {
            self.mouse.terminal_focus_press_consumed = true;
            // Terminal forwarding normally preempts ordinary mouse dispatch. Give bubbling
            // containers the focus press even though the tracking child deliberately does not get
            // it; window-manager shells use this to reconcile their logical pane focus.
            mouse_dispatch::emit_bubbling_mouse_down(&self.core.tree, plan.hit, mouse);
            return true;
        }
        #[cfg(feature = "native-pane")]
        let plan = TerminalMouseForward {
            text_hit: self
                .mouse
                .text_hit
                .map(|hit| hit.in_pane(mouse.y, plan.event.cell.1)),
            ..plan
        };
        plan.emit(ticks);
        true
    }

    pub(crate) fn dispatch_mouse_move(&mut self, mouse: MouseEvent) -> bool {
        if self.mouse.last_mouse.get() == Some((mouse.x, mouse.y)) {
            return false;
        }

        if !self.core.tree.has_mouse_move_handlers() {
            return false;
        }

        let Some(hit) = self
            .core
            .tree
            .mouse_move_test(mouse.x as i16, mouse.y as i16)
        else {
            return false;
        };

        let Some(action) =
            mouse::gather_mouse_move_action(&self.core.tree, hit, mouse.x, mouse.y, mouse.mods)
        else {
            return false;
        };

        action.cb.emit(action.event);
        // Emitting the move callback only queues a component message. The
        // message pump in the same runner tick decides whether that message
        // actually changed state and marks the corresponding dirty level. A
        // plain mouse move over an unchanged region must not force a paint by
        // itself; otherwise high-frequency terminal motion events can repaint
        // the whole tree even when the component returns `Update::none()`.
        false
    }

    /// Whether either side of a hover enter/leave transition paints differently
    /// when hovered.
    fn hover_transition_affects_paint(
        &self,
        prev_hovered: Option<NodeId>,
        hovered: Option<NodeId>,
        previous_regions: &[MouseRegionHoverState],
        current_regions: &[MouseRegionHoverState],
    ) -> bool {
        let previous = hover_paint_nodes(&self.core.tree, prev_hovered);
        let current = hover_paint_nodes(&self.core.tree, hovered);
        previous.iter().any(|id| !current.contains(id))
            || current.iter().any(|id| !previous.contains(id))
            || mouse::mouse_region_hover_transition_affects_paint(previous_regions, current_regions)
    }

    pub(crate) fn keyboard_input(&mut self, dirty: &mut super::DirtyTracker) {
        self.reveal_focus(dirty);
        self.dismiss_keyboard_hover(dirty);
    }

    pub(super) fn dismiss_keyboard_hover(&mut self, dirty: &mut super::DirtyTracker) {
        if !self.dismiss_hover_on_key || self.drag.is_active() || self.mouse.left_down_pos.is_some()
        {
            return;
        }
        let Some(position) = self.mouse.hover_position() else {
            return;
        };
        self.mouse.dismissed_hover = Some(position);
        let overlays = std::rc::Rc::clone(&self.core.overlay_manager);
        if mouse::dismiss_hover(
            &mut self.mouse,
            &mut self.core.tree,
            &mut overlays.borrow_mut(),
        ) {
            super::apply_dirty_level(dirty, self.motion_hover_dirty_level());
        }
    }

    pub(crate) fn update_hover_impl(&mut self, x: u16, y: u16, force_recompute: bool) -> bool {
        if !self.mouse.accept_hover_at(x, y) {
            return false;
        }
        let hovered_toast = crate::overlay::hovered_toast(&self.core.tree, x, y);
        if self
            .core
            .overlay_manager
            .borrow_mut()
            .set_hovered_toast(hovered_toast)
        {
            return true;
        }
        let prev_mouse = self.mouse.last_mouse.get();
        self.mouse.last_mouse.set(Some((x, y)));
        if prev_mouse != Some((x, y)) {
            self.mouse.suppress_pointer_item_hover_nodes.clear();
        }
        if !self.core.tree.has_hoverables() {
            return mouse::clear_mouse_hover_state(&mut self.mouse);
        }
        let hovered = self
            .core
            .tree
            .hover_test(x as i16, y as i16)
            .filter(|id| mouse::should_hover(&self.core.tree, *id, x, y));
        mouse::set_list_row_hover(
            &mut self.mouse,
            mouse::list_row_hover_state(&self.core.tree, hovered, x, y),
        );
        mouse::set_document_hint_hover(
            &mut self.mouse,
            mouse::document_hint_hover_state(&self.core.tree, hovered, x, y),
        );
        let prev_hovered = self.mouse.hovered;
        let node_changed = hovered != prev_hovered;
        let previous_regions = std::mem::take(&mut self.mouse.mouse_region_hover_chain);
        let current_regions = mouse::mouse_region_hover_state(&self.core.tree, hovered, x, y);
        let region_changed =
            mouse::mouse_region_hover_chains_differ(&previous_regions, &current_regions);
        mouse::emit_mouse_region_hover_changes(&previous_regions, &current_regions);
        self.mouse.mouse_region_hover_chain = current_regions;
        self.mouse.hovered = hovered;
        if node_changed || region_changed {
            let width_lock_cleared = if let Some(prev_id) = prev_hovered
                && self.core.tree.is_valid(prev_id)
                && let NodeKind::DraggableTabBar(tab_bar) =
                    &mut self.core.tree.node_mut(prev_id).kind
            {
                tab_bar.width_lock.take().is_some()
            } else {
                false
            };

            self.mouse.hovered_item_index = None;
            self.mouse.hover_paint_target = None;
            if let Some(id) = hovered
                && self.core.tree.is_valid(id)
                && matches!(
                    self.core.tree.node(id).kind,
                    NodeKind::Graph(_) | NodeKind::SequenceDiagram(_) | NodeKind::Flowchart(_)
                )
            {
                let _ = if matches!(self.core.tree.node(id).kind, NodeKind::Graph(_)) {
                    self.update_graph_node_hover(id, x, y)
                } else if matches!(self.core.tree.node(id).kind, NodeKind::Flowchart(_)) {
                    self.update_flowchart_item_hover(id, x, y)
                } else {
                    self.update_sequence_item_hover(id, x, y)
                };
            }
            // Resolve the tab under the pointer as the strip is entered, so the entering frame
            // already highlights the right one instead of catching up a motion event later.
            if let Some(id) = hovered
                && self.core.tree.is_valid(id)
                && matches!(self.core.tree.node(id).kind, NodeKind::Tabs(_))
            {
                let index = self.tabs_hover_index(id, x, y);
                self.mouse.hovered_item_index = index;
            }
            // Rich hover targets need the same eager entry resolution. The renderer uses the
            // current pointer position immediately, so retaining `None` here would make the next
            // motion within that same target look like a visual change.
            if let Some(id) = hovered
                && self.core.tree.is_valid(id)
            {
                self.mouse.hover_paint_target = self.hover_paint_target(id, x, y);
            }
            // Repaint only when the node leaving or entering hover actually
            // renders differently while hovered, or when a view asked a hover
            // question this crossing changes the answer to. A click-only
            // MouseRegion has no hover visuals, so its `on_hover_change`
            // callback decides via the `Update` it returns; forcing a paint here
            // repaints the whole tree on every motion event that crosses such a
            // region's boundary.
            return width_lock_cleared
                || self.hover_transition_affects_paint(
                    prev_hovered,
                    hovered,
                    &previous_regions,
                    &self.mouse.mouse_region_hover_chain,
                )
                || !self.core.hover_change_scopes(hovered).is_empty();
        }
        if !force_recompute && prev_mouse == Some((x, y)) {
            return false;
        }
        let Some(id) = self.mouse.hovered else {
            return false;
        };
        if !self.core.tree.is_valid(id) {
            return false;
        }
        // Check if this is a List/Table/Tabs with item-level hover
        let node = self.core.tree.node(id);
        let is_graph = matches!(node.kind, NodeKind::Graph(_));
        let is_sequence_diagram = matches!(node.kind, NodeKind::SequenceDiagram(_));
        let is_flowchart = matches!(node.kind, NodeKind::Flowchart(_));
        if is_graph {
            return self.update_graph_node_hover(id, x, y);
        }
        if is_sequence_diagram {
            return self.update_sequence_item_hover(id, x, y);
        }
        if is_flowchart {
            return self.update_flowchart_item_hover(id, x, y);
        }
        match &node.kind {
            NodeKind::List(list_node)
                if list_node
                    .item_hover_style
                    .resolves_non_empty(node.active_theme(), ThemeRole::ItemHover) =>
            {
                // Compute hovered item index
                let rect = node.rect;
                let inner = rect.inner(list_node.border, list_node.padding);
                if !inner.contains(x as i16, y as i16) {
                    if self.mouse.hovered_item_index.take().is_some() {
                        return true;
                    }
                    return false;
                }
                let top_reserved = if list_node.show_scroll_indicators && list_node.top_indicator {
                    1
                } else {
                    0
                };
                let rel_y = (y as i16).saturating_sub(inner.y) as usize;
                if rel_y < top_reserved {
                    if self.mouse.hovered_item_index.take().is_some() {
                        return true;
                    }
                    return false;
                }
                let item_row = rel_y.saturating_sub(top_reserved);
                let (start, end, _top, _bottom) =
                    crate::widgets::list::utils::calc_list_window_for_items_with_indicators(
                        list_node.offset,
                        &list_node.items,
                        inner.h as usize,
                        list_node.show_scroll_indicators,
                    );
                let visible_items = end.saturating_sub(start);
                let index = crate::widgets::list::utils::item_index_at_visual_line(
                    &list_node.items,
                    start,
                    item_row,
                    visible_items,
                )
                .filter(|idx| list_node.items[*idx].is_selectable());
                if index != self.mouse.hovered_item_index {
                    self.mouse.hovered_item_index = index;
                    return true;
                }
                false
            }
            NodeKind::Table(table_node)
                if table_node
                    .item_hover_style
                    .resolves_non_empty(node.active_theme(), ThemeRole::ItemHover) =>
            {
                let parent = self
                    .core
                    .tree
                    .ancestor_frame_integrated_vscrollbar_x(node.parent);
                let index = table_node
                    .geometry(node.rect, parent)
                    .row_at(table_node, x as i16, y as i16);
                if index != self.mouse.hovered_item_index {
                    self.mouse.hovered_item_index = index;
                    return true;
                }
                false
            }
            NodeKind::Tabs(tabs_node)
                if tabs_node
                    .tab_hover_style
                    .resolves_non_empty(node.active_theme(), ThemeRole::ItemHover) =>
            {
                // The strip resolves its own highlight from the pointer column at paint time
                // (`hovered_x` in the tabs renderer), so the only thing that can change here is
                // *which* tab that column lands on. Report dirt on that alone: answering every
                // motion event repaints the whole tree for as long as the pointer crosses the
                // strip, which is the cost a tab bar spanning the top of a window imposes on
                // every pointer movement.
                let index = self.tabs_hover_index(id, x, y);
                if index != self.mouse.hovered_item_index {
                    self.mouse.hovered_item_index = index;
                    return true;
                }
                false
            }
            NodeKind::DraggableTabBar(tabs_node)
                if tabs_node.label_presentation.marquee.on_hover()
                    || tabs_node
                        .tab_hover_style
                        .resolves_non_empty(node.active_theme(), ThemeRole::ItemHover)
                    || !tabs_node.close_hover_style.is_empty()
                    || !tabs_node.overflow_hover_style.is_empty() =>
            {
                let target = self.draggable_tab_bar_hover_target(id, x, y);
                if target != self.mouse.hover_paint_target {
                    self.mouse.hover_paint_target = target;
                    return true;
                }
                false
            }
            NodeKind::HexArea(hex_node) if !hex_node.hover_style.is_empty() => {
                let rect = node.rect;
                let index =
                    (hex_node.dispatch.pointer_hit)(hex_node, rect, x, y).map(|hit| hit.index);
                if index != self.mouse.hovered_item_index {
                    self.mouse.hovered_item_index = index;
                    return true;
                }
                false
            }
            NodeKind::TextArea(text_area)
                if !text_area.image_placeholder_hover_style.is_empty()
                    || text_area.sentinels.iter().any(|sentinel| {
                        sentinel.hover_style.is_some_and(|style| !style.is_empty())
                    })
                    || node_has_diff_context_separator_hover(&node.kind) =>
            {
                let target = self.text_area_hover_target(id, x, y);
                if target != self.mouse.hover_paint_target {
                    self.mouse.hover_paint_target = target;
                    return true;
                }
                false
            }
            NodeKind::DocumentView(_) if node_has_diff_context_separator_hover(&node.kind) => {
                let target = self.document_view_hover_target(id, x, y);
                if target != self.mouse.hover_paint_target {
                    self.mouse.hover_paint_target = target;
                    return true;
                }
                false
            }
            NodeKind::Frame(frame) if frame.has_hoverable_labels() => {
                let target = self.frame_label_hover_target(id, x, y);
                if target != self.mouse.hover_paint_target {
                    self.mouse.hover_paint_target = target;
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub(crate) fn update_hover(&mut self, x: u16, y: u16) -> bool {
        self.update_hover_impl(x, y, false)
    }

    pub(crate) fn apply_pointer_leave(&mut self, dirty: &mut super::DirtyTracker) {
        #[cfg(all(feature = "terminal", feature = "native-pane"))]
        self.presentation.leave_other_panes(u16::MAX, u16::MAX);
        self.forget_scroll(dirty);
        self.discrete_scroll_left.clear();
        self.bound_wheel = Default::default();
        // Its release may never be reported.
        #[cfg(feature = "devtools")]
        {
            use crate::devtools::state::PointerHold;
            let hold = &mut self.devtools_state.borrow_mut().pointer_hold;
            if *hold == PointerHold::App {
                *hold = PointerHold::Nobody;
                self.devtools_panel_stale = true;
            }
        }
        let overlays = std::rc::Rc::clone(&self.core.overlay_manager);
        let hover_dirty = mouse::release_pointer_hover(
            &mut self.mouse,
            &mut self.core.tree,
            &mut overlays.borrow_mut(),
        );
        if hover_dirty {
            super::apply_dirty_level(dirty, self.motion_hover_dirty_level());
        }
    }

    pub(crate) fn refresh_hover_from_last_mouse(&mut self) -> bool {
        let Some((x, y)) = self.mouse.last_mouse.get() else {
            return false;
        };

        self.update_hover_impl(x, y, true)
    }

    /// Optimised dispatch path for (coalesced) scroll-wheel events.
    ///
    /// `scroll_ticks` is the number of raw wheel events the runner coalesced into this dispatch,
    /// not a line count - each consumer scales it by its own multiplier.
    ///
    /// Compared to the generic `dispatch_mouse`:
    /// * hover is only updated when the mouse has actually moved,
    /// * terminal forwarding resolves its plan once and replays the wheel sequence `scroll_ticks`
    ///   times, so a tracking child sees every tick the host sent,
    /// * the tick count is forwarded to the tree handler so that a burst of events results in a
    ///   single tree mutation.
    pub(crate) fn dispatch_mouse_scroll(&mut self, mouse: MouseEvent, scroll_ticks: u16) -> bool {
        self.dispatch_wheel(mouse, mouse::Wheel::notches(scroll_ticks))
            .is_dirty()
    }

    /// [`dispatch_mouse_scroll`](Self::dispatch_mouse_scroll), reporting how much of the next frame
    /// the wheel invalidated.
    ///
    /// A terminal moving through its scrollback needs only a repaint: it reads its rows when it
    /// paints and has no children to lay out. Re-reconciling the whole tree for each tick of a fast
    /// wheel over a pane was most of what scrolling one cost.
    pub(crate) fn dispatch_wheel(
        &mut self,
        mouse: MouseEvent,
        wheel: mouse::Wheel,
    ) -> super::DirtyLevel {
        self.dispatch_wheel_consumed(mouse, wheel).0
    }

    /// [`dispatch_wheel`](Self::dispatch_wheel), and whether something took the wheel: a view
    /// scrolled or a terminal program was sent it. A repaint for hover alone takes nothing.
    pub(crate) fn dispatch_wheel_consumed(
        &mut self,
        mouse: MouseEvent,
        wheel: mouse::Wheel,
    ) -> (super::DirtyLevel, bool) {
        if self.pick_mouse(mouse) {
            return (super::DirtyLevel::None, false);
        }
        let trace = self.trace_input(AppInput::Wheel(mouse));
        let (level, taken_by) = self.route_wheel(mouse, wheel);
        let consumed = taken_by.is_some();
        self.finish_wheel_trace(trace, taken_by.flatten(), level.is_dirty());
        (level, consumed)
    }

    /// Turn the wheel. Returns who took it, if anyone did.
    fn route_wheel(
        &mut self,
        mouse: MouseEvent,
        wheel: mouse::Wheel,
    ) -> (super::DirtyLevel, Option<Option<NodeId>>) {
        self.mouse.dismissed_hover = None;
        self.note_pointer_for_trail(mouse);
        let (x, y) = self.to_content_coords(mouse.x, mouse.y);
        let adjusted_mouse = MouseEvent { x, y, ..mouse };
        self.mouse.last_mouse.set(Some((x, y)));
        #[cfg(feature = "terminal")]
        {
            self.mouse.last_pointer_mods = adjusted_mouse.mods;
        }
        let hovered_toast = crate::overlay::hovered_toast(&self.core.tree, x, y);
        let toast_hover_dirty = self
            .core
            .overlay_manager
            .borrow_mut()
            .set_hovered_toast(hovered_toast);

        #[cfg(feature = "terminal")]
        if wheel.horizontal {
            // A program that has the mouse has all of it, and is not told of a horizontal wheel.
            if terminal_mouse_forward_plan(&self.core.tree, adjusted_mouse, None).is_some() {
                let level = if self.revalidate_terminal_link_hover() {
                    super::DirtyLevel::PaintOnly
                } else {
                    super::DirtyLevel::None
                };
                return (level, None);
            }
        } else if self.forward_terminal_mouse_ticks(adjusted_mouse, wheel.steps) {
            let _ = self.revalidate_terminal_link_hover();
            let terminal = self.core.tree.wheel_test(x as i16, y as i16);
            return (super::DirtyLevel::LayoutOnly, Some(terminal));
        }

        let fallback_multiplier = self.core.ctx.env().scroll_multiplier.get().discrete;
        let scrolled = mouse::scroll_wheel_n(
            &mut self.core.tree,
            adjusted_mouse,
            wheel,
            fallback_multiplier,
            Some(&mut self.discrete_scroll_left),
        );
        let selection_dirty = if scrolled != mouse::WheelScroll::None && self.drag.is_active() {
            self.drag.remember_pointer(x, y);
            self.refresh_active_selection_drag_at(x, y)
        } else {
            false
        };
        let hover_dirty = self.update_hover_impl(x, y, true);
        #[cfg(feature = "terminal")]
        let link_hover_dirty = self.revalidate_terminal_link_hover();
        #[cfg(not(feature = "terminal"))]
        let link_hover_dirty = false;

        let consumed = match scrolled {
            mouse::WheelScroll::None => None,
            #[cfg(feature = "terminal")]
            mouse::WheelScroll::Paint(id) => Some(Some(id)),
            mouse::WheelScroll::Layout(id) => Some(Some(id)),
        };
        if toast_hover_dirty || hover_dirty || selection_dirty {
            return (super::DirtyLevel::LayoutOnly, consumed);
        }
        let level = match scrolled {
            mouse::WheelScroll::None if link_hover_dirty => super::DirtyLevel::PaintOnly,
            mouse::WheelScroll::None => super::DirtyLevel::None,
            #[cfg(feature = "terminal")]
            mouse::WheelScroll::Paint(_) => super::DirtyLevel::PaintOnly,
            mouse::WheelScroll::Layout(_) => super::DirtyLevel::LayoutOnly,
        };
        (level, consumed)
    }

    pub(crate) fn to_content_coords(&self, x: u16, y: u16) -> (u16, u16) {
        (x, y)
    }
}

/// The host's cell size, for turning a cell position back into the pixels a child asked for.
///
/// Only [`MouseEncoding::SgrPixels`] reads this, and that encoding is only reachable once
/// `pixel_mouse` has a measured size, so the fallback never reaches a child.
#[cfg(feature = "terminal")]
fn host_cell_size() -> crate::widgets::TerminalCellSize {
    #[cfg(unix)]
    if let Some((width, height)) = crate::app::input::pixel_mouse::cell_size() {
        return crate::widgets::TerminalCellSize::new(width, height);
    }
    crate::widgets::TerminalCellSize::default()
}

/// The cell size the child was told through `TIOCGWINSZ`. Snapshot-only terminals use the host size.
#[cfg(feature = "terminal")]
pub(crate) fn terminal_mouse_cell_size(
    terminal: &crate::widgets::internal::TerminalNode,
) -> crate::widgets::TerminalCellSize {
    terminal
        .screen
        .as_ref()
        .map_or_else(host_cell_size, |screen| screen.cell_size())
}

/// What forwarding a mouse event to a terminal requires, resolved from the node tree alone.
///
/// Split out from [`AppRunner::forward_terminal_mouse`] so `TestBackend` can share it. Without
/// that, the test harness silently skipped terminal forwarding entirely and mouse behavior over a
/// mouse-tracking terminal — which bypasses ordinary `MouseRegion` dispatch — could not be tested
/// by any application.
///
/// Resolving into a plan (rather than acting directly) keeps the tree borrow separate from the
/// `&mut self` needed to move focus.
#[cfg(feature = "terminal")]
pub(crate) struct TerminalMouseForward {
    pub(crate) hit: crate::core::node::NodeId,
    pub(crate) event: ForwardedMouseEvent,
    #[cfg(feature = "native-pane")]
    pub(crate) native: Option<crate::host::PaneFrameHandle>,
    #[cfg(feature = "native-pane")]
    text_hit: Option<crate::host::TextHit>,
    #[cfg(feature = "native-pane")]
    sub_cell: Option<(u16, u16)>,
    pub(crate) callback: crate::widgets::internal::TerminalMouseCallback,
    /// Clicks, drags, and scrolls focus the terminal they act on; plain motion must not, or
    /// hovering an any-event pane would steal focus.
    pub(crate) focus: bool,
}

#[cfg(feature = "terminal")]
impl TerminalMouseForward {
    pub(crate) fn emit(mut self, ticks: u16) {
        #[cfg(feature = "native-pane")]
        if let Some(route) = &self.native {
            use crate::host::{HostEvent, HostPointer, HostPointerKind, HostScroll, ScrollDelta};
            let (col, row) = self.event.cell;
            let kind = match self.event.kind {
                MouseKind::Down(b) => Some(HostPointerKind::Down(b)),
                MouseKind::Up(b) => Some(HostPointerKind::Up(b)),
                MouseKind::Drag(b) => Some(HostPointerKind::Drag(b)),
                MouseKind::Moved => Some(HostPointerKind::Moved),
                MouseKind::ScrollUp | MouseKind::ScrollDown => None,
            };
            let report = if let Some(kind) = kind {
                let mut pointer = HostPointer::new(kind, col, row);
                pointer.modifiers = self.event.mods;
                pointer.sub_cell = self.sub_cell;
                pointer.text_hit = self.text_hit;
                HostEvent::Pointer(pointer)
            } else {
                let dy = f64::from(ticks.max(1));
                let y = if self.event.kind == MouseKind::ScrollUp {
                    dy
                } else {
                    -dy
                };
                let mut scroll = HostScroll::new(ScrollDelta::Notches { x: 0., y }, col, row);
                scroll.modifiers = self.event.mods;
                scroll.sub_cell = self.sub_cell;
                HostEvent::Scroll(scroll)
            };
            if route.send(report) {
                return;
            }
        }
        self.event.repeat_count = ticks.max(1);
        if self.event.repeat_count > 1 {
            self.event.bytes = self
                .event
                .bytes
                .repeat(usize::from(self.event.repeat_count));
        }
        self.callback.emit(self.event);
    }
}

/// Consume the rest of a left-button gesture whose press only focused a tracking terminal.
///
/// This runs before hit-testing so the release is still consumed if the pointer leaves the
/// terminal. A fresh press abandons stale state from a release the host never delivered.
#[cfg(feature = "terminal")]
pub(crate) fn consume_terminal_focus_gesture(
    mouse: &mut crate::app::interaction_state::MouseTrackingState,
    kind: MouseKind,
) -> bool {
    match kind {
        MouseKind::Down(_) => {
            mouse.terminal_focus_press_consumed = false;
            false
        }
        MouseKind::Drag(MouseButton::Left) if mouse.terminal_focus_press_consumed => true,
        MouseKind::Up(MouseButton::Left) if mouse.terminal_focus_press_consumed => {
            mouse.terminal_focus_press_consumed = false;
            true
        }
        _ => false,
    }
}

#[cfg(feature = "terminal")]
pub(crate) fn terminal_mouse_forward_plan(
    tree: &crate::core::node::NodeTree,
    mouse: MouseEvent,
    sub_cell: Option<(u16, u16)>,
) -> Option<TerminalMouseForward> {
    // Shift is the escape hatch for local selection over a tracking terminal.
    if mouse.mods.shift {
        return None;
    }

    let hit = match mouse.kind {
        MouseKind::Down(button @ (MouseButton::Right | MouseButton::Middle))
        | MouseKind::Drag(button @ (MouseButton::Right | MouseButton::Middle))
        | MouseKind::Up(button @ (MouseButton::Right | MouseButton::Middle)) => {
            tree.secondary_hit_test(mouse.x as i16, mouse.y as i16, button, mouse.mods)?
        }
        _ => tree.hit_test(mouse.x as i16, mouse.y as i16)?,
    };
    terminal_mouse_forward_plan_for_hit(tree, hit, mouse, sub_cell)
}

#[cfg(feature = "terminal")]
pub(crate) fn terminal_mouse_forward_plan_for_hit(
    tree: &crate::core::node::NodeTree,
    hit: NodeId,
    mouse: MouseEvent,
    sub_cell: Option<(u16, u16)>,
) -> Option<TerminalMouseForward> {
    // Shift is the escape hatch for local selection over a tracking terminal.
    if mouse.mods.shift || !tree.is_valid(hit) {
        return None;
    }
    // Right presses retain their owner through release. Other events are picked
    // independently, so their capture policy must be uniform within the wrapper.
    let captured = match mouse.kind {
        MouseKind::Down(MouseButton::Right) => {
            mouse::find_mouse_region_modifier_capture(tree, hit, mouse).is_some()
        }
        _ => mouse::ancestor_mouse_region_captures_mods(tree, hit, mouse.mods),
    };
    if captured {
        return None;
    }

    terminal_mouse_forward_plan_at(tree, hit, mouse, sub_cell)
}

#[cfg(feature = "terminal")]
pub(crate) fn terminal_mouse_forward_plan_at(
    tree: &crate::core::node::NodeTree,
    hit: NodeId,
    mouse: MouseEvent,
    sub_cell: Option<(u16, u16)>,
) -> Option<TerminalMouseForward> {
    let node = tree.node(hit);
    let NodeKind::Terminal(term) = &node.kind else {
        return None;
    };
    let mouse_mode = term.input_mouse_mode();
    if !mouse_mode.mode.allows(mouse.kind) {
        return None;
    }

    let content_rect = terminal_mouse_content_rect(tree, hit)?;
    if content_rect.w == 0 || content_rect.h == 0 {
        return None;
    }
    if !content_rect.contains(mouse.x as i16, mouse.y as i16) {
        return None;
    }

    let callback = term.on_mouse_forward.clone()?;
    let geometry = crate::widgets::MouseReportGeometry {
        content_origin: (content_rect.x.max(0) as u16, content_rect.y.max(0) as u16),
        sub_cell,
        cell: terminal_mouse_cell_size(term),
    };
    let event = crate::widgets::encode_mouse_event(mouse, mouse_mode, geometry).ok()?;
    Some(TerminalMouseForward {
        #[cfg(feature = "native-pane")]
        native: term.pane_frame.clone(),
        #[cfg(feature = "native-pane")]
        text_hit: None,
        #[cfg(feature = "native-pane")]
        sub_cell,
        hit,
        event,
        callback,
        focus: !matches!(mouse.kind, MouseKind::Moved),
    })
}
