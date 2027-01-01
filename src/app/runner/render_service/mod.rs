#[cfg(any(feature = "devtools", feature = "profiling-tracing"))]
use web_time::Instant;

use crate::render::buffer::Cell;
use crate::render::layout::Position;
use std::cell::Cell as StdCell;
use std::collections::HashSet;
#[cfg(feature = "profiling-tracing")]
use tracing::trace_span;

use crate::Result;
use crate::core::component::Component;
use crate::core::node::{NodeId, NodeKind};
use crate::host::{PixelSize, PresentOutcome, PresentationFrame};
use crate::layout::drag_source_layout_hint::DragSourceLayoutScope;
use crate::layout::measure::min_size_constrained;
use crate::render::RenderContext;
use crate::render::common::caret_occluded;
use crate::render::image_target::ImageTarget;
use crate::render::renderers::input_cursor_position;
#[cfg(feature = "terminal")]
use crate::render::renderers::terminal_cursor_position;
use crate::render::tree::render_whole_then;
use crate::style::{Rect, ThemeRole};
use crate::widgets::DragPreview;

use crate::app::focus_service;
use crate::app::input::{focus, scrollbar};

use super::{
    ActiveDrag, AppRunner, DirtyLevel, DirtyTracker, messages::Intake,
    scroll_optimize::capture_scroll_frames,
};

mod row_damage;
#[cfg(all(test, feature = "terminal"))]
mod terminal_damage_tests;

#[cfg(feature = "devtools")]
mod devtools;
mod host_screen;
mod incremental_scroll;
#[cfg(not(target_arch = "wasm32"))]
mod inline;
mod screen;
#[cfg(not(target_arch = "wasm32"))]
mod terminal_screen;

pub(crate) use host_screen::HostScreen;
pub(crate) use screen::Screen;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawMode {
    Full,
    LayoutOnly,
    PaintOnly,
}

pub(super) const RENDER_STABILITY_MAX_PASSES: usize = 4;

#[derive(Clone, Copy, Debug)]
pub(super) struct ActiveTextAreaDragSnapshot {
    id: NodeId,
    cursor: usize,
    anchor: Option<usize>,
    scroll_offset: usize,
    scroll_override: Option<usize>,
    h_scroll_offset: usize,
    h_scroll_override: Option<usize>,
}

impl<C: Component> AppRunner<C> {
    /// Drain a pending focus request from the runtime env and apply it to
    /// `self.focus`. Returns `true` if a request was consumed.
    ///
    /// Called after closed overlays restore focus and before ordinary focus restoration so that a
    /// request issued from a freshly-mounted component's `init()` lands on the
    /// same frame — without it, `restore_focus` would fall back to "first
    /// focusable" for one frame before the request is honored on the next tick.
    pub(super) fn apply_pending_focus_request(&mut self) -> bool {
        let Some(request) = self.core.ctx.take_focus_request() else {
            return false;
        };
        self.core.tree.hidden_focus = None;
        crate::app::focus_service::apply_focus_request(
            &self.core.tree,
            &mut self.focus.refs(),
            request,
        );
        true
    }

    pub(super) fn drag_layout_collapse_scope(&self) -> DragSourceLayoutScope {
        let key = match &self.drag.active {
            ActiveDrag::DragDrop(d)
                if d.preview.uses_source_slot() && self.core.tree.is_valid(d.source_id) =>
            {
                self.core.tree.node(d.source_id).key.clone()
            }
            _ => None,
        };
        DragSourceLayoutScope::enter(key)
    }

    /// Process what rendering sent, which was queued after `queued` messages. What other threads
    /// sent waits for the next pass: the frame does not.
    fn drain_render_time_messages(&mut self, queued: u64) -> Result<DirtyLevel> {
        let sent = self.messages_queued_through();
        let through = if sent > queued {
            sent
        } else {
            self.messages_taken
        };
        let mut dirty = DirtyTracker::default();
        self.process_messages_in_time(&mut dirty, Intake::Through(through))?;
        Ok(dirty.level())
    }

    pub(super) fn render_element_until_scroll_stable(&mut self, bounds: Rect) -> Result<()> {
        self.render_stability_pending = false;
        let text_area_drag_snapshot = self.active_text_area_drag_snapshot();
        for _pass in 0..RENDER_STABILITY_MAX_PASSES {
            let scroll_generations = self.core.scroll.view_generations();
            let queued = self.messages_queued_through();
            #[cfg(feature = "image")]
            let image_measure_epoch = crate::widgets::internal::image_measure_invalidation_epoch();
            self.core.render_element(
                bounds,
                self.focus.focused,
                self.focus.focused_key.as_ref(),
                self.mouse.hovered,
            );

            let render_time_dirty = self.drain_render_time_messages(queued)?;
            let needs_state_rerender =
                matches!(render_time_dirty, DirtyLevel::LayoutOnly | DirtyLevel::Full);
            // A scroll-generation change only affects view output when some
            // view() actually reads the data that moved (full TextArea metrics
            // vs. scrollbar visibility only); otherwise another pass would
            // rebuild an identical tree.
            let scroll_stable = !self
                .core
                .scroll
                .view_dependencies_stale(&scroll_generations);
            #[cfg(feature = "image")]
            let image_measure_stable =
                image_measure_epoch == crate::widgets::internal::image_measure_invalidation_epoch();
            #[cfg(not(feature = "image"))]
            let image_measure_stable = true;
            if scroll_stable && image_measure_stable && !needs_state_rerender {
                break;
            }

            if _pass + 1 == RENDER_STABILITY_MAX_PASSES {
                // The last drain may have changed state after the final view.
                // Keep work bounded, but rebuild on the next paced frame.
                self.render_stability_pending = true;
                #[cfg(debug_assertions)]
                crate::debug::internal_log!(
                    "[tui-lipan] render stability cap reached: scroll_stable={} render_time_dirty={:?}",
                    scroll_stable,
                    render_time_dirty,
                );
            }
        }
        self.restore_active_text_area_drag_snapshot(text_area_drag_snapshot);
        Ok(())
    }

    fn seed_dnd_snapshot_cells_from_last_frame_if_needed(&self) {
        let anchor = match &self.drag.active {
            ActiveDrag::DragDrop(drag) => {
                if !matches!(drag.preview, DragPreview::SourceSnapshot) {
                    return;
                }
                drag.preview_snapshot_anchor
            }
            ActiveDrag::DraggableTabBar(drag) => {
                if !drag.started {
                    return;
                }
                drag.preview_snapshot_anchor
            }
            _ => return,
        };
        if self.dnd_snapshot_cells.borrow().is_some() {
            return;
        }
        let Some(anchor) = anchor else {
            return;
        };
        if anchor.is_empty() {
            return;
        }
        let Some(prev) = self.presentation.frame.as_ref() else {
            return;
        };
        let src_rect = crate::render::layout::Rect::new(
            anchor.x.max(0) as u16,
            anchor.y.max(0) as u16,
            anchor.w,
            anchor.h,
        );
        if src_rect.width == 0 || src_rect.height == 0 {
            return;
        }
        let mut cells: Vec<Cell> =
            Vec::with_capacity((src_rect.width as usize) * (src_rect.height as usize));
        let area = prev.area();
        for dy in 0..src_rect.height {
            for dx in 0..src_rect.width {
                let sx = src_rect.x + dx;
                let sy = src_rect.y + dy;
                let cell = if sx < area.width && sy < area.height {
                    prev.detached_cell(sx, sy).unwrap_or_default()
                } else {
                    Cell::default()
                };
                cells.push(cell);
            }
        }
        *self.dnd_snapshot_cells.borrow_mut() = Some((src_rect.width, src_rect.height, cells));
    }

    pub(super) fn active_text_area_drag_snapshot(&self) -> Option<ActiveTextAreaDragSnapshot> {
        let ActiveDrag::TextArea(drag) = &self.drag.active else {
            return None;
        };
        let id = drag.id;
        if !self.core.tree.is_valid(id) {
            return None;
        }

        let NodeKind::TextArea(text_area) = &self.core.tree.node(id).kind else {
            return None;
        };

        Some(ActiveTextAreaDragSnapshot {
            id,
            cursor: text_area.cursor,
            anchor: text_area.anchor,
            scroll_offset: text_area.scroll_offset,
            scroll_override: text_area.scroll_override,
            h_scroll_offset: text_area.h_scroll_offset,
            h_scroll_override: text_area.h_scroll_override,
        })
    }

    pub(super) fn restore_active_text_area_drag_snapshot(
        &mut self,
        snapshot: Option<ActiveTextAreaDragSnapshot>,
    ) {
        let Some(snapshot) = snapshot else {
            return;
        };
        let ActiveDrag::TextArea(drag) = &self.drag.active else {
            return;
        };
        if drag.id != snapshot.id || !self.core.tree.is_valid(snapshot.id) {
            return;
        }

        let NodeKind::TextArea(text_area) = &mut self.core.tree.node_mut(snapshot.id).kind else {
            return;
        };

        let max_scroll_offset = text_area
            .visual_lines_count
            .saturating_sub(text_area.geometry.content_viewport_h(false) as usize);
        let max_h_scroll_offset = text_area
            .max_line_width
            .saturating_sub(text_area.geometry.content_width);
        let max_cursor = text_area.value.len();

        text_area.cursor = snapshot.cursor.min(max_cursor);
        text_area.anchor = snapshot.anchor.map(|anchor| anchor.min(max_cursor));
        text_area.uncontrolled.update_reconciled_cursor(
            text_area.value.as_ref(),
            text_area.cursor,
            text_area.anchor,
        );
        text_area.scroll_offset = snapshot.scroll_offset.min(max_scroll_offset);
        text_area.scroll_override = snapshot
            .scroll_override
            .map(|offset| offset.min(max_scroll_offset));
        text_area.h_scroll_offset = snapshot.h_scroll_offset.min(max_h_scroll_offset);
        text_area.h_scroll_override = snapshot
            .h_scroll_override
            .map(|offset| offset.min(max_h_scroll_offset));
    }

    pub(super) fn preserved_caret_node(&self) -> Option<NodeId> {
        crate::app::caret::preserved_caret_node(
            &self.core.tree,
            self.focus.focused,
            &self.focus.focus_stack,
        )
    }

    pub(super) fn incremental_cursor_position(&self) -> Option<Position> {
        let id = crate::app::caret::caret_owner_node(
            &self.core.tree,
            self.focus.focused,
            self.preserved_caret_node(),
        )?;
        let position = self.focused_cursor_position(id)?;
        // This path places the caret without running the renderers, so the occlusion check they do
        // has to happen here too - a layer drawn over the focused widget still owns the cell.
        (!caret_occluded(&self.core.tree, id, position)).then_some(position)
    }

    /// Whether a blinking caret is in its lit phase. It is always lit while the window is not
    /// focused, so the host can outline it, and while an input method composes at it.
    pub(super) fn caret_blink_lit(&self) -> bool {
        !self.focus.window_focused
            || self.animation.blink_visible
            || self.focused_preedit().is_some()
    }

    /// The focused widget's caret shape and color, for the cursor trail.
    /// The cell text is entered at, whether the caret shows just now or not.
    pub(super) fn caret_area(&self) -> Option<Rect> {
        let mut position = self
            .focus
            .window_focused
            .then(|| self.incremental_cursor_position())
            .flatten()?;
        // While an input method composes, its candidates open at its own cursor.
        if let Some(columns) = self.focused_preedit().and_then(|p| p.cursor_columns()) {
            let right = self.core.ctx.viewport().w.saturating_sub(1);
            position.x = position.x.saturating_add(columns).min(right);
        }
        Some(Rect {
            x: i16::try_from(position.x).ok()?,
            y: i16::try_from(position.y).ok()?,
            w: 1,
            h: 1,
        })
    }

    fn caret_look(&self) -> crate::app::cursor_trail::CaretLook {
        crate::app::caret::focused_caret(&self.core.tree, self.focus.focused, None)
            .map(|caret| crate::app::cursor_trail::CaretLook {
                shape: caret.shape,
                color: caret.color,
            })
            .unwrap_or_default()
    }

    /// The focused widget (by key when it has one, so a rebuilt node is still the same widget),
    /// where it paints - its layout rectangle moved by the render-only
    /// offsets of `Animated` wrappers, with any overlay slide settled - and its size, so the trail can tell a
    /// caret that jumped from one its widget carried or reflowed.
    pub(in crate::app::runner) fn caret_owner(
        &self,
    ) -> Option<crate::app::cursor_trail::CaretOwner> {
        let id = self
            .focus
            .focused
            .filter(|&id| self.core.tree.is_valid(id))?;
        let tree = &self.core.tree;
        let rect = tree.node(id).rect;
        let (dx, dy) = crate::render::tree::node_resting_paint_offset(tree, id).cells();
        let (rest_x, rest_y) = self.caret_rest_offset();
        Some(crate::app::cursor_trail::CaretOwner {
            id: crate::app::cursor_trail::CaretOwnerId::of(id, tree.node(id).key.as_ref()),
            origin: (
                i32::from(rect.x) + dx + rest_x,
                i32::from(rect.y) + dy + rest_y,
            ),
            size: (rect.w, rect.h),
            grid: caret_grid(tree, id),
        })
    }

    /// How far the focused widget still has to travel with the `Animated` wrappers above it that
    /// declare a [`caret_rest_offset`](crate::widgets::Animated::caret_rest_offset).
    fn caret_rest_offset(&self) -> (i32, i32) {
        let tree = &self.core.tree;
        let mut offset = (0, 0);
        let mut current = self.focus.focused;
        while let Some(id) = current.filter(|&id| tree.is_valid(id)) {
            if let crate::core::node::NodeKind::Animated(animated) = &tree.node(id).kind {
                offset.0 += i32::from(animated.caret_rest_offset.0);
                offset.1 += i32::from(animated.caret_rest_offset.1);
            }
            if id == tree.root {
                break;
            }
            current = tree.node(id).parent;
        }
        offset
    }

    /// Apply a [`Context::skip_cursor_trail`](crate::Context::skip_cursor_trail) before the next
    /// caret is observed.
    fn take_cursor_trail_skip(&mut self) {
        if self.core.ctx.env().cursor_trail_skip.replace(false) {
            self.cursor_trail.skip_next_move();
        }
    }

    /// Hand the caret a presented frame left on the host to the cursor trail.
    pub(super) fn observe_cursor_trail(&mut self, position: Option<Position>) {
        if self.surface.is_inline() {
            return;
        }
        self.take_cursor_trail_skip();
        let env = self.core.ctx.env();
        let (config, now) = (env.cursor_trail.get(), env.now());
        let look = self.caret_look();
        self.cursor_trail.set_cell_size(self.known_cell_size());
        let owner = self.caret_owner();
        let position = position.map(|position| rest_at(position, self.caret_rest_offset()));
        self.cursor_trail
            .observe(config, position, owner, look, now);
    }

    /// The host's cell size, where it is known.
    fn known_cell_size(&self) -> Option<(u16, u16)> {
        match self.core.ctx.env().host_cell.get() {
            Some(cell) => Some((
                u16::try_from(cell.width).ok()?,
                u16::try_from(cell.height).ok()?,
            )),
            None => host_cell_size(),
        }
    }

    /// Take the trail state out of the runner for the length of a draw, so the paint inside the
    /// frame can watch the caret the tree just placed and draw the trail over it in that frame.
    fn begin_trail_pass(&mut self) -> TrailPass {
        self.take_cursor_trail_skip();
        self.cursor_trail.set_cell_size(self.known_cell_size());
        let env = self.core.ctx.env();
        TrailPass {
            config: env.cursor_trail.get(),
            now: env.now(),
            host: self.cursor_trail_host_colors(),
            look: self.caret_look(),
            owner: self.caret_owner(),
            rest: self.caret_rest_offset(),
            enabled: !self.surface.is_inline(),
            state: std::mem::take(&mut self.cursor_trail),
            painted: None,
            ran: false,
        }
    }

    /// Put the trail state back. A draw that never reached the full paint (the incremental
    /// scroll path) still reports where it left the caret.
    fn finish_trail_pass(&mut self, pass: TrailPass, caret: Option<Position>) {
        let TrailPass {
            state,
            painted,
            ran,
            now,
            ..
        } = pass;
        self.cursor_trail = state;
        if ran {
            self.cursor_trail.record_full_draw(painted, now);
        } else {
            self.observe_cursor_trail(caret);
        }
    }

    /// What the host terminal reported about its colors, which a trail blends against.
    fn cursor_trail_host_colors(&self) -> Option<crate::style::HostTerminalColors> {
        self.core.ctx.env().host_terminal_colors.get()
    }

    /// Whether a fast path that patches the host from the retained frame must stand down: the
    /// host shows trail cells only a full draw paints and clears.
    pub(super) fn cursor_trail_requires_full_draw(&self) -> bool {
        self.cursor_trail.requires_full_draw()
    }

    /// Where the focused widget's caret sits, read from widget state rather than from a paint.
    fn focused_cursor_position(&self, id: NodeId) -> Option<Position> {
        if !self.core.tree.is_valid(id) {
            return None;
        }

        let node = self.core.tree.node(id);
        let scroll_clip = crate::render::tree::scroll_view_clip_rect(
            &self.core.tree,
            node.parent,
            crate::render::layout::Rect::new(0, 0, 0, 0),
        );

        match &node.kind {
            NodeKind::Input(input) => {
                if input.disabled || input.read_only {
                    return None;
                }
                input_cursor_position(
                    &input.value,
                    input.cursor,
                    input.anchor,
                    crate::render::renderers::text_area::InputCursorDecor {
                        prefix: input.prefix.as_deref(),
                        suffix: input.suffix.as_deref(),
                        truncate_head: input.truncate_head,
                        mask: input.mask,
                    },
                    crate::render::renderers::text_area::InputCursorLayout {
                        content: input.geometry(node.rect).content,
                        clip_rect: scroll_clip,
                    },
                )
            }
            NodeKind::TextArea(text_area) => {
                if text_area.disabled || !text_area.draws_caret() {
                    return None;
                }
                (text_area.dispatch.cursor_position)(&self.core.tree, id, text_area, scroll_clip)
            }
            #[cfg(feature = "terminal")]
            NodeKind::Terminal(terminal) => {
                if !terminal.shows_caret() {
                    return None;
                }
                terminal_cursor_position(
                    terminal,
                    node.rect,
                    scroll_clip,
                    self.core
                        .tree
                        .parent_frame_integrated_v_edge(id)
                        .unwrap_or(false),
                )
            }
            _ => None,
        }
    }

    /// After keyboard- or programmatic-driven list/table selection changes, ignore pointer
    /// position for `item_hover_style` until the mouse moves again. Pointer row clicks opt out
    /// via `MouseTrackingState::pointer_driven_item_hover_selection`.
    /// Also suppresses hover for newly-appearing nodes (e.g. a modal just opened) so the
    /// hover style is never applied based on stale pointer position - only after the mouse
    /// actually moves.
    /// `Tree` is covered indirectly: it renders a `List`, which is tracked here by `NodeId`.
    fn sync_pointer_item_hover_suppression(&mut self) {
        let tree = &self.core.tree;
        let mut list_ids = HashSet::new();
        let mut table_ids = HashSet::new();

        for node in tree.iter() {
            match &node.kind {
                NodeKind::List(list)
                    if list
                        .item_hover_style
                        .resolves_non_empty(node.active_theme(), ThemeRole::ItemHover) =>
                {
                    list_ids.insert(node.id);
                    match self.last_seen_list_selection.insert(node.id, list.selected) {
                        None => {
                            // Newly appeared node (e.g. modal just opened) - suppress until
                            // the mouse actually moves.
                            self.mouse.suppress_pointer_item_hover_nodes.insert(node.id);
                        }
                        Some(prev)
                            if prev != list.selected
                                && !self
                                    .mouse
                                    .pointer_driven_item_hover_selection
                                    .contains(&node.id) =>
                        {
                            self.mouse.suppress_pointer_item_hover_nodes.insert(node.id);
                        }
                        _ => {}
                    }
                }
                NodeKind::Table(table)
                    if table
                        .item_hover_style
                        .resolves_non_empty(node.active_theme(), ThemeRole::ItemHover) =>
                {
                    table_ids.insert(node.id);
                    match self
                        .last_seen_table_selection
                        .insert(node.id, table.selected)
                    {
                        None => {
                            self.mouse.suppress_pointer_item_hover_nodes.insert(node.id);
                        }
                        Some(prev)
                            if prev != table.selected
                                && !self
                                    .mouse
                                    .pointer_driven_item_hover_selection
                                    .contains(&node.id) =>
                        {
                            self.mouse.suppress_pointer_item_hover_nodes.insert(node.id);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        self.last_seen_list_selection
            .retain(|id, _| list_ids.contains(id));
        self.last_seen_table_selection
            .retain(|id, _| table_ids.contains(id));
        self.mouse.pointer_driven_item_hover_selection.clear();
    }

    pub(super) fn render<S: Screen>(&mut self, screen: &mut S) -> Result<()> {
        #[cfg(feature = "profiling-tracing")]
        let _render_span = {
            let root = self.core.root_component_name();
            trace_span!("app.render_full", root = root).entered()
        };

        #[cfg(feature = "devtools")]
        let total_start = Instant::now();

        if self.surface.is_transcript() && self.surface.inline.transcript_reset_pending {
            return screen.draw_expanded_transcript(self);
        }

        let size = screen.size()?;

        let mut bounds = self.content_bounds(size.width, size.height);
        let mut overlay_bounds = self.overlay_bounds(size.width, size.height);
        self.sync_runtime_overlay_bounds(size.width, size.height);

        #[cfg(feature = "devtools")]
        self.install_devtools_overlay();

        #[cfg(feature = "devtools")]
        {
            let enabled = self.devtools_config.metrics
                && self.devtools_state.borrow().visible
                && !self.devtools_metrics_suppressed;
            crate::core::nested::set_frame_diagnostics_enabled(enabled);
        }

        #[cfg(feature = "devtools")]
        let reconcile_start = Instant::now();
        #[cfg(feature = "profiling-tracing")]
        let _reconcile_span = trace_span!("app.reconcile_full").entered();
        let drag_scope = self.drag_layout_collapse_scope();
        let reconcile_result = self.render_element_until_scroll_stable(bounds);
        drop(drag_scope);
        reconcile_result?;

        // Auto-height inline viewports follow the content (and temporarily
        // expand for open popovers): re-measure after reconcile and
        // re-reconcile at the settled bounds. Capped in case a view keeps
        // changing its natural height in response to the viewport.
        for _ in 0..RENDER_STABILITY_MAX_PASSES {
            let Some((new_bounds, new_overlay_bounds)) =
                screen.sync_inline_height(self, bounds, overlay_bounds)?
            else {
                break;
            };
            bounds = new_bounds;
            overlay_bounds = new_overlay_bounds;
            let drag_scope = self.drag_layout_collapse_scope();
            let reconcile_result = self.render_element_until_scroll_stable(bounds);
            drop(drag_scope);
            reconcile_result?;
        }

        self.clear_dirty_scopes();
        #[cfg(feature = "devtools")]
        let reconcile_duration = reconcile_start.elapsed();
        #[cfg(feature = "profiling-tracing")]
        drop(_reconcile_span);

        let draw_duration = self.finalize_after_reconcile(screen, DrawMode::Full)?;
        #[cfg(feature = "devtools")]
        self.record_devtools_frame_metrics(
            DrawMode::Full,
            total_start.elapsed(),
            reconcile_duration,
            draw_duration,
        );
        #[cfg(not(feature = "devtools"))]
        let _ = draw_duration;
        Ok(())
    }

    pub(super) fn render_layout_only<S: Screen>(&mut self, screen: &mut S) -> Result<()> {
        if self.surface.is_transcript() && self.surface.inline.transcript_reset_pending {
            return screen.draw_expanded_transcript(self);
        }

        #[cfg(feature = "devtools")]
        let total_start = Instant::now();

        #[cfg(feature = "profiling-tracing")]
        let _render_span = trace_span!("app.render_layout_only").entered();

        let size = screen.size()?;

        let bounds = self.content_bounds(size.width, size.height);
        let overlay_bounds = self.overlay_bounds(size.width, size.height);
        self.sync_runtime_overlay_bounds(size.width, size.height);

        #[cfg(feature = "devtools")]
        self.install_devtools_overlay();

        #[cfg(feature = "devtools")]
        {
            let enabled = self.devtools_config.metrics
                && self.devtools_state.borrow().visible
                && !self.devtools_metrics_suppressed;
            crate::core::nested::set_frame_diagnostics_enabled(enabled);
        }

        #[cfg(feature = "devtools")]
        let reconcile_start = Instant::now();
        if !self.reconcile_scoped_layout(bounds)? {
            return self.render(screen);
        }

        // A layout-only frame can still change the content's natural height
        // (e.g. a list gaining rows). When the auto inline height moves, fall
        // back to a full render so the tree is reconciled at the new bounds.
        if screen
            .sync_inline_height(self, bounds, overlay_bounds)?
            .is_some()
        {
            crate::debug::internal_log!(
                "[tui-lipan] layout-only fallback: inline auto height moved"
            );
            return self.render(screen);
        }
        #[cfg(feature = "devtools")]
        let reconcile_duration = reconcile_start.elapsed();

        let draw_duration = self.finalize_after_reconcile(screen, DrawMode::LayoutOnly)?;
        #[cfg(feature = "devtools")]
        self.record_devtools_frame_metrics(
            DrawMode::LayoutOnly,
            total_start.elapsed(),
            reconcile_duration,
            draw_duration,
        );
        #[cfg(not(feature = "devtools"))]
        let _ = draw_duration;
        Ok(())
    }

    /// Reconcile cached views for a scoped refresh. A stale dependency or a
    /// missing scope leaves the caller responsible for rebuilding from the root.
    pub(super) fn reconcile_scoped_layout(&mut self, bounds: Rect) -> Result<bool> {
        let scopes = self.take_dirty_scopes();
        if !scopes.is_empty()
            && !self
                .core
                .refresh_cached_scopes(&scopes, bounds, self.mouse.hovered)
        {
            crate::debug::internal_log!(
                "[tui-lipan] layout-only fallback: refresh_cached_scopes failed for {:?}",
                scopes
            );
            return Ok(false);
        }

        let drag_scope = self.drag_layout_collapse_scope();
        let text_area_drag_snapshot = self.active_text_area_drag_snapshot();
        let needs_full_render = (|| -> Result<bool> {
            for pass in 0..RENDER_STABILITY_MAX_PASSES {
                let scroll_generations = self.core.scroll.view_generations();
                let queued = self.messages_queued_through();
                #[cfg(feature = "image")]
                let image_measure_epoch =
                    crate::widgets::internal::image_measure_invalidation_epoch();
                let ok = self.core.reconcile_cached_element(
                    bounds,
                    self.focus.focused,
                    self.focus.focused_key.as_ref(),
                    self.mouse.hovered,
                );
                if !ok {
                    crate::debug::internal_log!(
                        "[tui-lipan] layout-only fallback: reconcile_cached_element failed"
                    );
                    return Ok(true);
                }
                #[cfg(feature = "image")]
                if image_measure_epoch
                    != crate::widgets::internal::image_measure_invalidation_epoch()
                {
                    return Ok(true);
                }

                let render_time_dirty = self.drain_render_time_messages(queued)?;
                // Fall back to a full render only when a view() reads scroll
                // data that actually moved (full TextArea metrics vs. rare
                // scrollbar-visibility flips): cached views are stale then.
                // Otherwise the reconcile above already applied the change.
                if self
                    .core
                    .scroll
                    .view_dependencies_stale(&scroll_generations)
                {
                    crate::debug::internal_log!(
                        "[tui-lipan] layout-only fallback: scroll generation changed"
                    );
                    return Ok(true);
                }

                match render_time_dirty {
                    DirtyLevel::Full => {
                        crate::debug::internal_log!(
                            "[tui-lipan] layout-only fallback: render-time message was Full"
                        );
                        return Ok(true);
                    }
                    DirtyLevel::LayoutOnly => {
                        let scopes = self.take_dirty_scopes();
                        if !scopes.is_empty()
                            && !self
                                .core
                                .refresh_cached_scopes(&scopes, bounds, self.mouse.hovered)
                        {
                            crate::debug::internal_log!(
                                "[tui-lipan] layout-only fallback: render-time refresh_cached_scopes failed for {:?}",
                                scopes
                            );
                            return Ok(true);
                        }
                    }
                    DirtyLevel::PaintOnly | DirtyLevel::DamagePaintOnly | DirtyLevel::None => {
                        return Ok(false);
                    }
                    #[cfg(feature = "terminal")]
                    DirtyLevel::TerminalPaintOnly | DirtyLevel::TerminalGraphicsOnly => {
                        return Ok(false);
                    }
                    #[cfg(feature = "image")]
                    DirtyLevel::ImageFramesOnly => return Ok(false),
                    DirtyLevel::SurfaceMotionOnly => return Ok(false),
                }

                if pass + 1 == RENDER_STABILITY_MAX_PASSES {
                    #[cfg(debug_assertions)]
                    crate::debug::internal_log!(
                        "[tui-lipan] layout render stability cap reached: render_time_dirty={:?}",
                        render_time_dirty,
                    );
                    return Ok(true);
                }
            }

            Ok(true)
        })();
        drop(drag_scope);
        let needs_full_render = needs_full_render?;
        self.restore_active_text_area_drag_snapshot(text_area_drag_snapshot);
        Ok(!needs_full_render)
    }

    fn finalize_after_reconcile<S: Screen>(
        &mut self,
        screen: &mut S,
        draw_mode: DrawMode,
    ) -> Result<std::time::Duration> {
        self.settle_after_reconcile();
        self.rebuild_views_for_settled_focus()?;
        self.core.commit_checked(self.core.ctx.viewport())?;
        let draw_duration = if self.skip_draw {
            std::time::Duration::ZERO
        } else {
            self.draw_current_tree(screen, draw_mode)?
        };
        screen.sync_mouse_motion(self)?;
        self.core.finish_layout_frame();
        Ok(draw_duration)
    }

    /// Rebuild the views that asked where focus is when settling moved it, so the frame shows the
    /// focus that input now goes to. Focus moved by input is resolved before the views run, so
    /// ordinary frames skip this; a focus request from a handler or a removed focused node does not.
    fn rebuild_views_for_settled_focus(&mut self) -> Result<()> {
        for _ in 0..RENDER_STABILITY_MAX_PASSES {
            if !self.core.views_read_stale_focus() {
                break;
            }
            let bounds = self.core.ctx.viewport();
            let drag_scope = self.drag_layout_collapse_scope();
            let reconciled = self.render_element_until_scroll_stable(bounds);
            drop(drag_scope);
            reconciled?;
            self.settle_after_reconcile();
        }
        Ok(())
    }

    /// Bring focus, hover, drags and the caches that follow the tree up to date with a tree just
    /// reconciled, before it is drawn.
    pub(super) fn settle_after_reconcile(&mut self) {
        self.sync_runtime_keymap_config();
        #[cfg(feature = "image")]
        self.refresh_image_layout_suspension();
        if let ActiveDrag::Scrollbar(drag) = &self.drag.active {
            let mut drag = drag.clone();
            if !self.core.tree.is_valid(drag.id)
                && scrollbar::rebind_drag_to_key(&self.core.tree, &mut drag)
            {
                self.drag.active = ActiveDrag::Scrollbar(drag.clone());
            }

            if self.core.tree.is_valid(drag.id) {
                let rect = self.core.tree.node(drag.id).rect;
                if self.drag.scrollbar_rect != Some(rect) {
                    self.drag.scrollbar_rect = Some(rect);
                    self.drag.scrollbar_recalc = true;
                }
            } else {
                self.drag.clear();
            }
        }
        // Honor a focus request issued during this frame's expand/reconcile
        // (e.g. from a newly-mounted component's `init()`) before
        // `restore_focus` falls back to the first focusable node.
        let before = self.focus.focused;
        self.restore_focus_after_closed_overlays();
        self.apply_pending_focus_request();
        focus::restore_focus(
            &self.core.tree,
            &mut self.focus.focused,
            &mut self.focus.focused_key,
            &mut self.focus.focused_tag,
            self.focus.policy,
        );
        focus_service::classify_focus_request(&self.core.tree, &mut self.focus.refs());
        self.ensure_overlay_focus();
        if self.focus.focused != before {
            self.settle_group_focus(before);
        }
        self.core.focus.update_from_tree(
            &self.core.tree,
            self.focus.focused,
            self.focus.focused_key.as_ref(),
        );
        self.notify_focus_change();
        #[cfg(feature = "devtools")]
        {
            self.update_devtools_focus_metrics();
            self.refresh_inspection();
        }
        self.mouse.hovered = self.mouse.hovered.filter(|id| self.core.tree.is_valid(*id));
        self.refresh_active_selection_drag_from_last_pointer();
        self.refresh_hover_from_last_mouse();
        #[cfg(feature = "terminal")]
        let _ = crate::app::input::handlers::terminal::revalidate_link_hover(
            &mut self.core.tree,
            &mut self.mouse,
        );
        self.prune_widget_caches_if_needed();

        // Tree structure changed - rebuild the JoinIndex for frame adjacency lookups.
        self.cached_join_index = crate::render::tree::build_join_index(&self.core.tree);

        // Layout changed - invalidate the scrollbar metrics cache so that
        // thumb positions are recomputed against the new geometry.
        self.scrollbar_metrics_cache.borrow_mut().clear();

        if self.core.tree.has_spinners() {
            self.update_spinner_frames();
        }
    }

    /// Paint-only fast path: skip the full component-view → expand →
    /// reconcile → layout pipeline and just re-draw the existing tree.
    ///
    /// Used when the only change is a cursor blink toggle, spinner frame
    /// advance, or image frame advance.
    /// Paint a frame whose only changes are live terminal content and fixed-allocation labels.
    ///
    /// Reached only from [`DirtyLevel::TerminalPaintOnly`](crate::app::interaction_state::DirtyLevel),
    /// which every source in the frame had to agree on, so by the time control arrives here the
    /// frame has *proven* that nothing outside those live sources looks different. That lets this
    /// mode read the damage and consider repainting only the rows that moved.
    ///
    /// This mode refreshes live terminals itself, because it has to see the damage before choosing
    /// how to draw. Anything it cannot handle falls through to the ordinary paint over the tree it
    /// already refreshed.
    #[cfg(feature = "terminal")]
    pub(super) fn render_terminal_graphics_only<S: Screen>(
        &mut self,
        screen: &mut S,
    ) -> Result<()> {
        self.render_terminal_paint_only(screen)
    }

    #[cfg(feature = "terminal")]
    pub(super) fn render_terminal_paint_only<S: Screen>(&mut self, screen: &mut S) -> Result<()> {
        #[cfg(feature = "profiling-tracing")]
        let _render_span = trace_span!("app.render_terminal_paint_only").entered();

        #[cfg(debug_assertions)]
        self.debug_paint_verify_root_view_claim(screen);

        #[cfg(feature = "devtools")]
        let total_start = Instant::now();

        if self.surface.is_transcript() && self.surface.inline.transcript_reset_pending {
            return screen.draw_expanded_transcript(self);
        }

        let refresh = self.refresh_live_terminals_detailed();
        self.emit_terminal_focus_change();
        if !refresh.visual_changed {
            return Ok(());
        }
        if screen.draw_graphics(self, &refresh)? {
            return Ok(());
        }
        let graphics_only = !refresh.graphics_only.is_empty() && refresh.text_damage.is_empty();
        let frame_area = screen.area();
        let damage_plan = if self.cursor_trail_requires_full_draw() {
            None
        } else {
            self.prepare_terminal_damage_plan(&refresh, frame_area)
        };
        if let Some(plan) = damage_plan {
            if graphics_only {
                crate::core::terminal_metrics::update(|metrics| {
                    metrics.graphics_widened_terminal += 1
                });
            }
            #[cfg(feature = "devtools")]
            let draw_start = Instant::now();
            screen.draw_rows(self, &plan)?;
            #[cfg(feature = "devtools")]
            self.record_devtools_frame_metrics(
                DrawMode::PaintOnly,
                total_start.elapsed(),
                std::time::Duration::ZERO,
                draw_start.elapsed(),
            );
            return Ok(());
        }

        if graphics_only {
            crate::core::terminal_metrics::update(|metrics| metrics.graphics_widened_normal += 1);
        }
        let draw_duration = self.draw_whole_tree(screen, DrawMode::PaintOnly)?;
        #[cfg(feature = "devtools")]
        self.record_devtools_frame_metrics(
            DrawMode::PaintOnly,
            total_start.elapsed(),
            std::time::Duration::ZERO,
            draw_duration,
        );
        #[cfg(not(feature = "devtools"))]
        let _ = draw_duration;
        Ok(())
    }

    /// Runtime-owned damage carries positive provenance: only these spinner nodes, the areas
    /// these render-resolved animations paint, and live content changed. A generic paint in the
    /// same frame widens the dirty level and never enters here.
    pub(super) fn render_damage_paint_only<S: Screen>(&mut self, screen: &mut S) -> Result<()> {
        #[cfg(feature = "profiling-tracing")]
        let _render_span = trace_span!("app.render_damage_paint_only").entered();
        if self.surface.is_inline() || self.cursor_trail_requires_full_draw() {
            return self.render_paint_only(screen);
        }
        #[cfg(feature = "devtools")]
        let total_start = Instant::now();
        screen.fit()?;
        let damage = std::mem::take(&mut self.animation.paint_damage);
        let frame_area = screen.area();
        #[cfg(feature = "terminal")]
        let plan = {
            let refresh = self.refresh_live_terminals_detailed();
            self.emit_terminal_focus_change();
            self.plan_live_damage(&refresh, &damage, frame_area)
        };
        #[cfg(not(feature = "terminal"))]
        let plan = {
            let mut damage = damage;
            damage.nodes.extend(self.core.tree.refresh_live_texts());
            self.plan_node_damage(&damage, frame_area)
        };
        match plan {
            Ok(plan) => screen.draw_rows(self, &plan),
            Err(row_damage::DamageRejection::NothingVisible) => Ok(()),
            Err(reason) => {
                crate::debug::internal_log!("[tui-lipan] paint damage fallback: {reason:?}");
                self.draw_whole_tree(screen, DrawMode::PaintOnly)?;
                Ok(())
            }
        }?;
        #[cfg(feature = "devtools")]
        self.record_devtools_frame_metrics(
            DrawMode::PaintOnly,
            total_start.elapsed(),
            std::time::Duration::ZERO,
            total_start.elapsed(),
        );
        Ok(())
    }

    pub(super) fn render_paint_only<S: Screen>(&mut self, screen: &mut S) -> Result<()> {
        #[cfg(feature = "profiling-tracing")]
        let _render_span = trace_span!("app.render_paint_only").entered();

        #[cfg(debug_assertions)]
        self.debug_paint_verify_root_view_claim(screen);

        #[cfg(feature = "devtools")]
        let total_start = Instant::now();

        if self.surface.is_transcript() && self.surface.inline.transcript_reset_pending {
            return screen.draw_expanded_transcript(self);
        }

        let draw_duration = self.draw_current_tree(screen, DrawMode::PaintOnly)?;
        #[cfg(feature = "devtools")]
        self.record_devtools_frame_metrics(
            DrawMode::PaintOnly,
            total_start.elapsed(),
            std::time::Duration::ZERO,
            draw_duration,
        );
        #[cfg(not(feature = "devtools"))]
        let _ = draw_duration;
        Ok(())
    }

    #[cfg(debug_assertions)]
    /// Root `Update::paint()` only: compares last committed root `view()` snapshot to a fresh `view()`.
    /// Nested scopes returning `Update::paint()` are not checked (would need per-scope snapshots).
    fn debug_paint_verify_root_view_claim<S: Screen>(&mut self, screen: &mut S) {
        if !self.debug_paint_claim_root {
            return;
        }
        self.debug_paint_claim_root = false;
        let Some(prev) = self.core.debug_last_root_view_before_expand.clone() else {
            return;
        };
        let Ok(size) = screen.size() else {
            return;
        };
        let bounds = self.content_bounds(size.width, size.height);
        let core = &mut *self.core;
        core.ctx.set_viewport(bounds);
        core.ctx.set_active_theme(&core.theme);
        let current = core.component.view(&core.ctx);
        if !crate::core::element_debug::debug_element_tree_eq(&prev, &current) {
            crate::debug::internal_log!(
                "[tui-lipan] Update::paint() at root but root view() output changed; use Update::render() or Update::full() instead"
            );
        }
    }

    fn draw_current_tree<S: Screen>(
        &mut self,
        screen: &mut S,
        draw_mode: DrawMode,
    ) -> Result<std::time::Duration> {
        // Every render path funnels through here, so this is the one place a live terminal screen
        // has to be read: a paint-only frame never re-runs `view()`, and the child program's output
        // still has to reach the buffer. Draw modes that have no use for *which* rows moved discard
        // the detail here, so no caller has to remember the refresh.
        #[cfg(feature = "terminal")]
        let _refresh = self.refresh_live_terminals_detailed();
        #[cfg(feature = "terminal")]
        self.emit_terminal_focus_change();
        #[cfg(not(feature = "terminal"))]
        self.core.tree.refresh_live_texts();
        self.draw_whole_tree(screen, draw_mode)
    }

    /// Draw the tree and remember the highlight it was drawn with. Partial paints rely on it.
    fn draw_whole_tree<S: Screen>(
        &mut self,
        screen: &mut S,
        draw_mode: DrawMode,
    ) -> Result<std::time::Duration> {
        let highlight = self.highlight();
        let took = screen.draw_tree(self, draw_mode)?;
        self.painted_highlight.replace(highlight);
        Ok(took)
    }

    /// Check that a partial paint left the retained frame as a full one would have.
    ///
    /// Every partial paint of every test ends here. Image protocols keep state a second paint
    /// would disturb, so a tree with images is left out.
    #[cfg(test)]
    fn assert_frame_is_a_full_paint(&self) {
        let has_images = self.core.tree.iter().any(|node| match &node.kind {
            #[cfg(feature = "terminal-images")]
            NodeKind::Terminal(terminal) => !terminal.images.is_empty(),
            #[cfg(feature = "image")]
            NodeKind::Image(_) => true,
            _ => false,
        });
        let Some(frame) = self.presentation.frame.as_ref().filter(|_| !has_images) else {
            return;
        };
        let full = self.with_render_context(&StdCell::new(None), |ctx| {
            crate::render::capture_render::paint_offscreen(frame.area(), ctx)
        });
        let full = crate::app::presentation::RetainedFrame::new(full.buffer);
        if self.presentation.has_overlays() {
            let (width, height) = host_cell_size().unwrap_or(ASSUMED_CELL_SIZE);
            let cell_size = self.core.ctx.env().host_cell.get().unwrap_or(PixelSize {
                width: u32::from(width),
                height: u32::from(height),
            });
            if !self.presentation.overlays_at_rest(cell_size) {
                return;
            }
            let _host_palette = crate::render::common::push_render_host_palette(
                self.core.ctx.host_terminal_colors(),
            );
            let flattened = self
                .presentation
                .flattened_for_test(cell_size, self.terminal_bg)
                .expect("base frame present");
            assert_eq!(flattened, full, "a partial paint differs from a full one");
        } else {
            assert_eq!(*frame, full, "a partial paint differs from a full one");
        }
    }

    /// What the host has yet to show, or `None` when it shows everything.
    pub(crate) fn presentation_frame(&mut self) -> Option<PresentationFrame<'_>> {
        let (width, height) = host_cell_size().unwrap_or(ASSUMED_CELL_SIZE);
        let cell_size = self.core.ctx.env().host_cell.get().unwrap_or(PixelSize {
            width: u32::from(width),
            height: u32::from(height),
        });
        let background = self.resolved_screen_background().and_then(|style| style.bg);
        self.presentation.frame(
            cell_size,
            background.map(crate::render::common::from_cell_color),
        )
    }

    /// Put the caret a draw placed into the frame, in the frame's own coordinates.
    fn set_presented_cursor(
        &mut self,
        frame_area: crate::render::layout::Rect,
        caret: Option<Position>,
    ) {
        self.set_presented_cursor_on(crate::host::SurfaceId::FRAME, frame_area, caret);
    }

    /// Put the caret a draw placed into `surface`, in `surface`'s own coordinates.
    fn set_presented_cursor_on(
        &mut self,
        surface: crate::host::SurfaceId,
        surface_area: crate::render::layout::Rect,
        caret: Option<Position>,
    ) {
        let cursor = caret.and_then(|caret| {
            let column = caret.x.checked_sub(surface_area.x)?;
            let row = caret.y.checked_sub(surface_area.y)?;
            let interaction = self.capture_interaction();
            let mut cursor = crate::render::capture_render::frame_cursor(
                &self.core.tree,
                interaction.focused,
                interaction.static_caret_node,
                interaction.vim_mode,
                Position::new(column, row),
            );
            cursor.surface = surface;
            Some(cursor)
        });
        self.presentation.set_cursor(cursor);
    }

    /// The frame just painted, drawn again off-screen from the production render context so it
    /// matches what the terminal received.
    pub(super) fn capture_painted_frame(&self) -> crate::capture::CapturedFrame {
        let _animations = crate::animation::registry::set_render_registry(
            std::rc::Rc::clone(&self.core.ctx.env().animations),
            self.core.ctx.env().clock.elapsed(),
            crate::animation::registry::PaintExtent::Full,
        );
        let vim_mode = self.capture_interaction().vim_mode;
        let cursor_position = StdCell::new(None);
        let trail = self.cursor_trail.painted().cloned();
        let host_colors = self.cursor_trail_host_colors();
        self.with_render_context(&cursor_position, |ctx| {
            crate::render::capture_render::capture_live_frame(
                self.core.ctx.viewport(),
                ctx,
                vim_mode,
                |buffer| {
                    trail.as_ref().is_some_and(|trail| {
                        trail.paint(buffer, host_colors);
                        trail.hides_caret()
                    })
                },
            )
        })
    }

    /// Where the images of a draw go, with every terminal that still exists.
    fn frame_images(&self) -> ImageTarget {
        #[cfg(feature = "terminal-images")]
        {
            let panes = self
                .core
                .tree
                .iter()
                .filter(|node| matches!(node.kind, NodeKind::Terminal(_)));
            self.images
                .clone()
                .with_alive_owners(panes.map(|node| node.id).collect())
        }
        #[cfg(not(feature = "terminal-images"))]
        {
            self.images.clone()
        }
    }

    /// Build the production [`RenderContext`] and run `f` inside it.
    ///
    /// The context borrows a dozen values that live only as long as one draw, so it is handed to
    /// a closure rather than returned: returning it would mean returning its backing storage too.
    ///
    /// Every draw goes through here, which is the point. A partial repaint is then *the ordinary
    /// paint at a narrower clip* - same focus chain, theme, selection, hover, drag state - rather
    /// than a second renderer with its own idea of them, and there is no context to keep in sync.
    ///
    /// The ambient scopes a draw needs are installed here too, so no caller can forget one. The
    /// animation registry is not among them: it has to be live before `flush_inline_inserts`,
    /// which runs well before any context exists.
    fn with_render_context<R>(
        &self,
        cursor_position: &StdCell<Option<Position>>,
        f: impl FnOnce(&RenderContext<'_>) -> R,
    ) -> R {
        let _preedit =
            crate::render::tree::preedit::PreeditScope::install(self.focused_preedit().cloned());
        let tab_drag_preview_label: Option<std::sync::Arc<str>> = match &self.drag.active {
            // Suppress text label when a snapshot preview is available.
            ActiveDrag::DraggableTabBar(d) if d.started && d.preview_snapshot_anchor.is_none() => {
                d.preview_label.clone()
            }
            _ => None,
        };
        let (mut drag_preview_label_owned, mut drag_preview_snapshot_rect, drag_preview_node) =
            self.drag_preview_context()
                .map_or((None, None, None), |(_, _, drag)| match &drag.preview {
                    crate::widgets::DragPreview::Label(label) => (Some(label.clone()), None, None),
                    crate::widgets::DragPreview::SourceSnapshot => {
                        let rect = drag
                            .preview_snapshot_anchor
                            .filter(|r| !r.is_empty() && r.x >= 0 && r.y >= 0)
                            .map(|r| {
                                crate::render::layout::Rect::new(r.x as u16, r.y as u16, r.w, r.h)
                            })
                            .or_else(|| {
                                if !self.core.tree.is_valid(drag.source_id) {
                                    return None;
                                }
                                let r = self.core.tree.node(drag.source_id).rect;
                                (r.x >= 0 && r.y >= 0).then(|| {
                                    crate::render::layout::Rect::new(
                                        r.x as u16, r.y as u16, r.w, r.h,
                                    )
                                })
                            });
                        (None, rect, None)
                    }
                    crate::widgets::DragPreview::Element => {
                        let preview_node = self
                            .core
                            .tree
                            .is_valid(drag.source_id)
                            .then(|| {
                                self.core
                                    .tree
                                    .node(drag.source_id)
                                    .kind
                                    .drag_preview_child()
                            })
                            .flatten();
                        (None, None, preview_node)
                    }
                    crate::widgets::DragPreview::None => (None, None, None),
                });
        // For tab bar drags, derive snapshot rect from the anchor set at drag activation.
        if drag_preview_snapshot_rect.is_none()
            && let ActiveDrag::DraggableTabBar(d) = &self.drag.active
            && d.started
        {
            drag_preview_snapshot_rect = d
                .preview_snapshot_anchor
                .filter(|r| !r.is_empty() && r.x >= 0 && r.y >= 0)
                .map(|r| crate::render::layout::Rect::new(r.x as u16, r.y as u16, r.w, r.h));
        }
        if drag_preview_label_owned.is_none() {
            drag_preview_label_owned = tab_drag_preview_label;
        }
        let drag_preview_at_mouse = matches!(
            &self.drag.active,
            ActiveDrag::DragDrop(d) if d.started
        ) || matches!(
            &self.drag.active,
            ActiveDrag::DraggableTabBar(d) if d.started
        );
        let (drag_preview_max_width, drag_preview_max_height) = self
            .drag_preview_context()
            .and_then(|(_, _, drag)| {
                if !matches!(drag.preview, DragPreview::SourceSnapshot) {
                    return None;
                }
                if !self.core.tree.is_valid(drag.source_id) {
                    return None;
                }
                match &self.core.tree.node(drag.source_id).kind {
                    NodeKind::DragSource(s) => Some((s.preview_max_width, s.preview_max_height)),
                    _ => None,
                }
            })
            .unwrap_or((None, None));
        let drop_slot_source_preview_rect = self.drag_preview_context().and_then(|(_, _, drag)| {
            if !matches!(drag.preview, DragPreview::SourceSnapshot) {
                return None;
            }
            let target_id = drag.hovered_target?;
            if !self.core.tree.is_valid(target_id) {
                return None;
            }
            let node = self.core.tree.node(target_id);
            let NodeKind::DropTarget(target) = &node.kind else {
                return None;
            };
            if target.drop_slot != crate::widgets::DropSlot::SourcePreview {
                return None;
            }
            let r = node.rect;
            (r.x >= 0 && r.y >= 0)
                .then(|| crate::render::layout::Rect::new(r.x as u16, r.y as u16, r.w, r.h))
        });
        let drag_preview_grab_offset = match &self.drag.active {
            ActiveDrag::DragDrop(d) if d.started => d.preview_snapshot_anchor.and_then(|r| {
                if r.x < 0 || r.y < 0 || r.w == 0 || r.h == 0 {
                    return None;
                }
                let gx = (i32::from(d.start_x) - i32::from(r.x))
                    .clamp(0, i32::from(r.w.saturating_sub(1))) as u16;
                let gy = (i32::from(d.start_y) - i32::from(r.y))
                    .clamp(0, i32::from(r.h.saturating_sub(1))) as u16;
                Some((gx, gy))
            }),
            ActiveDrag::DraggableTabBar(d) if d.started => {
                d.preview_snapshot_anchor.and_then(|r| {
                    if r.x < 0 || r.y < 0 || r.w == 0 || r.h == 0 {
                        return None;
                    }
                    let gx = (i32::from(d.start_x) - i32::from(r.x))
                        .clamp(0, i32::from(r.w.saturating_sub(1)))
                        as u16;
                    Some((gx, 0))
                })
            }
            _ => None,
        };
        let drag_preview_label = drag_preview_label_owned.as_deref();

        let ctx = RenderContext {
            tree: &self.core.tree,
            focused: self.focus.focused,
            static_caret_node: self.preserved_caret_node(),
            hovered: self.mouse.hovered,
            mouse_pos: self.mouse.hover_position(),
            suppress_pointer_item_hover_nodes: Some(&self.mouse.suppress_pointer_item_hover_nodes),
            blink_visible: self.caret_blink_lit(),
            effect_phase: self.animation.effect_phase_tick,
            images_enabled: !self.surface.is_inline(),
            contrast_policy: self.contrast_policy,
            read_only_selection: Some(&self.widgets.read_only_selection),
            scrollbar_metrics_cache: &self.scrollbar_metrics_cache,
            overlay_bg_snapshot: &self.overlay_bg_snapshot,
            join_index: &self.cached_join_index,
            cursor_position,
            terminal_bg: self.terminal_bg.map(crate::render::common::to_cell_color),
            drag_preview_label,
            drag_preview_at_mouse,
            drag_preview_snapshot_rect,
            drag_preview_node,
            dnd_snapshot_cells: &self.dnd_snapshot_cells,
            drag_preview_max_width,
            drag_preview_max_height,
            drag_preview_grab_offset,
            drop_slot_source_preview_rect,
            paint_glyph_caches: Some(self.paint_glyph_caches.clone()),
            copy_feedback: Some(&self.copy_feedback),
            copy_feedback_style: self.clipboard_config.copy_feedback.style,
            images: self.frame_images(),
        };

        self.paint_glyph_caches.borrow_mut().clear();

        // Install the opt-in root viewport background for this draw. The scope
        // covers both the full-redraw and the incremental-scroll fast paths so
        // exposed scroll rows stay filled with the configured surface.
        let _screen_bg_scope =
            crate::render::common::push_render_screen_background(self.resolved_screen_background());
        // The ANSI slots the host reported, so blends resolve theme colors exactly.
        let _host_palette_scope =
            crate::render::common::push_render_host_palette(self.core.ctx.host_terminal_colors());
        // What a client highlights is what the operator sees.
        let _highlight_scope = crate::render::common::push_render_highlight(self.highlight());

        f(&ctx)
    }

    fn prune_widget_caches_if_needed(&mut self) {
        let epoch = self.core.tree.epoch();
        if self.last_post_reconcile_epoch == epoch {
            return;
        }
        self.last_post_reconcile_epoch = epoch;

        self.widgets.prune(&self.core.tree);
    }

    pub(super) fn focused_node_has_cursor_anchor(&self) -> bool {
        if let Some(id) = self.focus.focused
            && self.core.tree.is_valid(id)
        {
            let has_anchor = match &self.core.tree.node(id).kind {
                NodeKind::Input(node) => !node.disabled && !node.read_only,
                NodeKind::TextArea(node) => !node.disabled && node.draws_caret(),
                #[cfg(feature = "terminal")]
                NodeKind::Terminal(node) => node.shows_caret(),
                _ => false,
            };
            if has_anchor {
                return true;
            }
        }
        self.preserved_caret_node().is_some()
    }

    pub(super) fn focused_node_requests_cursor(&self) -> bool {
        if let Some(id) = self.focus.focused
            && self.core.tree.is_valid(id)
            && crate::app::caret::focused_caret(&self.core.tree, Some(id), None).is_some()
        {
            // When the host terminal window is unfocused, keep the hardware
            // cursor visible regardless of blink phase so the emulator can
            // render its native unfocused glyph (outlined block). Hiding the
            // cursor during the blink-off half-cycle would leave nothing for
            // the emulator to outline.
            let blink_on = self.caret_blink_lit();
            if !crate::app::caret::caret_is_lit(&self.core.tree, id, blink_on) {
                return false;
            }

            return match &self.core.tree.node(id).kind {
                NodeKind::Input(node) => {
                    !node.disabled
                        && !node.read_only
                        && node
                            .anchor
                            .map(|anchor| anchor == node.cursor)
                            .unwrap_or(true)
                }
                NodeKind::TextArea(node) => {
                    !node.disabled
                        && node.draws_caret()
                        && node
                            .anchor
                            .map(|anchor| anchor == node.cursor)
                            .unwrap_or(true)
                }
                #[cfg(feature = "terminal")]
                NodeKind::Terminal(node) => node.shows_caret(),
                _ => false,
            };
        }

        self.preserved_caret_node().is_some()
    }
}

/// The cell size pixel measures are given in where the host has not told its own.
const ASSUMED_CELL_SIZE: (u16, u16) = (8, 16);

/// The host's cell size in pixels, where the input layer has learned it, for the cursor trail to
/// measure on screen. Elsewhere the trail assumes typical cell proportions.
#[cfg(all(unix, not(target_arch = "wasm32")))]
fn host_cell_size() -> Option<(u16, u16)> {
    crate::app::input::pixel_mouse::cell_size()
}

#[cfg(not(all(unix, not(target_arch = "wasm32"))))]
fn host_cell_size() -> Option<(u16, u16)> {
    None
}

/// The grid a focused terminal's caret moves in: its screen, which resizes after its widget does.
#[cfg(feature = "terminal")]
fn caret_grid(tree: &crate::core::node::NodeTree, id: NodeId) -> Option<(u16, u16)> {
    match &tree.node(id).kind {
        crate::core::node::NodeKind::Terminal(terminal) => terminal.screen.as_ref()?.size(),
        _ => None,
    }
}

#[cfg(not(feature = "terminal"))]
fn caret_grid(_tree: &crate::core::node::NodeTree, _id: NodeId) -> Option<(u16, u16)> {
    None
}

/// Where `caret` comes to rest after travelling `(dx, dy)` more cells.
fn rest_at(caret: Position, (dx, dy): (i32, i32)) -> Position {
    let at = |cell: u16, by: i32| (i32::from(cell) + by).clamp(0, i32::from(u16::MAX)) as u16;
    Position::new(at(caret.x, dx), at(caret.y, dy))
}

/// The cursor trail's part in one full draw, holding the trail state while the frame is painted.
struct TrailPass {
    state: crate::app::cursor_trail::CursorTrailState,
    config: Option<crate::app::CursorTrail>,
    look: crate::app::cursor_trail::CaretLook,
    owner: Option<crate::app::cursor_trail::CaretOwner>,
    /// How far the caret still has to travel with a widget the app moves itself.
    rest: (i32, i32),
    now: web_time::Instant,
    host: Option<crate::style::HostTerminalColors>,
    enabled: bool,
    painted: Option<crate::app::cursor_trail::CursorTrailFrame>,
    /// Whether the full paint ran, which is what watched the caret.
    ran: bool,
}

impl TrailPass {
    /// The full paint: the tree, then the trail over it, then the caret, which goes to the host
    /// only when the trail is not drawing it. Placements during the tree's paint are deferred,
    /// so a frame that hides the caret never shows it first. `native_panes` is for a host that
    /// takes several surfaces: the trail keeps the frame whole, so moving panes paint in it.
    fn draw(
        &mut self,
        f: &mut crate::render::Frame<'_>,
        ctx: &RenderContext<'_>,
        cursor_position: &StdCell<Option<Position>>,
        native_panes: bool,
    ) {
        {
            use crate::render::common::{caret_settles_at, defer_host_caret};
            let _deferred = defer_host_caret();
            crate::render::common::forget_caret_slide();
            render_whole_then(f, ctx, native_panes, |f| {
                // Aim at where the caret comes to rest, not where a sliding picker carries it.
                self.paint(f, cursor_position.get().map(caret_settles_at));
            });
        }
        if let Some(position) = cursor_position.get()
            && !self.hides_caret()
        {
            f.set_cursor_position(position);
        }
    }

    /// Observe where the caret landed, advance the trail physics, and prepare the frame to paint
    /// without painting it into a buffer yet.
    fn advance_frame(&mut self, caret: Option<Position>) {
        if !self.enabled {
            return;
        }
        self.ran = true;
        let caret = caret.map(|caret| rest_at(caret, self.rest));
        self.state
            .observe(self.config, caret, self.owner, self.look, self.now);
        self.state.advance(self.config, self.now);
        self.painted = self.state.frame(self.config);
    }

    /// After the tree has painted and placed the caret: see where it went, move the trail on, and
    /// paint it over the frame.
    fn paint(&mut self, f: &mut crate::render::Frame<'_>, caret: Option<Position>) {
        self.advance_frame(caret);
        if let Some(frame) = self.painted.as_ref() {
            frame.paint(f.buffer_mut(), self.host);
        }
    }

    fn hides_caret(&self) -> bool {
        self.painted
            .as_ref()
            .is_some_and(crate::app::cursor_trail::CursorTrailFrame::hides_caret)
    }
}

#[cfg(test)]
mod tests {
    use super::RENDER_STABILITY_MAX_PASSES;
    use std::cell::Cell;
    use std::rc::Rc;
    #[cfg(feature = "devtools")]
    use std::time::Duration;
    #[cfg(feature = "devtools")]
    use web_time::Instant;

    use crate::app::context::SurfaceMode;
    use crate::backend::terminal::Terminal;
    use crate::backend::terminal::TestBackend;
    use crate::render::buffer::Buffer;
    use crate::render::layout::Position;
    use crate::render::primitives::{Paragraph, Widget};

    use super::inline::{
        clear_inline_transcript_surface, reanchor_inline_viewport_to_top,
        wrap_transcript_visual_lines,
    };
    use super::{AppRunner, DrawMode, capture_scroll_frames};
    use crate::app::App;
    use crate::app::interaction_state::{DirtyLevel, DirtyTracker};
    use crate::core::component::{Component, Context, Update};
    use crate::core::element::IntoElement;
    use crate::runtime::RuntimeCore;
    use crate::style::{Length, Rect, Style, Theme};
    use crate::widgets::{
        Frame, ScrollEvent, ScrollView, ScrollViewportEvent, Text, TextArea, VStack,
    };

    #[cfg(feature = "devtools")]
    use crate::app::context::DevToolsConfig;

    struct ScrollWithInput;

    struct ScrollWithHoverableFrame;

    struct ViewportChangeSiblingState;

    struct TextAreaRerenderOnScroll;

    #[cfg(feature = "devtools")]
    struct MemoMetricsRoot;

    #[cfg(feature = "devtools")]
    struct MemoMetricsChild;

    #[cfg(feature = "devtools")]
    struct MetricsViewCounter {
        app_views: Rc<Cell<usize>>,
    }

    enum ViewportChangeMsg {
        Viewport(ScrollViewportEvent),
    }

    #[derive(Clone, Debug)]
    enum TextAreaScrollMsg {
        Scroll(ScrollEvent),
    }

    #[cfg(feature = "devtools")]
    impl Component for MemoMetricsRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
            crate::child::<MemoMetricsChild, _>(|| MemoMetricsChild, 7)
        }
    }

    #[cfg(feature = "devtools")]
    impl Component for MemoMetricsChild {
        type Message = ();
        type Properties = u64;
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn memo_key(&self, props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
            Some(*props)
        }

        fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
            Text::new("memoized").into()
        }
    }

    #[cfg(feature = "devtools")]
    impl Component for MetricsViewCounter {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            ctx.set_devtools_metrics(|| [crate::DevToolsMetric::new("Age", "1 ms")]);
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
            self.app_views.set(self.app_views.get() + 1);
            Text::new("metrics").into()
        }
    }

    impl Component for ScrollWithInput {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn accepts_direct_drops(&self, _: &Context<Self>) -> bool {
            true
        }

        fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
            VStack::new()
                .height(Length::Px(10))
                .child(
                    ScrollView::new()
                        .offset(1)
                        .children((0..8).map(|i| Text::new(format!("row {i}")).into())),
                )
                .child(TextArea::new("hello").height(Length::Px(3)))
                .into()
        }
    }

    impl Component for ScrollWithHoverableFrame {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
            ScrollView::new()
                .offset(1)
                .children((0..8).map(|i| {
                    Frame::new()
                        .border(false)
                        .height(Length::Auto)
                        .padding((1, 0, 1, 2))
                        .hover_style(Style::new().dim_by(0.1))
                        .child(Text::new(format!("row {i}")))
                        .into()
                }))
                .into()
        }
    }

    impl Component for ViewportChangeSiblingState {
        type Message = ViewportChangeMsg;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                ViewportChangeMsg::Viewport(event) => {
                    ctx.state = event.visible.len();
                }
            }
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> crate::core::element::Element {
            VStack::new()
                .child(Text::new(format!("visible:{}", ctx.state)))
                .child(
                    ScrollView::new()
                        .height(Length::Px(3))
                        .on_viewport_change(ctx.link().callback(ViewportChangeMsg::Viewport))
                        .children((0..6).map(|i| Text::new(format!("row {i}")).into())),
                )
                .into()
        }
    }

    impl Component for TextAreaRerenderOnScroll {
        type Message = TextAreaScrollMsg;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                TextAreaScrollMsg::Scroll(event) => ctx.state = event.offset,
            }
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> crate::core::element::Element {
            let body = (0..24)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n");

            VStack::new()
                .child(Text::new(format!("offset:{}", ctx.state)).height(Length::Px(1)))
                .child(
                    TextArea::new(body)
                        .line_numbers(false)
                        .border(false)
                        .on_scroll(ctx.link().callback(TextAreaScrollMsg::Scroll)),
                )
                .into()
        }
    }

    fn make_runner() -> AppRunner<ScrollWithInput> {
        let app = App::new().mouse(false);
        AppRunner::new(app, ScrollWithInput, ())
    }

    fn make_hover_runner() -> AppRunner<ScrollWithHoverableFrame> {
        let app = App::new().mouse(false);
        AppRunner::new(app, ScrollWithHoverableFrame, ())
    }

    #[cfg(feature = "devtools")]
    fn tree_contains_text(tree: &crate::core::node::NodeTree, expected: &str) -> bool {
        tree.iter().any(|node| {
            let crate::core::node::NodeKind::Text(text) = &node.kind else {
                return false;
            };
            text.spans
                .iter()
                .any(|span| span.content.as_ref() == expected)
        })
    }

    struct ChainedRenderMessages;
    impl Component for ChainedRenderMessages {
        type Properties = ();
        type State = usize;
        type Message = ();
        fn create_state(&self, _: &()) -> usize {
            0
        }
        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
            ctx.state += 1;
            Update::full()
        }
        fn view(&self, ctx: &Context<Self>) -> crate::core::element::Element {
            if ctx.state < RENDER_STABILITY_MAX_PASSES + 1 {
                ctx.link().send(());
            }
            Text::new(format!("state:{}", ctx.state)).into()
        }
    }

    #[test]
    fn capped_render_schedules_followup_for_the_last_state_change() {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), ChainedRenderMessages, ());
        runner.core = RuntimeCore::new_test(
            ChainedRenderMessages,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.render_element_until_scroll_stable(viewport).unwrap();
        assert_eq!(runner.core.ctx.state, RENDER_STABILITY_MAX_PASSES);
        assert!(
            runner.render_stability_pending,
            "last-pass messages must schedule another frame"
        );
        runner.render_element_until_scroll_stable(viewport).unwrap();
        assert!(
            !runner.render_stability_pending,
            "settled renders must stop requesting frames"
        );
        let text = runner
            .core
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                crate::core::node::NodeKind::Text(text) => Some(text.spans[0].content.as_ref()),
                _ => None,
            })
            .unwrap();
        assert_eq!(text, format!("state:{}", RENDER_STABILITY_MAX_PASSES + 1));
    }

    struct FocusMarker;
    impl Component for FocusMarker {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, ctx: &Context<Self>) -> crate::core::element::Element {
            let marker = if ctx.has_focus_within_key("b") {
                "on b"
            } else {
                "off b"
            };
            VStack::new()
                .child(Text::new(marker))
                .child(crate::widgets::Button::new("a").key("a"))
                .child(crate::widgets::Button::new("b").key("b"))
                .into()
        }
    }

    #[cfg(all(unix, feature = "native-pane"))]
    #[test]
    fn native_pane_repaints_an_idle_tty_on_attach_and_after_handoff() {
        use std::io::{Read, Write};
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        use std::sync::mpsc;
        use std::time::Duration;

        use crate::app::runner::native_pane::NativePane;
        use crate::host::PaneFrame;

        let mut runner = make_runner();
        runner.core.init();
        let mut terminal = crate::backend::create_test_terminal(40, 10).unwrap();
        runner.render(&mut terminal).unwrap();
        runner.frame_rendered = false;
        let cells = terminal.previous().as_slice().to_vec();

        const LIMIT: Duration = Duration::from_secs(3);
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.path().join("pane");
        let listener = UnixListener::bind(&path).unwrap();
        let (send, peers) = mpsc::channel();
        let desktop = std::thread::spawn(move || {
            for attempt in 0..4 {
                let (mut peer, _) = listener.accept().unwrap();
                peer.set_read_timeout(Some(LIMIT)).unwrap();
                if attempt < 3 {
                    let mut hello = *b"LIPN\x02\0\0\0\x08\0\x10\0";
                    hello[5] = [0, 1, 13][attempt];
                    peer.write_all(&hello).unwrap();
                }
                send.send(peer).unwrap();
            }
        });
        let (wake, wakes) = mpsc::channel();
        let mut pane = NativePane::start(path, || true, move || wake.send(()).is_ok()).unwrap();
        for flags in [0, 1, 13] {
            let accessibility = flags != 0;
            let mut peer = peers.recv_timeout(LIMIT).unwrap();
            wakes.recv_timeout(LIMIT).unwrap();
            pane.publish(&runner);
            let frame = PaneFrame::read_from(&peer).unwrap();
            assert_eq!(frame.size(), (40, 10));
            assert!(frame.accepts_direct_drops());
            assert_eq!(!frame.outline().is_empty(), accessibility);
            assert_eq!(frame.action_generation().is_some(), flags == 13);
            assert_eq!(terminal.previous().as_slice(), cells.as_slice());
            #[cfg(feature = "terminal")]
            {
                use crate::host::{HostEvent, HostScroll, PaneInput, ScrollDelta};
                let event = HostEvent::Scroll(HostScroll::new(
                    ScrollDelta::Pixels { x: 0., y: -3.5 },
                    3,
                    1,
                ));
                PaneInput::from_event(event.clone())
                    .unwrap()
                    .write_to(&peer)
                    .unwrap();
                wakes.recv_timeout(LIMIT).unwrap();
                let mut dirty = crate::app::interaction_state::DirtyTracker::default();
                pane.sync_profile(&mut runner, &mut dirty);
                use crate::dnd::{DirectDrop, DragPosition};
                if flags == 1 {
                    // The previous writer vanished while a preview was showing.
                    // Its leave precedes this connection's first report.
                    assert_eq!(
                        pane.control.next_input(),
                        Some(HostEvent::DirectDrop(DirectDrop::Leave))
                    );
                }
                assert_eq!(pane.control.next_input(), Some(event));
                let generation = runner.core.generation();
                for requested in [generation.wrapping_add(1), generation] {
                    let action = HostEvent::SemanticAction(crate::host::HostSemanticAction {
                        target: crate::automation::SemanticNodeId::ROOT,
                        kind: crate::host::HostSemanticActionKind::Focus,
                        pane_generation: Some(requested),
                    });
                    PaneInput::from_event(action.clone())
                        .unwrap()
                        .write_to(&peer)
                        .unwrap();
                    wakes.recv_timeout(LIMIT).unwrap();
                    assert_eq!(
                        pane.control.next_input(),
                        (flags == 13 && requested == generation).then_some(action)
                    );
                }
                if flags == 13 {
                    // A commit with identical pixels must still renew the action targets.
                    runner
                        .core
                        .commit_checked(runner.core.ctx.viewport())
                        .unwrap();
                    pane.publish(&runner);
                    let renewed = PaneFrame::read_from(&peer).unwrap();
                    assert_eq!(renewed.action_generation(), Some(runner.core.generation()));
                }
                let position = DragPosition {
                    cell_x: 3,
                    cell_y: 1,
                    pixel_x: 27,
                    pixel_y: 18,
                };
                let send = |drop| {
                    let event = HostEvent::DirectDrop(drop);
                    PaneInput::from_event(event.clone())
                        .unwrap()
                        .write_to(&peer)
                        .unwrap();
                    wakes.recv_timeout(LIMIT).unwrap();
                    assert_eq!(pane.control.next_input(), Some(event));
                };
                send(DirectDrop::Over {
                    position,
                    files: false,
                });
                if accessibility {
                    send(DirectDrop::Text {
                        position,
                        text: "東京\nZürich".into(),
                    });
                }
                assert_eq!(runner.max_surfaces, PaneFrame::MAX_LAYERS);
            }
            pane.control.pause(true);
            assert_eq!(peer.read(&mut [0]).unwrap(), 0, "shell regains the pane");
            wakes.recv_timeout(LIMIT).unwrap();
            if accessibility {
                // A delivered copy already ended the preview.
                assert_eq!(pane.control.next_input(), None);
            }
            pane.control.pause(false);
        }
        // The last desktop never sends its hello. App exit must still free its connection
        // immediately, so the shell can launch another application in this pane.
        let mut stalled = peers.recv_timeout(LIMIT).unwrap();
        stalled
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        drop(pane);
        assert_eq!(stalled.read(&mut [0]).unwrap(), 0);
        desktop.join().unwrap();
    }

    /// The native frame shows where a handler's focus request moved focus, not where it was.
    #[test]
    fn focus_request_restyles_the_native_frame() {
        let mut runner = AppRunner::new(App::new().mouse(false), FocusMarker, ());
        runner.core.init();
        let mut terminal = crate::backend::create_test_terminal(20, 5).expect("test terminal");
        runner.render(&mut terminal).expect("first frame");
        runner.core.ctx.request_focus("b");
        runner.render(&mut terminal).expect("focus frame");
        let marker = runner.core.tree.iter().find_map(|node| match &node.kind {
            crate::core::node::NodeKind::Text(text) => Some(text.spans[0].content.clone()),
            _ => None,
        });
        assert_eq!(marker.as_deref(), Some("on b"));
    }

    #[test]
    fn render_time_viewport_change_updates_sibling_in_same_render() {
        let app = App::new().mouse(false);
        let mut runner = AppRunner::new(app, ViewportChangeSiblingState, ());
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };

        runner.core = RuntimeCore::new_test(
            ViewportChangeSiblingState,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner
            .render_element_until_scroll_stable(viewport)
            .expect("render-time viewport message should process");

        let status = runner
            .core
            .tree
            .iter()
            .filter_map(|node| match &node.kind {
                crate::core::node::NodeKind::Text(text) => text.spans.first(),
                _ => None,
            })
            .map(|span| span.content.as_ref())
            .find(|content| content.starts_with("visible:"))
            .expect("status text should be rendered");

        assert_eq!(status, "visible:3");
    }

    #[test]
    fn incremental_cursor_position_tracks_focused_text_area_without_terminal_query() {
        let mut runner = make_runner();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };

        runner.core = RuntimeCore::new_test(
            ScrollWithInput,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        let text_area_id = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, crate::core::node::NodeKind::TextArea(_)))
            .map(|node| node.id)
            .expect("text area exists");
        runner.focus.focused = Some(text_area_id);

        let cursor = runner
            .incremental_cursor_position()
            .expect("cursor position should be known from widget state");

        assert_eq!(cursor, Position::new(0, 7));
    }

    /// Paint the tree the way `draw_current_tree` does, returning the cells and caret it drew.
    fn production_paint<C: Component>(runner: &AppRunner<C>) -> (Buffer, Option<Position>) {
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).expect("test terminal");
        let cursor_position = Cell::new(None);
        let buffer = runner.with_render_context(&cursor_position, |ctx| {
            terminal
                .draw(|f| crate::render::tree::render(f, ctx))
                .expect("paint should succeed")
                .clone()
        });
        (buffer, cursor_position.get())
    }

    #[derive(Clone)]
    struct RepaintingEditable {
        input: bool,
        blinking: bool,
        shape: crate::CaretShape,
        tick: Rc<Cell<usize>>,
    }

    impl Component for RepaintingEditable {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> crate::Element {
            let editable: crate::Element = if self.input {
                crate::widgets::Input::new("query")
                    .caret_shape(self.shape)
                    .caret_blinking(self.blinking)
                    .height(Length::Px(1))
                    .border(false)
                    .key("editable")
            } else {
                TextArea::new("query")
                    .caret_shape(self.shape)
                    .caret_blinking(self.blinking)
                    .height(Length::Px(1))
                    .border(false)
                    .key("editable")
            };
            VStack::new()
                .child(Text::new(format!("tick {}", self.tick.get())).height(Length::Px(1)))
                .child(editable)
                .into()
        }
    }

    #[test]
    fn editable_carets_keep_their_blink_cadence_while_other_content_repaints() {
        use crate::CaretShape;
        use crate::app::runner::terminal::TerminalManager;
        #[cfg(feature = "terminal-images")]
        let _image_host = crate::backend::image_support::test_kitty_host((8, 16), true);
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        for shape in [CaretShape::Bar, CaretShape::TerminalDefault] {
            for blinking in [false, true] {
                for input in [false, true] {
                    let tick = Rc::new(Cell::new(0));
                    let component = RepaintingEditable {
                        input,
                        blinking,
                        shape,
                        tick: tick.clone(),
                    };
                    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
                    runner.core = RuntimeCore::new_test_with_clock(
                        component,
                        (),
                        viewport,
                        Theme::default(),
                        SurfaceMode::Fullscreen,
                        Rc::new(Cell::new(false)),
                        crate::automation::ClockMode::Controlled,
                    )
                    .into();
                    runner.core.init();
                    runner.core.render_element(viewport, None, None, None);
                    runner.focus.focused = runner
                        .core
                        .tree
                        .iter()
                        .find(|node| {
                            matches!(
                                node.kind,
                                crate::core::node::NodeKind::Input(_)
                                    | crate::core::node::NodeKind::TextArea(_)
                            )
                        })
                        .map(|node| node.id);
                    runner.focus.window_focused = true;
                    runner.animation.last_blink = runner.core.ctx.env().now();
                    let software_blinks = blinking && shape != CaretShape::TerminalDefault;
                    let mut terminal = TerminalManager {
                        osc12_supported: false,
                        ..Default::default()
                    };
                    for frame in 1..=12 {
                        tick.set(frame);
                        runner
                            .core
                            .ctx
                            .env()
                            .advance_clock(std::time::Duration::from_millis(100));
                        let mut dirty = DirtyTracker::default();
                        runner.advance_timers(&mut dirty);
                        assert_eq!(
                            dirty.level() == DirtyLevel::PaintOnly,
                            software_blinks && frame % 5 == 0,
                            "frame={frame}, input={input}, blinking={blinking}, shape={shape:?}",
                        );
                        runner.core.render_element(viewport, None, None, None);
                        let expected = !software_blinks || frame / 5 % 2 == 0;
                        let (buffer, cursor) = production_paint(&runner);
                        assert_eq!(
                            cursor.is_some(),
                            expected,
                            "frame={frame}, input={input}, blinking={blinking}, shape={shape:?}"
                        );
                        assert_eq!(runner.focused_node_requests_cursor(), expected);
                        let label: String = (0..10).map(|x| buffer[(x, 0)].symbol()).collect();
                        assert!(
                            label.contains(&format!("tick {frame}")),
                            "the sibling must repaint on every frame"
                        );
                        let captured = runner.capture_painted_frame();
                        assert_eq!(captured.cursor.is_some(), expected);
                        let mut commands = Vec::new();
                        terminal
                            .update_cursor(
                                &mut commands,
                                &runner.core.tree,
                                runner.focus.focused,
                                &std::collections::HashMap::new(),
                            )
                            .unwrap();
                        let style = if shape == CaretShape::TerminalDefault {
                            "\x1b[0 q"
                        } else {
                            "\x1b[6 q"
                        };
                        assert!(String::from_utf8_lossy(&commands).contains(style));
                    }
                    // An unfocused host must have a cursor to draw its native outline.
                    runner.focus.window_focused = false;
                    runner.animation.blink_visible = false;
                    assert!(production_paint(&runner).1.is_some());
                    assert!(runner.focused_node_requests_cursor());
                }
            }
        }
    }

    #[test]
    fn editable_carets_use_their_own_blink_policy_during_the_framework_blink_off_phase() {
        for blinking in [false, true] {
            for input in [false, true] {
                let mut runner = make_runner();
                let widget: crate::Element = if input {
                    crate::widgets::Input::new("query")
                        .caret_blinking(blinking)
                        .into()
                } else {
                    TextArea::new("query").caret_blinking(blinking).into()
                };
                runner.core.tree = crate::core::node::NodeTree::new();
                crate::layout::LayoutEngine::reconcile_with_focus(
                    &mut runner.core.tree,
                    &widget,
                    Rect {
                        x: 0,
                        y: 0,
                        w: 40,
                        h: 10,
                    },
                    None,
                );
                runner.focus.focused = Some(runner.core.tree.root);
                runner.animation.blink_visible = false;
                let (_, cursor) = production_paint(&runner);
                assert_eq!(
                    cursor.is_some(),
                    !blinking,
                    "input={input}, blinking={blinking}"
                );
                assert!(runner.incremental_cursor_position().is_some());
                assert_eq!(runner.focused_node_requests_cursor(), !blinking);
            }
        }
    }

    #[test]
    fn painted_frame_matches_the_production_paint_through_a_cursor_blink() {
        let mut runner = make_runner();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        runner.core = RuntimeCore::new_test(
            ScrollWithInput,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);
        runner.focus.focused = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, crate::core::node::NodeKind::TextArea(_)))
            .map(|node| node.id);

        for blink_visible in [true, false] {
            runner.animation.blink_visible = blink_visible;
            let (painted, painted_cursor) = production_paint(&runner);
            assert!(
                painted_cursor.is_some(),
                "editable carets remain placed through both framework blink phases",
            );

            let frame = runner.capture_painted_frame();
            assert_eq!(
                frame
                    .cursor
                    .as_ref()
                    .map(|cursor| Position::new(cursor.x, cursor.y)),
                painted_cursor,
                "blink_visible = {blink_visible}: the delivered caret must match the paint",
            );
            for y in 0..frame.height {
                for x in 0..frame.width {
                    let cell = frame.cell(x, y);
                    let expected = &painted[(x, y)];
                    assert_eq!(cell.symbol, expected.symbol(), "symbol at ({x}, {y})");
                    assert_eq!(
                        cell.fg,
                        crate::render::common::from_cell_color(expected.fg),
                        "fg at ({x}, {y})",
                    );
                    assert_eq!(
                        cell.bg,
                        crate::render::common::from_cell_color(expected.bg),
                        "bg at ({x}, {y})",
                    );
                }
            }
        }
    }

    #[test]
    fn active_selection_drag_disables_incremental_scroll_plan() {
        let mut runner = make_runner();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };

        runner.core = RuntimeCore::new_test(
            ScrollWithInput,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        runner.drag.active =
            crate::app::runner::ActiveDrag::TextArea(crate::app::input::drag::TextAreaDrag {
                id: runner
                    .core
                    .tree
                    .iter()
                    .find(|node| matches!(node.kind, crate::core::node::NodeKind::TextArea(_)))
                    .map(|node| node.id)
                    .expect("text area exists"),
                anchor: 0,
            });

        assert!(runner.active_selection_drag_requires_full_repaint());
        assert!(
            runner
                .prepare_incremental_scroll_plan(
                    DrawMode::LayoutOnly,
                    crate::render::layout::Rect::new(0, 0, viewport.w, viewport.h),
                    &[],
                )
                .is_none()
        );
    }

    struct NestedScroll;

    impl Component for NestedScroll {
        type Message = ();
        type Properties = ();
        type State = (usize, usize);

        fn create_state(&self, _: &()) -> Self::State {
            (0, 0)
        }

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, ctx: &Context<Self>) -> crate::Element {
            ScrollView::new()
                .border(true)
                .offset(ctx.state.0)
                .child(Text::new("above").height(Length::Px(3)))
                .child(
                    ScrollView::new()
                        .height(Length::Px(8))
                        .offset(ctx.state.1)
                        .children((0..20).map(|i| Text::new(format!("row {i}")).into())),
                )
                .child(Text::new("below"))
                .into()
        }
    }

    #[test]
    fn incremental_scroll_keeps_the_outer_border_fixed() {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), NestedScroll, ());
        runner.core = RuntimeCore::new_test(
            NestedScroll,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();

        // The inner view fills rows 1..9 at offset 3. Other offsets clip it at
        // the bottom border, past the end of the screen, or at the top border.
        for outer in [3, 2, 1, 4] {
            runner.core.ctx.state = (outer, 0);
            runner.core.render_element(viewport, None, None, None);
            runner.last_scroll_frames = capture_scroll_frames(&runner.core.tree);
            let (before, _) = production_paint(&runner);
            let area = before.area();

            runner.core.ctx.state = (outer, 1);
            runner.core.render_element(viewport, None, None, None);
            assert_ne!(before, production_paint(&runner).0, "inner content moved");
            runner.presentation.frame = Some(before.into());
            let current = capture_scroll_frames(&runner.core.tree);
            let plan = runner.prepare_incremental_scroll_plan(DrawMode::LayoutOnly, area, &current);
            assert_eq!(
                plan.map(|plan| plan.scroll_rows),
                (outer == 3).then_some(1..9),
                "outer offset {outer}, frames {current:?}"
            );
        }
    }

    struct ScrollWithTallerLinkedScrollbar;

    impl Component for ScrollWithTallerLinkedScrollbar {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut crate::Context<Self>) -> crate::Update {
            crate::Update::none()
        }

        fn view(&self, _: &crate::Context<Self>) -> crate::Element {
            let rows = (0..30).map(|row| crate::widgets::Text::new(format!("row {row}")).into());
            let view: crate::Element = crate::widgets::ScrollView::new().children(rows).into();
            crate::widgets::HStack::new()
                .child(
                    crate::widgets::VStack::new()
                        .child(crate::widgets::Text::new("above"))
                        .child(view.key("log")),
                )
                .child(crate::widgets::Scrollbar::new("log"))
                .into()
        }
    }

    #[test]
    fn incremental_scroll_repaints_a_linked_scrollbar_outside_the_band() {
        let mut runner =
            AppRunner::new(App::new().mouse(false), ScrollWithTallerLinkedScrollbar, ());
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        runner.core = RuntimeCore::new_test(
            ScrollWithTallerLinkedScrollbar,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        let current = capture_scroll_frames(&runner.core.tree);
        runner.last_scroll_frames = vec![crate::app::runner::ScrollFrameSnapshot {
            scroll_offset: current[0].scroll_offset + 1,
            ..current[0].clone()
        }];
        runner.presentation.frame = Some(
            Buffer::empty(crate::render::layout::Rect::new(
                0, 0, viewport.w, viewport.h,
            ))
            .into(),
        );

        let plan = runner
            .prepare_incremental_scroll_plan(
                DrawMode::LayoutOnly,
                crate::render::layout::Rect::new(0, 0, viewport.w, viewport.h),
                &current,
            )
            .expect("a pure scroll takes the fast path");
        assert_eq!(plan.scroll_rows, 1..10);
        assert!(plan.repaint_regions.contains(&Rect {
            x: 39,
            y: 0,
            w: 1,
            h: 10,
        }));
    }

    #[test]
    fn changed_scroll_content_hash_disables_incremental_scroll_plan() {
        let mut runner = make_runner();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };

        runner.core = RuntimeCore::new_test(
            ScrollWithInput,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        let current_frames = capture_scroll_frames(&runner.core.tree);
        let current = current_frames
            .first()
            .cloned()
            .expect("scroll view snapshot exists");
        assert!(current.content_hash.is_some());
        let previous = crate::app::runner::ScrollFrameSnapshot {
            scroll_offset: current.scroll_offset.saturating_sub(1),
            ..current.clone()
        };

        runner.last_scroll_frames = vec![previous.clone()];
        runner.presentation.frame = Some(
            Buffer::empty(crate::render::layout::Rect::new(
                0, 0, viewport.w, viewport.h,
            ))
            .into(),
        );

        assert!(
            runner
                .prepare_incremental_scroll_plan(
                    DrawMode::LayoutOnly,
                    crate::render::layout::Rect::new(0, 0, viewport.w, viewport.h),
                    &current_frames,
                )
                .is_some(),
            "unchanged content hash should allow the pure scroll fast path"
        );

        runner.last_scroll_frames = vec![crate::app::runner::ScrollFrameSnapshot {
            content_hash: previous.content_hash.map(|hash| hash.wrapping_add(1)),
            ..previous
        }];

        assert!(
            runner
                .prepare_incremental_scroll_plan(
                    DrawMode::LayoutOnly,
                    crate::render::layout::Rect::new(0, 0, viewport.w, viewport.h),
                    &current_frames,
                )
                .is_none(),
            "changed content hash must force a full draw so shifted rows are not stale"
        );

        // A jump by 65,537 lines must not reuse stale rows as a one-line scroll.
        let mut long = current_frames;
        long[0].content_height = 80_000;
        long[0].scroll_offset = 65_537;
        runner.last_scroll_frames = vec![crate::app::runner::ScrollFrameSnapshot {
            scroll_offset: 0,
            ..long[0].clone()
        }];
        assert!(
            runner
                .prepare_incremental_scroll_plan(
                    DrawMode::LayoutOnly,
                    crate::render::layout::Rect::new(0, 0, viewport.w, viewport.h),
                    &long
                )
                .is_none()
        );
    }

    struct BothAxesScrollView;

    impl Component for BothAxesScrollView {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
            ScrollView::new()
                .axis(crate::widgets::ScrollAxis::Both)
                .h_scrollbar(true)
                .children((0..30).map(|_| {
                    Text::new("x".repeat(60))
                        .width(Length::Auto)
                        .height(Length::Px(1))
                        .into()
                }))
                .into()
        }
    }

    // Regression: the scroll-region fast path must not include the standalone
    // horizontal scrollbar row, or vertical scrolling shifts/duplicates the bar.
    #[test]
    fn capture_scroll_frames_excludes_horizontal_scrollbar_row() {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), BothAxesScrollView, ());
        runner.core = RuntimeCore::new_test(
            BothAxesScrollView,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        let frames = capture_scroll_frames(&runner.core.tree);
        let frame = frames.first().expect("scroll view snapshot exists");

        // 60-col content overflows the 40-col viewport, so the bottom row is the
        // horizontal scrollbar. The scrollable region must stop above it (rows 0..9).
        assert_eq!(frame.scroll_rows, 0..9);
    }

    #[test]
    fn active_text_area_drag_survives_full_rerenders_from_scroll_callbacks() {
        let app = App::new().mouse(false);
        let mut runner = AppRunner::new(app, TextAreaRerenderOnScroll, ());
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 24,
            h: 5,
        };

        runner.core = RuntimeCore::new_test(
            TextAreaRerenderOnScroll,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner
            .render_element_until_scroll_stable(viewport)
            .expect("initial render should succeed");

        let text_area_id = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, crate::core::node::NodeKind::TextArea(_)))
            .map(|node| node.id)
            .expect("text area exists");
        let rect = runner.core.tree.node(text_area_id).rect;
        let x = rect.x.max(0) as u16;
        let y = rect.y.saturating_add(rect.h as i16).saturating_sub(1) as u16;

        runner.drag.active =
            crate::app::runner::ActiveDrag::TextArea(crate::app::input::drag::TextAreaDrag {
                id: text_area_id,
                anchor: 0,
            });
        runner.drag.last_pointer_pos = Some((x, y));
        if let crate::core::node::NodeKind::TextArea(node) =
            &mut runner.core.tree.node_mut(text_area_id).kind
        {
            node.cursor = 0;
            node.anchor = Some(0);
        }

        for _ in 0..5 {
            assert!(runner.tick_stationary_drag_autoscroll());

            let mut dirty = DirtyTracker::default();
            runner
                .process_pending_messages(&mut dirty)
                .expect("scroll callback should process");
            assert_eq!(dirty.level(), DirtyLevel::Full);

            runner
                .render_element_until_scroll_stable(viewport)
                .expect("drag render should preserve live text area state");
            runner.refresh_active_selection_drag_from_last_pointer();
        }

        let crate::core::node::NodeKind::TextArea(node) = &runner.core.tree.node(text_area_id).kind
        else {
            unreachable!()
        };
        assert!(
            node.scroll_offset >= 5,
            "scroll should keep advancing across drag-time rerenders"
        );
        assert!(node.cursor > 0);
        assert_eq!(node.anchor, Some(0));
    }

    #[test]
    fn hoverable_scroll_region_disables_incremental_scroll_plan_under_mouse() {
        let mut runner = make_hover_runner();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };

        runner.core = RuntimeCore::new_test(
            ScrollWithHoverableFrame,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        let current_frames = capture_scroll_frames(&runner.core.tree);
        let current = current_frames
            .first()
            .cloned()
            .expect("scroll view snapshot exists");
        let previous = crate::app::runner::ScrollFrameSnapshot {
            scroll_offset: current.scroll_offset.saturating_sub(1),
            ..current.clone()
        };

        runner.last_scroll_frames = vec![previous];
        runner.presentation.frame = Some(
            Buffer::empty(crate::render::layout::Rect::new(
                0, 0, viewport.w, viewport.h,
            ))
            .into(),
        );
        runner
            .mouse
            .last_mouse
            .set(Some((1, current.scroll_rows.start)));

        assert!(
            runner
                .prepare_incremental_scroll_plan(
                    DrawMode::LayoutOnly,
                    crate::render::layout::Rect::new(0, 0, viewport.w, viewport.h),
                    &current_frames,
                )
                .is_none()
        );
    }

    #[test]
    fn reanchor_inline_viewport_to_top_resets_stale_offset_after_resize() {
        let backend = TestBackend::new(20, 5);
        let mut terminal = Terminal::inline(backend, 2).expect("inline terminal should initialize");

        // Resize first so the viewport adopts the final terminal width.
        terminal.backend_mut().resize(12, 5);
        terminal.autoresize().expect("autoresize should succeed");

        // Push history above the viewport so it sits at a non-top offset, the
        // state `reanchor_inline_viewport_to_top` is meant to reset.
        terminal
            .insert_before(3, |buf| {
                Paragraph::new("line 1\nline 2\nline 3").render(buf.area(), buf);
            })
            .expect("history insert should succeed");
        assert!(terminal.get_frame().area().y > 0);

        reanchor_inline_viewport_to_top(&mut terminal)
            .expect("re-anchoring inline viewport should succeed");

        let area = terminal.get_frame().area();
        assert_eq!(area.y, 0);
        assert_eq!(area.height, 2);
        assert_eq!(area.width, 12);
    }

    #[test]
    fn clear_inline_transcript_surface_keeps_host_scrollback_and_reanchors_inline_viewport() {
        let backend = TestBackend::new(20, 6);
        let mut terminal = Terminal::inline(backend, 3).expect("inline terminal should initialize");

        terminal
            .insert_before(2, |buf| {
                Paragraph::new("history-1\nhistory-2").render(buf.area(), buf);
            })
            .expect("history insert should succeed");

        assert_eq!(terminal.get_frame().area().y, 2);

        clear_inline_transcript_surface(&mut terminal)
            .expect("transcript surface clear should reanchor viewport");

        let area = terminal.get_frame().area();
        assert_eq!(area.y, 0);
        assert_eq!(area.height, 3);
    }

    #[test]
    fn inline_element_commit_reuses_scratch_buffer_and_resizes_with_width() {
        let mut runner = make_runner();
        let backend = TestBackend::new(20, 8);
        let mut terminal = Terminal::inline(backend, 4).expect("inline terminal should initialize");

        assert!(runner.inline_commit_scratch.is_none());
        let rendered = runner
            .render_inline_element_commit_buffer(19, Text::new("first line").into())
            .expect("first inline element commit should produce a buffer");
        assert_eq!(rendered.area().width, 19);

        let scratch = runner
            .inline_commit_scratch
            .as_mut()
            .expect("scratch buffer should be initialized");
        assert_eq!(scratch.area().width, 19);

        terminal.backend_mut().resize(12, 8);
        terminal.autoresize().expect("autoresize should succeed");

        let rendered = runner
            .render_inline_element_commit_buffer(11, Text::new("second line").into())
            .expect("second inline element commit should produce a buffer");
        assert_eq!(rendered.area().width, 11);

        let scratch = runner
            .inline_commit_scratch
            .as_mut()
            .expect("scratch buffer should remain initialized");
        assert_eq!(scratch.area().width, 11);
    }

    #[test]
    fn transcript_replay_wraps_visual_lines_for_narrow_widths() {
        let lines = [crate::style::RichText::from(vec![crate::style::Span::new(
            "alpha beta gamma",
        )])];

        let wrapped = wrap_transcript_visual_lines(&lines, 6);
        let joined = wrapped
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>();

        assert!(joined.len() > 1);
        assert_eq!(joined.join(""), "alpha beta gamma");
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn hidden_devtools_panel_skips_frame_metrics_recording() {
        let mut runner = AppRunner::new(App::new().mouse(false), ScrollWithInput, ());
        assert!(!runner.devtools_state.borrow().visible);

        runner.record_devtools_frame_metrics(
            DrawMode::Full,
            Duration::from_millis(3),
            Duration::from_millis(1),
            Duration::from_millis(2),
        );

        assert!(runner.devtools_state.borrow().frame_history.is_empty());
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn app_metric_rows_share_context_storage_with_panel_state() {
        let mut runner = AppRunner::new(App::new().mouse(false), ScrollWithInput, ());
        runner.core.ctx.set_devtools_metrics(|| {
            [
                crate::DevToolsMetric::new("Panes", "4"),
                crate::DevToolsMetric::new("Clients", "2"),
            ]
        });

        let metrics = Rc::clone(&runner.devtools_state.borrow().app_metrics);
        assert_eq!(
            metrics.rows.borrow().as_slice(),
            [
                crate::DevToolsMetric::new("Panes", "4"),
                crate::DevToolsMetric::new("Clients", "2"),
            ]
        );
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn metrics_set_in_init_appear_in_the_first_frame() {
        let app_views = Rc::new(Cell::new(0));
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            MetricsViewCounter {
                app_views: Rc::clone(&app_views),
            },
            (),
        );
        assert!(runner.set_devtools_visible(true));
        runner.devtools_state.borrow_mut().set_active_tab(2);
        runner.install_devtools_overlay();

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);
        assert_eq!(app_views.get(), 1);
        assert!(tree_contains_text(&runner.core.tree, "1 ms"));
        assert!(!runner.apply_pending_devtools_request());
    }

    /// DevTools rebuilds its panel on its own: the app's view does not run, the frame is not
    /// counted as the app's, the result is exactly what a full paint would show, and an idle panel
    /// asks the loop for nothing.
    #[cfg(feature = "devtools")]
    #[test]
    fn devtools_panel_refreshes_alone_and_matches_a_full_paint() {
        let app_views = Rc::new(Cell::new(0));
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            MetricsViewCounter {
                app_views: Rc::clone(&app_views),
            },
            (),
        );
        assert!(runner.set_devtools_visible(true));
        runner.devtools_state.borrow_mut().set_active_tab(2);
        runner.core.init();
        let mut terminal = crate::backend::create_test_terminal(60, 20).expect("test terminal");
        runner.render(&mut terminal).expect("app frame");
        assert_eq!(app_views.get(), 1);
        assert_eq!(runner.devtools_state.borrow().frame_history.len(), 1);

        // Rows published outside `view()` reach the panel without an app frame.
        runner
            .core
            .ctx
            .set_devtools_metrics(|| [crate::DevToolsMetric::new("Age", "from update")]);
        assert_eq!(panel_wait(&mut runner), Some(Duration::ZERO));
        runner
            .render_devtools_panel_refresh(&mut terminal)
            .expect("panel refresh");

        assert!(tree_contains_text(&runner.core.tree, "from update"));
        assert_eq!(app_views.get(), 1, "the app's view must not run");
        assert_eq!(
            runner.devtools_state.borrow().frame_history.len(),
            1,
            "a panel refresh is not an app frame"
        );
        let cursor = std::cell::Cell::new(None);
        let expected = runner.with_render_context(&cursor, |ctx| {
            let mut oracle = Terminal::new(TestBackend::new(60, 20)).expect("oracle");
            oracle
                .draw(|f| crate::render::render(f, ctx))
                .expect("full paint")
                .clone()
        });
        assert_eq!(runner.presentation.frame.as_deref(), Some(&expected));

        // Nothing new to show: nothing to wake for.
        assert_eq!(panel_wait(&mut runner), None);

        // On Stats, a new app frame waits out the refresh interval instead of refreshing at once.
        runner.devtools_state.borrow_mut().set_active_tab(0);
        runner.record_devtools_frame_metrics(
            DrawMode::Full,
            Duration::from_millis(1),
            Duration::ZERO,
            Duration::ZERO,
        );
        let wait = panel_wait(&mut runner).expect("a recorded frame makes the panel stale");
        assert!(wait > Duration::ZERO && wait <= Duration::from_millis(250));
    }

    /// How long until the panel is rebuilt on its own, as the loop sees it.
    #[cfg(feature = "devtools")]
    fn panel_wait<C: Component>(runner: &mut AppRunner<C>) -> Option<Duration> {
        let now = runner.clock_now();
        runner.note_devtools_staleness(now);
        runner
            .devtools_panel_due(now)
            .map(|due| due.saturating_duration_since(now))
    }

    /// Using the panel is DevTools' business, not the app's: a panel message rebuilds only the
    /// panel, at once, and neither it nor input aimed at the panel counts as an app frame or shows
    /// up as a painted app frame.
    #[cfg(feature = "devtools")]
    #[test]
    fn devtools_panel_interaction_is_not_an_app_frame() {
        let app_views = Rc::new(Cell::new(0));
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            MetricsViewCounter {
                app_views: Rc::clone(&app_views),
            },
            (),
        );
        assert!(runner.set_devtools_visible(true));
        runner.core.init();
        let mut terminal = crate::backend::create_test_terminal(60, 20).expect("test terminal");
        runner.render(&mut terminal).expect("app frame");
        runner
            .render_devtools_panel_refresh(&mut terminal)
            .expect("catch up");
        let frames = runner.devtools_state.borrow().frame_history.len();

        let scope = runner
            .core
            .extra_root_scope()
            .expect("the panel is mounted");
        runner.core.queue.borrow_mut().push_back((
            scope,
            Box::new(crate::devtools::component::DevToolsMsg::TabChanged(
                crate::widgets::TabsEvent { index: 1 },
            )),
        ));
        let mut dirty = DirtyTracker::default();
        runner
            .process_pending_messages(&mut dirty)
            .expect("panel message");
        assert_eq!(
            dirty.level(),
            DirtyLevel::None,
            "no app frame for a tab switch"
        );
        assert_eq!(
            panel_wait(&mut runner),
            Some(Duration::ZERO),
            "a tab switch is shown at once, not after the refresh interval"
        );

        runner.frame_rendered = false;
        runner.host_frame_presented = false;
        runner
            .render_devtools_panel_refresh(&mut terminal)
            .expect("panel refresh");
        assert!(
            !runner.frame_rendered && !runner.host_frame_presented,
            "a panel refresh is not a painted app frame"
        );
        assert_eq!(app_views.get(), 1, "the app's view must not run");
        assert_eq!(runner.devtools_state.borrow().frame_history.len(), frames);
        let panel = runner.devtools_panel_rect().expect("panel");
        assert_eq!(panel.w, 60, "the Logs tab spans the width");
        let cursor = std::cell::Cell::new(None);
        let expected = runner.with_render_context(&cursor, |ctx| {
            let mut oracle = Terminal::new(TestBackend::new(60, 20)).expect("oracle");
            oracle
                .draw(|f| crate::render::render(f, ctx))
                .expect("full paint")
                .clone()
        });
        assert_eq!(runner.presentation.frame.as_deref(), Some(&expected));

        // A component inside the panel, such as the Logs tab's log view, is the panel's too.
        let log_view = (2..4096)
            .map(crate::callback::ScopeId)
            .find(|&scope| {
                runner
                    .core
                    .components
                    .display_name_for_scope(scope)
                    .is_some_and(|name| name.as_ref() == "LogViewComponent")
            })
            .expect("the Logs tab mounts a log view component");
        let mut dirty = DirtyTracker::default();
        runner.apply_component_update(
            &mut dirty,
            log_view,
            crate::core::component::UpdateLevel::Render,
        );
        assert_eq!(
            dirty.level(),
            DirtyLevel::None,
            "no app frame for the log view"
        );
        assert_eq!(panel_wait(&mut runner), Some(Duration::ZERO));
        runner
            .render_devtools_panel_refresh(&mut terminal)
            .expect("panel refresh");

        // An app frame changes nothing the Logs tab shows.
        runner.record_devtools_frame_metrics(
            DrawMode::Full,
            Duration::from_millis(1),
            Duration::ZERO,
            Duration::ZERO,
        );
        assert_eq!(panel_wait(&mut runner), None);

        // Every input event the panel receives dirties only DevTools' frame, whatever the branch
        // handling it marks; the same event elsewhere, or app work joining it in either order,
        // makes the frame the app's.
        use crate::app::input::convert::crossterm_events;
        use crate::host::HostEvent;
        use crossterm::event::{
            KeyCode as CKeyCode, KeyEvent as CKeyEvent, KeyModifiers, MouseButton as CMouseButton,
            MouseEvent as CMouseEvent, MouseEventKind,
        };
        let filter = runner
            .core
            .tree
            .iter()
            .find(|node| {
                node.key
                    .as_ref()
                    .is_some_and(|key| key.as_ref() == "devtools-filter")
            })
            .expect("the Logs tab has a filter")
            .id;
        let inside = (
            u16::try_from(panel.x).expect("x") + 1,
            u16::try_from(panel.y).expect("y") + 1,
        );
        let mouse = |kind, (column, row)| {
            HostEvent::Pointer(crossterm_events::pointer(CMouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }))
        };
        let key = HostEvent::Key(crossterm_events::key(CKeyEvent::new(
            CKeyCode::Char('x'),
            KeyModifiers::NONE,
        )));
        let paste = HostEvent::Paste("pasted".into());
        let scroll = MouseEventKind::ScrollDown;
        let drag = MouseEventKind::Drag(CMouseButton::Left);
        // (case, event, focus in the filter, pointer, DevTools' alone)
        let cases = [
            ("key in the filter", key.clone(), true, None, true),
            ("paste in the filter", paste.clone(), true, None, true),
            (
                "scroll over the panel",
                mouse(scroll, inside),
                false,
                Some(inside),
                true,
            ),
            (
                "move over the panel",
                mouse(MouseEventKind::Moved, inside),
                false,
                Some(inside),
                true,
            ),
            (
                "drag over the panel",
                mouse(drag, inside),
                false,
                Some(inside),
                true,
            ),
            ("key to the app", key, false, None, false),
            ("paste to the app", paste, false, None, false),
            (
                "scroll over the app",
                mouse(scroll, (0, 0)),
                false,
                Some((0, 0)),
                false,
            ),
        ];
        for (case, event, focus_in_filter, pointer, devtools_only) in cases {
            for (app_before, app_after) in [(false, false), (true, false), (false, true)] {
                runner.focus.focused = focus_in_filter.then_some(filter);
                runner.mouse.last_mouse.set(None);
                let mut dirty = DirtyTracker::default();
                if app_before {
                    dirty.mark_damage_paint();
                }
                let started = runner.begin_devtools_event(&event, &dirty);
                // What the loop's branch for the event leaves behind: the pointer where the event
                // is, and some mark. Which mark does not matter.
                runner.mouse.last_mouse.set(pointer);
                dirty.mark_layout();
                runner.end_devtools_event(started, &mut dirty);
                // Later in the same pass, such as a spinner coming due.
                if app_after {
                    dirty.mark_damage_paint();
                }
                let expected = devtools_only && !app_before && !app_after;
                assert_eq!(
                    dirty.devtools_input_only(),
                    expected,
                    "{case}, app work before: {app_before}, after: {app_after}"
                );
            }
        }
        runner.focus.focused = None;

        // A frame held for the frame clock or behind queued keys keeps what dirtied it.
        for continuous in [true, false] {
            let mut dirty = DirtyTracker::default();
            dirty.merge_held_frame(DirtyLevel::PaintOnly, continuous, true);
            assert!(
                dirty.devtools_input_only(),
                "held, continuous: {continuous}"
            );
            dirty.mark_damage_paint();
            assert!(
                !dirty.devtools_input_only(),
                "joined, continuous: {continuous}"
            );
            let mut dirty = DirtyTracker::default();
            dirty.merge_held_frame(DirtyLevel::PaintOnly, continuous, false);
            assert!(
                !dirty.devtools_input_only(),
                "app, continuous: {continuous}"
            );
        }

        // A DevTools-only frame is not recorded; one the app joined is.
        for (app_work, recorded) in [(false, 0), (true, 1)] {
            let mut dirty = DirtyTracker::default();
            dirty.mark_devtools_input(DirtyTracker::mark_paint);
            if app_work {
                dirty.mark_damage_paint();
            }
            runner.note_devtools_frame_provenance(&dirty);
            let before = runner.devtools_state.borrow().frame_history.len();
            runner.record_devtools_frame_metrics(
                DrawMode::PaintOnly,
                Duration::from_millis(1),
                Duration::ZERO,
                Duration::ZERO,
            );
            assert_eq!(
                runner.devtools_state.borrow().frame_history.len() - before,
                recorded,
                "app work: {app_work}"
            );
        }
    }

    /// Keys queued behind one another while typing in the panel's log filter: the next key edits
    /// the value this one fed back, so the panel has to be brought up to date between them even
    /// though no app frame is drawn.
    #[cfg(feature = "devtools")]
    #[test]
    fn queued_keys_typed_into_the_devtools_filter_all_land() {
        use crate::core::event::{KeyCode, KeyEvent, KeyMods};

        let mut runner = AppRunner::new(
            App::new().mouse(false),
            MetricsViewCounter {
                app_views: Rc::new(Cell::new(0)),
            },
            (),
        );
        assert!(runner.set_devtools_visible(true));
        runner.devtools_state.borrow_mut().set_active_tab(1);
        runner.core.init();
        let mut terminal = crate::backend::create_test_terminal(60, 20).expect("test terminal");
        runner.render(&mut terminal).expect("app frame");
        let filter = runner
            .core
            .tree
            .iter()
            .find(|node| {
                node.key
                    .as_ref()
                    .is_some_and(|key| key.as_ref() == "devtools-filter")
            })
            .expect("the Logs tab has a filter")
            .id;
        runner.focus.focused = Some(filter);

        let frames = runner.devtools_state.borrow().frame_history.len();
        // The event loop's per-key steps while more keys are queued: dispatch, drain the update,
        // reconcile without drawing.
        for ch in "fallback".chars() {
            let result =
                runner.dispatch_layered_key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE));
            let mut dirty = DirtyTracker::default();
            runner
                .drain_messages_and_commands(&mut dirty)
                .expect("drain");
            let level = if result.mark_full {
                DirtyLevel::Full
            } else if result.mark_layout {
                DirtyLevel::LayoutOnly
            } else {
                result.dirty_override.unwrap_or(dirty.level())
            };
            runner
                .reconcile_for_queued_input(&mut terminal, level)
                .expect("reconcile");
        }
        assert_eq!(runner.devtools_state.borrow().log_filter.text(), "fallback");
        assert_eq!(
            runner.devtools_state.borrow().frame_history.len(),
            frames,
            "nothing drawn mid-burst is a frame"
        );
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn context_devtools_visible_tracks_panel_and_runner_controls() {
        let mut runner = AppRunner::new(App::new().mouse(false), ScrollWithInput, ());
        assert!(!runner.core.ctx.devtools_visible());

        // The framework F12 path uses this runner-owned visibility transition.
        assert!(runner.set_devtools_visible(true));
        assert!(runner.core.ctx.devtools_visible());

        // Esc closes the panel through DevToolsState itself.
        runner.devtools_state.borrow_mut().set_visible(false);
        assert!(!runner.core.ctx.devtools_visible());

        runner.core.ctx.show_devtools();
        assert!(!runner.core.ctx.devtools_visible());
        assert!(runner.apply_pending_devtools_request());
        assert!(runner.core.ctx.devtools_visible());

        runner.core.ctx.hide_devtools();
        assert!(runner.apply_pending_devtools_request());
        assert!(!runner.core.ctx.devtools_visible());

        runner.core.ctx.toggle_devtools();
        assert!(runner.apply_pending_devtools_request());
        assert!(runner.core.ctx.devtools_visible());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn first_host_frame_carries_titles_set_during_init() {
        use crate::prelude::*;

        struct TitledChild;

        impl Component for TitledChild {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                ctx.set_title("child");
                Update::none()
            }

            fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                Text::new("child").into()
            }
        }

        struct TitledRoot {
            child: bool,
        }

        impl Component for TitledRoot {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                ctx.set_title("root");
                Update::none()
            }

            fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                if self.child {
                    crate::child(|| TitledChild, ())
                } else {
                    Text::new("root").into()
                }
            }
        }

        for (child, expected) in [(false, "root"), (true, "child")] {
            let mut runner = AppRunner::new(
                App::new().mouse(false).title("start"),
                TitledRoot { child },
                (),
            );
            let mut terminal = crate::backend::create_test_terminal(20, 4).unwrap();
            runner.core.init();
            // `render` would ask the host for its size, which CI's tty-less runners cannot answer;
            // reconcile at fixed bounds and draw, the same two steps it takes.
            let bounds = Rect {
                x: 0,
                y: 0,
                w: 20,
                h: 4,
            };
            runner.core.render_element(bounds, None, None, None);
            runner.render_paint_only(&mut terminal).unwrap();
            let output = String::from_utf8_lossy(&terminal.backend().test_output()).into_owned();
            assert!(
                output.contains(&format!("\x1b]2;{expected}\x07")),
                "first frame must carry {expected:?}: {output:?}"
            );
            assert!(!output.contains("\x1b]2;start"), "{output:?}");
        }
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn changing_the_host_default_background_resends_unchanged_cells() {
        use crate::prelude::*;

        const HOST_BG: Color = Color::Rgb(10, 11, 12);

        struct OnHostBackground;

        impl Component for OnHostBackground {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                Text::new("Q").style(Style::new().bg(HOST_BG)).into()
            }
        }

        let mut runner = AppRunner::new(App::new().mouse(false), OnHostBackground, ());
        let mut terminal = crate::backend::create_test_terminal(8, 2).unwrap();
        runner.core.init();
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 2,
        };
        runner.core.render_element(bounds, None, None, None);
        runner.render_paint_only(&mut terminal).unwrap();
        let first = terminal.backend().test_output().len();

        runner.core.ctx.set_host_default_background(Some(HOST_BG));
        runner.render_paint_only(&mut terminal).unwrap();
        let output = terminal.backend().test_output();
        let second = String::from_utf8_lossy(&output[first..]).into_owned();
        assert!(
            second.contains('Q'),
            "the unchanged cell must be sent again: {second:?}"
        );
        assert!(!second.contains("48;2;10;11;12"), "{second:?}");
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn pulsing_tint_scope_keeps_trough_concrete_and_restores_default_background_when_cleared() {
        use crate::prelude::*;
        use crate::style::EffectPulse;

        const HOST_BG: Color = Color::Rgb(10, 11, 12);
        const ALERT: Color = Color::Rgb(220, 60, 60);

        struct SplitPanes;

        impl Component for SplitPanes {
            type Message = bool;
            type Properties = ();
            type State = bool;

            fn create_state(&self, _props: &Self::Properties) -> Self::State {
                true
            }

            fn update(&mut self, pulsing: bool, ctx: &mut Context<Self>) -> Update {
                ctx.state = pulsing;
                Update::render()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let left_text = Text::new("L").style(Style::new().bg(HOST_BG));
                let left = if ctx.state {
                    let pulse = ctx.pulsing_amount(
                        "alert-tint",
                        EffectPulse::new(0.0, 0.20)
                            .period(std::time::Duration::from_millis(1000))
                            .frame_rate(10),
                    );
                    EffectScope::new()
                        .cells_only()
                        .tint_by(ALERT, pulse)
                        .child(left_text)
                } else {
                    EffectScope::new().child(left_text)
                };
                let right = Text::new("R").style(Style::new().bg(HOST_BG));
                HStack::new()
                    .child(VStack::new().width(Length::Px(4)).child(left))
                    .child(VStack::new().width(Length::Px(4)).child(right))
                    .into()
            }
        }

        let mut runner = AppRunner::new(App::new().mouse(false), SplitPanes, ());
        let mut terminal = crate::backend::create_test_terminal(8, 1).unwrap();
        runner.core.init();
        runner.core.ctx.set_host_default_background(Some(HOST_BG));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 1,
        };
        runner.core.render_element(bounds, None, None, None);
        runner.render_paint_only(&mut terminal).unwrap();

        let first = String::from_utf8_lossy(&terminal.backend().test_output()).into_owned();
        let l_pos = first.find('L').expect("left pane drawn");
        let r_pos = first.find('R').expect("right pane drawn");
        assert!(
            first[..l_pos].contains("48;2;10;11;12"),
            "pulsing pane at trough (alpha=0) must emit concrete host_bg: {:?}",
            &first[..l_pos]
        );
        assert!(
            first[l_pos..r_pos].contains("49m") && !first[l_pos..r_pos].contains("48;2;10;11;12"),
            "non-pulsing peer pane must still emit default background: {:?}",
            &first[l_pos..r_pos]
        );

        let before_clear = terminal.backend().test_output().len();
        runner.core.ctx.state = false;
        runner.core.render_element(bounds, None, None, None);
        runner.render_paint_only(&mut terminal).unwrap();

        let output = terminal.backend().test_output();
        let cleared = String::from_utf8_lossy(&output[before_clear..]).into_owned();
        assert!(
            cleared.contains('L'),
            "clearing the pulse at trough must resend unchanged host_bg cells: {cleared:?}"
        );
        assert!(
            !cleared.contains("48;2;10;11;12"),
            "cleared pane must return to default background: {cleared:?}"
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn fg_only_pulse_non_moving_pulse_and_covering_sibling_keep_default_background() {
        use crate::prelude::*;
        use crate::style::{ColorTransform, EffectPulse};

        const HOST_BG: Color = Color::Rgb(10, 11, 12);
        const ALERT: Color = Color::Rgb(220, 60, 60);

        struct Cases;

        impl Component for Cases {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let pulse = ctx.pulsing_amount(
                    "shared-pulse",
                    EffectPulse::new(0.0, 0.25)
                        .period(std::time::Duration::from_millis(1000))
                        .frame_rate(10),
                );
                // 1) Foreground-only pulse: background never moves off HOST_BG.
                let fg_only = EffectScope::new()
                    .transform_fg(ColorTransform::tint(ALERT, pulse))
                    .child(Text::new("F").style(Style::new().bg(HOST_BG)));
                // 2) Background pulse toward HOST_BG itself: HOST_BG never moves.
                let toward_host = EffectScope::new()
                    .transform_bg(ColorTransform::opacity_toward(pulse, HOST_BG))
                    .child(Text::new("O").style(Style::new().bg(HOST_BG)));
                // 3) Later ZStack sibling painting HOST_BG over a pulsing scope beneath it.
                let covered = ZStack::new()
                    .child(
                        EffectScope::new()
                            .tint_by(ALERT, pulse)
                            .child(Text::new("B").style(Style::new().bg(HOST_BG))),
                    )
                    .child(
                        VStack::new()
                            .style(Style::new().bg(HOST_BG))
                            .child(Text::new("C").style(Style::new().bg(HOST_BG))),
                    );

                HStack::new()
                    .child(VStack::new().width(Length::Px(3)).child(fg_only))
                    .child(VStack::new().width(Length::Px(3)).child(toward_host))
                    .child(VStack::new().width(Length::Px(3)).child(covered))
                    .into()
            }
        }

        let mut runner = AppRunner::new(App::new().mouse(false), Cases, ());
        let mut terminal = crate::backend::create_test_terminal(9, 1).unwrap();
        runner.core.init();
        runner.core.ctx.set_host_default_background(Some(HOST_BG));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 9,
            h: 1,
        };
        runner.core.render_element(bounds, None, None, None);
        runner.render_paint_only(&mut terminal).unwrap();

        let output = String::from_utf8_lossy(&terminal.backend().test_output()).into_owned();
        assert!(
            output.contains('F') && output.contains('O') && output.contains('C'),
            "{output:?}"
        );
        assert!(
            !output.contains("48;2;10;11;12"),
            "fg-only pulse, non-moving pulse, and covering sibling must all keep default background: {output:?}"
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn pulsing_label_effects_keep_only_overflowing_label_cells_concrete() {
        use crate::prelude::*;
        use crate::{EffectPulse, LabelPresentation};

        const HOST_BG: Color = Color::Rgb(10, 11, 12);
        struct Labels;
        impl Component for Labels {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                let pulse = ctx.pulsing_amount("label", EffectPulse::new(0.0, 0.3));
                let presentation = LabelPresentation::new()
                    .overflow(Overflow::Clip)
                    .overflow_effect(VisualEffect::tint(Color::Red, pulse).background_only());
                let style = Style::new().bg(HOST_BG);
                Canvas::new()
                    .child_at(
                        Rect {
                            x: 0,
                            y: 0,
                            w: 4,
                            h: 1,
                        },
                        Text::new("LABEL")
                            .style(style)
                            .presentation(presentation.clone()),
                    )
                    .child_at(
                        Rect {
                            x: 4,
                            y: 0,
                            w: 4,
                            h: 1,
                        },
                        Text::new("FIT")
                            .style(style)
                            .presentation(presentation.clone()),
                    )
                    .child_at(
                        Rect {
                            x: 0,
                            y: 1,
                            w: 8,
                            h: 1,
                        },
                        DraggableTabBar::new()
                            .tab(DraggableTab::new("TABS LONG"))
                            .tab_max_width(Some(4))
                            .show_close_buttons(false)
                            .style(style)
                            .label_presentation(presentation),
                    )
                    .into()
            }
        }

        let mut runner = AppRunner::new(App::new().mouse(false), Labels, ());
        let mut terminal = crate::backend::create_test_terminal(8, 2).unwrap();
        runner.core.init();
        runner.core.ctx.set_host_default_background(Some(HOST_BG));
        runner.core.render_element(
            Rect {
                x: 0,
                y: 0,
                w: 8,
                h: 2,
            },
            None,
            None,
            None,
        );
        runner.render_paint_only(&mut terminal).unwrap();

        let frame = runner.presentation.frame.as_ref().unwrap();
        assert_eq!(
            std::array::from_fn(|x| frame[(x as u16, 0)].solid_background),
            [true, true, true, true, false, false, false, false]
        );
        assert_eq!(
            std::array::from_fn(|x| frame[(x as u16, 1)].solid_background),
            [false, true, true, true, true, false, false, false]
        );
        let output = String::from_utf8_lossy(&terminal.backend().test_output()).into_owned();
        assert!(output.contains("48;2;10;11;12"), "{output:?}");
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn pulsing_background_respects_covering_paint() {
        use crate::prelude::*;
        use crate::{CellEffect, EffectCell, EffectContext, EffectPulse, LabelPresentation};
        use std::sync::Arc;

        #[derive(Debug)]
        struct RestoreBackdrop;

        impl CellEffect for RestoreBackdrop {
            fn apply(&self, _: &mut EffectCell, _: &EffectContext) {}

            fn uses_backdrop(&self) -> bool {
                true
            }

            fn apply_with_backdrop(
                &self,
                cell: &mut EffectCell,
                under: &EffectCell,
                _: &EffectContext,
            ) {
                *cell = under.clone();
            }
        }

        const HOST_BG: Color = Color::Rgb(10, 11, 12);
        const HALF_HOST_BG: Paint = Paint::rgba(10, 11, 12, 128);

        #[derive(Clone, Copy, Debug)]
        enum Cover {
            AlphaCenter,
            ZStack,
            Text,
            ThemedText,
            BackdropLabel,
            MaskedLabel,
            ZStackWithThemeBackground,
        }

        impl Component for Cover {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let pulse = ctx.pulsing_amount("tint", EffectPulse::new(0.0, 0.25));
                let underlay = EffectScope::new()
                    .tint_by(Color::Red, pulse)
                    .child(Text::new("abcd").style(Style::new().bg(HOST_BG)));
                let host_style = Style::new().bg(HOST_BG);
                let cover: Element = match self {
                    Self::AlphaCenter => Center::new().style(Style::new().bg(HALF_HOST_BG)).into(),
                    Self::ZStack => ZStack::new().style(host_style).into(),
                    Self::Text => Text::new("T").style(host_style).into(),
                    Self::MaskedLabel => Text::new("COVER")
                        .style(host_style)
                        .presentation(
                            LabelPresentation::new()
                                .overflow(Overflow::Clip)
                                .overflow_effect(VisualEffect::Clipped {
                                    bounds: None,
                                    mask: Some(Arc::new(crate::CellMask {
                                        origin: (0, 0),
                                        w: 4,
                                        h: 1,
                                        bits: Arc::from([0b0101]),
                                    })),
                                    inner: Box::new(VisualEffect::tint(Color::Red, pulse)),
                                }),
                        )
                        .into(),
                    Self::BackdropLabel => Text::new("COVER")
                        .style(host_style)
                        .presentation(
                            LabelPresentation::new()
                                .overflow(Overflow::Clip)
                                .overflow_effect(VisualEffect::Clipped {
                                    bounds: Some(Rect {
                                        x: 2,
                                        y: 0,
                                        w: 2,
                                        h: 1,
                                    }),
                                    mask: None,
                                    inner: Box::new(VisualEffect::Custom(Arc::new(
                                        RestoreBackdrop,
                                    ))),
                                }),
                        )
                        .into(),
                    Self::ThemedText => Text::new("T")
                        .style(host_style)
                        .span(Span::new("A").bg(HALF_HOST_BG))
                        .into(),
                    Self::ZStackWithThemeBackground => ZStack::new().into(),
                };
                let cover = match self {
                    Self::ThemedText | Self::ZStackWithThemeBackground => ThemeProvider::new(
                        Theme::default().primary(host_style.fg(Paint::rgba(220, 220, 220, 128))),
                    )
                    .child(cover)
                    .into(),
                    _ => cover,
                };
                ZStack::new().child(underlay).child(cover).into()
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 1,
        };
        for (cover, expected) in [
            (Cover::AlphaCenter, [true; 4]),
            (Cover::ZStack, [false; 4]),
            (Cover::Text, [false, true, true, true]),
            (Cover::ThemedText, [false, true, true, true]),
            (Cover::BackdropLabel, [false, false, true, true]),
            (Cover::MaskedLabel, [true, false, true, false]),
            (Cover::ZStackWithThemeBackground, [true; 4]),
        ] {
            let mut runner = AppRunner::new(App::new().mouse(false), cover, ());
            let mut terminal = crate::backend::create_test_terminal(4, 1).unwrap();
            runner.core.init();
            runner.core.ctx.set_host_default_background(Some(HOST_BG));
            runner.core.render_element(bounds, None, None, None);
            runner.render_paint_only(&mut terminal).unwrap();

            let frame = runner.presentation.frame.as_ref().unwrap();
            assert_eq!(
                std::array::from_fn(|x| frame[(x as u16, 0)].solid_background),
                expected,
                "{cover:?}"
            );
            let output = terminal.backend().test_output();
            let output = String::from_utf8_lossy(&output);
            assert_eq!(
                output.contains("48;2;10;11;12"),
                expected.contains(&true),
                "{cover:?}: {output:?}"
            );
        }
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn pulsing_background_survives_overlay_compositing_at_trough() {
        use crate::prelude::*;
        use crate::style::EffectPulse;

        const HOST_BG: Color = Color::Rgb(10, 11, 12);

        struct CoveredPulse {
            surface: Color,
            backdrop: Color,
        }

        impl Component for CoveredPulse {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let pulse = ctx.pulsing_amount("tint", EffectPulse::new(0.0, 0.25));
                ZStack::new()
                    .child(
                        EffectScope::new()
                            .tint_by(Color::Red, pulse)
                            .child(VStack::new().style(Style::new().bg(HOST_BG))),
                    )
                    .child(
                        Modal::new()
                            .width(Length::Px(4))
                            .height(Length::Px(1))
                            .border(false)
                            .padding(0)
                            .frame_style(Style::new().bg(self.surface))
                            .backdrop_style(Style::new().bg(self.backdrop))
                            .child(Text::new("OVER")),
                    )
                    .into()
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 1,
        };
        for (opacity, surface, backdrop, expected_rgb) in [
            (0.5, HOST_BG, Color::Transparent, true),
            (1.0, Color::Transparent, Color::Transparent, true),
            (1.0, HOST_BG, Color::Transparent, false),
            (1.0, Color::Transparent, HOST_BG, false),
        ] {
            let component = CoveredPulse { surface, backdrop };
            let mut runner = AppRunner::new(App::new().mouse(false), component, ());
            let mut terminal = crate::backend::create_test_terminal(bounds.w, bounds.h).unwrap();
            runner.core.init();
            runner.core.ctx.set_host_default_background(Some(HOST_BG));
            runner.core.render_element(bounds, None, None, None);

            let mut overlays = runner.core.tree.overlay_roots().to_vec();
            assert_eq!(overlays.len(), 1);
            // Set the compositor's visibility directly, keeping the pulse on its first frame.
            overlays[0].opacity = opacity;
            runner.core.tree.set_overlay_roots(overlays);
            runner.render_paint_only(&mut terminal).unwrap();

            let output = terminal.backend().test_output();
            let output = String::from_utf8_lossy(&output);
            let overlay = output.find("OVER").expect("overlay text drawn");
            assert_eq!(
                output[..overlay].contains("48;2;10;11;12"),
                expected_rgb,
                "opacity={opacity} surface={surface:?} backdrop={backdrop:?}: {output:?}"
            );
        }
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn pulsing_background_tracks_animated_background_opacity() {
        use crate::prelude::*;
        use crate::style::EffectPulse;

        const HOST_BG: Color = Color::Rgb(10, 11, 12);

        #[derive(Debug)]
        struct Layers {
            opacity: f32,
            fg_only: bool,
            target: Option<Color>,
            pulse_on_top: bool,
        }

        impl Component for Layers {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let pulse = ctx.pulsing_amount("tint", EffectPulse::new(0.0, 0.25));
                let pane = |name| {
                    VStack::new()
                        .style(Style::new().bg(HOST_BG))
                        .child(Text::new(name))
                };
                let layer = |name, pulsing| -> Element {
                    if pulsing {
                        EffectScope::new()
                            .tint_by(Color::Red, pulse)
                            .child(pane(name))
                            .into()
                    } else {
                        pane(name).into()
                    }
                };
                let mut top = Animated::new(layer("TOP", self.pulse_on_top))
                    .opacity(self.opacity)
                    .opacity_fg_only(self.fg_only);
                if let Some(target) = self.target {
                    top = top.opacity_target(target);
                }
                ZStack::new()
                    .child(layer("BASE", !self.pulse_on_top))
                    .child(top)
                    .into()
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 1,
        };
        for (opacity, fg_only, target, pulse_on_top, keep_rgb) in [
            (0.5, false, None, false, true),
            (0.0, false, None, false, true),
            (0.0, false, None, true, false),
            (0.5, true, None, false, false),
            (0.0, true, None, true, true),
            (0.5, false, Some(HOST_BG), false, false),
            (0.0, false, Some(HOST_BG), true, false),
        ] {
            let component = Layers {
                opacity,
                fg_only,
                target,
                pulse_on_top,
            };
            let mut runner = AppRunner::new(App::new().mouse(false), component, ());
            let mut terminal = crate::backend::create_test_terminal(bounds.w, bounds.h).unwrap();
            runner.core.init();
            runner.core.ctx.set_host_default_background(Some(HOST_BG));
            runner.core.render_element(bounds, None, None, None);
            runner.render_paint_only(&mut terminal).unwrap();

            let output = terminal.backend().test_output();
            let output = String::from_utf8_lossy(&output);
            assert_eq!(
                output.contains("48;2;10;11;12"),
                keep_rgb,
                "opacity={opacity} fg_only={fg_only} target={target:?} pulse_on_top={pulse_on_top}: {output:?}"
            );
        }
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn pulsing_background_resends_live_text_when_only_background_ownership_changes() {
        use crate::TextSource;
        use crate::prelude::*;
        use crate::style::EffectPulse;

        const HOST_BG: Color = Color::Rgb(10, 11, 12);

        struct LiveCover(TextSource);

        impl Component for LiveCover {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let pulse = ctx.pulsing_amount("tint", EffectPulse::new(0.0, 0.25));
                ZStack::new()
                    .child(
                        EffectScope::new()
                            .tint_by(Color::Red, pulse)
                            .child(VStack::new().style(Style::new().bg(HOST_BG))),
                    )
                    .child(VStack::new().child(Text::from_source(self.0.clone()).fade_overflow(2)))
                    .into()
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 4,
        };
        let source = TextSource::new([Span::new("LIVE tail").bg(HOST_BG)]);
        let mut runner = AppRunner::new(App::new().mouse(false), LiveCover(source.clone()), ());
        let mut terminal = crate::backend::create_test_terminal(bounds.w, bounds.h).unwrap();
        runner.core.init();
        runner.core.ctx.set_host_default_background(Some(HOST_BG));
        runner.core.render_element(bounds, None, None, None);
        runner.render_paint_only(&mut terminal).unwrap();
        assert!(!runner.presentation.frame.as_ref().unwrap()[(0, 0)].solid_background);
        let before = terminal.backend().test_output().len();

        assert!(source.set([Span::new("LIVE tail").bg(Color::Transparent)]));
        let refresh = runner.core.tree.refresh_live_terminals_detailed();
        let area = terminal.get_frame().area();
        let plan = runner
            .plan_live_damage(&refresh, &Default::default(), area)
            .expect("live text qualifies for a row repaint");
        runner.draw_rows_to_terminal(&mut terminal, &plan).unwrap();

        let output = terminal.backend().test_output();
        let output = String::from_utf8_lossy(&output[before..]);
        // The fade can emit an SGR sequence between glyphs in the label.
        let text = output
            .find('L')
            .expect("unchanged logical cells must be resent");
        assert!(output[..text].contains("48;2;10;11;12"), "{output:?}");
        assert!(runner.presentation.frame.as_ref().unwrap()[(0, 0)].solid_background);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn pulsing_background_in_scroll_band_disables_host_scroll() {
        use crate::prelude::*;
        use crate::style::EffectPulse;

        const HOST_BG: Color = Color::Rgb(10, 11, 12);

        struct ScrollingUnderPulse;

        impl Component for ScrollingUnderPulse {
            type Message = ();
            type Properties = ();
            type State = usize;

            fn create_state(&self, _: &()) -> usize {
                0
            }

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let scroll = ScrollView::new()
                    .scrollbar(false)
                    .show_scroll_indicators(false)
                    .offset(ctx.state)
                    .children((0..8).map(|row| {
                        Text::new(format!("row {row}"))
                            .style(Style::new().bg(HOST_BG))
                            .into()
                    }));
                let pulse = ctx.pulsing_amount("tint", EffectPulse::new(0.0, 0.25));
                ZStack::new()
                    .child(scroll)
                    .child(
                        VStack::new().child(
                            EffectScope::new()
                                .tint_by(Color::Red, pulse)
                                .child(Spacer::new().height(Length::Px(1))),
                        ),
                    )
                    .into()
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 8,
            h: 4,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), ScrollingUnderPulse, ());
        let mut terminal = crate::backend::create_test_terminal(8, 4).unwrap();
        runner.core.init();
        runner.core.ctx.set_host_default_background(Some(HOST_BG));
        runner.core.render_element(bounds, None, None, None);
        runner.render_paint_only(&mut terminal).unwrap();

        let ownership = |frame: &crate::app::presentation::RetainedFrame| {
            frame
                .as_slice()
                .iter()
                .map(|cell| cell.solid_background)
                .collect::<Vec<_>>()
        };
        let frame = runner.presentation.frame.as_ref().unwrap();
        let previous = ownership(frame);
        assert!(frame[(0, 0)].solid_background);
        assert!(!frame[(0, 1)].solid_background);
        let before_scroll = terminal.backend().test_output().len();
        runner.core.ctx.state = 1;
        runner.core.render_element(bounds, None, None, None);
        let frame_area = crate::render::layout::Rect::new(0, 0, 8, 4);
        let current_scroll_frames = capture_scroll_frames(&runner.core.tree);
        assert!(
            runner
                .prepare_incremental_scroll_plan(
                    DrawMode::LayoutOnly,
                    frame_area,
                    &current_scroll_frames
                )
                .is_some()
        );
        runner
            .draw_current_tree(&mut terminal, DrawMode::LayoutOnly)
            .unwrap();

        assert_eq!(
            ownership(runner.presentation.frame.as_ref().unwrap()),
            previous
        );
        let output = terminal.backend().test_output();
        let scroll = String::from_utf8_lossy(&output[before_scroll..]);
        assert!(!scroll.contains("\x1b[1;4r"), "{scroll:?}");
        assert!(scroll.contains("48;2;10;11;12"), "{scroll:?}");
    }

    #[test]
    fn context_set_title_replaces_the_app_title_only_when_it_changes() {
        let mut runner =
            AppRunner::new(App::new().mouse(false).title("start"), ScrollWithInput, ());
        assert!(!runner.apply_pending_title_request());

        runner.core.ctx.set_title("start");
        assert!(!runner.apply_pending_title_request());

        runner.core.ctx.set_title("first");
        runner.core.ctx.set_title("second");
        assert!(runner.apply_pending_title_request());
        assert_eq!(runner.title.as_deref(), Some("second"));
        assert!(!runner.apply_pending_title_request());

        runner.core.ctx.set_title("a\x07b\x1b]2;c\u{9c}");
        assert!(runner.apply_pending_title_request());
        assert_eq!(runner.title.as_deref(), Some("ab]2;c"));
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn disabled_metrics_config_skips_frame_history_even_when_visible() {
        let mut runner = AppRunner::new(
            App::new().mouse(false).devtools_config(DevToolsConfig {
                logs: true,
                metrics: false,
                show_framework_logs: true,
            }),
            ScrollWithInput,
            (),
        );
        runner.devtools_state.borrow_mut().set_visible(true);

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        runner.core = RuntimeCore::new_test(
            ScrollWithInput,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        runner.record_devtools_frame_metrics(
            DrawMode::LayoutOnly,
            Duration::from_millis(5),
            Duration::from_millis(2),
            Duration::from_millis(1),
        );

        assert!(runner.devtools_state.borrow().frame_history.is_empty());
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn visible_metrics_config_records_frame_history() {
        let mut runner = AppRunner::new(App::new().mouse(false), ScrollWithInput, ());
        runner.devtools_state.borrow_mut().set_visible(true);

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        runner.core = RuntimeCore::new_test(
            ScrollWithInput,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);

        runner
            .devtools_state
            .borrow_mut()
            .push_frame_metrics(crate::devtools::FrameMetrics {
                timestamp: Instant::now(),
                dirty_level: "baseline".to_string(),
                total_duration: Duration::from_millis(1),
                reconcile_duration: Duration::from_millis(1),
                draw_duration: Duration::from_millis(1),
                node_count: 1,
                overlay_count: 0,
                memo_hits: 0,
                memo_misses: 0,
                memo_miss_reasons: Vec::new(),
                attributions: Vec::new(),
                component_timings: Vec::new(),
                input_sourced_full: false,
            });
        let baseline = runner.devtools_state.borrow().frame_history.len();

        runner.record_devtools_frame_metrics(
            DrawMode::PaintOnly,
            Duration::from_millis(7),
            Duration::ZERO,
            Duration::from_millis(4),
        );

        assert_eq!(
            runner.devtools_state.borrow().frame_history.len(),
            baseline + 1
        );
    }

    #[cfg(feature = "devtools")]
    #[test]
    fn memo_component_hit_reaches_devtools_frame_history() {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), MemoMetricsRoot, ());
        runner.core = RuntimeCore::new_test(
            MemoMetricsRoot,
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner.core.render_element(viewport, None, None, None);
        let _ = crate::core::nested::take_memo_frame_stats();

        runner.devtools_state.borrow_mut().set_visible(true);
        crate::core::nested::set_frame_diagnostics_enabled(true);
        runner.core.render_element(viewport, None, None, None);
        runner.record_devtools_frame_metrics(
            DrawMode::Full,
            Duration::from_millis(1),
            Duration::from_millis(1),
            Duration::ZERO,
        );
        crate::core::nested::set_frame_diagnostics_enabled(false);

        let frame = runner
            .devtools_state
            .borrow()
            .latest_frame()
            .cloned()
            .expect("visible metrics should record a frame");
        assert_eq!((frame.memo_hits, frame.memo_misses), (1, 0));
    }

    #[cfg(feature = "image")]
    #[test]
    fn corrupt_pixel_stream_settles_to_alt_size_in_first_runner_render() {
        use std::io::Cursor;

        use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

        use crate::widgets::{Image, VStack};

        let rgba = RgbaImage::from_pixel(47, 37, Rgba([0x22, 0x44, 0x88, 0xFF]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut out, ImageFormat::Png)
            .expect("png encoding should succeed");
        let mut png = out.into_inner();
        let idat = png
            .windows(4)
            .position(|w| w == b"IDAT")
            .expect("png should contain an IDAT chunk");
        png.truncate(idat + 8);

        struct BrokenImageView(Vec<u8>);

        impl Component for BrokenImageView {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
                VStack::new()
                    .child(Image::from_bytes(self.0.clone()).alt("broken"))
                    .into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 20,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), BrokenImageView(png.clone()), ());
        runner.core = RuntimeCore::new_test(
            BrokenImageView(png),
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner
            .render_element_until_scroll_stable(viewport)
            .expect("first runner render should settle");

        let image_node = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, crate::core::node::NodeKind::Image(_)))
            .expect("image node should exist");
        assert_eq!((image_node.rect.w, image_node.rect.h), (6, 1));
    }

    #[cfg(feature = "image")]
    #[test]
    fn corrupt_pixel_stream_settles_with_more_than_128_unique_images() {
        use std::io::Cursor;

        use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

        use crate::widgets::{Image, VStack};

        let rgba = RgbaImage::from_pixel(49, 39, Rgba([0x22, 0x44, 0x88, 0xFF]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut out, ImageFormat::Png)
            .expect("png encoding should succeed");
        let mut broken_png = out.into_inner();
        let idat = broken_png
            .windows(4)
            .position(|w| w == b"IDAT")
            .expect("png should contain an IDAT chunk");
        broken_png.truncate(idat + 8);

        let mut images = Vec::with_capacity(130);
        images.push((broken_png, Some("broken")));
        for idx in 1..=129u16 {
            let rgba = RgbaImage::from_pixel(1, 1, Rgba([idx as u8, (idx >> 8) as u8, 0x55, 0xFF]));
            let mut buf = Cursor::new(Vec::new());
            DynamicImage::ImageRgba8(rgba)
                .write_to(&mut buf, ImageFormat::Png)
                .expect("png encoding should succeed");
            images.push((buf.into_inner(), None));
        }

        struct ManyImagesView(Vec<(Vec<u8>, Option<&'static str>)>);

        impl Component for ManyImagesView {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
                let mut stack = VStack::new();
                for (bytes, alt) in &self.0 {
                    let mut img = Image::from_bytes(bytes.clone());
                    if let Some(alt) = alt {
                        img = img.alt(*alt);
                    }
                    stack = stack.child(img);
                }
                stack.into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 200,
        };
        let mut runner =
            AppRunner::new(App::new().mouse(false), ManyImagesView(images.clone()), ());
        runner.core = RuntimeCore::new_test(
            ManyImagesView(images),
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();
        runner
            .render_element_until_scroll_stable(viewport)
            .expect("first runner render should settle");

        let first_image_id = runner.core.tree.node(runner.core.tree.root).children[0];
        let first_image_node = runner.core.tree.node(first_image_id);
        assert_eq!((first_image_node.rect.w, first_image_node.rect.h), (6, 1));
    }

    #[cfg(feature = "image")]
    #[test]
    fn recovered_image_path_invalidates_failed_decode_cache() {
        use std::io::Cursor;

        use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

        use crate::widgets::{Image, VStack};

        let path = std::env::temp_dir().join(format!(
            "tui-lipan-image-recover-{}.png",
            std::process::id()
        ));

        let rgba = RgbaImage::from_pixel(40, 40, Rgba([0x22, 0x44, 0x88, 0xFF]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut out, ImageFormat::Png)
            .expect("png encoding should succeed");
        let valid_png = out.into_inner();

        let idat = valid_png
            .windows(4)
            .position(|w| w == b"IDAT")
            .expect("png should contain an IDAT chunk");
        std::fs::write(&path, &valid_png[..idat + 8]).expect("write truncated png");

        struct PathImageView(String);

        impl Component for PathImageView {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
                VStack::new()
                    .child(Image::new(self.0.clone()).alt("broken"))
                    .into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 20,
        };
        let path_str = path.to_string_lossy().into_owned();
        let mut runner =
            AppRunner::new(App::new().mouse(false), PathImageView(path_str.clone()), ());
        runner.core = RuntimeCore::new_test(
            PathImageView(path_str),
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();

        runner
            .render_element_until_scroll_stable(viewport)
            .expect("initial broken render should settle");
        let broken_node = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, crate::core::node::NodeKind::Image(_)))
            .expect("image node should exist");
        assert_eq!((broken_node.rect.w, broken_node.rect.h), (6, 1));

        std::fs::write(&path, &valid_png).expect("write valid png");
        runner
            .render_element_until_scroll_stable(viewport)
            .expect("recovered image render should settle");
        let recovered_node = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, crate::core::node::NodeKind::Image(_)))
            .expect("image node should exist");
        assert_eq!((recovered_node.rect.w, recovered_node.rect.h), (4, 2));

        let _ = std::fs::remove_file(&path);
    }

    #[cfg(feature = "image")]
    #[test]
    fn more_than_1024_corrupt_images_converge_without_thrashing_failed_cache() {
        use std::io::Cursor;

        use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

        use crate::widgets::{Image, VStack};

        let rgba = RgbaImage::from_pixel(47, 37, Rgba([0x22, 0x44, 0x88, 0xFF]));
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut out, ImageFormat::Png)
            .expect("png encoding should succeed");
        let mut template = out.into_inner();
        let idat = template
            .windows(4)
            .position(|w| w == b"IDAT")
            .expect("png should contain an IDAT chunk");
        template.truncate(idat + 8);

        let sources: Vec<Vec<u8>> = (0..1025u16)
            .map(|idx| {
                let mut bytes = template.clone();
                bytes.extend_from_slice(&idx.to_le_bytes());
                bytes
            })
            .collect();

        struct ManyBrokenImagesView(Vec<Vec<u8>>);

        impl Component for ManyBrokenImagesView {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _props: &Self::Properties) -> Self::State {}

            fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
                let mut stack = VStack::new();
                for bytes in &self.0 {
                    stack = stack.child(Image::from_bytes(bytes.clone()).alt("broken"));
                }
                stack.into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 2000,
        };
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            ManyBrokenImagesView(sources.clone()),
            (),
        );
        runner.core = RuntimeCore::new_test(
            ManyBrokenImagesView(sources),
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        )
        .into();
        runner.core.init();

        runner
            .render_element_until_scroll_stable(viewport)
            .expect("1025 corrupt images should converge within pass cap");
        assert!(
            !runner.render_stability_pending,
            "first render with 1025 corrupt images must settle without arming another frame"
        );

        let epoch_after_first = crate::widgets::internal::image_measure_invalidation_epoch();
        runner
            .render_element_until_scroll_stable(viewport)
            .expect("subsequent render should stay settled");
        assert!(
            !runner.render_stability_pending,
            "subsequent render must stay settled"
        );
        assert_eq!(
            crate::widgets::internal::image_measure_invalidation_epoch(),
            epoch_after_first,
            "failed-source cache must not evict and re-bump epoch across passes"
        );

        let children = &runner.core.tree.node(runner.core.tree.root).children;
        assert_eq!(children.len(), 1025);
        for &child_id in &[children[0], children[1024]] {
            let node = runner.core.tree.node(child_id);
            assert_eq!((node.rect.w, node.rect.h), (6, 1));
        }
    }
}
