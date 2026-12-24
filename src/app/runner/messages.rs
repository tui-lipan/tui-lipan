use std::time::Duration;

use web_time::Instant;

use crate::Result;
use crate::automation::ClockMode;
use crate::callback::ScopeId;
use crate::core::component::{Component, UpdateLevel};

use crate::app::input::focus;

use super::{AppRunner, DirtyTracker, FrameworkCommandAction};

/// How long messages are processed before input is looked at and a frame is drawn.
const BUDGET: Duration = Duration::from_millis(4);

/// How many are processed however long that takes.
const AT_LEAST: usize = 2;

/// How many messages are queued before those of other threads wait where they are. What input sends
/// is queued behind them, so there are few while the app is behind.
pub(super) const QUEUED: usize = 64;
pub(super) const QUEUED_BEHIND: usize = 4;

/// Which messages a pass takes up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intake {
    /// Those of every thread, as many as [`BUDGET`] allows.
    InTime,
    /// Those queued until this many have been taken, however long that takes, and no more:
    /// input waits for them.
    Through(u64),
}

impl<C: Component> AppRunner<C> {
    pub(super) fn drain_messages_and_commands(&mut self, dirty: &mut DirtyTracker) -> Result<()> {
        self.core.drain_commands();
        self.process_pending_messages(dirty)?;

        self.core.drain_commands();
        self.process_pending_messages(dirty)
    }

    /// Take up messages of other threads. Returns whether there may be more.
    pub(super) fn queue_commands(&mut self) -> bool {
        self.core
            .queue_commands(if self.behind { QUEUED_BEHIND } else { QUEUED })
    }

    /// Process what `intake` allows. Returns whether some is left.
    pub(super) fn process_messages_in_time(
        &mut self,
        dirty: &mut DirtyTracker,
        intake: Intake,
    ) -> Result<bool> {
        if self.core.ctx.env().clock.mode() == ClockMode::Controlled {
            self.drain_messages_and_commands(dirty)?;
            return Ok(false);
        }
        if let Intake::Through(through) = intake {
            self.core.ctx.env().host.deliver();
            self.process_messages_through(dirty, through)?;
            self.behind = !self.core.queue.borrow().is_empty();
            return Ok(self.behind);
        }
        let until = Instant::now() + BUDGET;
        let mut processed = 0;
        // Twice, as what is sent meanwhile is often the answer to what was processed.
        for round in 0.. {
            let more = self.queue_commands();
            self.process_messages_while(dirty, u64::MAX, || {
                processed += 1;
                processed <= AT_LEAST || Instant::now() < until
            })?;
            let late = processed > AT_LEAST && Instant::now() >= until;
            if late || (round > 0 && !more) {
                break;
            }
        }
        self.queue_commands();
        self.behind = !self.core.queue.borrow().is_empty();
        Ok(self.behind)
    }

    /// Process messages until `through` have been taken, and in time what processing them sent:
    /// that is part of what they did.
    fn process_messages_through(&mut self, dirty: &mut DirtyTracker, through: u64) -> Result<()> {
        let until = Instant::now() + BUDGET;
        let mut queued = self.messages_queued_through();
        self.process_messages_while(dirty, through, || true)?;
        while self.messages_queued_through() > queued && Instant::now() < until {
            queued = self.messages_queued_through();
            self.process_messages_while(dirty, queued, || Instant::now() < until)?;
        }
        Ok(())
    }

    /// The count of messages taken once those queued now have been.
    pub(super) fn messages_queued_through(&self) -> u64 {
        self.messages_taken + self.core.queue.borrow().len() as u64
    }

    pub(super) fn process_pending_messages(&mut self, dirty: &mut DirtyTracker) -> Result<()> {
        self.process_messages_while(dirty, u64::MAX, || true)
    }

    /// Process messages while `go_on` says so, until `through` have been taken.
    fn process_messages_while(
        &mut self,
        dirty: &mut DirtyTracker,
        through: u64,
        mut go_on: impl FnMut() -> bool,
    ) -> Result<()> {
        while self.messages_taken < through
            && go_on()
            && let Some((scope, msg)) = { self.core.queue.borrow_mut().pop_front() }
        {
            self.messages_taken += 1;
            #[cfg(feature = "devtools")]
            let (traced, msg) = {
                let (origin, msg) = crate::devtools::trace::untag(msg);
                (self.begin_traced_update(origin), msg)
            };
            let mut update = self.core.dispatch_message(scope, msg)?;
            let edit = update.text_area_edit.take();
            let update_level = update.run(&self.core.command_tx, self.core.ctx.env());
            #[cfg(feature = "devtools")]
            self.end_traced_update(traced, scope, update_level != UpdateLevel::None);
            if self.sync_theme_request(true) {
                dirty.mark_full();
            }
            if let Some(edit) = edit
                && let Some(id) = dirty.editor_for_message(self.messages_taken)
                && self.apply_editor_edit(scope, id, *edit)
            {
                // Preserve normal invalidation for the next layout, including an
                // unrelated sibling refresh. A paint may reuse the patched node.
                self.mark_dirty_scope(scope);
                self.animation.paint_damage.nodes.push(id);
                dirty.accept_editor_damage();
            } else if scope == ScopeId(1) {
                self.apply_root_update(dirty, update_level);
            } else {
                self.apply_component_update(dirty, scope, update_level);
            }
            self.refresh_command_chord(dirty);
        }
        self.apply_lifecycle_updates(dirty);
        self.refresh_command_chord(dirty);
        self.sync_runtime_keymap_config();
        Ok(())
    }

    fn apply_editor_edit(
        &mut self,
        scope: ScopeId,
        id: crate::core::node::NodeId,
        edit: crate::core::component::TextAreaEdit,
    ) -> bool {
        use crate::core::node::NodeKind;
        let tree = &self.core.tree;
        if self.surface.is_inline()
            || self.core.extra_root_element.is_some()
            || !tree.is_valid(id)
            || edit.identity.scope != scope
            || tree.node(id).key.as_ref() != Some(&edit.identity.key)
            || crate::core::component::node_scope(tree, id) != scope
            || !tree.overlay_roots().is_empty()
        {
            return false;
        }
        // Damage is expressed in screen rows. An ancestor may move those rows
        // or sample pixels outside them, in which case use the normal layout.
        let mut parent = tree.node(id).parent;
        while let Some(ancestor) = parent {
            let node = tree.node(ancestor);
            match &node.kind {
                NodeKind::Animated(a) if a.visual_position_offset_cells() != (0, 0) => {
                    return false;
                }
                NodeKind::EffectScope(s)
                    if s.effects.iter().any(|e| {
                        !matches!(e, crate::style::VisualEffect::ColorTransform { .. })
                    }) =>
                {
                    return false;
                }
                _ => {}
            }
            parent = node.parent;
        }
        let dispatch = match &self.core.tree.node(id).kind {
            NodeKind::TextArea(ta) => ta.dispatch,
            _ => return false,
        };
        if !(dispatch.try_local_edit)(
            &mut self.core.tree,
            id,
            &edit.value,
            edit.cursor,
            edit.anchor,
        ) {
            return false;
        }
        self.core
            .scroll
            .refresh_editor_metrics(edit.identity, &self.core.tree, id);
        true
    }

    /// End the pending command chord when an update asked to, or when it changed the commands so
    /// that nothing continues the chord any more. Either way the prefix and which-key chrome
    /// clear now, not at the next key.
    fn refresh_command_chord(&mut self, dirty: &mut DirtyTracker) {
        let canceled = self.core.ctx.env().command_chord_cancel.replace(false);
        let registry = self.core.ctx.command_registry();
        let runtime = &mut self.key_dispatch_state.command_runtime;
        runtime.sync_registry(&registry);
        if (canceled || !runtime.is_pending()) && self.reset_command_chord() {
            dirty.mark_full();
        }
    }

    pub(super) fn apply_lifecycle_updates(&mut self, dirty: &mut DirtyTracker) {
        while let Some((scope, level)) = self.core.take_lifecycle_update() {
            if self.core.components.is_mounted_scope(scope) {
                self.apply_component_update(dirty, scope, level);
            }
        }
        if self.sync_theme_request(true) {
            dirty.mark_full();
        }
    }

    /// Apply an [`UpdateLevel`] returned by a root lifecycle or message callback.
    pub(super) fn apply_root_update(
        &mut self,
        dirty: &mut DirtyTracker,
        update_level: UpdateLevel,
    ) {
        if self.sync_theme_request(true) {
            dirty.mark_full();
        }
        self.apply_component_update(dirty, ScopeId(1), update_level);
    }

    pub(super) fn apply_component_update(
        &mut self,
        dirty: &mut DirtyTracker,
        scope: ScopeId,
        update_level: UpdateLevel,
    ) {
        // The DevTools panel's own state changed. Only its view reads that state, so it is rebuilt
        // on its own, at once, and nothing about it is the app's frame.
        #[cfg(feature = "devtools")]
        if !matches!(update_level, UpdateLevel::None) && self.devtools_owns_scope(scope) {
            self.devtools_panel_stale = true;
            self.devtools_panel_refresh_now = true;
            return;
        }
        match update_level {
            UpdateLevel::None => {}
            UpdateLevel::Paint => {
                #[cfg(debug_assertions)]
                if scope == ScopeId(1) {
                    self.debug_paint_claim_root = true;
                }
                dirty.mark_paint();
            }
            #[cfg(feature = "terminal")]
            UpdateLevel::TerminalGraphics => dirty.mark_terminal_graphics(),
            #[cfg(feature = "terminal")]
            UpdateLevel::TerminalPaint => {
                #[cfg(debug_assertions)]
                if scope == ScopeId(1) {
                    self.debug_paint_claim_root = true;
                }
                dirty.mark_terminal_paint();
            }
            UpdateLevel::Render => {
                self.mark_dirty_scope(scope);
                dirty.mark_layout();
            }
            UpdateLevel::Full => {
                if scope == ScopeId(1) {
                    self.clear_dirty_scopes();
                }
                dirty.mark_full();
            }
        }

        #[cfg(feature = "devtools")]
        if !matches!(update_level, UpdateLevel::None)
            && self.devtools_config.metrics
            && self.devtools_state.borrow().visible
            && !self.devtools_metrics_suppressed
        {
            let level = match update_level {
                UpdateLevel::Paint => super::DirtyLevel::PaintOnly,
                #[cfg(feature = "terminal")]
                UpdateLevel::TerminalGraphics => super::DirtyLevel::TerminalGraphicsOnly,
                #[cfg(feature = "terminal")]
                UpdateLevel::TerminalPaint => super::DirtyLevel::TerminalPaintOnly,
                UpdateLevel::Render => super::DirtyLevel::LayoutOnly,
                UpdateLevel::Full => super::DirtyLevel::Full,
                UpdateLevel::None => unreachable!(),
            };
            let name = if scope == ScopeId(1) {
                self.root_component_display_name
                    .get_or_insert_with(|| {
                        std::sync::Arc::from(
                            crate::core::nested::short_type_name(self.core.root_component_name())
                                .as_str(),
                        )
                    })
                    .clone()
            } else {
                self.core
                    .components
                    .display_name_for_scope(scope)
                    .unwrap_or_else(|| std::sync::Arc::from("?"))
            };
            self.note_attribution(
                crate::devtools::state::UpdateSource::Component { scope, name },
                level,
            );
        }
    }

    /// Whether `scope` is the DevTools panel or a component inside it, such as its log view.
    #[cfg(feature = "devtools")]
    pub(super) fn devtools_owns_scope(&self, scope: ScopeId) -> bool {
        let Some(panel) = self.core.extra_root_scope() else {
            return false;
        };
        let mut current = scope;
        while current != ScopeId(1) {
            if current == panel {
                return true;
            }
            match self.core.components.parent_scope(current) {
                Some(parent) => current = parent,
                None => return false,
            }
        }
        false
    }

    /// Record a scope once. A queued application root covers both expanded trees.
    pub(super) fn mark_dirty_scope(&mut self, scope: ScopeId) {
        let root = ScopeId(1);
        if self.dirty_scope_set.contains(&root) {
            return;
        }
        if scope == root {
            self.clear_dirty_scopes();
        }
        if self.dirty_scope_set.insert(scope) {
            self.dirty_component_scopes.push(scope);
        }
    }

    /// Take the next batch in insertion order, keeping the outermost dirty scopes.
    pub(super) fn take_dirty_scopes(&mut self) -> Vec<ScopeId> {
        let mut scopes = std::mem::take(&mut self.dirty_component_scopes);
        scopes.retain(|&scope| {
            !self
                .core
                .components
                .ancestor_scopes(scope)
                .any(|ancestor| self.dirty_scope_set.contains(&ancestor))
        });
        self.dirty_scope_set.clear();
        scopes
    }

    pub(super) fn clear_dirty_scopes(&mut self) {
        self.dirty_component_scopes.clear();
        self.dirty_scope_set.clear();
    }

    pub(super) fn apply_framework_commands(&mut self) -> bool {
        let mut actions = self.framework_command_queue.borrow_mut();
        if actions.is_empty() {
            return false;
        }

        let pending: Vec<FrameworkCommandAction> = actions.drain(..).collect();
        drop(actions);

        let mut dirty = false;
        for action in pending {
            match action {
                FrameworkCommandAction::Quit => {
                    self.core.ctx.quit();
                    dirty = true;
                }
                #[cfg(feature = "devtools")]
                FrameworkCommandAction::ToggleDevtools => {
                    self.core.ctx.toggle_devtools();
                    dirty = true;
                }
                #[cfg(feature = "devtools")]
                FrameworkCommandAction::InspectWidget => {
                    self.inspect_widget();
                    dirty = true;
                }
                FrameworkCommandAction::FocusNext => {
                    dirty |= self.framework_focus_step(focus::FocusDirection::Next);
                }
                FrameworkCommandAction::FocusPrev => {
                    dirty |= self.framework_focus_step(focus::FocusDirection::Prev);
                }
                FrameworkCommandAction::DismissOverlay => {
                    if self.handle_overlay_escape() {
                        dirty = true;
                    }
                }
            }
        }

        self.notify_focus_change();

        dirty
    }

    /// Tab traversal issued as a framework command (`Command::focus_next()` etc.).
    ///
    /// Returns whether a repaint is needed: an overlay consuming the step, or
    /// focus actually moving. [`FocusPolicy::Manual`] suppresses the framework
    /// step, matching key dispatch.
    ///
    /// [`FocusPolicy::Manual`]: crate::FocusPolicy::Manual
    pub(super) fn framework_focus_step(&mut self, direction: focus::FocusDirection) -> bool {
        let before = self.focus.focused;
        let overlay_handled = match direction {
            focus::FocusDirection::Next => self.focus_overlay_next(),
            focus::FocusDirection::Prev => self.focus_overlay_prev(),
        };
        if overlay_handled {
            return true;
        }
        if !focus::step_for_policy(
            &self.core.tree,
            &mut self.focus.focused,
            &mut self.focus.focused_key,
            &mut self.focus.focused_tag,
            self.focus.policy,
            direction,
        ) {
            return false;
        }
        if self.focus.focused != before {
            crate::app::focus_service::release_closing_saves(
                &self.core.tree,
                &mut self.focus.focus_stack,
            );
            self.animation.reset_blink();
            return true;
        }
        false
    }
}
