//! Layered keyboard dispatch for the native event loop.

use std::sync::Arc;

use crate::app::FocusPolicy;
use crate::app::focus_service::{self, FocusRefs, FocusStackEntry, OverlayKey};
use crate::app::input::command_registry::{CommandRegistry, CommandShortcutResult};
use crate::app::input::focus;
use crate::app::input::focus::FocusDirection;
use crate::app::input::focus_group::{self, GroupKeyOutcome};
use crate::app::input::handlers::{KeyCtx, key_capture};
use crate::app::input::key_dispatch::{
    CommandDispatchState, DispatchOps, DispatchOutcome, FocusKind, FrameworkDispatch,
    TerminalPreflightDispatch, dispatch_key,
};
use crate::app::input::keyboard;
use crate::app::input::keymap::{
    Action, BindingMatch, BindingMode, Keymap, KeymapRuntime, KeymapRuntimeResult,
};
use crate::app::input::runtime_dispatch::{
    FrameworkSideEffect, RuntimeKeyDispatchConfig, RuntimeKeyDispatchOutcome,
    RuntimeKeyDispatchState, outcome_to_dispatch_result,
};
use crate::app::interaction_state::DirtyLevel;
use crate::callback::ScopeId;
use crate::core::component::Component;
use crate::core::element::Key;
use crate::core::event::{KeyCode, KeyEvent, KeyEventKind};
use crate::core::node::{NodeId, OverlayRoot};
use crate::layout::tag::Tag;
use crate::runtime::{BubbleKeyResult, BubbleStep};

use super::AppRunner;

/// Who took a key, for the DevTools inspector.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(feature = "devtools"), allow(dead_code))]
pub(crate) enum KeyHandler {
    #[default]
    Nobody,
    KeyCapture,
    /// The command whose shortcut is still held down.
    HeldShortcut,
    /// A chord the key continued, cancelled or completed.
    Chord,
    Clipboard,
    /// The key dismissed an overlay.
    Dismissal,
    /// An overlay with nothing to focus keeps keys from what is beneath.
    BlockingOverlay,
    FocusedWidget,
    Component(ScopeId),
    Command(Option<Arc<str>>),
    Framework,
    PageScroll,
}

#[derive(Debug, Default)]
pub(crate) struct LayeredKeyEventResult {
    pub handler: KeyHandler,
    pub bubble: BubbleKeyResult,
    pub consumed: bool,
    pub quit: bool,
    pub dirty_override: Option<DirtyLevel>,
    pub mark_layout: bool,
    pub mark_full: bool,
    pub terminal_shift_navigation: bool,
}

impl<C: Component> AppRunner<C> {
    pub(crate) fn reset_command_chord(&mut self) -> bool {
        self.key_dispatch_state.reset_command_chord();
        self.core.ctx.env().set_command_chord(None, false)
    }

    #[cfg(test)]
    pub(crate) fn dispatch_layered_key(&mut self, key: KeyEvent) -> LayeredKeyEventResult {
        self.dispatch_layered_key_event(key)
    }

    /// Dispatch a key press, or the host's auto-repeat of a held key.
    pub(crate) fn dispatch_layered_key_event(&mut self, key: KeyEvent) -> LayeredKeyEventResult {
        let before = self.focus.focused;
        self.sync_runtime_keymap_config();
        self.framework_effects.clear();

        // A fresh press ends the previous shortcut's ownership even when a KeyCapture takes it.
        self.key_dispatch_state.release_stale_hold(key);

        if key_capture::preflight(&self.core.tree, self.focus.focused, key) {
            self.keymap_runtime.reset();
            self.reset_command_chord();
            return LayeredKeyEventResult {
                handler: KeyHandler::KeyCapture,
                consumed: true,
                mark_full: true,
                ..Default::default()
            };
        }

        // After the KeyCapture, which takes keys before everything else, a repeat of a key whose
        // shortcut ran a command stays with that command.
        let registry = self.core.ctx.command_registry();
        let commands_allowed = self.commands_allowed(matches!(key.code, KeyCode::Esc));
        if self
            .key_dispatch_state
            .dispatch_held_repeat(key, commands_allowed, &registry)
        {
            return LayeredKeyEventResult {
                handler: KeyHandler::HeldShortcut,
                consumed: true,
                mark_full: true,
                ..Default::default()
            };
        }

        if matches!(key.code, KeyCode::Esc) {
            // A keystroke that cancels a chord is spent on the cancel. Forwarding it as well would
            // let one press do two things, and for a terminal sink the second one is not harmless:
            // terminals read `ESC` followed by a key as `Alt+<key>`, so a leaked cancel silently
            // turns the *next* keystroke into a meta chord. `reset_command_chord` reports whether
            // anything was actually pending, so with no chord in flight Esc stays an ordinary key
            // and still reaches whatever has focus.
            if self.reset_command_chord() {
                return LayeredKeyEventResult {
                    handler: KeyHandler::Chord,
                    consumed: true,
                    mark_full: true,
                    ..Default::default()
                };
            }
        }

        let focus_kind = if self
            .focus
            .focused
            .is_some_and(|id| self.core.tree.is_valid(id) && self.focused_is_terminal(id))
        {
            FocusKind::Terminal
        } else {
            FocusKind::Widget
        };

        let mut chord_text_action = None;
        if focus_kind == FocusKind::Widget {
            match self.keymap_runtime.feed(key) {
                KeymapRuntimeResult::Pending => {
                    return LayeredKeyEventResult {
                        handler: KeyHandler::Chord,
                        consumed: true,
                        ..Default::default()
                    };
                }
                KeymapRuntimeResult::Matched(binding) if binding.is_chord => {
                    if binding.action == Action::Quit {
                        return LayeredKeyEventResult {
                            handler: KeyHandler::Framework,
                            consumed: true,
                            quit: true,
                            mark_full: true,
                            ..Default::default()
                        };
                    }
                    if binding.action == Action::DismissOverlay && self.handle_overlay_escape() {
                        return LayeredKeyEventResult {
                            handler: KeyHandler::Dismissal,
                            consumed: true,
                            mark_full: true,
                            ..Default::default()
                        };
                    }
                    if !binding.action.runs_in_text_widget() {
                        return LayeredKeyEventResult {
                            handler: KeyHandler::Chord,
                            consumed: true,
                            ..Default::default()
                        };
                    }
                    chord_text_action = Some(binding.action);
                }
                KeymapRuntimeResult::Matched(_) | KeymapRuntimeResult::None => {}
            }
        } else {
            self.keymap_runtime.reset();
        }

        // After the chord matcher, so a chord can claim a copy or cut key as its next step, and a
        // copy that breaks a chord has already cancelled it.
        if chord_text_action.is_none() {
            let selection = self.dispatch_selection_clipboard_shortcut(key);
            if selection.handled {
                return LayeredKeyEventResult {
                    handler: KeyHandler::Clipboard,
                    consumed: true,
                    dirty_override: selection.dirty_override,
                    mark_full: selection.dirty_override.is_none(),
                    ..Default::default()
                };
            }
        }

        let dismiss_handled = self
            .keymap
            .matches(key)
            .iter()
            .any(|binding| binding.action == Action::DismissOverlay)
            && self.handle_overlay_escape();
        if dismiss_handled {
            return LayeredKeyEventResult {
                handler: KeyHandler::Dismissal,
                consumed: true,
                mark_full: true,
                ..Default::default()
            };
        }

        if self.top_capturing_overlay_is_empty() {
            if self
                .keymap
                .matches(key)
                .iter()
                .any(|binding| binding.action == Action::Quit)
            {
                return LayeredKeyEventResult {
                    handler: KeyHandler::Framework,
                    consumed: true,
                    quit: true,
                    mark_full: true,
                    ..Default::default()
                };
            }
            return self.blocked_by_overlay(key);
        }

        if self
            .core
            .tree
            .top_capturing_overlay()
            .is_some_and(|overlay| overlay.captures_focus)
            && self.focus.focused.is_none()
            && !matches!(key.code, KeyCode::Esc)
        {
            return self.blocked_by_overlay(key);
        }

        if focus_kind == FocusKind::Terminal {
            self.keymap_runtime.reset();
        }

        let key_dispatch_config = self.key_dispatch_config;
        let command_registry = self.core.ctx.command_registry();

        let AppRunner {
            core,
            focus: focus_state,
            widgets,
            keymap,
            keymap_runtime,
            text_area_newline_binding,
            clipboard,
            clipboard_config,
            copy_feedback,
            key_dispatch_state,
            framework_effects,
            ..
        } = self;

        let mut key_ctx = KeyCtx {
            read_only_selection: Some(&widgets.read_only_selection),
            input_history: &mut widgets.input_history,
            textarea_history: &mut widgets.textarea_history,
            text_area_vim_state: &mut widgets.text_area_vim_state,
            hex_history: &mut widgets.hex_history,
            hex_pending_edit: &mut widgets.hex_pending_edit,
            keymap,
            text_area_newline_binding: *text_area_newline_binding,
            clipboard,
            clipboard_config,
            copy_feedback,
            dirty_override: None,
            chord_action: None,
        };

        if let Some(action) = chord_text_action {
            keyboard::dispatch_chord_action(
                &mut core.tree,
                focus_state.focused,
                action,
                &mut key_ctx,
            );
            return LayeredKeyEventResult {
                handler: KeyHandler::Chord,
                consumed: true,
                dirty_override: key_ctx.dirty_override,
                mark_full: true,
                ..Default::default()
            };
        }

        let mut bubble = BubbleKeyResult::default();
        let mut command = None;
        let mut ops = RunnerDispatchOps {
            drag: &mut self.drag,
            core,
            bubble: &mut bubble,
            command: &mut command,
            focused: &mut focus_state.focused,
            focused_key: &mut focus_state.focused_key,
            focused_tag: &mut focus_state.focused_tag,
            focus_stack: &mut focus_state.focus_stack,
            unclassified_focus_request: &mut focus_state.unclassified_focus_request,
            deferred_outside_focus: &mut focus_state.deferred_outside_focus,
            focus_policy: focus_state.policy,
            keymap,
            keymap_runtime,
            key_dispatch_state,
            key_dispatch_config,
            framework_effects,
            command_registry,
            key_ctx: &mut key_ctx,
            group_layout_dirty: false,
            #[cfg(feature = "terminal")]
            clipboard,
            #[cfg(feature = "terminal")]
            clipboard_config,
        };

        let outcome = dispatch_key(
            crate::app::input::key_dispatch::DispatchRequest::new(key, focus_kind)
                .key_policy(key_dispatch_config.key_dispatch_policy)
                .terminal_policy(key_dispatch_config.terminal_key_policy)
                .chord_mismatch_policy(key_dispatch_config.chord_mismatch_policy),
            &mut ops,
        );
        let mut dispatch = ops.finish(outcome);
        let dirty_override = key_ctx.dirty_override;
        if self.core.tree.has_focus_groups()
            && (self.core.tree.focus_seek.is_some()
                || (before != self.focus.focused
                    && matches!(
                        outcome,
                        DispatchOutcome::Framework | DispatchOutcome::Bubble
                    )
                    && !matches!(key.code, KeyCode::Char(_))))
            && self.settle_group_focus(before)
        {
            dispatch.layout_dirty = true;
        }
        let handler = match outcome {
            DispatchOutcome::Unhandled => KeyHandler::Nobody,
            DispatchOutcome::Widget
            | DispatchOutcome::Terminal
            | DispatchOutcome::TerminalPreflight => KeyHandler::FocusedWidget,
            DispatchOutcome::Bubble => bubble
                .handled_by
                .map_or(KeyHandler::Framework, KeyHandler::Component),
            DispatchOutcome::Command => KeyHandler::Command(command),
            DispatchOutcome::CommandPending => KeyHandler::Chord,
            DispatchOutcome::Framework | DispatchOutcome::FrameworkQuit => KeyHandler::Framework,
            DispatchOutcome::AmbientScroll => KeyHandler::PageScroll,
        };

        let terminal_shift_navigation = dispatch.handled
            && focus_kind == FocusKind::Terminal
            && key.mods.shift
            && matches!(
                key.code,
                KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
            );

        LayeredKeyEventResult {
            handler,
            consumed: dispatch.handled,
            bubble,
            quit: dispatch.quit,
            dirty_override,
            mark_layout: dispatch.layout_dirty,
            mark_full: dispatch.dirty && !dispatch.layout_dirty,
            terminal_shift_navigation,
        }
    }

    /// Keep a key from what an overlay with nothing to focus covers. DevTools is above the overlay.
    fn blocked_by_overlay(&mut self, key: KeyEvent) -> LayeredKeyEventResult {
        let handler = match devtools_effect(&self.keymap.matches(key)) {
            Some(effect) => {
                self.framework_effects.push(effect);
                KeyHandler::Framework
            }
            None => KeyHandler::BlockingOverlay,
        };
        LayeredKeyEventResult {
            handler,
            consumed: true,
            ..Default::default()
        }
    }

    pub(super) fn focused_is_terminal(&self, id: NodeId) -> bool {
        #[cfg(feature = "terminal")]
        {
            matches!(
                self.core.tree.node(id).kind,
                crate::core::node::NodeKind::Terminal(_)
            )
        }
        #[cfg(not(feature = "terminal"))]
        {
            let _ = id;
            false
        }
    }
}

/// The DevTools shortcut among `matches`, if any.
fn devtools_effect(matches: &[BindingMatch]) -> Option<FrameworkSideEffect> {
    matches.iter().find_map(|binding| match binding.action {
        Action::ToggleDevTools => Some(FrameworkSideEffect::ToggleDevtools),
        Action::InspectWidget => Some(FrameworkSideEffect::InspectWidget),
        _ => None,
    })
}

struct RunnerDispatchOps<'a, 'b, C: Component> {
    core: &'a mut crate::runtime::RuntimeCore<C>,
    drag: &'a mut crate::app::interaction_state::DragState,
    bubble: &'a mut BubbleKeyResult,
    /// The command the key ran.
    command: &'a mut Option<Arc<str>>,
    focused: &'a mut Option<NodeId>,
    focused_key: &'a mut Option<Key>,
    focused_tag: &'a mut Option<Tag>,
    focus_stack: &'a mut Vec<FocusStackEntry>,
    unclassified_focus_request: &'a mut Option<Key>,
    deferred_outside_focus: &'a mut Option<Key>,
    focus_policy: FocusPolicy,
    keymap: &'a Keymap,
    keymap_runtime: &'a mut KeymapRuntime,
    key_dispatch_state: &'a mut RuntimeKeyDispatchState,
    key_dispatch_config: RuntimeKeyDispatchConfig,
    framework_effects: &'a mut Vec<FrameworkSideEffect>,
    command_registry: CommandRegistry,
    key_ctx: &'a mut KeyCtx<'b>,
    group_layout_dirty: bool,
    #[cfg(feature = "terminal")]
    clipboard: &'a crate::clipboard::ClipboardService,
    #[cfg(feature = "terminal")]
    clipboard_config: &'a crate::clipboard::ClipboardConfig,
}

impl<C: Component> RunnerDispatchOps<'_, '_, C> {
    fn top_capturing_overlay_is_empty(&self) -> bool {
        focus_service::top_capturing_overlay_is_empty(&self.core.tree, *self.focused)
    }

    fn handle_overlay_escape(&mut self) -> bool {
        let overlays: Vec<_> = self.core.tree.overlay_roots().to_vec();
        for overlay in overlays.iter().rev() {
            if overlay.dismiss_policy.dismiss_on_escape() {
                return self.dismiss_overlay(overlay);
            }
            if overlay.dismiss_policy.escape_passthrough() {
                return false;
            }
            if overlay.captures_focus {
                return true;
            }
        }
        false
    }

    fn dismiss_overlay(&mut self, overlay: &OverlayRoot) -> bool {
        let dismissed = if let Some(id) = overlay.overlay_id {
            self.core.overlay_manager.borrow_mut().dismiss(id)
        } else if let Some(cb) = &overlay.on_dismiss {
            cb.emit(());
            true
        } else {
            false
        };

        if dismissed && overlay.captures_focus {
            let mut refs = FocusRefs {
                policy: self.focus_policy,
                focused: &mut *self.focused,
                focused_key: &mut *self.focused_key,
                focused_tag: &mut *self.focused_tag,
                focus_stack: &mut *self.focus_stack,
                unclassified_focus_request: &mut *self.unclassified_focus_request,
                deferred_outside_focus: &mut *self.deferred_outside_focus,
            };
            focus_service::dismiss_capturing_overlay(
                &self.core.tree,
                &mut refs,
                OverlayKey::of(overlay),
            );
        }
        dismissed
    }

    fn focus_overlay_next(&mut self) -> bool {
        let mut refs = FocusRefs {
            policy: self.focus_policy,
            focused: &mut *self.focused,
            focused_key: &mut *self.focused_key,
            focused_tag: &mut *self.focused_tag,
            focus_stack: &mut *self.focus_stack,
            unclassified_focus_request: &mut *self.unclassified_focus_request,
            deferred_outside_focus: &mut *self.deferred_outside_focus,
        };
        focus_service::overlay_step(&self.core.tree, &mut refs, FocusDirection::Next)
    }

    fn focus_overlay_prev(&mut self) -> bool {
        let mut refs = FocusRefs {
            policy: self.focus_policy,
            focused: &mut *self.focused,
            focused_key: &mut *self.focused_key,
            focused_tag: &mut *self.focused_tag,
            focus_stack: &mut *self.focus_stack,
            unclassified_focus_request: &mut *self.unclassified_focus_request,
            deferred_outside_focus: &mut *self.deferred_outside_focus,
        };
        focus_service::overlay_step(&self.core.tree, &mut refs, FocusDirection::Prev)
    }

    #[cfg(feature = "terminal")]
    fn focused_is_terminal(&self, id: NodeId) -> bool {
        matches!(
            self.core.tree.node(id).kind,
            crate::core::node::NodeKind::Terminal(_)
        )
    }

    fn forward_terminal_key(&mut self, key: KeyEvent) -> bool {
        #[cfg(feature = "terminal")]
        if let Some(id) = self.focused.filter(|id| self.core.tree.is_valid(*id))
            && self.focused_is_terminal(id)
        {
            use crate::app::input::handlers::terminal::forward_key;
            let forward = forward_key(&mut self.core.tree, id, key);
            if let Some(level) = forward.dirty_override() {
                self.key_ctx.dirty_override = Some(level);
            }
            return forward.handled;
        }
        keyboard::dispatch_key(&mut self.core.tree, *self.focused, key, self.key_ctx)
    }

    fn set_focus_target(&mut self, target: NodeId) {
        *self.focused = Some(target);
        *self.focused_key = self.core.tree.node(target).key.clone();
        *self.focused_tag = Some(crate::layout::tag::tag_of_node(self.core.tree.node(target)));
        focus_service::release_closing_saves(&self.core.tree, self.focus_stack);
    }

    fn bubble_key(&mut self, key: KeyEvent) -> bool {
        if !self.core.tree.has_focus_groups() {
            let result = self
                .core
                .bubble_key(*self.focused, self.focused_key.as_ref(), key);
            self.bubble.updates.extend(result.updates);
            self.bubble.handled = result.handled;
            self.bubble.handled_by = result.handled_by;
            return result.handled;
        }

        let Some(focused_id) = (*self.focused)
            .filter(|&id| self.core.tree.is_valid(id) && !self.core.tree.node(id).inert)
        else {
            let result = self
                .core
                .bubble_key(*self.focused, self.focused_key.as_ref(), key);
            self.bubble.updates.extend(result.updates);
            self.bubble.handled = result.handled;
            self.bubble.handled_by = result.handled_by;
            return result.handled;
        };

        self.core
            .focus
            .update_from_tree(&self.core.tree, *self.focused, self.focused_key.as_ref());
        let steps = self.core.collect_bubble_steps(focused_id);
        let overlays = self.core.overlay_manager.borrow().generation();
        let mut seen_home_end_group = false;
        let mut seen_search_group = false;
        let mut handled_by_component = false;
        let mut handled_by_group = false;

        for step in steps {
            match step {
                BubbleStep::Component(scope) => {
                    if self.core.dispatch_scope_key(scope, key, self.bubble) {
                        handled_by_component = true;
                        break;
                    }
                }
                BubbleStep::FocusGroup(group_id) => {
                    match focus_group::handle_group_key(
                        &mut self.core.tree,
                        group_id,
                        focused_id,
                        key,
                        self.key_ctx,
                        &mut seen_home_end_group,
                        &mut seen_search_group,
                    ) {
                        GroupKeyOutcome::Declined => {}
                        GroupKeyOutcome::Pending => {
                            handled_by_group = true;
                            break;
                        }
                        GroupKeyOutcome::Moved {
                            target,
                            item,
                            scrolled,
                        } => {
                            self.set_focus_target(target);
                            focus_group::report_move(&self.core.tree, group_id, item);
                            if scrolled {
                                self.group_layout_dirty = true;
                            }
                            handled_by_group = true;
                            break;
                        }
                        GroupKeyOutcome::ForwardedSearch { target } => {
                            self.set_focus_target(target);
                            self.group_layout_dirty = true;
                            handled_by_group = true;
                            break;
                        }
                    }
                }
            }
        }

        if self.core.overlay_manager.borrow().generation() != overlays {
            self.bubble
                .updates
                .push((ScopeId(1), crate::UpdateLevel::Full));
        }

        handled_by_component || handled_by_group
    }

    fn finish(self, outcome: DispatchOutcome) -> RuntimeKeyDispatchOutcome {
        let mut result = outcome_to_dispatch_result(outcome);
        // A component claims the key independently of what it asks us to draw. The
        // runner applies its scoped updates alongside any later dispatch effects.
        if self.bubble.handled {
            result.dirty = false;
        }
        if self.group_layout_dirty {
            result.dirty = true;
            result.layout_dirty = true;
        }

        if let Some(level) = self.key_ctx.dirty_override {
            // See the sibling `finish` in `app::input::runtime_dispatch`: `DirtyLevel::None` means
            // handled *and* nothing to redraw.
            result.dirty = !matches!(level, DirtyLevel::None);
            result.layout_dirty = matches!(level, DirtyLevel::LayoutOnly | DirtyLevel::Full);
        }

        let runtime = &mut self.key_dispatch_state.command_runtime;
        let started = runtime.take_started();
        let command_chord_prefix = runtime.pending_prefix();
        if self
            .core
            .ctx
            .env()
            .set_command_chord(command_chord_prefix, started)
        {
            result.dirty = true;
            // Prefix chrome can be anywhere, including outside the scope that
            // handled the mismatch. Neither a widget override nor a local
            // component update can account for that change.
            result.layout_dirty = false;
            self.key_ctx.dirty_override = None;
        }

        result
    }
}

impl<C: Component> DispatchOps for RunnerDispatchOps<'_, '_, C> {
    fn continue_command_chord(&mut self, key: KeyEvent) -> CommandDispatchState {
        let was_pending = self.key_dispatch_state.command_runtime.is_pending();
        match self
            .key_dispatch_state
            .command_runtime
            .feed(key, &self.command_registry)
        {
            CommandShortcutResult::Pending
                if !was_pending
                    && self.key_dispatch_config.key_dispatch_policy
                        == crate::KeyDispatchPolicy::WidgetFirst =>
            {
                self.key_dispatch_state.command_runtime.reset();
                self.key_dispatch_state.pending_command_prefix = None;
                CommandDispatchState::None
            }
            CommandShortcutResult::Pending => {
                // Remember the first key that starts an accepted chord so a later
                // mismatch can replay it under `ForwardPrefixAndCurrent`.
                if !was_pending {
                    self.key_dispatch_state.pending_command_prefix = Some(key);
                }
                CommandDispatchState::Pending
            }
            CommandShortcutResult::Matched(_id) if !was_pending => {
                self.key_dispatch_state.command_runtime.reset();
                self.key_dispatch_state.pending_command_prefix = None;
                CommandDispatchState::None
            }
            CommandShortcutResult::Matched(id) => {
                self.key_dispatch_state.pending_command_prefix = None;
                *self.command = Some(id.as_str().into());
                self.key_dispatch_state.held_shortcut = self.command_registry.run_shortcut(
                    id.clone(),
                    key,
                    key.kind == KeyEventKind::Repeat,
                );
                CommandDispatchState::Matched(id.as_str().into())
            }
            CommandShortcutResult::Mismatch => {
                // Keep the swallowed prefix so the consuming sink can forward it
                // ahead of the mismatching key under `ForwardPrefixAndCurrent`.
                // Other policies leave it to be cleared on the next reset or
                // non-chord key.
                CommandDispatchState::Mismatch
            }
            CommandShortcutResult::None => {
                self.key_dispatch_state.pending_command_prefix = None;
                CommandDispatchState::None
            }
        }
    }

    fn reset_command_chord(&mut self) {
        self.key_dispatch_state.reset_command_chord();
    }

    fn dispatch_widget(&mut self, key: KeyEvent) -> bool {
        use crate::app::input::runtime_dispatch::dispatch_widget_with_policy;
        if crate::app::input::handlers::keyboard_drag::pickup(
            &mut self.core.tree,
            self.drag,
            *self.focused,
            key,
        ) {
            return true;
        }
        dispatch_widget_with_policy(
            &mut self.core.tree,
            *self.focused,
            key,
            self.key_ctx,
            self.key_dispatch_config.key_dispatch_policy,
        )
    }

    fn dispatch_bubble(&mut self, key: KeyEvent) -> bool {
        use crate::app::input::key_dispatch::ChordMismatchPolicy;
        if matches!(
            self.key_dispatch_config.chord_mismatch_policy,
            ChordMismatchPolicy::ForwardPrefixAndCurrent
        ) && let Some(prefix) = self.key_dispatch_state.take_mismatched_prefix()
        {
            // Keep the prefix's updates, but only the current key decides consumption.
            self.bubble_key(prefix);
        }
        self.bubble_key(key)
    }

    fn dispatch_command(&mut self, key: KeyEvent) -> bool {
        // This key can run a single-key command or start a chord, including under `WidgetFirst`
        // once the focused widget and bubbling handlers have declined it. A chord pending before
        // it was continued or abandoned already, or, under `TerminalFirst`, continues here once
        // the terminal declines the key; a key the terminal takes ends that chord.
        match self
            .key_dispatch_state
            .command_runtime
            .feed(key, &self.command_registry)
        {
            CommandShortcutResult::Pending => {
                self.key_dispatch_state.pending_command_prefix = Some(key);
                true
            }
            CommandShortcutResult::Matched(id) => {
                *self.command = Some(id.as_str().into());
                self.key_dispatch_state.held_shortcut =
                    self.command_registry
                        .run_shortcut(id, key, key.kind == KeyEventKind::Repeat);
                true
            }
            CommandShortcutResult::Mismatch | CommandShortcutResult::None => {
                self.key_dispatch_state.command_runtime.reset();
                false
            }
        }
    }

    fn dispatch_framework(&mut self, key: KeyEvent) -> FrameworkDispatch {
        let runtime_match = match self.keymap_runtime.feed(key) {
            KeymapRuntimeResult::Pending => return FrameworkDispatch::Handled,
            KeymapRuntimeResult::Matched(binding) => Some(binding),
            KeymapRuntimeResult::None => None,
        };
        let action_from_chord = runtime_match.is_some_and(|binding| binding.is_chord);
        let matches = if action_from_chord {
            runtime_match
                .map(|binding| vec![binding.binding_match()])
                .unwrap_or_default()
        } else {
            self.keymap.matches(key)
        };
        let has_quit = matches
            .iter()
            .any(|binding| binding.action == Action::Quit && binding.mode != BindingMode::Fallback);

        if !self.top_capturing_overlay_is_empty() && has_quit {
            return FrameworkDispatch::Quit;
        }

        if matches
            .iter()
            .any(|binding| binding.action == Action::DismissOverlay)
            && self.handle_overlay_escape()
        {
            return FrameworkDispatch::Handled;
        }

        if matches
            .iter()
            .any(|binding| binding.action == Action::FocusNext)
        {
            if !action_from_chord
                && crate::app::input::runtime_dispatch::should_dispatch_text_area_tab_first(
                    &self.core.tree,
                    *self.focused,
                    key,
                )
                && keyboard::dispatch_key(&mut self.core.tree, *self.focused, key, self.key_ctx)
            {
                return FrameworkDispatch::Handled;
            }
            if self.focus_overlay_next() {
                return FrameworkDispatch::Handled;
            }
            if focus::step_for_policy(
                &self.core.tree,
                self.focused,
                self.focused_key,
                self.focused_tag,
                self.focus_policy,
                focus::FocusDirection::Next,
            ) {
                focus_service::release_closing_saves(&self.core.tree, self.focus_stack);
                return FrameworkDispatch::Handled;
            }
            return FrameworkDispatch::None;
        }

        if matches
            .iter()
            .any(|binding| binding.action == Action::FocusPrev)
        {
            if !action_from_chord
                && crate::app::input::runtime_dispatch::should_dispatch_text_area_tab_first(
                    &self.core.tree,
                    *self.focused,
                    key,
                )
                && keyboard::dispatch_key(&mut self.core.tree, *self.focused, key, self.key_ctx)
            {
                return FrameworkDispatch::Handled;
            }
            if self.focus_overlay_prev() {
                return FrameworkDispatch::Handled;
            }
            if focus::step_for_policy(
                &self.core.tree,
                self.focused,
                self.focused_key,
                self.focused_tag,
                self.focus_policy,
                focus::FocusDirection::Prev,
            ) {
                focus_service::release_closing_saves(&self.core.tree, self.focus_stack);
                return FrameworkDispatch::Handled;
            }
            return FrameworkDispatch::None;
        }

        if let Some(effect) = devtools_effect(&matches) {
            self.framework_effects.push(effect);
            return FrameworkDispatch::Handled;
        }

        if has_quit {
            if action_from_chord || self.top_capturing_overlay_is_empty() {
                return FrameworkDispatch::Quit;
            }
            if self.bubble_key(key) {
                return FrameworkDispatch::Handled;
            }
            return FrameworkDispatch::Quit;
        }

        FrameworkDispatch::None
    }

    fn dispatch_framework_fallback(&mut self, key: KeyEvent) -> FrameworkDispatch {
        crate::app::input::runtime_dispatch::dispatch_framework_fallback(
            &self.core.tree,
            *self.focused,
            self.keymap,
            key,
        )
    }

    fn dispatch_terminal_preflight(&mut self, key: KeyEvent) -> TerminalPreflightDispatch {
        #[cfg(not(feature = "terminal"))]
        {
            let _ = key;
            TerminalPreflightDispatch::NotApplicable
        }
        #[cfg(feature = "terminal")]
        {
            use crate::app::input::handlers::terminal::{TerminalPreflightResult, preflight_key};
            let Some(id) = self.focused.filter(|id| self.core.tree.is_valid(*id)) else {
                return TerminalPreflightDispatch::NotApplicable;
            };
            match preflight_key(
                &mut self.core.tree,
                id,
                key,
                self.clipboard,
                self.clipboard_config,
            ) {
                TerminalPreflightResult::Consumed => TerminalPreflightDispatch::Consumed,
                TerminalPreflightResult::Forward => TerminalPreflightDispatch::Forward,
                TerminalPreflightResult::NotConsumed => TerminalPreflightDispatch::NotConsumed,
                TerminalPreflightResult::NotApplicable => TerminalPreflightDispatch::NotApplicable,
            }
        }
    }

    fn dispatch_terminal(&mut self, key: KeyEvent) -> bool {
        use crate::app::input::key_dispatch::ChordMismatchPolicy;
        if matches!(
            self.key_dispatch_config.chord_mismatch_policy,
            ChordMismatchPolicy::ForwardPrefixAndCurrent
        ) && let Some(prefix) = self.key_dispatch_state.take_mismatched_prefix()
        {
            self.forward_terminal_key(prefix);
        }
        self.forward_terminal_key(key)
    }

    fn dispatch_view_caret(&mut self, key: KeyEvent) -> bool {
        keyboard::dispatch_view_caret(&mut self.core.tree, *self.focused, key, self.key_ctx)
    }

    fn dispatch_ambient_scroll(&mut self, key: KeyEvent) -> bool {
        keyboard::dispatch_ambient_page_scroll(&mut self.core.tree, key)
    }
}
