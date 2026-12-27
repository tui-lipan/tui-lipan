use crate::app::input::keyboard::{CopyIntent, SelectionScope};
use crate::app::input::mouse;
use crate::clipboard::{CopyOnSelect, PasteSource, RightClickAction};
use crate::core::component::Component;
use crate::core::event::{MouseButton, MouseEvent, MouseKind};
use crate::core::node::{NodeId, NodeKind, NodeTree, SecondaryPress};

use super::{
    MouseDispatchCtx, SelectionOwner, find_ancestor_mouse_region_drag_target,
    pending_mouse_region_drag,
};

pub(crate) fn transition_overlay_click<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: &MouseEvent,
    x: u16,
    y: u16,
) -> Option<bool> {
    if let MouseKind::Down(button @ (MouseButton::Left | MouseButton::Right)) = mouse.kind
        && ctx.handle_overlay_click(button, x, y, mouse.mods)
    {
        if button == MouseButton::Right {
            ctx.mouse_state().context_menu_press_consumed = true;
        } else {
            ctx.mouse_state().overlay_left_press_consumed = true;
        }
        return Some(true);
    }
    None
}

pub(crate) fn transition_terminal_link_down<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
) -> bool {
    if !matches!(mouse.kind, MouseKind::Down(MouseButton::Left)) {
        return false;
    }
    #[cfg(feature = "terminal")]
    {
        let Some(hit) = crate::app::input::handlers::terminal::modified_link_hit(ctx.tree(), mouse)
        else {
            return false;
        };
        ctx.mouse_state().terminal_link_press =
            Some(crate::app::interaction_state::TerminalLinkPress {
                node_id: hit.node_id,
                uri: hit.event.uri,
                kind: hit.event.kind,
            });
        true
    }
    #[cfg(not(feature = "terminal"))]
    {
        let _ = (ctx, mouse);
        false
    }
}

/// Consume the rest of a terminal-link gesture and activate it on a matching release.
pub(crate) fn transition_terminal_link_gesture<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
) -> Option<bool> {
    ctx.mouse_state().terminal_link_press.as_ref()?;
    match mouse.kind {
        MouseKind::Drag(MouseButton::Left) => Some(true),
        MouseKind::Up(MouseButton::Left) => {
            let press = ctx.mouse_state().terminal_link_press.take()?;
            let dragged = ctx.mouse_state().drag_threshold_exceeded;
            let state = ctx.mouse_state();
            state.left_down_node = None;
            state.left_down_frame_label = None;
            state.left_down_pos = None;
            state.pending_drag_source = None;

            #[cfg(feature = "terminal")]
            if !dragged
                && let Some(hit) = crate::app::input::handlers::terminal::link_hit_at_node(
                    ctx.tree(),
                    press.node_id,
                    mouse,
                )
                && hit.event.uri == press.uri
                && hit.event.kind == press.kind
            {
                hit.callback.emit(hit.event);
            }
            #[cfg(not(feature = "terminal"))]
            let _ = (press, dragged);

            Some(true)
        }
        _ => None,
    }
}

#[cfg(feature = "diff-view")]
pub(crate) fn transition_diff_line_range_gesture<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
) -> Option<bool> {
    ctx.mouse_state().diff_line_range_drag.as_ref()?;
    match mouse.kind {
        MouseKind::Drag(MouseButton::Left) => {
            let (node_id, start) = {
                let drag = ctx.mouse_state().diff_line_range_drag.as_ref()?;
                (drag.node_id, drag.start)
            };
            let target = ctx
                .tree()
                .hit_test(mouse.x as i16, mouse.y as i16)
                .unwrap_or(node_id);
            if let Some(end) =
                mouse::diff_line_event_at_node(ctx.tree(), target, mouse.y, mouse.mods)
                && end.pane == start.pane
            {
                let range = crate::widgets::DiffLineRange::new(start.anchor, end.anchor);
                if range.is_valid() {
                    ctx.tree_mut()
                        .update_diff_line_range_preview(target, end.logical_line);
                }
            }
            Some(true)
        }
        MouseKind::Up(MouseButton::Left) => {
            let drag = ctx.mouse_state().diff_line_range_drag.take()?;
            ctx.tree_mut().clear_diff_line_range_preview();
            if !ctx.mouse_state().drag_threshold_exceeded {
                return None;
            }
            let target = ctx
                .tree()
                .hit_test(mouse.x as i16, mouse.y as i16)
                .unwrap_or(drag.node_id);
            let end = mouse::diff_line_event_at_node(ctx.tree(), target, mouse.y, mouse.mods);
            if let Some(end) = end
                && end.pane == drag.start.pane
            {
                let range = crate::widgets::DiffLineRange::new(drag.start.anchor, end.anchor);
                if range.is_valid() {
                    drag.callback.emit(crate::widgets::DiffLineRangeEvent {
                        pane: drag.start.pane,
                        range,
                        start_logical_line: drag.start.logical_line,
                        end_logical_line: end.logical_line,
                    });
                }
            }
            let state = ctx.mouse_state();
            state.left_down_node = None;
            state.left_down_frame_label = None;
            state.left_down_pos = None;
            state.pending_drag_source = None;
            Some(true)
        }
        _ => None,
    }
}

pub(crate) fn transition_right_click<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
    hover_dirty: bool,
) -> Option<bool> {
    if !matches!(mouse.kind, MouseKind::Down(MouseButton::Right)) {
        return None;
    }

    // A fresh press replaces any drag whose release was lost.
    ctx.mouse_state().mouse_region_drag = None;

    let MouseEvent { x, y, mods, .. } = mouse;
    let Some(hit) = ctx
        .tree()
        .secondary_hit_test(x as i16, y as i16, MouseButton::Right, mods)
    else {
        return Some(hover_dirty);
    };
    let capture = mouse::find_mouse_region_modifier_capture(ctx.tree(), hit, mouse);

    #[cfg(feature = "terminal")]
    let use_default_context_routing =
        match super::terminal_right::application_first_press(ctx, hit, mouse, capture.is_some()) {
            super::terminal_right::RightPressRoute::Handled => return Some(true),
            super::terminal_right::RightPressRoute::Fallback => false,
            super::terminal_right::RightPressRoute::Default => true,
        };
    #[cfg(not(feature = "terminal"))]
    let use_default_context_routing = true;

    if let Some(owner) = capture {
        if let NodeKind::MouseRegion(region) = &ctx.tree().node(owner).kind
            && region.accepts_drag_press(MouseButton::Right, mods)
        {
            let sub_cell = ctx.mouse_state().sub_cell.get();
            ctx.mouse_state().mouse_region_drag =
                pending_mouse_region_drag(ctx.tree(), owner, MouseButton::Right, x, y, sub_cell);
        }
        return Some(hover_dirty);
    }

    if use_default_context_routing && dispatch_context_menu(ctx.tree(), hit, mouse) {
        ctx.mouse_state().context_menu_press_consumed = true;
        return Some(true);
    }

    #[cfg(feature = "terminal")]
    if use_default_context_routing && super::terminal_right::forward_right_press(ctx, hit, mouse) {
        return Some(true);
    }

    let drag_target =
        find_ancestor_mouse_region_drag_target(ctx.tree(), hit, MouseButton::Right, mouse);
    if let Some(target) = drag_target {
        let sub_cell = ctx.mouse_state().sub_cell.get();
        ctx.mouse_state().mouse_region_drag =
            pending_mouse_region_drag(ctx.tree(), target, MouseButton::Right, x, y, sub_cell);
    }

    if ctx.handle_right_click_textarea(hit, mouse) {
        return Some(true);
    }

    if drag_target.is_none() && right_click_clipboard(ctx, hit) {
        return Some(true);
    }

    Some(hover_dirty)
}

// The nearest accepting handler resolves its own semantic target. The caller owns
// the gesture through release, even when the callback opens a popup or removes the node.
fn dispatch_context_menu(tree: &NodeTree, hit: NodeId, mouse: MouseEvent) -> bool {
    dispatch_secondary_click(tree, hit, mouse, false)
}

fn dispatch_secondary_click(
    tree: &NodeTree,
    mut hit: NodeId,
    mouse: MouseEvent,
    middle: bool,
) -> bool {
    loop {
        let node = tree.node(hit);
        if dispatch_secondary_node(tree, node, mouse, middle) {
            return true;
        }
        let Some(parent) = node.parent else {
            return false;
        };
        hit = parent;
    }
}

fn dispatch_secondary_node(
    tree: &NodeTree,
    node: &crate::core::node::Node,
    mouse: MouseEvent,
    middle: bool,
) -> bool {
    use crate::core::node::WidgetNode;
    if let NodeKind::MouseRegion(region) = &node.kind {
        return dispatch_mouse_region_secondary(region, node.rect, mouse, middle);
    }
    if middle || node.kind.is_disabled() {
        return false;
    }
    let parent_border_x = tree.ancestor_frame_integrated_vscrollbar_x(node.parent);
    node.kind.dispatch_context_menu(SecondaryPress {
        mouse,
        rect: node.rect,
        parent_border_x,
    })
}

fn dispatch_mouse_region_secondary(
    region: &crate::widgets::internal::MouseRegionNode,
    rect: crate::style::Rect,
    mouse: MouseEvent,
    middle: bool,
) -> bool {
    let callback = if middle {
        &region.on_middle_click
    } else {
        &region.on_context_menu
    };
    let Some(callback) = callback else {
        return false;
    };
    if !mouse::mouse_region_accepts_point(region, rect, mouse.x, mouse.y) {
        return false;
    }
    callback.emit(crate::core::event::MouseRegionEvent {
        x: mouse.x,
        y: mouse.y,
        local_x: (mouse.x as i16).saturating_sub(rect.x).max(0) as u16,
        local_y: (mouse.y as i16).saturating_sub(rect.y).max(0) as u16,
        target_w: rect.w,
        target_h: rect.h,
        kind: mouse.kind,
        mods: mouse.mods,
    });
    true
}

pub(crate) fn transition_middle_click<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
    x: u16,
    y: u16,
    hover_dirty: bool,
) -> Option<bool> {
    if !matches!(mouse.kind, MouseKind::Down(MouseButton::Middle)) {
        return None;
    }
    let Some(hit) =
        ctx.tree()
            .secondary_hit_test(x as i16, y as i16, MouseButton::Middle, mouse.mods)
    else {
        return Some(hover_dirty);
    };
    if !ctx.drag_is_active() && dispatch_secondary_click(ctx.tree(), hit, mouse, true) {
        ctx.mouse_state().middle_click_press_consumed = true;
        return Some(true);
    }
    if ctx.forward_terminal_mouse_at(hit, mouse) {
        return Some(true);
    }
    if middle_click_draggable_tab_bar(ctx, hit, x, y) {
        ctx.mouse_state().middle_click_press_consumed = true;
        return Some(true);
    }
    let (_, source) = ctx.pointer_clipboard_actions();
    Some(paste_at_pointer(ctx, hit, source) || hover_dirty)
}

/// Close a closeable tab in a `DraggableTabBar` on middle-click anywhere on the tab.
fn middle_click_draggable_tab_bar<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    hit: NodeId,
    x: u16,
    y: u16,
) -> bool {
    if ctx.drag_is_active() {
        return false;
    }
    let node = ctx.tree().node(hit);
    let NodeKind::DraggableTabBar(node_tabs) = &node.kind else {
        return false;
    };
    if node_tabs.disabled || node_tabs.tabs.is_empty() {
        return false;
    }
    let Some(on_close) = node_tabs.on_close.clone() else {
        return false;
    };
    let inner = node.rect.inner(node_tabs.border, node_tabs.padding);
    if !inner.contains(x as i16, y as i16) {
        return false;
    }
    let col = (x as i32).saturating_sub(inner.x as i32) as usize;
    let Some(crate::widgets::draggable_tab_bar::DraggableTabHitTarget::Tab(tab_hit)) =
        crate::widgets::DraggableTabBar::hit_target_at_view_col(
            &node_tabs.tabs,
            &node_tabs.display_options(),
            &node_tabs.viewport_options(inner.w as usize),
            col,
        )
    else {
        return false;
    };
    if !node_tabs
        .tabs
        .get(tab_hit.index)
        .is_some_and(crate::widgets::draggable_tab_bar::is_closeable_tab)
    {
        return false;
    }

    let inner_w = inner.w as usize;
    if let NodeKind::DraggableTabBar(node_tabs) = &mut ctx.tree_mut().node_mut(hit).kind {
        node_tabs.lock_closed_tab_width(tab_hit.index, inner_w);
    }
    on_close.emit(crate::widgets::DraggableTabCloseEvent {
        index: tab_hit.index,
    });
    true
}

/// Run the configured right-click clipboard action against the widget under the pointer.
fn right_click_clipboard<C: Component, T: MouseDispatchCtx<C>>(ctx: &mut T, hit: NodeId) -> bool {
    let (action, _) = ctx.pointer_clipboard_actions();
    match action {
        RightClickAction::Disabled => false,
        RightClickAction::PasteClipboard => paste_at_pointer(ctx, hit, PasteSource::Clipboard),
        RightClickAction::CopyOrPaste => {
            copy_at_pointer(ctx, hit) || paste_at_pointer(ctx, hit, PasteSource::Clipboard)
        }
        RightClickAction::CopyOnly => copy_at_pointer(ctx, hit),
    }
}

/// Copy the selection owned by the widget under the pointer. A selection elsewhere in the tree
/// is left alone, so a right click never copies text the user is not pointing at.
fn copy_at_pointer<C: Component, T: MouseDispatchCtx<C>>(ctx: &mut T, hit: NodeId) -> bool {
    let scope = match ctx.selection_owner_for_node(hit) {
        Some(SelectionOwner::Node(id)) => SelectionScope::Node(id),
        Some(SelectionOwner::DocumentShared {
            scroll_view_id,
            shared_selection_id,
        }) => SelectionScope::DocumentShared {
            scroll_view_id,
            shared_selection_id,
        },
        None => return false,
    };
    ctx.copy_selection(CopyOnSelect::Clipboard, CopyIntent::Explicit, scope)
}

/// Paste into the editable widget under the pointer, focusing it first so the paste lands where
/// the user clicked rather than wherever focus happened to be. A press over anything that is not
/// editable, or over a widget that cannot take pointer focus, pastes nowhere.
fn paste_at_pointer<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    hit: NodeId,
    source: PasteSource,
) -> bool {
    if source == PasteSource::Disabled {
        return false;
    }
    let Some(target) = pointer_paste_target(ctx.tree(), hit) else {
        return false;
    };
    let focus_dirty = ctx.focused_node() != Some(target) && ctx.focus_for_node(target);
    if ctx.focused_node() != Some(target) {
        return focus_dirty;
    }
    ctx.paste_into_focused(source) || focus_dirty
}

/// The nearest `Input`, `TextArea`, or `Terminal` at or above `hit`.
fn pointer_paste_target(tree: &NodeTree, hit: NodeId) -> Option<NodeId> {
    let mut current = Some(hit);
    while let Some(id) = current {
        if !tree.is_valid(id) {
            return None;
        }
        let node = tree.node(id);
        match &node.kind {
            NodeKind::Input(_) | NodeKind::TextArea(_) => return Some(id),
            #[cfg(feature = "terminal")]
            NodeKind::Terminal(_) => return Some(id),
            _ => current = node.parent,
        }
    }
    None
}

pub(crate) fn transition_hit_test_and_scrollbar<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    x: u16,
    y: u16,
) -> (
    Option<crate::core::node::NodeId>,
    Option<crate::core::node::ScrollbarTarget>,
) {
    let hit_before_resolve = ctx.tree().hit_test(x as i16, y as i16);
    let scrollbar_target = ctx.tree().scrollbar_target_at(x as i16, y as i16);
    (hit_before_resolve, scrollbar_target)
}

pub(crate) fn transition_selection_clear<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    is_down: bool,
    hit_before_resolve: Option<crate::core::node::NodeId>,
    scrollbar_target: Option<crate::core::node::ScrollbarTarget>,
) -> bool {
    if !is_down {
        return false;
    }
    if hit_before_resolve.is_some_and(|id| is_in_selection_preserving_popover(ctx.tree(), id))
        || scrollbar_target
            .is_some_and(|target| is_in_selection_preserving_popover(ctx.tree(), target.id))
    {
        return false;
    }
    let keep_selection = hit_before_resolve
        .and_then(|id| ctx.selection_owner_for_node(id))
        .or_else(|| {
            scrollbar_target.and_then(|target| {
                let scrolled = ctx.tree().scrolled_node(target.id);
                ctx.selection_owner_for_node(scrolled)
            })
        });
    ctx.clear_selectable_widget_selections(keep_selection)
}

fn is_in_selection_preserving_popover(tree: &NodeTree, start: NodeId) -> bool {
    let mut child = start;
    let mut current = tree
        .is_valid(start)
        .then(|| tree.node(start).parent)
        .flatten();
    while let Some(id) = current {
        if !tree.is_valid(id) {
            return false;
        }
        let node = tree.node(id);
        if let NodeKind::Popover(popover) = &node.kind
            && popover.preserve_selection
            && *popover.content == child
        {
            return true;
        }
        child = id;
        current = node.parent;
    }
    false
}

pub(crate) struct WidgetDownParams {
    pub hit: crate::core::node::NodeId,
    pub mouse: MouseEvent,
    pub adjusted_mouse: MouseEvent,
    pub actions: mouse::HitActions,
    pub x: u16,
    pub y: u16,
    pub hover_dirty: bool,
}

pub(crate) fn transition_widget_down<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    params: WidgetDownParams,
    dirty: &mut bool,
) -> Option<bool> {
    let WidgetDownParams {
        hit,
        mouse,
        adjusted_mouse,
        actions,
        x,
        y,
        hover_dirty,
    } = params;
    if let Some(cb) = actions.on_mouse_down {
        cb.emit(adjusted_mouse);
    }

    if let Some(change) = actions.slider_change {
        return Some(ctx.handle_slider_click(hit, change, x, y));
    }

    if let Some(change) = actions.progress_change
        && ctx.handle_progress_click(change)
    {
        return Some(true);
    }

    if let Some(action) = actions.draggable_tab_bar_action
        && ctx.handle_draggable_tab_bar_click(action, x, y, *dirty)
    {
        return Some(true);
    }

    if let Some(grab) = actions.splitter_grab
        && ctx.handle_splitter_click(grab, x, y)
    {
        return Some(true);
    }

    if let Some(select) = actions.list_select
        && ctx.handle_list_click(hit, select, x, y)
    {
        return Some(true);
    }

    if let Some(select) = actions.table_select
        && ctx.handle_table_click(hit, select, x, y)
    {
        return Some(true);
    }

    if ctx.handle_terminal_click(hit, mouse, x, y, hover_dirty) {
        return Some(true);
    }

    #[cfg(feature = "diff-view")]
    if let Some(start) = actions.diff_line_range_start {
        ctx.tree_mut().set_diff_line_range_preview(
            start.node_id,
            start.event.pane,
            start.event.logical_line,
            start.event.logical_line,
        );
        ctx.mouse_state().diff_line_range_drag =
            Some(crate::app::interaction_state::DiffLineRangeDragState {
                node_id: start.node_id,
                callback: start.cb,
                start: start.event,
            });
        return Some(true);
    }

    let node = ctx.tree().node(hit);
    if let NodeKind::TextArea(ta) = &node.kind
        && let Some(callback) = &ta.on_gutter_click
        && let Some(line) = ta.gutter_line_at(node.rect, x as i16, y as i16)
    {
        callback.emit(line);
        return Some(true);
    }

    if let Some(change) = actions.textarea_change
        && ctx.handle_textarea_click(change, x, y)
    {
        return Some(true);
    }

    let (dv_handled, dv_dirty) = ctx.handle_document_view_click(hit, mouse, x, y);
    if dv_handled {
        return Some(true);
    }
    *dirty |= dv_dirty;

    if let Some(change) = actions.input_change
        && ctx.handle_input_click(change, x)
    {
        return Some(true);
    }

    if ctx.handle_hex_area_click(hit, mouse, x, y) {
        return Some(true);
    }

    None
}

pub(crate) fn emit_bubbling_mouse_down(
    tree: &crate::core::node::NodeTree,
    hit: crate::core::node::NodeId,
    mouse: MouseEvent,
) {
    let mut current = tree.node(hit).parent;
    while let Some(id) = current {
        if !tree.is_valid(id) {
            break;
        }
        let node = tree.node(id);
        if let NodeKind::MouseRegion(region) = &node.kind
            && region.enabled
            && !region.click_through
            && region.bubble_mouse_down
            && let Some(cb) = &region.on_mouse_down
        {
            cb.emit(crate::core::event::MouseRegionEvent::at(mouse, node.rect));
        }
        current = node.parent;
    }
}

pub(crate) fn transition_widget_up<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    hit: crate::core::node::NodeId,
    mouse: MouseEvent,
    actions: mouse::HitActions,
    x: u16,
    y: u16,
) -> Option<bool> {
    if let Some(cb) = actions.on_mouse_up.clone() {
        cb.emit(mouse);
    }

    let down_node = ctx.mouse_state().left_down_node.take();
    let down_frame_label = ctx.mouse_state().left_down_frame_label.take();
    ctx.mouse_state().left_down_pos.take();
    if down_node == Some(hit)
        && !ctx.mouse_state().drag_threshold_exceeded
        && !ctx.mouse_state().click_consumed
    {
        if let Some(change) = actions.tabs_change
            && ctx.handle_tabs_click(change)
        {
            return Some(true);
        }

        if let Some(change) = actions.border_tabs_change
            && ctx.handle_tabs_click(change)
        {
            return Some(true);
        }

        if let Some(click) = actions.frame_label_click
            && down_frame_label == Some(click.target)
        {
            click.cb.emit(mouse);
            return Some(true);
        }

        if let Some(toggle) = actions.checkbox_toggle {
            return Some(ctx.handle_checkbox_click(toggle));
        }

        #[cfg(feature = "diff-view")]
        if let Some(click) = actions.diff_context_separator_click {
            click.cb.emit(click.event);
            return Some(true);
        }

        #[cfg(feature = "diff-view")]
        let diff_line_handled = actions.diff_line_click.is_some();
        #[cfg(feature = "diff-view")]
        if let Some(click) = actions.diff_line_click {
            click.cb.emit(click.event);
        }
        #[cfg(not(feature = "diff-view"))]
        let diff_line_handled = false;

        if let Some(click) = actions.document_click {
            if click.link.is_none()
                && matches!(&ctx.tree().node(hit).kind, NodeKind::DocumentView(doc) if doc.passthrough_clicks)
                && let Some(cb) = mouse::find_ancestor_on_click(ctx.tree(), hit)
            {
                return Some(ctx.handle_fallback_click(cb, mouse));
            }
            return Some(ctx.handle_document_click(click));
        }

        if let Some(click) = actions.graph_node_click {
            return Some(ctx.handle_graph_node_click(click));
        }

        let moved =
            crate::app::input::handlers::diagram::focus_at(ctx.tree_mut(), hit, x as i16, y as i16);

        if let Some(click) = actions.sequence_item_click {
            return Some(ctx.handle_sequence_item_click(click));
        }

        if let Some(click) = actions.flowchart_item_click {
            return Some(ctx.handle_flowchart_item_click(click));
        }

        if moved {
            return Some(true);
        }

        if let Some(change) = actions.textarea_change.as_ref()
            && (change.dispatch.process_sentinel_click)(change, mouse, x, y)
        {
            return Some(true);
        }

        if matches!(&ctx.tree().node(hit).kind, NodeKind::DocumentView(doc) if doc.passthrough_clicks)
            && let Some(cb) = mouse::find_ancestor_on_click(ctx.tree(), hit)
        {
            return Some(ctx.handle_fallback_click(cb, mouse));
        }

        if let Some(cb) = actions.on_click {
            return Some(ctx.handle_fallback_click(cb, mouse));
        }

        // Drag sources and drop targets only wrap content for drag and drop: a press that never
        // became a drag is a click on whatever holds them, such as a list or tree row.
        if matches!(
            &ctx.tree().node(hit).kind,
            NodeKind::DragSource(_) | NodeKind::DropTarget(_)
        ) && let Some(cb) = mouse::find_ancestor_on_click(ctx.tree(), hit)
        {
            return Some(ctx.handle_fallback_click(cb, mouse));
        }
        if diff_line_handled {
            return Some(true);
        }
    }
    None
}
