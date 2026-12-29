#[cfg(feature = "devtools")]
use std::mem;
#[cfg(feature = "devtools")]
use std::rc::Rc;
#[cfg(feature = "devtools")]
use std::time::Duration;
#[cfg(feature = "devtools")]
use web_time::Instant;

use crate::core::component::Component;

use super::{AppRunner, DrawMode};

/// The most often DevTools rebuilds its panel to show what changed. Each rebuild runs only the
/// panel's view and repaints only its cells.
#[cfg(feature = "devtools")]
const DEVTOOLS_PANEL_REFRESH_INTERVAL: Duration = Duration::from_millis(250);

#[cfg(feature = "devtools")]
fn dirty_level_label(draw_mode: DrawMode) -> &'static str {
    match draw_mode {
        DrawMode::Full => "full",
        DrawMode::LayoutOnly => "layout",
        DrawMode::PaintOnly => "paint",
    }
}

impl<C: Component> AppRunner<C> {
    #[cfg(feature = "devtools")]
    pub(super) fn update_devtools_focus_metrics(&mut self) {
        let focused = self.focus.focused.filter(|id| self.core.tree.is_valid(*id));
        let (key, tag) = focused
            .map(|id| {
                let node = self.core.tree.node(id);
                (
                    node.key.clone(),
                    Some(crate::layout::tag::tag_of_node(node)),
                )
            })
            .unwrap_or_default();
        let ring_len = self.core.tree.top_capturing_overlay().map_or_else(
            || crate::app::input::focus::traversal_focusables(&self.core.tree, focused).len(),
            |overlay| {
                if overlay.auto_focus {
                    crate::app::focus_service::overlay_ring(&self.core.tree, overlay.id).len()
                } else {
                    0
                }
            },
        );
        self.devtools_state.borrow_mut().focus = crate::devtools::state::FocusMetrics {
            policy: self.focus.policy,
            node_id: focused,
            key,
            tag,
            ring_len,
            stack_depth: self.focus.focus_stack.len(),
        };
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn record_devtools_frame_metrics(
        &mut self,
        draw_mode: DrawMode,
        total_duration: std::time::Duration,
        reconcile_duration: std::time::Duration,
        draw_duration: std::time::Duration,
    ) {
        if !self.devtools_metrics_suppressed && !self.devtools_input_frame {
            self.trace_frame(
                reconcile_duration,
                (!self.skip_draw).then_some(draw_duration),
            );
        }
        // A reconcile held back from the screen while more input is queued is not a frame.
        // What it gathered stays pending for the frame that is drawn.
        if self.skip_draw {
            return;
        }
        // Drain first so pending attributions / memo stats never leak across
        // early returns (panel refreshes, metrics disabled, panel hidden).
        let pending = mem::take(&mut self.pending_attributions);
        let memo_stats = crate::core::nested::take_memo_frame_stats();
        let view_samples = crate::core::nested::take_view_timings();

        // A panel refresh only re-renders the panel with metrics app frames
        // recorded. Recording here would both mislead (it would time DevTools,
        // not the app) and mark the panel stale again, refreshing forever.
        if self.devtools_metrics_suppressed {
            return;
        }
        // Input aimed at the panel caused this frame, and nothing the app did joined it.
        if std::mem::take(&mut self.devtools_input_frame) {
            return;
        }
        if !self.devtools_config.metrics {
            return;
        }
        if !self.devtools_state.borrow().visible {
            return;
        }

        let attributions = crate::devtools::state::finalize_frame_attributions(pending);
        let input_sourced_full = matches!(draw_mode, DrawMode::Full)
            && attributions.iter().any(|a| {
                matches!(a.source, crate::devtools::state::UpdateSource::Input(_))
                    && a.level == crate::app::interaction_state::DirtyLevel::Full
            });
        let component_timings = crate::core::nested::aggregate_view_timings(&view_samples, 5)
            .into_iter()
            .map(|t| crate::devtools::state::ComponentTiming {
                name: t.name,
                scope: t.scope,
                duration: t.duration,
                calls: t.calls,
            })
            .collect();

        let mut node_count = self.core.tree.iter().count();
        if let Some(devtools_root) = self
            .core
            .tree
            .iter()
            .find(|node| {
                node.key
                    .as_ref()
                    .is_some_and(|key| key.as_ref() == crate::devtools::DEVTOOLS_KEY)
            })
            .map(|node| node.id)
        {
            let mut stack = vec![devtools_root];
            let mut devtools_nodes = 0usize;
            while let Some(id) = stack.pop() {
                if !self.core.tree.is_valid(id) {
                    continue;
                }
                devtools_nodes = devtools_nodes.saturating_add(1);
                for &child in &self.core.tree.node(id).children {
                    stack.push(child);
                }
            }
            node_count = node_count.saturating_sub(devtools_nodes);
        }

        let mut state = self.devtools_state.borrow_mut();
        state.push_view_samples(view_samples);
        state.push_frame_metrics(crate::devtools::FrameMetrics {
            timestamp: self.clock_now(),
            dirty_level: dirty_level_label(draw_mode).to_string(),
            total_duration,
            reconcile_duration,
            draw_duration,
            node_count,
            overlay_count: self.core.tree.overlay_roots().len(),
            memo_hits: u64::from(memo_stats.hits),
            memo_misses: u64::from(memo_stats.misses),
            memo_miss_reasons: memo_stats.reasons,
            attributions,
            component_timings,
            input_sourced_full,
        });

        // The panel just drawn shows the *previous* frame's metrics (it was built
        // before this record). Refresh metrics at the usual throttled cadence.
        if state.is_stats_tab_active()
            || (state.is_inspect_tab_active() && state.inspector.found.is_some())
        {
            self.devtools_panel_stale = true;
        }
    }

    /// Remember, for the frame about to be drawn, whether it is the app's at all.
    #[cfg(feature = "devtools")]
    pub(crate) fn note_devtools_frame_provenance(
        &mut self,
        dirty: &crate::app::interaction_state::DirtyTracker,
    ) {
        self.devtools_input_frame = dirty.devtools_input_only();
    }

    /// Note what made the panel stale without anyone saying so: app metric rows the host published
    /// and frame samples ageing out of the FPS window.
    #[cfg(feature = "devtools")]
    pub(crate) fn note_devtools_staleness(&mut self, now: Instant) {
        let mut state = self.devtools_state.borrow_mut();
        if !state.visible {
            return;
        }
        if state.app_metrics.take_changed() && state.is_app_tab_active() {
            self.devtools_panel_stale = true;
        }
        if state.expire_fps_samples(now) && state.is_stats_tab_active() {
            self.devtools_panel_stale = true;
        }
    }

    /// When the panel should be rebuilt on its own, `now` or earlier being at once, and `None` when
    /// it shows everything there is to show.
    #[cfg(feature = "devtools")]
    pub(crate) fn devtools_panel_due(&self, now: Instant) -> Option<Instant> {
        let state = self.devtools_state.borrow();
        if !state.visible {
            return None;
        }
        if self.devtools_panel_refresh_now {
            return Some(now);
        }
        if self.devtools_panel_stale {
            return Some(
                self.devtools_panel_refreshed_at
                    .map_or(now, |at| at + DEVTOOLS_PANEL_REFRESH_INTERVAL),
            );
        }
        state
            .next_fps_expiry()
            .filter(|_| state.is_stats_tab_active())
    }

    /// Rebuild the DevTools panel alone and repaint only the cells it covers.
    ///
    /// Only the panel's own view runs, so the app's `view()` is not called, and the draw is
    /// confined to the panel's area before and after the rebuild, so the rest of the screen is
    /// neither repainted nor compared. Anything that rules out a partial repaint falls back to an
    /// ordinary draw of the tree. The frame is DevTools' own work: it records no metrics.
    #[cfg(feature = "devtools")]
    pub(crate) fn render_devtools_panel_refresh<S: super::Screen>(
        &mut self,
        screen: &mut S,
    ) -> crate::Result<()> {
        if self.surface.is_transcript() && self.surface.inline.transcript_reset_pending {
            return Ok(());
        }
        self.devtools_panel_stale = false;
        self.devtools_panel_refresh_now = false;
        self.devtools_panel_refreshed_at = Some(self.clock_now());
        // The host is shown DevTools' cells, not an app frame: paint observers, captures and frame
        // pacing must not count it, so the app frame state this iteration had is put back after.
        let app_frame_rendered = self.frame_rendered;
        let app_frame_presented = self.host_frame_presented;
        // Framework log lines written while DevTools refreshes itself would mark it stale again.
        let _log_guard = crate::debug::suppress_devtools_log();
        self.devtools_metrics_suppressed = true;
        // What the app's frame has gathered so far stays its own, and the panel adds nothing.
        let diagnostics = crate::core::nested::FrameDiagnostics::default().replace_current();
        let result = self.refresh_devtools_panel(screen);
        self.core.finish_layout_frame();
        diagnostics.replace_current();
        self.devtools_metrics_suppressed = false;
        self.frame_rendered = app_frame_rendered;
        self.host_frame_presented = app_frame_presented;
        result
    }

    #[cfg(feature = "devtools")]
    fn refresh_devtools_panel<S: super::Screen>(&mut self, screen: &mut S) -> crate::Result<()> {
        let Some(scope) = self.core.extra_root_scope() else {
            return self.render(screen);
        };
        let size = screen.size()?;
        let bounds = self.content_bounds(size.width, size.height);
        self.sync_runtime_overlay_bounds(size.width, size.height);
        let before = self.devtools_panel_rect();
        if !self
            .core
            .refresh_cached_scopes(&[scope], bounds, self.mouse.hovered)
            || !self.core.reconcile_cached_element(
                bounds,
                self.focus.focused,
                self.focus.focused_key.as_ref(),
                self.mouse.hovered,
            )
        {
            return self.render(screen);
        }
        self.settle_after_reconcile();
        self.core.commit_checked(self.core.ctx.viewport())?;
        if self.skip_draw {
            return Ok(());
        }
        let frame_area = screen.area();
        let areas: Vec<_> = [before, self.devtools_panel_rect()]
            .into_iter()
            .flatten()
            .collect();
        if self.highlight() != *self.painted_highlight.borrow() {
            self.draw_current_tree(screen, DrawMode::LayoutOnly)?;
            screen.sync_mouse_motion(self)?;
            return Ok(());
        }
        match self.plan_area_damage(&areas, frame_area) {
            Ok(plan) => screen.draw_rows(self, &plan)?,
            Err(super::row_damage::DamageRejection::NothingVisible) => {}
            Err(_) => {
                self.draw_current_tree(screen, DrawMode::LayoutOnly)?;
            }
        }
        screen.sync_mouse_motion(self)?;
        Ok(())
    }

    /// Whether `node` is the panel's frame or inside it.
    #[cfg(feature = "devtools")]
    pub(crate) fn devtools_panel_contains(&self, node: crate::core::node::NodeId) -> bool {
        let tree = &self.core.tree;
        let Some(panel) = tree
            .iter()
            .find(|candidate| {
                candidate
                    .key
                    .as_ref()
                    .is_some_and(|key| key.as_ref() == crate::devtools::DEVTOOLS_KEY)
            })
            .map(|candidate| candidate.id)
        else {
            return false;
        };
        let mut stack = vec![panel];
        while let Some(id) = stack.pop() {
            if id == node {
                return true;
            }
            if tree.is_valid(id) {
                stack.extend(tree.node(id).children.iter().copied());
            }
        }
        false
    }

    /// Where the panel's frame sits, which is all of the panel that paints anything: the stack
    /// around it spans the viewport only to anchor it to the bottom.
    #[cfg(feature = "devtools")]
    pub(crate) fn devtools_panel_rect(&self) -> Option<crate::style::Rect> {
        self.core
            .tree
            .iter()
            .find(|node| {
                node.key
                    .as_ref()
                    .is_some_and(|key| key.as_ref() == crate::devtools::DEVTOOLS_KEY)
            })
            .map(|node| node.rect)
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn install_devtools_overlay(&mut self) {
        if self.devtools_state.borrow().visible {
            self.core
                .set_extra_root_element(Some(crate::devtools::panel_element(Rc::clone(
                    &self.devtools_state,
                ))));
            return;
        }
        self.core.set_extra_root_element(None);
    }
}
