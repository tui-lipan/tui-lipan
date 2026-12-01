//! What a pass of the loop does with a host's input.
use super::input_queue::{EventSource, InputQueue};
use super::pointer_burst::{BurstEnd, CoalescedPointer, PointerBurst};
use super::{
    ActiveDrag, AppRunner, DirtyLevel, DirtyTracker, active_drag_dirty_level, apply_dirty_level,
    effective_active_drag_dirty_level, mouse_dispatch_dirty_level,
};
use crate::Result;
use crate::app::input::convert::to_key_event;
#[cfg(feature = "terminal")]
use crate::app::input::convert::{key_modifier_state, modifier_key_state};
use crate::app::input::mouse::Wheel;
use crate::core::component::Component;
use crate::core::event::{KeyCode, KeyEvent, MouseEvent, MouseKind};
use crate::host::{HostKey, HostPointer, KeyEventKind};
#[cfg(feature = "terminal")]
use crate::host::{HostKeyCode, ModifierKey};

impl<C: Component> AppRunner<C> {
    pub(super) fn handle_key(&mut self, host_key: HostKey, dirty: &mut DirtyTracker) {
        let alt_side = self.alt_tracker.update(host_key);
        self.shift_pause.observe_key(host_key);
        self.pointer_modifiers.forget();
        #[cfg(feature = "terminal")]
        self.follow_held_keys(host_key, alt_side, dirty);

        let Some(mut key) = to_key_event(host_key) else {
            return;
        };
        key.mods.alt_side = alt_side;
        crate::debug::internal_log!("[tui-lipan] event: key {:?}", key.code);
        self.press_key(key, host_key.kind == KeyEventKind::Repeat, dirty);
    }

    /// Dispatch a key. Returns whether something consumed it.
    pub(crate) fn press_key(
        &mut self,
        key: KeyEvent,
        repeat: bool,
        dirty: &mut DirtyTracker,
    ) -> bool {
        if matches!(key.code, KeyCode::Esc)
            && matches!(self.drag.active, ActiveDrag::DragDrop(_))
            && self.cancel_drag_drop()
        {
            self.animation.reset_blink();
            dirty.mark_full();
            return true;
        }

        self.animation.reset_blink();

        #[cfg(feature = "devtools")]
        let _devtools_guard = self
            .focus
            .focused
            .filter(|id| self.core.tree.is_valid(*id))
            .is_some_and(|id| {
                self.core
                    .tree
                    .node_has_ancestor_with_key(id, crate::devtools::DEVTOOLS_KEY)
            })
            .then(crate::debug::suppress_devtools_log);

        let result = self.dispatch_layered_key_event(key, repeat);
        self.notify_focus_change();

        if self.drain_framework_effects() {
            dirty.mark_full();
        }

        if result.quit {
            crate::debug::internal_log!("[tui-lipan] action: quit via key {:?}", key.code);
            self.core.ctx.quit();
            dirty.mark_full();
        } else if let Some(level) = result.dirty_override {
            self.mark_input_dirty(dirty, level, "input:key");
        } else if result.mark_full {
            self.mark_input_dirty(dirty, DirtyLevel::Full, "input:key");
        } else if result.mark_layout {
            self.mark_input_dirty(dirty, DirtyLevel::LayoutOnly, "input:key");
        }

        if result.terminal_shift_navigation {
            dirty.mark_layout();
        }
        result.consumed || result.quit
    }

    /// Follow the modifiers held for what shows or is told of them.
    #[cfg(feature = "terminal")]
    fn follow_held_keys(
        &mut self,
        key: HostKey,
        alt_side: crate::AltSide,
        dirty: &mut DirtyTracker,
    ) {
        if let Some(mods) = modifier_key_state(key)
            && self.refresh_terminal_link_hover_at_pointer(mods)
        {
            dirty.mark_paint();
        }
        if self.core.ctx.modifier_key_reporting_enabled() {
            let mut mods = key_modifier_state(key);
            mods.alt_side = alt_side;
            if matches!(
                key.code,
                HostKeyCode::Modifier(
                    ModifierKey::LeftAlt | ModifierKey::RightAlt | ModifierKey::AltGraph
                )
            ) {
                mods.alt = alt_side != crate::AltSide::Unknown;
            }
            self.set_held_modifiers(mods, dirty);
        }
    }

    /// Handle a pointer report, and those queued behind it that carry on from it. Returns whether
    /// they were nothing but motion, a drag, or the wheel.
    pub(super) fn handle_pointer<S: EventSource>(
        &mut self,
        pointer: HostPointer,
        input: &mut InputQueue<S>,
        dirty: &mut DirtyTracker,
    ) -> Result<bool> {
        crate::debug::increment_mouse_events();
        let motion_only = match self.convert_pointer(pointer) {
            CoalescedPointer::Ignored => false,
            CoalescedPointer::OutsideViewport => {
                self.apply_pointer_leave(dirty);
                false
            }
            CoalescedPointer::Inside(mouse) => self.handle_mouse(mouse, input, dirty)?,
        };
        // After coalescing, so Ctrl and Shift follow the newest report.
        self.sync_pointer_modifiers(dirty);
        Ok(motion_only)
    }

    /// A pointer report in app coordinates, with its modifiers noted.
    pub(super) fn convert_pointer(&mut self, pointer: HostPointer) -> CoalescedPointer {
        self.observe_pointer_modifiers(pointer.modifiers);
        self.classify_host_mouse(pointer)
    }

    fn handle_mouse<S: EventSource>(
        &mut self,
        mouse: MouseEvent,
        input: &mut InputQueue<S>,
        dirty: &mut DirtyTracker,
    ) -> Result<bool> {
        let kind = match mouse.kind {
            MouseKind::Down(_) | MouseKind::Up(_) => {
                self.dispatch_pointer_drag(mouse, "input:mouse", dirty);
                return Ok(false);
            }
            MouseKind::Moved if !self.needs_mouse_motion() => {
                let (x, y) = self.to_content_coords(mouse.x, mouse.y);
                self.mouse.last_mouse.set(Some((x, y)));
                return Ok(true);
            }
            kind => kind,
        };
        let sub_cell = self.mouse.sub_cell.get();
        let burst = PointerBurst::gather(mouse, sub_cell, input, |pointer| {
            self.convert_pointer(pointer)
        })?;
        // Forwarded with the report that is kept: stale pixels within the right cell are a pointer
        // that jitters where it should glide.
        self.mouse.sub_cell.set(burst.sub_cell);
        let motion_only = !matches!(burst.end, BurstEnd::Then(..));
        match kind {
            MouseKind::Moved => self.finish_motion(burst, dirty),
            MouseKind::ScrollUp | MouseKind::ScrollDown => self.finish_scroll(burst, dirty),
            _ => self.finish_drag(burst, dirty),
        }
        Ok(motion_only)
    }

    fn finish_drag(&mut self, burst: PointerBurst, dirty: &mut DirtyTracker) {
        // A terminal forwards drags to its program, so what was gathered is still dispatched.
        self.dispatch_pointer_drag(burst.mouse, "input:drag", dirty);
        match burst.end {
            BurstEnd::Drained => {}
            BurstEnd::Left => self.apply_pointer_leave(dirty),
            BurstEnd::Then(next, sub_cell) => {
                self.mouse.sub_cell.set(sub_cell);
                self.dispatch_pointer_drag(next, "input:drag", dirty);
            }
        }
    }

    fn finish_motion(&mut self, burst: PointerBurst, dirty: &mut DirtyTracker) {
        if burst.end == BurstEnd::Left {
            self.apply_pointer_leave(dirty);
            return;
        }
        if self.dispatch_mouse(burst.mouse) {
            apply_dirty_level(dirty, self.motion_hover_dirty_level());
        }
        if let BurstEnd::Then(next, sub_cell) = burst.end {
            self.mouse.sub_cell.set(sub_cell);
            let before = active_drag_dirty_level(&self.drag.active);
            if self.dispatch_mouse(next) {
                let after = active_drag_dirty_level(&self.drag.active);
                let level = self.pointer_dirty_level(next, before, after);
                self.mark_input_dirty(dirty, level, "input:mouse");
            }
        }
    }

    fn finish_scroll(&mut self, burst: PointerBurst, dirty: &mut DirtyTracker) {
        self.forget_scroll();
        // A scrolled view is re-reconciled from the cached element tree so newly visible children
        // are laid out, and a scrolled terminal is only repainted; neither reruns view().
        self.scroll_wheel(burst.mouse, Wheel::notches(burst.count), dirty);
        match burst.end {
            BurstEnd::Drained => {}
            BurstEnd::Left => self.apply_pointer_leave(dirty),
            BurstEnd::Then(next, sub_cell) => {
                self.mouse.sub_cell.set(sub_cell);
                if self.dispatch_mouse(next) {
                    self.mark_input_dirty(dirty, DirtyLevel::Full, "input:mouse");
                }
            }
        }
    }

    /// Turn the wheel over what the pointer is at.
    pub(super) fn scroll_wheel(
        &mut self,
        mouse: MouseEvent,
        wheel: Wheel,
        dirty: &mut DirtyTracker,
    ) {
        let level = self.dispatch_wheel(mouse, wheel);
        if level.is_dirty() {
            apply_dirty_level(dirty, level);
            #[cfg(feature = "devtools")]
            self.note_attribution(
                crate::devtools::state::UpdateSource::Input("input:scroll"),
                level,
            );
        }
    }

    /// Dispatch a report that may start, move or end a drag.
    fn dispatch_pointer_drag(
        &mut self,
        mouse: MouseEvent,
        source: &'static str,
        dirty: &mut DirtyTracker,
    ) {
        let before = effective_active_drag_dirty_level(&self.drag);
        if self.dispatch_mouse(mouse) {
            let after = effective_active_drag_dirty_level(&self.drag);
            let level = self.pointer_dirty_level(mouse, before, after);
            self.mark_input_dirty(dirty, level, source);
        }
    }

    fn pointer_dirty_level(
        &mut self,
        mouse: MouseEvent,
        before: Option<DirtyLevel>,
        after: Option<DirtyLevel>,
    ) -> DirtyLevel {
        let hover = self.motion_hover_dirty_level();
        mouse_dispatch_dirty_level(mouse.kind, before, after, hover)
    }

    /// Mark what input dirtied, and tell DevTools what it came from.
    fn mark_input_dirty(
        &mut self,
        dirty: &mut DirtyTracker,
        level: DirtyLevel,
        #[cfg_attr(not(feature = "devtools"), allow(unused_variables))] source: &'static str,
    ) {
        #[cfg(feature = "devtools")]
        self.apply_input_dirty(dirty, level, source);
        #[cfg(not(feature = "devtools"))]
        apply_dirty_level(dirty, level);
    }
}
