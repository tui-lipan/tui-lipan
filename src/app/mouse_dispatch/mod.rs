use crate::app::input::mouse;
use crate::app::interaction_state::ActiveDrag;
use crate::app::runner::AppRunner;
use crate::core::component::Component;
use crate::core::event::{MouseButton, MouseEvent, MouseKind};
use crate::core::node::NodeKind;

mod click;
mod dispatch_drag;
mod scroll;
#[cfg(feature = "terminal")]
pub(crate) mod terminal_right;

pub(crate) use click::*;
pub(crate) use dispatch_drag::*;
pub(crate) use scroll::*;

pub(crate) fn dispatch_mouse_runner<C: Component>(
    runner: &mut AppRunner<C>,
    mouse: MouseEvent,
) -> bool {
    dispatch_mouse_shared(runner, mouse)
}

pub(crate) struct TextareaVimExternalSelectionParams<'a> {
    pub id: crate::core::node::NodeId,
    pub vim_motions: bool,
    pub read_only: bool,
    pub has_on_change: bool,
    pub on_vim_mode_change: Option<&'a crate::callback::Callback<crate::widgets::TextAreaVimMode>>,
    pub cursor: usize,
    pub anchor: Option<usize>,
}

pub(crate) trait MouseDispatchCtx<C: Component> {
    fn adjust_mouse(&mut self, mouse: MouseEvent) -> MouseEvent;
    fn mouse_state(&mut self) -> &mut crate::app::interaction_state::MouseTrackingState;
    fn host_cell_size(&self) -> Option<crate::host::PixelSize> {
        None
    }
    fn drag_state(&mut self) -> &mut crate::app::interaction_state::DragState;
    fn tree(&self) -> &crate::core::node::NodeTree;
    fn tree_mut(&mut self) -> &mut crate::core::node::NodeTree;
    fn drag_is_active(&self) -> bool;
    fn active_drag(&self) -> ActiveDrag;
    fn reset_command_chord(&mut self) -> bool;

    fn dispatch_mouse_move(&mut self, mouse: MouseEvent) -> bool;
    #[cfg(feature = "terminal")]
    fn sync_terminal_link_hover(&mut self, mouse: MouseEvent) -> bool {
        self.mouse_state().last_pointer_mods = mouse.mods;
        false
    }
    fn update_toast_hover(&mut self, _x: u16, _y: u16) -> bool {
        false
    }
    fn update_hover(&mut self, x: u16, y: u16) -> bool;
    fn update_hover_impl(&mut self, x: u16, y: u16, force_recompute: bool) -> bool;
    fn dispatch_active_drag(&mut self, x: u16, y: u16) -> Option<bool>;
    fn handle_drag_release(&mut self, x: u16, y: u16) -> Option<bool>;
    fn handle_overlay_click(
        &mut self,
        _button: crate::core::event::MouseButton,
        _x: u16,
        _y: u16,
        _mods: crate::core::event::KeyMods,
    ) -> bool {
        false
    }
    fn scroll_wheel_multiplier(&self) -> f32 {
        1.0
    }
    fn scroll_wheel_step(&mut self, event: MouseEvent, scroll_ticks: usize) -> bool {
        let fallback_multiplier = self.scroll_wheel_multiplier();
        crate::app::input::mouse::handle_scroll_wheel_n(
            self.tree_mut(),
            event,
            scroll_ticks,
            fallback_multiplier,
            None,
        )
    }
    fn refresh_active_selection_drag_after_scroll(&mut self, _x: u16, _y: u16) -> bool {
        false
    }
    fn forward_terminal_mouse(&mut self, _mouse: MouseEvent) -> bool {
        false
    }
    fn forward_terminal_mouse_at(
        &mut self,
        _hit: crate::core::node::NodeId,
        _mouse: MouseEvent,
    ) -> bool {
        false
    }
    fn handle_right_click_textarea(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
    ) -> bool;
    /// The configured right-click action and middle-click paste source.
    fn pointer_clipboard_actions(
        &self,
    ) -> (
        crate::clipboard::RightClickAction,
        crate::clipboard::PasteSource,
    ) {
        (
            crate::clipboard::RightClickAction::Disabled,
            crate::clipboard::PasteSource::Disabled,
        )
    }
    fn focused_node(&self) -> Option<crate::core::node::NodeId> {
        None
    }
    fn paste_into_focused(&mut self, _source: crate::clipboard::PasteSource) -> bool {
        false
    }
    fn copy_selection(
        &mut self,
        _target: crate::clipboard::CopyOnSelect,
        _intent: crate::app::input::keyboard::CopyIntent,
        _scope: crate::app::input::keyboard::SelectionScope,
    ) -> bool {
        false
    }
    fn copy_selection_on_release(&mut self, _id: crate::core::node::NodeId) {}
    #[cfg(feature = "terminal")]
    fn copy_terminal_selection_on_release(
        &mut self,
        _id: crate::core::node::NodeId,
        _selection: crate::widgets::TerminalSelection,
        _lineage: crate::widgets::ScrollbackLineage,
    ) {
    }

    fn selection_owner_for_node(&self, start: crate::core::node::NodeId) -> Option<SelectionOwner>;
    fn clear_selectable_widget_selections(&mut self, keep: Option<SelectionOwner>) -> bool;

    fn focus_for_node(&mut self, id: crate::core::node::NodeId) -> bool;
    fn hide_pressed_focus(&mut self, _hit: crate::core::node::NodeId) {}
    fn notify_focus_change(&mut self) {}
    fn handle_scrollbar_click(
        &mut self,
        target: crate::core::node::ScrollbarTarget,
        x: u16,
        y: u16,
    ) -> bool;
    fn handle_slider_click(
        &mut self,
        hit: crate::core::node::NodeId,
        change: crate::app::input::mouse::SliderChange,
        x: u16,
        y: u16,
    ) -> bool;
    fn handle_progress_click(&mut self, change: crate::app::input::mouse::ProgressChange) -> bool;
    fn handle_draggable_tab_bar_click(
        &mut self,
        action: crate::app::input::mouse::DraggableTabBarAction,
        x: u16,
        y: u16,
        dirty: bool,
    ) -> bool;
    fn handle_splitter_click(
        &mut self,
        grab: crate::app::input::mouse::SplitterGrab,
        x: u16,
        y: u16,
    ) -> bool;
    fn handle_list_click(
        &mut self,
        hit: crate::core::node::NodeId,
        select: crate::app::input::mouse::ListSelect,
        x: u16,
        y: u16,
    ) -> bool;
    fn handle_table_click(
        &mut self,
        hit: crate::core::node::NodeId,
        select: crate::app::input::mouse::TableSelect,
        x: u16,
        y: u16,
    ) -> bool;
    fn handle_terminal_click(
        &mut self,
        _hit: crate::core::node::NodeId,
        _mouse: MouseEvent,
        _x: u16,
        _y: u16,
        _hover_dirty: bool,
    ) -> bool {
        false
    }
    fn handle_textarea_click(
        &mut self,
        change: crate::app::input::mouse::TextAreaChange,
        x: u16,
        y: u16,
    ) -> bool;
    fn handle_document_view_click(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
        x: u16,
        y: u16,
    ) -> (bool, bool);
    fn handle_input_click(&mut self, hit: crate::core::node::NodeId, x: u16, y: u16) -> bool;
    fn handle_hex_area_click(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
        x: u16,
        y: u16,
    ) -> bool;

    fn handle_tabs_click(&mut self, change: crate::app::input::mouse::TabsChange) -> bool;
    fn handle_checkbox_click(&mut self, toggle: crate::app::input::mouse::CheckboxToggle) -> bool;
    fn handle_document_click(&mut self, click: crate::app::input::mouse::DocumentClick) -> bool;
    fn handle_graph_node_click(&mut self, click: crate::app::input::mouse::GraphNodeClick) -> bool;
    fn handle_sequence_item_click(
        &mut self,
        click: crate::app::input::mouse::SequenceItemClick,
    ) -> bool;
    fn handle_flowchart_item_click(
        &mut self,
        click: crate::app::input::mouse::FlowchartItemClick,
    ) -> bool;
    fn handle_fallback_click(
        &mut self,
        cb: crate::callback::Callback<MouseEvent>,
        mouse: MouseEvent,
    ) -> bool;
}

pub(crate) enum SelectionOwner {
    Node(crate::core::node::NodeId),
    DocumentShared {
        scroll_view_id: crate::core::node::NodeId,
        shared_selection_id: std::sync::Arc<str>,
    },
}
fn dispatch_mouse_shared<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
) -> bool {
    let command_chord_dirty = matches!(mouse.kind, MouseKind::Up(_)) && ctx.reset_command_chord();
    let adjusted_mouse = ctx.adjust_mouse(mouse);
    let handled = dispatch_mouse_inner(ctx, adjusted_mouse);
    ctx.mouse_state()
        .last_mouse
        .set(Some((adjusted_mouse.x, adjusted_mouse.y)));
    #[cfg(feature = "terminal")]
    let link_hover_dirty = ctx.sync_terminal_link_hover(adjusted_mouse);
    #[cfg(not(feature = "terminal"))]
    let link_hover_dirty = false;
    handled || command_chord_dirty || link_hover_dirty
}

fn dispatch_with_click_through_skipped<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
) -> bool {
    let prev = ctx.tree().skip_click_through();
    ctx.tree().set_skip_click_through(true);
    let dirty = dispatch_mouse_inner(ctx, mouse);
    ctx.tree().set_skip_click_through(prev);
    dirty
}

fn dispatch_deferred_click_through<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    down_mouse: MouseEvent,
    up_mouse: MouseEvent,
) -> bool {
    let prev = ctx.tree().skip_click_through();
    ctx.tree().set_skip_click_through(true);
    let down_dirty = dispatch_mouse_inner(ctx, down_mouse);
    ctx.notify_focus_change();
    let up_dirty = dispatch_mouse_inner(ctx, up_mouse);
    ctx.tree().set_skip_click_through(prev);
    down_dirty || up_dirty
}

fn dispatch_mouse_inner<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
) -> bool {
    // Gesture ownership precedes overlays, drags and terminal release forwarding.
    if ctx.mouse_state().consume_context_menu_gesture(mouse.kind)
        || ctx.mouse_state().consume_middle_click_gesture(mouse.kind)
        || ctx.mouse_state().consume_overlay_left_gesture(mouse.kind)
    {
        return true;
    }
    #[cfg(feature = "terminal")]
    if terminal_right::consume_terminal_right_gesture(ctx, mouse) {
        return true;
    }
    if matches!(mouse.kind, MouseKind::Down(MouseButton::Left)) {
        ctx.mouse_state().click_through_left_gesture = false;
    } else if ctx.mouse_state().click_through_left_gesture && !ctx.tree().skip_click_through() {
        match mouse.kind {
            MouseKind::Drag(MouseButton::Left) => {
                return dispatch_with_click_through_skipped(ctx, mouse);
            }
            MouseKind::Up(MouseButton::Left) => {
                ctx.mouse_state().click_through_left_gesture = false;
                return dispatch_with_click_through_skipped(ctx, mouse);
            }
            _ => {}
        }
    }
    let x = mouse.x;
    let y = mouse.y;
    let adjusted_mouse = mouse;
    if ctx.update_toast_hover(x, y) && matches!(mouse.kind, MouseKind::Moved) {
        return true;
    }
    let is_down = matches!(mouse.kind, MouseKind::Down(MouseButton::Left));
    let is_up = matches!(mouse.kind, MouseKind::Up(MouseButton::Left));

    transition_drag_threshold(ctx, &mouse, x, y);

    if let Some(result) = transition_terminal_link_gesture(ctx, mouse) {
        return result;
    }

    #[cfg(feature = "diff-view")]
    if let Some(result) = transition_diff_line_range_gesture(ctx, mouse) {
        return result;
    }

    if let Some(result) = transition_mouse_region_drag(ctx, &mouse, x, y) {
        return result;
    }

    if ctx.mouse_state().pending_click_through.is_some() && !ctx.tree().skip_click_through() {
        match mouse.kind {
            MouseKind::Drag(MouseButton::Left) => return false,
            MouseKind::Up(MouseButton::Left) => {
                if let Some(down_mouse) = ctx.mouse_state().pending_click_through.take() {
                    return dispatch_deferred_click_through(ctx, down_mouse, adjusted_mouse);
                }
            }
            _ => {}
        }
    }

    if let Some(result) = transition_pan_view_drag(ctx, &mouse, x, y) {
        return result;
    }

    if let Some(result) = transition_drag_move(ctx, adjusted_mouse, x, y) {
        return result;
    }

    if let Some(result) = transition_active_drag(ctx, &mouse, x, y) {
        return result;
    }

    let (drag_dirty, drag_consumed_up) = transition_drag_release(ctx, &mouse, x, y);
    if drag_consumed_up {
        return drag_dirty;
    }

    if matches!(mouse.kind, MouseKind::Up(button) if button != MouseButton::Right) {
        let prev = ctx.tree().skip_click_through();
        if is_up {
            ctx.tree().set_skip_click_through(true);
        }
        let forwarded = ctx.forward_terminal_mouse(mouse);
        if is_up {
            ctx.tree().set_skip_click_through(prev);
        }
        if forwarded {
            return true;
        }
    }

    if let Some(result) = transition_overlay_click(ctx, &mouse, x, y) {
        return result;
    }

    if let Some(result) = transition_mouse_move(ctx, mouse, x, y) {
        return result;
    }

    let has_active_drag = matches!(
        ctx.active_drag(),
        ActiveDrag::Slider(_)
            | ActiveDrag::Progress(_)
            | ActiveDrag::TableResize { .. }
            | ActiveDrag::DragDrop(_)
            | ActiveDrag::Splitter(_)
            | ActiveDrag::Scrollbar(_)
            | ActiveDrag::TextArea(_)
            | ActiveDrag::DocumentView(_)
            | ActiveDrag::Input(_)
            | ActiveDrag::HexArea(_)
    );

    let should_update_hover = matches!(mouse.kind, MouseKind::Down(_) | MouseKind::Up(_))
        || (matches!(mouse.kind, MouseKind::Drag(_)) && has_active_drag);

    let mut hover_dirty = false;
    if should_update_hover {
        hover_dirty = ctx.update_hover(x, y);
    }
    // Notify passive wrappers even when the child owns the click or starts a drag.
    if matches!(mouse.kind, MouseKind::Down(_)) {
        for region in &ctx.mouse_state().mouse_region_hover_chain {
            if let Some(press) = &region.on_hover_press {
                press.emit(());
            }
        }
    }

    if let Some(result) = transition_scroll_wheel(ctx, mouse, x, y) {
        return result;
    }

    // Only a terminal program has a use for the side and extra buttons.
    if matches!(
        mouse.kind,
        MouseKind::Down(button)
            if !matches!(button, MouseButton::Left | MouseButton::Right | MouseButton::Middle)
    ) {
        return ctx.forward_terminal_mouse(mouse) || hover_dirty;
    }

    if let Some(result) = transition_middle_click(ctx, mouse, x, y, hover_dirty) {
        return result;
    }

    if let Some(result) = transition_right_click(ctx, mouse, hover_dirty) {
        return result;
    }

    if !is_down && !is_up {
        return hover_dirty;
    }

    // Any left-button release reaching this point did not complete a click-through region's drag,
    // so skip click-through regions when matching the release against the target below.
    let prev_skip = ctx.tree().skip_click_through();
    if is_up && !prev_skip {
        ctx.tree().set_skip_click_through(true);
    }
    let result = dispatch_left_button_event(ctx, mouse, adjusted_mouse, x, y, hover_dirty);
    if is_up && !prev_skip {
        ctx.tree().set_skip_click_through(prev_skip);
    }
    result
}

fn dispatch_left_button_event<C: Component, T: MouseDispatchCtx<C>>(
    ctx: &mut T,
    mouse: MouseEvent,
    adjusted_mouse: MouseEvent,
    x: u16,
    y: u16,
    hover_dirty: bool,
) -> bool {
    let is_down = matches!(mouse.kind, MouseKind::Down(MouseButton::Left));
    let is_up = matches!(mouse.kind, MouseKind::Up(MouseButton::Left));

    let (hit_before_resolve, scrollbar_target) = transition_hit_test_and_scrollbar(ctx, x, y);

    let hit = hit_before_resolve
        .map(|id| mouse::resolve_left_click_target(ctx.tree(), id, x, y, mouse.mods));

    if is_down
        && !ctx.tree().skip_click_through()
        && let Some(hit_id) = hit
        && let Some(accepts_drag) = match &ctx.tree().node(hit_id).kind {
            NodeKind::MouseRegion(region) if region.enabled && region.click_through => {
                Some(region.accepts_drag_press(MouseButton::Left, mouse.mods))
            }
            _ => None,
        }
    {
        ctx.mouse_state().mouse_region_drag = None;
        if accepts_drag {
            let sub_cell = ctx.mouse_state().sub_cell.get();
            ctx.mouse_state().mouse_region_drag =
                pending_mouse_region_drag(ctx.tree(), hit_id, MouseButton::Left, x, y, sub_cell);
            ctx.mouse_state().pending_click_through = Some(adjusted_mouse);
            return hover_dirty;
        }
        ctx.mouse_state().click_through_left_gesture = true;
        return dispatch_with_click_through_skipped(ctx, adjusted_mouse) || hover_dirty;
    }

    let selection_dirty =
        transition_selection_clear(ctx, is_down, hit_before_resolve, scrollbar_target);

    if is_down {
        // A fresh button-down always begins a new interaction. Drop any in-flight
        // drag so a previous session whose button-up was lost cannot linger and
        // swallow this one (the Drag/Up arms ignore mismatched-button state without
        // clearing it, so the reset has to happen here). Left-drag is established
        // below; right-drag is handled earlier in `transition_right_click`.
        ctx.mouse_state().mouse_region_drag = None;

        // First pass, before the scrollbar/terminal/hit-miss early returns below and
        // before `resolve_left_click_target` (which may move the hit above the
        // draggable region): start from the raw deepest hit (or the scrollbar target)
        // so a drag that begins on those nodes is not lost. The post-resolve pass
        // further down refines this for the common path.
        let drag_start =
            hit_before_resolve.or_else(|| scrollbar_target.as_ref().map(|target| target.id));
        if let Some(start) = drag_start
            && let Some(target) =
                find_ancestor_mouse_region_drag_target(ctx.tree(), start, MouseButton::Left, mouse)
        {
            let sub_cell = ctx.mouse_state().sub_cell.get();
            let drag =
                pending_mouse_region_drag(ctx.tree(), target, MouseButton::Left, x, y, sub_cell);
            ctx.mouse_state().mouse_region_drag = drag;
        }
    }

    let terminal_link_down = is_down && transition_terminal_link_down(ctx, adjusted_mouse);
    if is_down && !terminal_link_down && ctx.forward_terminal_mouse(adjusted_mouse) {
        return true;
    }

    if is_down
        && let Some(target) = scrollbar_target
        && ctx.handle_scrollbar_click(target, x, y)
    {
        return true;
    }

    let Some(hit) = hit else {
        if is_up {
            let state = ctx.mouse_state();
            state.left_down_node = None;
            state.left_down_frame_label = None;
            state.left_down_pos = None;
            state.pending_drag_source = None;
        }
        return selection_dirty || hover_dirty;
    };

    if is_down {
        ctx.mouse_state().left_down_node = Some(hit);
        ctx.mouse_state().left_down_frame_label = None;
    }

    let mut dirty = selection_dirty;
    // Resizing changes geometry without choosing a keyboard input target.
    let acquire_focus = is_down && !matches!(ctx.tree().node(hit).kind, NodeKind::Splitter(_));
    if acquire_focus && ctx.focus_for_node(hit) {
        dirty = true;
    }
    if acquire_focus
        && !ctx.tree().node(hit).is_focusable()
        && let Some(pan_id) = nearest_pan_view(ctx.tree(), hit)
        && ctx.focus_for_node(pan_id)
    {
        dirty = true;
    }

    if is_down {
        ctx.hide_pressed_focus(hit);
        let actions = mouse::gather_hit_actions(ctx.tree(), hit, x, y, mouse.mods);
        ctx.mouse_state().left_down_frame_label =
            actions.frame_label_click.as_ref().map(|click| click.target);
        emit_bubbling_mouse_down(ctx.tree(), hit, adjusted_mouse);
        if terminal_link_down {
            return true;
        }
        // Second pass (common path): refine the drag target from the resolved hit. If
        // nothing is found here the first-pass result is intentionally left in place.
        let drag_target = if mouse_region_has_drag_callbacks(&actions)
            && mouse_region_drag_target_accepts_mods(ctx.tree(), hit, MouseButton::Left, mouse.mods)
        {
            Some(hit)
        } else {
            find_ancestor_mouse_region_drag_target(ctx.tree(), hit, MouseButton::Left, mouse)
        };
        if let Some(target) = drag_target {
            let sub_cell = ctx.mouse_state().sub_cell.get();
            let drag =
                pending_mouse_region_drag(ctx.tree(), target, MouseButton::Left, x, y, sub_cell);
            ctx.mouse_state().mouse_region_drag = drag;
        }
        if let Some(pan_id) = nearest_pan_view(ctx.tree(), hit) {
            ctx.mouse_state().pan_view_drag =
                Some(crate::app::interaction_state::PanViewDragState {
                    node_id: pan_id,
                    last_pos: (x, y),
                    started: false,
                });
        }
        ctx.mouse_state().pending_drag_source = actions.drag_source_grab;
        if let Some(result) = transition_widget_down(
            ctx,
            WidgetDownParams {
                hit,
                mouse,
                adjusted_mouse,
                actions,
                x,
                y,
                hover_dirty,
            },
            &mut dirty,
        ) {
            return result;
        }
    }

    if is_up {
        let actions = mouse::gather_hit_actions(ctx.tree(), hit, x, y, mouse.mods);
        if let Some(result) = transition_widget_up(ctx, hit, mouse, actions, x, y) {
            return result;
        }
    }

    dirty
}

impl<C: Component> MouseDispatchCtx<C> for AppRunner<C> {
    fn adjust_mouse(&mut self, mouse: MouseEvent) -> MouseEvent {
        let (x, y) = self.to_content_coords(mouse.x, mouse.y);
        MouseEvent { x, y, ..mouse }
    }

    fn mouse_state(&mut self) -> &mut crate::app::interaction_state::MouseTrackingState {
        &mut self.mouse
    }

    fn host_cell_size(&self) -> Option<crate::host::PixelSize> {
        self.core.ctx.env().host_cell.get()
    }

    fn drag_state(&mut self) -> &mut crate::app::interaction_state::DragState {
        &mut self.drag
    }

    fn tree(&self) -> &crate::core::node::NodeTree {
        &self.core.tree
    }

    fn tree_mut(&mut self) -> &mut crate::core::node::NodeTree {
        &mut self.core.tree
    }

    fn drag_is_active(&self) -> bool {
        self.drag.is_active()
    }

    fn active_drag(&self) -> ActiveDrag {
        self.drag.active.clone()
    }

    fn reset_command_chord(&mut self) -> bool {
        AppRunner::<C>::reset_command_chord(self)
    }

    fn dispatch_mouse_move(&mut self, mouse: MouseEvent) -> bool {
        AppRunner::<C>::dispatch_mouse_move(self, mouse)
    }

    #[cfg(feature = "terminal")]
    fn sync_terminal_link_hover(&mut self, mouse: MouseEvent) -> bool {
        self.mouse.last_pointer_mods = mouse.mods;
        if matches!(mouse.kind, MouseKind::Drag(_)) && self.mouse.terminal_link_hover.is_none() {
            return false;
        }
        self.revalidate_terminal_link_hover()
    }

    fn update_toast_hover(&mut self, x: u16, y: u16) -> bool {
        if !self.mouse.accept_hover_at(x, y) {
            return false;
        }
        let hovered = crate::overlay::hovered_toast(&self.core.tree, x, y);
        self.core
            .overlay_manager
            .borrow_mut()
            .set_hovered_toast(hovered)
    }

    fn update_hover(&mut self, x: u16, y: u16) -> bool {
        AppRunner::<C>::update_hover(self, x, y)
    }

    fn update_hover_impl(&mut self, x: u16, y: u16, force_recompute: bool) -> bool {
        AppRunner::<C>::update_hover_impl(self, x, y, force_recompute)
    }

    fn dispatch_active_drag(&mut self, x: u16, y: u16) -> Option<bool> {
        AppRunner::<C>::dispatch_active_drag(self, x, y)
    }

    fn handle_drag_release(&mut self, x: u16, y: u16) -> Option<bool> {
        AppRunner::<C>::handle_drag_release(self, x, y)
    }

    fn handle_overlay_click(
        &mut self,
        button: crate::core::event::MouseButton,
        x: u16,
        y: u16,
        mods: crate::core::event::KeyMods,
    ) -> bool {
        AppRunner::<C>::handle_overlay_click(self, button, x, y, mods)
    }

    fn scroll_wheel_multiplier(&self) -> f32 {
        self.core.ctx.env().scroll_multiplier.get().discrete
    }

    fn scroll_wheel_step(&mut self, event: MouseEvent, scroll_ticks: usize) -> bool {
        let fallback_multiplier = self.core.ctx.env().scroll_multiplier.get().discrete;
        crate::app::input::mouse::handle_scroll_wheel_n(
            &mut self.core.tree,
            event,
            scroll_ticks,
            fallback_multiplier,
            Some(&mut self.discrete_scroll_left),
        )
    }

    fn refresh_active_selection_drag_after_scroll(&mut self, x: u16, y: u16) -> bool {
        AppRunner::<C>::refresh_active_selection_drag_at(self, x, y)
    }

    fn forward_terminal_mouse(&mut self, mouse: MouseEvent) -> bool {
        #[cfg(feature = "terminal")]
        {
            self.forward_terminal_mouse(mouse)
        }
        #[cfg(not(feature = "terminal"))]
        {
            let _ = mouse;
            false
        }
    }

    fn forward_terminal_mouse_at(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
    ) -> bool {
        #[cfg(feature = "terminal")]
        {
            self.forward_terminal_mouse_at(hit, mouse)
        }
        #[cfg(not(feature = "terminal"))]
        {
            let _ = (hit, mouse);
            false
        }
    }

    fn handle_right_click_textarea(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
    ) -> bool {
        AppRunner::<C>::handle_right_click_textarea(self, hit, mouse)
    }

    fn pointer_clipboard_actions(
        &self,
    ) -> (
        crate::clipboard::RightClickAction,
        crate::clipboard::PasteSource,
    ) {
        (
            self.clipboard_config.right_click_action,
            self.clipboard_config.middle_click_paste,
        )
    }

    fn focused_node(&self) -> Option<crate::core::node::NodeId> {
        self.focus.focused
    }

    fn paste_into_focused(&mut self, source: crate::clipboard::PasteSource) -> bool {
        // A replay must not read another clipboard, even if this read fails or completes later.
        #[cfg(all(feature = "ui-snapshot-json", not(target_arch = "wasm32")))]
        {
            self.mouse.pointer_paste_requested = true;
        }
        self.paste_from_source(source)
    }

    fn copy_selection(
        &mut self,
        target: crate::clipboard::CopyOnSelect,
        intent: crate::app::input::keyboard::CopyIntent,
        scope: crate::app::input::keyboard::SelectionScope,
    ) -> bool {
        self.copy_active_selection(target, intent, scope)
    }

    #[cfg(feature = "terminal")]
    fn copy_terminal_selection_on_release(
        &mut self,
        id: crate::core::node::NodeId,
        selection: crate::widgets::TerminalSelection,
        lineage: crate::widgets::ScrollbackLineage,
    ) {
        self.copy_terminal_drag_selection(id, selection, lineage);
    }

    fn copy_selection_on_release(&mut self, id: crate::core::node::NodeId) {
        let target = self.clipboard_config.copy_on_mouse_select;
        self.copy_active_selection(
            target,
            crate::app::input::keyboard::CopyIntent::Implicit,
            crate::app::input::keyboard::SelectionScope::Anywhere {
                preferred: Some(id),
            },
        );
    }

    fn selection_owner_for_node(&self, start: crate::core::node::NodeId) -> Option<SelectionOwner> {
        use crate::app::runner::events::SelectionOwner as RunnerSelectionOwner;

        AppRunner::<C>::selection_owner_for_node(self, start).map(|owner| match owner {
            RunnerSelectionOwner::Node(id) => SelectionOwner::Node(id),
            RunnerSelectionOwner::DocumentShared {
                scroll_view_id,
                shared_selection_id,
            } => SelectionOwner::DocumentShared {
                scroll_view_id,
                shared_selection_id,
            },
        })
    }

    fn clear_selectable_widget_selections(&mut self, keep: Option<SelectionOwner>) -> bool {
        use crate::app::runner::events::SelectionOwner as RunnerSelectionOwner;

        let keep = keep.map(|owner| match owner {
            SelectionOwner::Node(id) => RunnerSelectionOwner::Node(id),
            SelectionOwner::DocumentShared {
                scroll_view_id,
                shared_selection_id,
            } => RunnerSelectionOwner::DocumentShared {
                scroll_view_id,
                shared_selection_id,
            },
        });
        AppRunner::<C>::clear_selectable_widget_selections(self, keep)
    }

    fn focus_for_node(&mut self, id: crate::core::node::NodeId) -> bool {
        AppRunner::<C>::focus_for_node(self, id)
    }

    fn hide_pressed_focus(&mut self, hit: crate::core::node::NodeId) {
        AppRunner::<C>::hide_pressed_focus(self, hit);
    }

    fn notify_focus_change(&mut self) {
        AppRunner::<C>::notify_focus_change(self);
    }

    fn handle_scrollbar_click(
        &mut self,
        target: crate::core::node::ScrollbarTarget,
        x: u16,
        y: u16,
    ) -> bool {
        AppRunner::<C>::handle_scrollbar_click(self, target, x, y)
    }

    fn handle_slider_click(
        &mut self,
        hit: crate::core::node::NodeId,
        change: crate::app::input::mouse::SliderChange,
        x: u16,
        y: u16,
    ) -> bool {
        AppRunner::<C>::handle_slider_click(self, hit, change, x, y)
    }

    fn handle_progress_click(&mut self, change: crate::app::input::mouse::ProgressChange) -> bool {
        AppRunner::<C>::handle_progress_click(self, change)
    }

    fn handle_draggable_tab_bar_click(
        &mut self,
        action: crate::app::input::mouse::DraggableTabBarAction,
        x: u16,
        y: u16,
        dirty: bool,
    ) -> bool {
        AppRunner::<C>::handle_draggable_tab_bar_click(self, action, x, y, dirty)
    }

    fn handle_splitter_click(
        &mut self,
        grab: crate::app::input::mouse::SplitterGrab,
        x: u16,
        y: u16,
    ) -> bool {
        AppRunner::<C>::handle_splitter_click(self, grab, x, y)
    }

    fn handle_list_click(
        &mut self,
        hit: crate::core::node::NodeId,
        select: crate::app::input::mouse::ListSelect,
        x: u16,
        y: u16,
    ) -> bool {
        AppRunner::<C>::handle_list_click(self, hit, select, x, y)
    }

    fn handle_table_click(
        &mut self,
        hit: crate::core::node::NodeId,
        select: crate::app::input::mouse::TableSelect,
        x: u16,
        y: u16,
    ) -> bool {
        AppRunner::<C>::handle_table_click(self, hit, select, x, y)
    }

    fn handle_terminal_click(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
        x: u16,
        y: u16,
        hover_dirty: bool,
    ) -> bool {
        #[cfg(feature = "terminal")]
        {
            AppRunner::<C>::handle_terminal_click(self, hit, mouse, x, y, hover_dirty)
        }
        #[cfg(not(feature = "terminal"))]
        {
            let _ = (hit, mouse, x, y, hover_dirty);
            false
        }
    }

    fn handle_textarea_click(
        &mut self,
        change: crate::app::input::mouse::TextAreaChange,
        x: u16,
        y: u16,
    ) -> bool {
        AppRunner::<C>::handle_textarea_click(self, change, x, y)
    }

    fn handle_document_view_click(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
        x: u16,
        y: u16,
    ) -> (bool, bool) {
        AppRunner::<C>::handle_document_view_click(self, hit, mouse, x, y)
    }

    fn handle_input_click(&mut self, hit: crate::core::node::NodeId, x: u16, y: u16) -> bool {
        AppRunner::<C>::handle_input_click(self, hit, x, y)
    }

    fn handle_hex_area_click(
        &mut self,
        hit: crate::core::node::NodeId,
        mouse: MouseEvent,
        x: u16,
        y: u16,
    ) -> bool {
        AppRunner::<C>::handle_hex_area_click(self, hit, mouse, x, y)
    }

    fn handle_tabs_click(&mut self, change: crate::app::input::mouse::TabsChange) -> bool {
        AppRunner::<C>::handle_tabs_click(self, change)
    }

    fn handle_checkbox_click(&mut self, toggle: crate::app::input::mouse::CheckboxToggle) -> bool {
        AppRunner::<C>::handle_checkbox_click(self, toggle)
    }

    fn handle_document_click(&mut self, click: crate::app::input::mouse::DocumentClick) -> bool {
        AppRunner::<C>::handle_document_click_event(self, click)
    }

    fn handle_graph_node_click(&mut self, click: crate::app::input::mouse::GraphNodeClick) -> bool {
        AppRunner::<C>::handle_graph_node_click(self, click)
    }

    fn handle_sequence_item_click(
        &mut self,
        click: crate::app::input::mouse::SequenceItemClick,
    ) -> bool {
        AppRunner::<C>::handle_sequence_item_click(self, click)
    }

    fn handle_flowchart_item_click(
        &mut self,
        click: crate::app::input::mouse::FlowchartItemClick,
    ) -> bool {
        AppRunner::<C>::handle_flowchart_item_click(self, click)
    }

    fn handle_fallback_click(
        &mut self,
        cb: crate::callback::Callback<MouseEvent>,
        mouse: MouseEvent,
    ) -> bool {
        AppRunner::<C>::handle_fallback_on_click(self, cb, mouse)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod context_menu_tests;
