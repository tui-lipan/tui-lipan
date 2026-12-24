use std::time::Duration;
use web_time::Instant;

#[cfg(feature = "image")]
use crate::backend::image_support;
use crate::core::component::Component;

use super::{AppRunner, DirtyTracker};

/// How long a caret the framework blinks stays shown, or hidden.
const BLINK_INTERVAL: Duration = Duration::from_millis(500);

impl<C: Component> AppRunner<C> {
    pub(super) fn clock_now(&self) -> Instant {
        self.core.ctx.env().now()
    }

    fn clock_elapsed(&self, since: Instant) -> Duration {
        self.core.ctx.env().elapsed(since)
    }

    /// How far to advance transitions on a tick that arrived `elapsed` after the previous one.
    ///
    /// Wall-clock gaps (idle, the first tick after startup, a blocked loop) must not advance a full
    /// transition in one step - `Transition::tick` clamps elapsed to duration. The cap is never
    /// tighter than one frame of the cadence actually in flight, though: capping below the interval
    /// would advance a transition slower than wall clock and stretch its configured duration.
    pub(super) fn animation_step(elapsed: Duration, interval: Duration) -> Duration {
        elapsed.min(interval.max(Duration::from_millis(50)))
    }

    /// Time left until the shared `EffectScope` phase is due to step, if any scope is animated.
    pub(super) fn until_next_effect_tick(&self) -> Option<Duration> {
        let interval = self.core.tree.animated_effect_scope_interval()?;
        Some(interval.saturating_sub(self.clock_elapsed(self.animation.last_effect_tick)))
    }

    /// How long after the last image tick the next animation frame is due. `None` while nothing
    /// animates or playback is paused.
    #[cfg(feature = "image")]
    fn image_frame_interval(&self) -> Option<Duration> {
        if !self.core.tree.has_animated_images() || self.image_animations_suspended() {
            return None;
        }
        let due = self.next_image_frame_due_in_ms()?;
        Some(Duration::from_millis(u64::from(
            due.max(super::image_tick_floor_ms()),
        )))
    }

    /// Only software-blinking carets need paint ticks. Static carets never schedule them, nor does
    /// one an input method composes at: it stays lit, with the preedit drawn from it.
    pub(super) fn caret_blinks(&self) -> bool {
        self.core.tree.motion.full()
            && self.focus.window_focused
            && self.focused_preedit().is_none()
            && crate::app::caret::focused_caret(&self.core.tree, self.focus.focused, None)
                .is_some_and(|caret| caret.framework_blinks && caret.blinking)
    }

    /// When the app next has something to do on its own, as of `now` on the runtime clock.
    ///
    /// Read off the state [`Self::advance_timers`] leaves, which moves everything due by `now` past
    /// it: a deadline that has passed is one no tick would clear.
    pub(crate) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        // An interval too long to count to never ends.
        let after = |since: Instant, interval: Duration| since.checked_add(interval);
        let animation = &self.animation;
        let deadlines = [
            // There is no wake for image rendering resuming, nor for a terminal source that cannot
            // announce its output: they are looked at every frame.
            self.polls_every_frame()
                .then(|| after(now, self.frame_interval))
                .flatten(),
            self.stationary_drag_autoscroll_pending()
                .then(|| match self.drag.last_autoscroll_tick {
                    Some(last) => after(last, self.stationary_drag_autoscroll_interval()),
                    None => Some(now),
                })
                .flatten(),
            // The DevTools panel refreshes itself, outside any app frame.
            #[cfg(feature = "devtools")]
            self.devtools_panel_due(now),
            self.core
                .tree
                .has_spinners()
                .then(|| after(animation.last_spinner_tick, animation.spinner_tick_interval))
                .flatten(),
            self.active_animation_interval()
                .and_then(|interval| after(animation.last_animated_tick, interval)),
            self.core
                .tree
                .animated_effect_scope_interval()
                .and_then(|interval| after(animation.last_effect_tick, interval)),
            #[cfg(feature = "image")]
            match self.image_frame_interval() {
                Some(interval) => after(animation.last_image_tick, interval),
                // Playback resumes when its pause ends.
                None => animation
                    .image_animation_suspend_until
                    .filter(|until| now < *until && self.core.tree.has_animated_images()),
            },
            self.caret_blinks()
                .then(|| after(animation.last_blink, BLINK_INTERVAL))
                .flatten(),
            self.core
                .ctx
                .env()
                .command_chord_reveal_due_in()
                .and_then(|remaining| after(now, remaining)),
            self.copy_feedback.next_due(now),
            self.cursor_trail.next_due(
                self.core.ctx.env().cursor_trail.get(),
                self.frame_interval,
                now,
            ),
            self.overlay_deadline(),
            self.pixel_scroll_deadline(),
        ];
        deadlines.into_iter().flatten().min()
    }

    fn polls_every_frame(&self) -> bool {
        #[cfg(feature = "image")]
        let images = self.animation.image_rendering_was_suspended;
        #[cfg(not(feature = "image"))]
        let images = false;
        #[cfg(feature = "terminal")]
        {
            images || self.core.tree.has_polling_terminals()
        }
        #[cfg(not(feature = "terminal"))]
        {
            images
        }
    }

    fn overlay_deadline(&self) -> Option<Instant> {
        let overlay_manager = self.core.overlay_manager.borrow();
        if !overlay_manager.motion.full() {
            return overlay_manager.next_expiration();
        }
        if overlay_manager.entries().is_empty() {
            return None;
        }
        self.animation
            .last_overlay_tick
            .checked_add(overlay_tick_interval(&overlay_manager))
    }

    /// Step the shared `EffectScope` phase once its animation interval has elapsed.
    ///
    /// Returns whether an animated effect scope is still active and needs a repaint. Both the
    /// event loop and headless recording call this, so recorded effects animate like live ones.
    pub(super) fn advance_effect_phase(&mut self) -> bool {
        let Some(interval) = self.core.tree.animated_effect_scope_interval() else {
            return false;
        };
        if self.clock_elapsed(self.animation.last_effect_tick) < interval {
            return false;
        }
        self.animation.last_effect_tick = self.clock_now();
        self.animation.effect_phase_tick = self.animation.effect_phase_tick.wrapping_add(1);
        self.core.set_effect_phase(self.animation.effect_phase_tick);
        self.core.tree.refresh_animated_effect_scope_activity();
        self.core.tree.has_animated_effect_scopes()
    }

    /// Cadence required by the animations currently in flight.
    ///
    /// A concrete property or tree animation feeds view/layout and keeps the app-wide frame rate.
    /// A late-bound color or effect amount only changes cells while painting, so by itself it uses the cheaper color
    /// cadence. When both are active they share the higher-rate frame instead of running two clocks.
    pub(super) fn active_animation_interval(&self) -> Option<Duration> {
        let animations = &self.core.ctx.env().animations;
        if self.core.tree.has_animated_widgets()
            || self.core.tree.has_animated_scrolls()
            || animations.has_active_view_transition()
        {
            Some(self.frame_interval)
        } else {
            animations
                .active_render_transition_interval(self.color_animation_interval)
                .map(|interval| self.frame_interval.max(interval))
        }
    }

    /// Show the feedback that copies asked for.
    pub(super) fn take_up_copy_feedback(&mut self, dirty: &mut DirtyTracker) {
        let copy_feedback_requests = self.core.ctx.take_copy_feedback_requests();
        if !copy_feedback_requests.is_empty() {
            let feedback = self.core.ctx.env().clipboard_config.borrow().copy_feedback;
            if feedback.is_visible() {
                for (id, range) in copy_feedback_requests {
                    if self.core.tree.is_valid(id) {
                        let range = range.and_then(|selection| {
                            crate::app::copy_feedback::capture_terminal_range(
                                &self.core.tree,
                                id,
                                selection,
                            )
                        });
                        self.copy_feedback.trigger_range(id, feedback, range);
                        dirty.mark_paint();
                    }
                }
            }
        }
    }

    /// Let feedback that has been shown long enough go.
    pub(crate) fn tick_copy_feedback(&mut self, dirty: &mut DirtyTracker) {
        {
            let tree = &self.core.tree;
            let read_only = &self.widgets.read_only_selection;
            self.copy_feedback.record_selections(|id| {
                crate::app::copy_feedback::copied_selection(tree, read_only, id)
            });
        }
        let copy_feedback_tick = self.copy_feedback.tick_at(self.clock_now());
        for copied in &copy_feedback_tick.clear {
            if crate::app::copy_feedback::clear_copied_selection(
                &mut self.core.tree,
                &mut self.widgets.read_only_selection,
                copied,
            ) {
                crate::debug::internal_log!("[tui-lipan] dirty: copied selection cleared");
                // Clearing can run a widget's change callback, which may queue an app update.
                dirty.mark_full();
            }
        }
        if copy_feedback_tick.needs_paint {
            crate::debug::internal_log!("[tui-lipan] dirty: copy feedback expired");
            dirty.mark_paint();
        }
    }

    /// Move everything the app does on its own up to now: animations, carets, spinners, overlays.
    pub(crate) fn advance_timers(&mut self, dirty: &mut DirtyTracker) {
        // Suppress framework-internal debug_log! entries (cursor blink, spinner
        // tick, etc.) from appearing in the devtools panel — they are not useful
        // to the application developer and would pollute the log view.
        #[cfg(feature = "devtools")]
        let _devtools_guard = crate::debug::suppress_devtools_log();

        // Detect image rendering suspension transitions: when suspension just
        // expired, trigger a repaint so images replace their placeholders.
        #[cfg(feature = "image")]
        {
            let currently_suspended =
                !self.images.is_host() && image_support::image_rendering_suspended();
            if self.animation.image_rendering_was_suspended && !currently_suspended {
                crate::debug::internal_log!(
                    "[tui-lipan] dirty: image rendering suspension expired"
                );
                dirty.mark_paint();
            }
            self.animation.image_rendering_was_suspended = currently_suspended;
        }

        #[cfg(feature = "devtools")]
        self.note_devtools_staleness(self.clock_now());

        let animation_interval = self.active_animation_interval();

        #[cfg(feature = "image")]
        let image_interval = self.image_frame_interval();
        #[cfg(feature = "image")]
        if image_interval.is_none() {
            // Avoid large catch-up jumps when playback is paused.
            self.animation.last_image_tick = self.clock_now();
        }

        self.tick_pixel_scroll(dirty);

        if self.caret_blinks() && self.clock_elapsed(self.animation.last_blink) >= BLINK_INTERVAL {
            self.animation.blink_visible = !self.animation.blink_visible;
            self.animation.last_blink = self.clock_now();
            crate::debug::internal_log!("[tui-lipan] dirty: cursor blink toggle");
            dirty.mark_paint();
        }

        // A deferred chord reveal is the one piece of chord chrome no key event can schedule: the
        // chord went pending on a keystroke, and the frame that reveals it has to come from the
        // loop instead. Skipped entirely at the default zero delay, where the key dispatch that
        // set the chord already painted everything there is to paint.
        if !self
            .core
            .ctx
            .env()
            .command_chord_reveal_delay
            .get()
            .is_zero()
        {
            let revealed = self.core.ctx.command_chord_revealed();
            if revealed != self.animation.command_chord_revealed {
                self.animation.command_chord_revealed = revealed;
                crate::debug::internal_log!("[tui-lipan] dirty: command chord reveal");
                // `mark_full`, not `mark_paint`: revealing chord chrome means the view returns a
                // subtree it did not return before, and a paint-only frame redraws the existing
                // tree without ever re-running `view`. This fires once per chord, not per frame.
                dirty.mark_full();
            }
        }

        self.take_up_copy_feedback(dirty);
        self.tick_copy_feedback(dirty);

        if self.cursor_trail.tick(
            self.core.ctx.env().cursor_trail.get(),
            self.frame_interval,
            self.clock_now(),
        ) {
            crate::debug::internal_log!("[tui-lipan] dirty: cursor trail");
            dirty.mark_paint();
        }

        // Advance the shared 50 ms clock directly to the next frame any spinner needs.
        if self.core.tree.has_spinners()
            && self.clock_elapsed(self.animation.last_spinner_tick)
                >= self.animation.spinner_tick_interval
        {
            let ticks = (self
                .clock_elapsed(self.animation.last_spinner_tick)
                .as_millis()
                / 50) as u64;
            self.animation.spinner_frame =
                self.animation.spinner_frame.wrapping_add(ticks as usize);
            self.animation.last_spinner_tick += Duration::from_millis(ticks * 50);
            if self.update_spinner_frames() {
                crate::debug::internal_log!("[tui-lipan] dirty: spinner glyph changed");
                dirty.mark_damage_paint();
            }
        }

        if let Some(interval) = animation_interval
            && self.clock_elapsed(self.animation.last_animated_tick) >= interval
        {
            let dt = self.clock_elapsed(self.animation.last_animated_tick);
            self.animation.last_animated_tick = self.clock_now();
            let dt = Self::animation_step(dt, interval);
            // Pulses keep wall-clock time rather than the capped step: a stall must not slow them.
            let now = self.core.ctx.env().clock.elapsed();
            let outcome = crate::app::animation::tick_tree_animations(
                &mut self.core.tree,
                dt,
                &mut self.animation.motion_only_nodes,
            );
            // Property-scoped transitions: advance and mark full re-render when
            // any interpolated value changed (the new value must flow through
            // the next view() into the rendered styles).
            let transitions = self.core.ctx.env().animations.tick(dt, now);
            if outcome.changed || transitions.view_changed || transitions.render_changed {
                crate::debug::internal_log!("[tui-lipan] dirty: animated widget tick");
            }
            // A value a view read concretely has to flow through the next `view()` to reach the
            // rendered styles. A late-bound paint or effect amount does not: the renderer resolves
            // it while drawing, so the whole transition costs repaints.
            //
            // When the registry knows every area the changed values paint, only those areas are
            // repainted. A tree animation in the same frame needs the whole tree painted anyway.
            if transitions.view_changed {
                dirty.merge_continuous_level(super::DirtyLevel::Full);
            } else if outcome.needs_layout {
                dirty.merge_continuous_level(super::DirtyLevel::LayoutOnly);
            } else if outcome.needs_paint {
                dirty.mark_paint();
            } else {
                if transitions.render_changed {
                    match transitions.render_damage {
                        // Nothing on screen reads what changed.
                        crate::animation::registry::RenderDamage::None => {}
                        crate::animation::registry::RenderDamage::Areas(areas) => {
                            self.animation.paint_damage.add_areas(areas);
                            dirty.mark_damage_paint();
                        }
                        crate::animation::registry::RenderDamage::Unbounded => dirty.mark_paint(),
                    }
                }
                if outcome.surface_motion_only {
                    if self.max_surfaces > 1 {
                        dirty.mark_surface_motion();
                    } else {
                        dirty.mark_paint();
                    }
                }
            }
        }

        if self.advance_effect_phase() {
            dirty.mark_paint();
        }

        if self.stationary_drag_autoscroll_pending() {
            let interval = self.stationary_drag_autoscroll_interval();
            let due = self
                .drag
                .last_autoscroll_tick
                .is_none_or(|last| self.clock_elapsed(last) >= interval);
            if due && self.tick_stationary_drag_autoscroll() {
                crate::debug::internal_log!("[tui-lipan] dirty: stationary drag autoscroll");
                if self.drag.autoscroll_layout_dirty {
                    dirty.merge_continuous_level(super::DirtyLevel::LayoutOnly);
                } else {
                    dirty.mark_paint();
                }
            }
        }

        #[cfg(feature = "image")]
        if let Some(interval) = image_interval
            && self.clock_elapsed(self.animation.last_image_tick) >= interval
        {
            let delta_ms = self
                .clock_elapsed(self.animation.last_image_tick)
                .as_millis();
            let delta_ms = delta_ms.min(u32::MAX as u128) as u32;
            let delta_ms = delta_ms.min(super::image_tick_catchup_cap_ms()).max(1);
            self.animation.last_image_tick = self.clock_now();

            let advanced = self.update_image_frames(delta_ms.max(1));
            if !advanced.is_empty() {
                crate::debug::internal_log!("[tui-lipan] dirty: image animation tick");
                if self.images.is_host() {
                    self.animation.advanced_images.extend(advanced);
                    dirty.mark_image_frames();
                } else {
                    dirty.mark_paint();
                }
            }
        }

        if self
            .overlay_deadline()
            .is_some_and(|due| due <= self.clock_now())
        {
            let tick_result = self
                .core
                .overlay_manager
                .borrow_mut()
                .tick_at(self.clock_now());
            if tick_result.dirty {
                crate::debug::internal_log!("[tui-lipan] dirty: overlay tick");
                let motion_synced = tick_result.transition_only
                    && self.max_surfaces > 1
                    && !self.surface.is_inline()
                    && {
                        let core = &mut *self.core;
                        core.overlay_manager.borrow().sync_overlay_root_transitions(
                            core.tree.overlay_roots_mut(),
                            &mut self.animation.motion_only_overlays,
                        )
                    };
                if motion_synced {
                    dirty.mark_surface_motion();
                } else {
                    dirty.merge_continuous_level(super::DirtyLevel::Full);
                }
            }
            self.animation.last_overlay_tick = self.clock_now();
        }

        #[cfg(feature = "image")]
        if !self.images.is_host() {
            let protocol_epoch = crate::render::renderers::image::image_protocol_ready_epoch();
            if protocol_epoch != self.animation.last_image_protocol_epoch {
                self.animation.last_image_protocol_epoch = protocol_epoch;
                crate::debug::internal_log!("[tui-lipan] dirty: image protocol ready");
                dirty.mark_paint();
            }
        }
    }
}

/// A fade reads smoothly at 30 FPS; a slide moves whole cells and needs 60 to avoid stepping.
fn overlay_tick_interval(overlay_manager: &crate::overlay::OverlayManager) -> Duration {
    if overlay_manager.has_active_motion() {
        Duration::from_millis(16)
    } else if overlay_manager.has_active_transitions() {
        Duration::from_millis(33)
    } else {
        Duration::from_millis(100)
    }
}
