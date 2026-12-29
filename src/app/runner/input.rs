//! What a pass of the loop does with a host's input.
use super::input_queue::{EventSource, InputQueue};
use super::inspector::AppInput;
use super::key_dispatch::KeyHandler;
use super::pointer_burst::{BurstEnd, CoalescedPointer, PointerBurst};
use super::{
    AppRunner, DirtyLevel, DirtyTracker, active_drag_dirty_level, apply_dirty_level,
    effective_active_drag_dirty_level, mouse_dispatch_dirty_level,
};
use crate::Result;
#[cfg(feature = "terminal")]
use crate::app::input::convert::{key_modifier_state, modifier_key_state};
use crate::app::input::mouse::Wheel;
use crate::core::component::Component;
use crate::core::event::{KeyCode, KeyEvent, KeyEventKind, MouseEvent, MouseKind};
#[cfg(feature = "terminal")]
use crate::core::event::{ModifierKey, ModifierSide};
use crate::host::HostPointer;

pub(crate) struct KeyPress {
    pub handled: bool,
    pub component_update: bool,
    handler: KeyHandler,
}

impl<C: Component> AppRunner<C> {
    pub(super) fn handle_key(&mut self, mut key: KeyEvent, dirty: &mut DirtyTracker) {
        key.sides = self.side_tracker.update(&key);
        self.shift_pause.observe_key(&key);
        self.pointer_modifiers.forget();
        #[cfg(feature = "terminal")]
        self.follow_held_keys(&key, dirty);

        crate::debug::internal_log!("[tui-lipan] event: key {:?}", key.code);
        self.press_key(key, dirty);
    }

    /// What an input method composes, for the widget that has the focus. Empty text clears it.
    pub(super) fn set_preedit(&mut self, preedit: crate::host::Preedit) {
        self.preedit = self
            .focus
            .focused
            .filter(|_| !preedit.text.is_empty())
            .map(|id| (id, preedit));
    }

    /// The preedit of the widget that has the focus, if the input method still composes for it.
    pub(super) fn focused_preedit(&self) -> Option<&crate::host::Preedit> {
        self.preedit
            .as_ref()
            .filter(|(owner, _)| Some(*owner) == self.focus.focused)
            .map(|(_, preedit)| preedit)
    }

    /// Give a key focus and shortcuts do not see to who asked for it: text no key code names is
    /// typed, and a release, a modifier or a lock key goes to a focused terminal pane, whose
    /// program gets it when it asked. Returns whether something took it.
    fn deliver_undispatched_key(&mut self, key: KeyEvent, dirty: &mut DirtyTracker) -> bool {
        let shortcut = key.mods.ctrl || key.mods.alt || key.mods.super_key;
        if key.code == KeyCode::Unidentified
            && key.kind != KeyEventKind::Release
            && !key.text.is_empty()
            && !shortcut
        {
            self.animation.reset_blink();
            self.dismiss_keyboard_hover(dirty);
            let level = self.type_text(key.text.as_str());
            apply_dirty_level(dirty, level);
            return level != DirtyLevel::None;
        }
        // A release of a key whose press ran a shortcut belongs to that shortcut.
        if key.kind == KeyEventKind::Release
            && self
                .key_dispatch_state
                .held_shortcut
                .as_ref()
                .is_some_and(|held| held.key().same_chord(&key))
        {
            self.key_dispatch_state.held_shortcut = None;
            return true;
        }
        self.forward_every_key_event(key)
    }

    #[cfg(feature = "terminal")]
    fn forward_every_key_event(&self, key: KeyEvent) -> bool {
        let Some(id) = self.focus.focused.filter(|id| self.core.tree.is_valid(*id)) else {
            return false;
        };
        crate::app::input::handlers::terminal::forward_every_key_event(&self.core.tree, id, key)
    }

    /// Without terminal panes, nothing asks for every key event.
    #[cfg(not(feature = "terminal"))]
    fn forward_every_key_event(&self, _key: KeyEvent) -> bool {
        false
    }

    /// Dispatch a key. An unconsumed key can still update a component.
    pub(crate) fn press_key(&mut self, key: KeyEvent, dirty: &mut DirtyTracker) -> KeyPress {
        if self.pick_key(&key, dirty) {
            return KeyPress {
                handled: true,
                component_update: false,
                handler: KeyHandler::default(),
            };
        }
        if !key.is_dispatched() {
            return KeyPress {
                handled: self.deliver_undispatched_key(key, dirty),
                component_update: false,
                handler: KeyHandler::default(),
            };
        }
        self.dismiss_keyboard_hover(dirty);
        let trace = self.trace_input(AppInput::Key(&key));
        let press = self.route_key(key, dirty);
        self.finish_key_trace(trace, press.handler.clone(), dirty.is_dirty());
        press
    }

    fn route_key(&mut self, key: KeyEvent, dirty: &mut DirtyTracker) -> KeyPress {
        if self
            .drag
            .handle_keyboard_drag(&mut self.core.tree, self.focus.focused, key)
            || matches!(key.code, KeyCode::Esc)
                && (self.cancel_drag_drop() || self.cancel_draggable_tab_bar_drag())
        {
            self.animation.reset_blink();
            dirty.mark_full();
            return KeyPress {
                handled: true,
                component_update: false,
                handler: KeyHandler::FocusedWidget,
            };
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

        let focused = self.focus.focused;
        let result = self.dispatch_layered_key_event(key);
        self.notify_focus_change();
        let component_update = !result.bubble.updates.is_empty();
        for (scope, level) in result.bubble.updates {
            self.apply_component_update(dirty, scope, level);
        }

        if self.drain_framework_effects() {
            dirty.mark_full();
        }

        if result.quit {
            crate::debug::internal_log!("[tui-lipan] action: quit via key {:?}", key.code);
            self.core.ctx.quit();
        }
        // A component may call ctx.quit() directly and return Update::none().
        // As with the quit action, show pending changes before leaving the loop.
        if self.core.ctx.should_quit() {
            dirty.mark_full();
        } else if let Some(level) = result.dirty_override {
            self.mark_input_dirty(dirty, level, "input:key");
        } else if result.mark_full {
            self.mark_input_dirty(dirty, DirtyLevel::Full, "input:key");
        } else if result.mark_layout {
            let only_key = !dirty.is_dirty();
            self.mark_input_dirty(dirty, DirtyLevel::LayoutOnly, "input:key");
            // Keep normal layout until the component explicitly accepts this exact
            // edit. Queued work, a focus transfer or a second key rules it out.
            if only_key
                && let Some(id) = focused
                && self.focus.focused == Some(id)
                && self.focused_preedit().is_none()
                && self.core.queue.borrow().len() == 1
                && self.core.tree.is_valid(id)
                && matches!(&self.core.tree.node(id).kind,
                    crate::core::node::NodeKind::TextArea(ta) if ta.uncontrolled.last_reported.is_some())
            {
                dirty.note_editor_key(id, self.messages_taken + 1);
            }
        }

        if result.terminal_shift_navigation {
            dirty.mark_layout();
        }
        KeyPress {
            handled: result.consumed || result.quit,
            component_update,
            handler: result.handler,
        }
    }

    /// Follow the modifiers held for what shows or is told of them.
    #[cfg(feature = "terminal")]
    fn follow_held_keys(&mut self, key: &KeyEvent, dirty: &mut DirtyTracker) {
        if let Some(mods) = modifier_key_state(key)
            && self.refresh_terminal_link_hover_at_pointer(mods)
        {
            dirty.mark_paint();
        }
        if self.core.ctx.modifier_key_reporting_enabled() {
            let mut mods = key_modifier_state(key);
            if matches!(
                key.code,
                KeyCode::Modifier(
                    ModifierKey::LeftAlt | ModifierKey::RightAlt | ModifierKey::AltGraph
                )
            ) {
                mods.alt = key.sides.alt != ModifierSide::Unknown;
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
        self.mouse.sub_cell.set(pointer.sub_cell);
        self.mouse.pointer_outside.set(pointer.outside);
        let motion_only = match self.receive_pointer(pointer) {
            CoalescedPointer::Ignored => false,
            CoalescedPointer::BoundWheel(trigger, mouse) => {
                self.run_wheel_step(trigger, mouse, dirty);
                false
            }
            CoalescedPointer::OutsideViewport => {
                self.apply_pointer_leave(dirty);
                false
            }
            CoalescedPointer::Inside(mouse) => self.handle_mouse(mouse, input, dirty)?,
        };
        // A press can also arrive as the last report in a burst. Only dispatch knows
        // whether a tab, context menu or other handler took it before the paste fallback.
        #[cfg(all(feature = "ui-snapshot-json", not(target_arch = "wasm32")))]
        if std::mem::take(&mut self.mouse.pointer_paste_requested)
            && let Some(recording) = &mut input.recording
        {
            recording.redact_pointer_paste();
        }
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
                #[cfg(feature = "terminal")]
                {
                    self.mouse.last_pointer_mods = mouse.mods;
                }
                return Ok(true);
            }
            kind => kind,
        };
        let sub_cell = self.mouse.sub_cell.get();
        let outside = self.mouse.pointer_outside.get();
        let burst = PointerBurst::gather(mouse, sub_cell, outside, input, |pointer| {
            self.receive_pointer(pointer)
        })?;
        // Forwarded with the report that is kept: stale pixels within the right cell are a pointer
        // that jitters where it should glide.
        self.mouse.sub_cell.set(burst.sub_cell);
        self.mouse.pointer_outside.set(burst.outside);
        let bound_wheel = match burst.end {
            BurstEnd::BoundWheel(trigger, mouse) => Some((trigger, mouse)),
            _ => None,
        };
        let motion_only = bound_wheel.is_none() && !matches!(burst.end, BurstEnd::Then(..));
        match kind {
            MouseKind::Moved => self.finish_motion(burst, dirty),
            MouseKind::ScrollUp | MouseKind::ScrollDown => self.finish_scroll(burst, dirty),
            _ => self.finish_drag(burst, dirty),
        }
        if let Some((trigger, mouse)) = bound_wheel {
            self.run_wheel_step(trigger, mouse, dirty);
        }
        Ok(motion_only)
    }

    fn finish_drag(&mut self, burst: PointerBurst, dirty: &mut DirtyTracker) {
        // A terminal forwards drags to its program, so what was gathered is still dispatched.
        self.dispatch_pointer_drag(burst.mouse, "input:drag", dirty);
        match burst.end {
            BurstEnd::Drained | BurstEnd::BoundWheel(..) => {}
            BurstEnd::Left => self.apply_pointer_leave(dirty),
            BurstEnd::Then(next, sub_cell, outside) => {
                self.mouse.sub_cell.set(sub_cell);
                self.mouse.pointer_outside.set(outside);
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
        if let BurstEnd::Then(next, sub_cell, outside) = burst.end {
            self.mouse.sub_cell.set(sub_cell);
            self.mouse.pointer_outside.set(outside);
            let before = active_drag_dirty_level(&self.drag.active);
            if self.dispatch_mouse(next) {
                let after = active_drag_dirty_level(&self.drag.active);
                let level = self.pointer_dirty_level(next, before, after);
                self.mark_input_dirty(dirty, level, "input:mouse");
            }
        }
    }

    /// Run the commands `notches` of the wheel are bound to and scroll by the rest.
    fn turn_wheel(&mut self, mouse: MouseEvent, notches: u16, dirty: &mut DirtyTracker) {
        let notches = self.run_wheel_commands(mouse, notches, dirty);
        if notches > 0 {
            // A scrolled view is re-reconciled from the cached element tree so newly visible
            // children are laid out, and a scrolled terminal is only repainted; neither reruns
            // view().
            self.scroll_wheel(mouse, Wheel::notches(notches), dirty);
        }
    }

    fn finish_scroll(&mut self, burst: PointerBurst, dirty: &mut DirtyTracker) {
        self.forget_scroll(dirty);
        self.turn_wheel(burst.mouse, burst.count, dirty);
        match burst.end {
            BurstEnd::Drained | BurstEnd::BoundWheel(..) => {}
            BurstEnd::Left => self.apply_pointer_leave(dirty),
            BurstEnd::Then(next, sub_cell, outside) => {
                self.mouse.sub_cell.set(sub_cell);
                self.mouse.pointer_outside.set(outside);
                if matches!(next.kind, MouseKind::ScrollUp | MouseKind::ScrollDown) {
                    self.turn_wheel(next, 1, dirty);
                } else if self.dispatch_mouse(next) {
                    self.mark_input_dirty(dirty, DirtyLevel::Full, "input:mouse");
                }
            }
        }
    }

    /// Turn the wheel over what the pointer is at. Returns whether a widget consumed the scroll.
    pub(super) fn scroll_wheel(
        &mut self,
        mouse: MouseEvent,
        wheel: Wheel,
        dirty: &mut DirtyTracker,
    ) -> bool {
        let (level, consumed) = self.dispatch_wheel_consumed(mouse, wheel);
        if level.is_dirty() {
            apply_dirty_level(dirty, level);
            #[cfg(feature = "devtools")]
            self.note_attribution(
                crate::devtools::state::UpdateSource::Input("input:scroll"),
                level,
            );
        }
        consumed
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
