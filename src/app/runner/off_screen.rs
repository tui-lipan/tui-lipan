//! Laying an app out and capturing it without a screen to draw on.

use std::time::Duration;

use super::render_service::{DrawMode, HostScreen, RENDER_STABILITY_MAX_PASSES, Screen as _};
use super::{ActiveDrag, AppRunner, DirtyLevel, DirtyTracker};
use crate::Result;
use crate::app::focus_service;
use crate::app::input::focus::{self, FocusDirection};
use crate::core::component::Component;
use crate::core::node::NodeId;
use crate::host::{PixelSize, PresentOutcome, PresentationFrame};
use crate::style::Rect;
use crate::ui_snapshot::{UiSnapshot, UiSnapshotOptions};

impl<C: Component> AppRunner<C> {
    /// Start the app laid out at `bounds`.
    pub(crate) fn start_off_screen(&mut self, bounds: Rect) {
        self.core.set_viewport(bounds);
        self.core.init();
        self.sync_runtime_config_after_init();
        self.take_up_copy_feedback(&mut DirtyTracker::default());
        self.lay_out(bounds);
    }

    /// Lay out and resolve focus for one off-screen frame.
    pub(crate) fn lay_out(&mut self, bounds: Rect) {
        self.last_bounds = bounds;
        #[cfg(feature = "devtools")]
        let started = web_time::Instant::now();
        #[cfg(feature = "terminal")]
        let _ = self.refresh_live_terminals_detailed();
        #[cfg(feature = "devtools")]
        self.install_devtools_overlay();
        // Settling can move focus under views that asked where it was; rebuild those.
        for _ in 0..RENDER_STABILITY_MAX_PASSES {
            let drag_scope = self.drag_layout_collapse_scope();
            self.core.render_element(
                bounds,
                self.focus.focused,
                self.focus.focused_key.as_ref(),
                self.mouse.hovered,
            );
            drop(drag_scope);
            self.core.tree.refresh_live_texts();
            self.apply_pending_title_request();
            self.settle_after_reconcile();
            // The inspector may have found another widget at its cell.
            #[cfg(feature = "devtools")]
            let panel_stale = std::mem::take(&mut self.devtools_panel_refresh_now);
            #[cfg(not(feature = "devtools"))]
            let panel_stale = false;
            if !panel_stale && !self.core.views_read_stale_focus() {
                break;
            }
        }
        #[cfg(feature = "devtools")]
        self.trace_off_screen_frame(started.elapsed());
        self.clear_dirty_scopes();
    }

    /// TestBackend captures repaint the entire realized tree on demand, so
    /// it needs current live snapshots but has no retained damage to preserve.
    pub(crate) fn refresh_after_key(&mut self, level: DirtyLevel) -> Result<()> {
        let bounds = self.core.viewport();
        if level == DirtyLevel::Full || bounds != self.last_bounds {
            self.lay_out(bounds);
            return Ok(());
        }
        #[cfg(feature = "devtools")]
        let started = web_time::Instant::now();
        #[cfg(feature = "terminal")]
        let _ = self.refresh_live_terminals_detailed();
        if level == DirtyLevel::LayoutOnly {
            if !self.reconcile_scoped_layout(bounds)? {
                self.lay_out(bounds);
                return Ok(());
            }
            self.settle_after_reconcile();
            if self.core.views_read_stale_focus() {
                self.lay_out(bounds);
                return Ok(());
            }
        }
        self.core.tree.refresh_live_texts();
        self.apply_pending_title_request();
        #[cfg(feature = "devtools")]
        {
            let laid_out = level == DirtyLevel::LayoutOnly;
            let took = if laid_out {
                started.elapsed()
            } else {
                Duration::ZERO
            };
            self.trace_off_screen_frame(took);
            // The panel shows the trace, which is over now.
            if self.devtools_panel_refresh_now {
                self.lay_out(bounds);
            }
        }
        Ok(())
    }

    /// Run everything that is queued, and what that queues. Returns whether there is something new
    /// to show.
    pub(crate) fn run_queued(&mut self) -> Result<bool> {
        let mut dirty = DirtyTracker::default();
        loop {
            self.drain_messages_and_commands(&mut dirty)?;
            if self.core.queue.borrow().is_empty() {
                break;
            }
        }
        if self.apply_framework_commands() {
            dirty.mark_full();
        }
        if self.apply_pending_devtools_request() {
            dirty.mark_full();
        }
        self.take_up_copy_feedback(&mut dirty);
        #[cfg(feature = "devtools")]
        if std::mem::take(&mut self.devtools_panel_refresh_now) {
            dirty.mark_full();
        }
        Ok(dirty.is_dirty()
            | self.core.take_full_repaint_request()
            | self.apply_pending_title_request()
            | self.core.ctx.env().focus_request.borrow().is_some()
            // A requested snapshot is taken of a frame.
            | !self.core.ctx.env().pending_ui_snapshot.borrow().is_empty())
    }

    /// Let `dt` pass for what moves in the tree. Returns whether the view has to be rebuilt for it.
    pub(crate) fn advance_motion(&mut self, dt: Duration) -> bool {
        let was_revealed = self.core.ctx.command_chord_revealed();
        self.core.ctx.env().advance_clock(dt);
        let mut scratch = Vec::new();
        let outcome =
            crate::app::animation::tick_tree_animations(&mut self.core.tree, dt, &mut scratch);
        let env = self.core.ctx.env();
        let transitions = env.animations.tick(dt, env.clock.elapsed());
        let revealed = self.core.ctx.command_chord_revealed();
        self.animation.command_chord_revealed = revealed;
        outcome.needs_layout || transitions.view_changed || revealed != was_revealed
    }

    /// Put the focus on `node`.
    pub(crate) fn move_focus(&mut self, node: NodeId) {
        self.set_focus(node);
        focus_service::release_closing_saves(&self.core.tree, &mut self.focus.focus_stack);
        self.notify_focus_change();
    }

    /// Focus nothing, and forget what was focused.
    pub(crate) fn blur(&mut self) {
        self.focus.focused = None;
        self.focus.focused_key = None;
        self.focus.focused_tag = None;
        self.focus.unclassified_focus_request = None;
        self.focus.deferred_outside_focus = None;
        focus_service::release_closing_saves(&self.core.tree, &mut self.focus.focus_stack);
        self.notify_focus_change();
    }

    /// Move the focus as Tab does, whatever the focus policy.
    pub(crate) fn step_focus(&mut self, direction: FocusDirection) {
        let before = self.focus.focused;
        let handled = match direction {
            FocusDirection::Next => self.focus_overlay_next(),
            FocusDirection::Prev => self.focus_overlay_prev(),
        };
        if !handled {
            let step = match direction {
                FocusDirection::Next => focus::focus_next,
                FocusDirection::Prev => focus::focus_prev,
            };
            step(
                &self.core.tree,
                &mut self.focus.focused,
                &mut self.focus.focused_key,
                &mut self.focus.focused_tag,
            );
            focus_service::release_closing_saves(&self.core.tree, &mut self.focus.focus_stack);
        }
        if self.core.tree.has_focus_groups()
            && self.focus.focused != before
            && let Some(target) = self.focus.focused
            && crate::app::input::focus_group::has_ancestor_group(&self.core.tree, target)
        {
            crate::app::input::focus_group::reveal_in_ancestor_scroll_views(
                &mut self.core.tree,
                target,
            );
        }
        self.notify_focus_change();
    }

    /// Paste `text` as a terminal does. Returns whether something took it.
    pub(crate) fn paste(&mut self, text: &str) -> bool {
        self.top_capturing_overlay_is_empty()
            || self.dispatch_focused_paste(text, crate::PasteOrigin::Terminal)
    }

    /// Give those who asked to see frames the one laid out. Returns whether any was told.
    pub(crate) fn show_observers(&mut self) -> Result<bool> {
        let answered = self.apply_pending_ui_snapshot_request()?;
        Ok(self.deliver_painted_frame() | answered)
    }

    /// Paint for a host whose cells are `cell_size`, and let `show` present what it has yet to see.
    /// Returns whether there was anything.
    pub(crate) fn present_off_screen(
        &mut self,
        cell_size: PixelSize,
        show: impl FnOnce(&PresentationFrame<'_>) -> PresentOutcome,
    ) -> Result<bool> {
        let bounds = self.core.viewport();
        let mut screen = HostScreen::new(bounds.w, bounds.h, cell_size, 1);
        screen.draw_tree(self, DrawMode::Full)?;
        let Some((generation, outcome)) = self
            .presentation_frame()
            .map(|frame| (frame.generation, show(&frame)))
        else {
            return Ok(false);
        };
        let Some(released) = self.presentation.presented(generation, outcome) else {
            return Ok(false);
        };
        #[cfg(feature = "terminal")]
        self.core
            .ctx
            .env()
            .terminal_presentation_observers
            .deliver(released.tokens);
        #[cfg(not(feature = "terminal"))]
        let _ = released;
        Ok(true)
    }

    /// The app as it is laid out at `bounds`, to look at and to read.
    pub(crate) fn ui_snapshot(&self, bounds: Rect, options: &UiSnapshotOptions) -> UiSnapshot {
        let _animations = self.core.capture_animations();
        crate::ui_snapshot::build_ui_snapshot(
            &self.core.tree,
            bounds,
            self.capture_interaction(),
            self.core.ctx.env().effect_phase.get(),
            self.resolved_screen_background(),
            options,
        )
    }

    /// Focus and pointer state for an off-screen capture.
    pub(crate) fn capture_interaction(
        &self,
    ) -> crate::render::capture_render::CaptureInteraction<'_> {
        let (drag_preview_node, drag_preview_grab_offset) = match &self.drag.active {
            ActiveDrag::DragDrop(d)
                if d.started && matches!(d.preview, crate::widgets::DragPreview::Element) =>
            {
                let node = self
                    .core
                    .tree
                    .is_valid(d.source_id)
                    .then(|| self.core.tree.node(d.source_id).kind.drag_preview_child())
                    .flatten();
                let grab_offset = d.preview_snapshot_anchor.and_then(|r| {
                    if r.x < 0 || r.y < 0 || r.w == 0 || r.h == 0 {
                        return None;
                    }
                    let gx = (i32::from(d.start_x) - i32::from(r.x))
                        .clamp(0, i32::from(r.w.saturating_sub(1)))
                        as u16;
                    let gy = (i32::from(d.start_y) - i32::from(r.y))
                        .clamp(0, i32::from(r.h.saturating_sub(1)))
                        as u16;
                    Some((gx, gy))
                });
                (node, grab_offset)
            }
            _ => (None, None),
        };
        let static_caret_node = self.preserved_caret_node();
        let caret_node = crate::app::caret::caret_owner_node(
            &self.core.tree,
            self.focus.focused,
            static_caret_node,
        );
        crate::render::capture_render::CaptureInteraction {
            copy_feedback: Some(&self.copy_feedback),
            focused: self.focus.focused,
            static_caret_node,
            hovered: self.mouse.hovered,
            mouse_pos: self.mouse.hover_position(),
            vim_mode: caret_node
                .and_then(|id| self.widgets.text_area_vim_state.get(&id))
                .map(|state| state.mode),
            drag_preview_node,
            drag_preview_grab_offset,
        }
    }

    /// Capture the current tree as a frame, without a terminal.
    pub(crate) fn capture_off_screen(
        &self,
        bounds: crate::style::Rect,
    ) -> crate::capture::CapturedFrame {
        self.capture_reusing(bounds, Vec::new())
    }

    pub(crate) fn capture_reusing(
        &self,
        bounds: crate::style::Rect,
        cells: Vec<crate::capture::CapturedCell>,
    ) -> crate::capture::CapturedFrame {
        let _animations = crate::animation::registry::set_render_registry(
            std::rc::Rc::clone(&self.core.ctx.env().animations),
            self.core.ctx.env().clock.elapsed(),
            crate::animation::registry::PaintExtent::Full,
        );
        let _highlight = crate::render::common::push_render_highlight(self.highlight());
        crate::render::capture_render::render_to_captured_frame_with_interaction(
            &self.core.tree,
            bounds,
            self.capture_interaction(),
            self.core.ctx.env().effect_phase.get(),
            self.resolved_screen_background(),
            cells,
        )
    }
}
