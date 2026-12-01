//! Runs without a terminal: snapshots, recordings and automation.

use super::*;

const HEADLESS_AUTOMATION_VIEWPORT_ENV: &str = "TUI_LIPAN_AUTOMATION_VIEWPORT";

fn headless_automation_viewport() -> Result<Rect> {
    let raw =
        std::env::var(HEADLESS_AUTOMATION_VIEWPORT_ENV).unwrap_or_else(|_| "80x24".to_owned());
    let (width, height) = raw.split_once('x').ok_or_else(|| {
        std::io::Error::other(format!(
            "{HEADLESS_AUTOMATION_VIEWPORT_ENV} must be WIDTHxHEIGHT"
        ))
    })?;
    let width = width.parse::<u16>().map_err(|_| {
        std::io::Error::other(format!(
            "{HEADLESS_AUTOMATION_VIEWPORT_ENV} width must be an integer"
        ))
    })?;
    let height = height.parse::<u16>().map_err(|_| {
        std::io::Error::other(format!(
            "{HEADLESS_AUTOMATION_VIEWPORT_ENV} height must be an integer"
        ))
    })?;
    Ok(Rect {
        x: 0,
        y: 0,
        w: width.max(1),
        h: height.max(1),
    })
}

pub(super) fn automation_error_code(error: &crate::automation::AutomationError) -> &'static str {
    use crate::automation::AutomationError;

    match error {
        AutomationError::Cancelled => "CANCELLED",
        AutomationError::DeadlineExceeded | AutomationError::WaitTimeout { .. } => {
            "DEADLINE_EXCEEDED"
        }
        AutomationError::NoMatch { .. } => "NO_MATCH",
        AutomationError::AmbiguousMatch { .. } => "AMBIGUOUS_MATCH",
        AutomationError::NotActionable => "NOT_ACTIONABLE",
        AutomationError::NotInView => "NOT_IN_VIEW",
        AutomationError::DuplicateAutomationId { .. } => "DUPLICATE_AUTOMATION_ID",
        AutomationError::UnsupportedFormat(_) => "UNSUPPORTED_FORMAT",
        AutomationError::DrainDidNotConverge { .. } => "DRAIN_DID_NOT_CONVERGE",
        AutomationError::SessionClosed => "SESSION_CLOSED",
        AutomationError::Script(_) => "MALFORMED_OPERATION",
        _ => "OPERATION_ERROR",
    }
}

/// Adapts [`AppRunner`] to the shared action executor.
///
/// The runner needs the viewport to re-render after each action, which the trait
/// does not carry, so it is bound here for the duration of one script.
pub(super) struct HeadlessActionHost<'a, C: Component> {
    pub(super) runner: &'a mut AppRunner<C>,
    pub(super) bounds: crate::style::Rect,
    pub(super) deadline: Option<std::time::Instant>,
    pub(super) cancelled: Option<&'a std::sync::atomic::AtomicBool>,
    pub(super) controlled_operations: bool,
}

impl<C: Component> crate::session::OperationHost for HeadlessActionHost<'_, C> {
    fn duplicate_automation_id(&self) -> Option<crate::automation::AutomationId> {
        self.runner.core.duplicate_automation_id().cloned()
    }

    fn cancelled(&self) -> bool {
        self.cancelled
            .is_some_and(|cancelled| cancelled.load(std::sync::atomic::Ordering::Acquire))
    }

    fn wall_deadline(&self) -> Option<std::time::Instant> {
        self.deadline
    }

    fn semantics(&self) -> crate::automation::SemanticTree {
        self.runner.core.semantic_tree(self.runner.focus.focused)
    }

    fn current_pointer(&self) -> Option<(u16, u16)> {
        self.runner.mouse.last_mouse.get()
    }

    fn clock_mode(&self) -> crate::automation::ClockMode {
        if self.controlled_operations {
            crate::automation::ClockMode::Controlled
        } else {
            self.runner.core.ctx.env().clock.mode()
        }
    }

    fn send_key(&mut self, key: crate::core::event::KeyEvent) -> Result<()> {
        self.runner.headless_dispatch_key(key, self.bounds)
    }

    fn send_mouse(&mut self, event: MouseEvent) -> Result<()> {
        match event.kind {
            crate::core::event::MouseKind::Moved => {
                self.runner.dispatch_mouse(event);
            }
            crate::core::event::MouseKind::ScrollUp | crate::core::event::MouseKind::ScrollDown => {
                self.runner.dispatch_mouse_scroll(event, 1);
            }
            _ => {
                self.runner.dispatch_mouse(event);
            }
        }
        self.runner.notify_focus_change();
        Ok(())
    }

    fn focus_node(&mut self, node: NodeId) -> Result<bool> {
        if !self.runner.core.tree.node(node).is_focusable() {
            return Ok(false);
        }
        self.runner.set_focus(node);
        crate::app::focus_service::release_closing_saves(
            &self.runner.core.tree,
            &mut self.runner.focus.focus_stack,
        );
        self.runner.notify_focus_change();
        Ok(true)
    }

    fn focus_step(&mut self, direction: crate::automation::FocusDirection) -> Result<()> {
        let direction = match direction {
            crate::automation::FocusDirection::Next => focus::FocusDirection::Next,
            crate::automation::FocusDirection::Previous => focus::FocusDirection::Prev,
        };
        self.runner.framework_focus_step(direction);
        self.runner.notify_focus_change();
        Ok(())
    }

    fn resize(
        &mut self,
        width: u16,
        height: u16,
    ) -> std::result::Result<(), crate::automation::AutomationError> {
        self.bounds.w = width;
        self.bounds.h = height;
        self.runner.last_bounds = self.bounds;
        self.runner.headless_render(self.bounds);
        Ok(())
    }

    fn advance(
        &mut self,
        duration: Duration,
    ) -> std::result::Result<(), crate::automation::AutomationError> {
        let mut remaining = duration;
        while !remaining.is_zero() {
            if self.cancelled() {
                return Err(crate::automation::AutomationError::Cancelled);
            }
            if self
                .wall_deadline()
                .is_some_and(|deadline| std::time::Instant::now() >= deadline)
            {
                return Err(crate::automation::AutomationError::DeadlineExceeded);
            }
            let step = remaining.min(Duration::from_millis(16));
            self.runner.headless_advance_clock(step, self.bounds)?;
            remaining = remaining.saturating_sub(step);
        }
        Ok(())
    }

    fn sleep(
        &mut self,
        duration: Duration,
    ) -> std::result::Result<(), crate::automation::AutomationError> {
        let start = std::time::Instant::now();
        let deadline = start.checked_add(duration).unwrap_or(start);
        while std::time::Instant::now() < deadline {
            if self.cancelled() {
                return Err(crate::automation::AutomationError::Cancelled);
            }
            if self
                .wall_deadline()
                .is_some_and(|request_deadline| std::time::Instant::now() >= request_deadline)
            {
                return Err(crate::automation::AutomationError::DeadlineExceeded);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            self.runner
                .headless_settle(remaining.min(Duration::from_millis(10)), self.bounds)?;
        }
        Ok(())
    }

    fn drain_round(&mut self) -> std::result::Result<bool, crate::automation::AutomationError> {
        self.runner.core.drain_due_timers();
        let mut dirty = DirtyTracker::default();
        self.runner.drain_messages_and_commands(&mut dirty)?;
        if dirty.is_dirty() {
            self.runner.headless_render(self.bounds);
        }
        Ok(dirty.is_dirty())
    }

    fn idle_report(&self, dirty: bool) -> crate::automation::IdleReport {
        let (due_timers, future_timers) = self.runner.core.deferred_timer_counts();
        crate::automation::IdleReport {
            queued_messages: self.runner.core.queue.borrow().len(),
            due_timers,
            future_timers,
            dirty,
            tracked_commands: self.runner.core.ctx.env().activity.tracked_commands(),
            external_links_untracked: true,
        }
    }

    fn logical_elapsed(&self) -> Duration {
        self.runner.core.ctx.env().clock.elapsed()
    }

    fn wait_for_activity(&mut self, timeout: Duration) {
        let _ = self.runner.core.wait_for_command(timeout);
    }

    fn commit_after_drain(
        &mut self,
    ) -> std::result::Result<(), crate::automation::AutomationError> {
        self.runner.headless_render(self.bounds);
        if let Some(id) = self.runner.core.duplicate_automation_id() {
            return Err(crate::automation::AutomationError::DuplicateAutomationId {
                id: id.clone(),
            });
        }
        Ok(())
    }

    fn checkpoint(
        &mut self,
        name: &str,
    ) -> std::result::Result<crate::automation::Checkpoint, crate::automation::AutomationError>
    {
        crate::automation::validate_checkpoint_name(name)?;
        let directory = std::env::var_os("TUI_LIPAN_AUTOMATION_ARTIFACTS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("automation-artifacts"));
        let path = directory.join(format!("{name}.md"));
        let bytes = crate::automation::semantic_markdown(&self.semantics());
        crate::utils::atomic_file::write(&path, &bytes)?;
        Ok(crate::automation::Checkpoint {
            name: Arc::from(name),
            generation: self.runner.core.generation(),
            artifacts: vec![crate::automation::CheckpointArtifact {
                format: crate::automation::CheckpointFormat::Markdown,
                bytes: None,
                path: Some(path),
                baseline: None,
            }],
        })
    }
}

impl<C: Component> AppRunner<C> {
    /// Run one scripted action, then settle the frame it produced.
    pub(super) fn headless_action(
        &mut self,
        action: &crate::automation::AutomationStep,
        bounds: crate::style::Rect,
    ) -> Result<()> {
        crate::ui_snapshot::execute_step(
            &mut HeadlessActionHost {
                runner: self,
                bounds,
                deadline: None,
                cancelled: None,
                controlled_operations: true,
            },
            action,
        )
    }

    /// Dispatch one scripted key and settle the frame it produced.
    ///
    /// Each key gets its own dispatch, message drain, and re-render, mirroring
    /// the event loop. Batching them instead makes every keystroke act on a stale
    /// tree, so a typed string collapses to its last character.
    pub(super) fn headless_dispatch_key(
        &mut self,
        key: crate::core::event::KeyEvent,
        bounds: crate::style::Rect,
    ) -> Result<()> {
        self.dispatch_layered_key(key);
        self.notify_focus_change();
        // Without this, framework-level bindings (F12 for DevTools) queue an
        // effect that the headless path never applies, so a snapshot script
        // asking for the panel silently captures the app without it.
        self.drain_framework_effects();

        let mut dirty = DirtyTracker::default();
        self.drain_messages_and_commands(&mut dirty)?;
        self.headless_render(bounds);
        Ok(())
    }

    /// Advance the synthetic clock by `total`, capturing a frame every `step`.
    ///
    /// Animations tick in clamped increments so a long hold cannot skip a
    /// transition, matching how the event loop paces its own frames.
    pub(super) fn headless_hold(
        &mut self,
        cast: &mut crate::capture::CastRecording,
        frames: &mut headless_record::FrameSink,
        clock: &mut std::time::Duration,
        total: std::time::Duration,
        step: std::time::Duration,
        bounds: crate::style::Rect,
    ) -> Result<()> {
        const MAX_TICK: std::time::Duration = std::time::Duration::from_millis(50);

        let mut remaining = total;
        while !remaining.is_zero() {
            let frame_span = step.min(remaining);

            // Animations tick in clamped sub-steps so a long frame cannot skip a
            // transition, but exactly one frame is emitted per `step`. Tying the
            // two together would emit frames at the clamp rate rather than the
            // requested rate.
            let mut advanced = std::time::Duration::ZERO;
            let mut dirty_view = false;
            while advanced < frame_span {
                // An effect phase steps at most once per tick, so end a tick where the next
                // effect step falls, as the event loop's poll timeout does. Capping at the whole
                // interval instead would drop the remainder at every captured frame and play
                // effects slower than live whenever the frame step is not a multiple of it.
                // A phase already due, such as for a scope that just appeared after a stretch
                // with no animated effects, steps now, as the event loop's zero poll timeout
                // does, rather than after a whole sub-step. Stepping without `continue` keeps
                // a zero-interval effect from spinning this loop.
                if self
                    .until_next_effect_tick()
                    .is_some_and(|until| until.is_zero())
                {
                    self.advance_effect_phase();
                }
                let mut tick = (frame_span - advanced).min(MAX_TICK);
                if let Some(until_effect) = self.until_next_effect_tick()
                    && !until_effect.is_zero()
                {
                    tick = tick.min(until_effect);
                }
                self.core.ctx.env().advance_clock(tick);
                let (_, _, needs_layout) =
                    crate::app::animation::tick_tree_animations(&mut self.core.tree, tick);
                let transitions = self
                    .core
                    .ctx
                    .env()
                    .animations
                    .tick(tick, self.core.ctx.env().clock.elapsed());
                dirty_view |= needs_layout || transitions.view_changed;
                // The captured frame reads the effect phase directly, so no render is needed.
                self.advance_effect_phase();
                let revealed = self.core.ctx.command_chord_revealed();
                if revealed != self.animation.command_chord_revealed {
                    self.animation.command_chord_revealed = revealed;
                    dirty_view = true;
                }
                advanced += tick;
            }

            let mut dirty = DirtyTracker::default();
            self.drain_messages_and_commands(&mut dirty)?;
            if dirty_view {
                self.headless_render(bounds);
            }

            *clock += frame_span;
            let frame = self.headless_frame(bounds);
            cast.push_frame(clock.as_secs_f64(), &frame);
            frames.capture(&frame)?;
            remaining = remaining.saturating_sub(frame_span);
        }
        Ok(())
    }

    /// Play a key script off-screen and write an asciinema cast, without a terminal.
    pub(super) fn run_headless_record(
        mut self,
        config: headless_record::HeadlessRecordConfig,
    ) -> Result<()> {
        crate::debug::init_logging();

        let bounds = config.viewport;
        self.core.ctx.set_viewport(bounds);
        self.last_bounds = bounds;
        self.core.init();
        self.sync_runtime_config_after_init();
        self.headless_render(bounds);

        self.notify_focus_change();
        let mut dirty = DirtyTracker::default();
        self.drain_messages_and_commands(&mut dirty)?;
        if dirty.is_dirty() {
            self.headless_render(bounds);
        }

        let title = self
            .title
            .clone()
            .or_else(|| {
                config
                    .path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "recording".to_owned());

        let mut cast = crate::capture::CastRecording::new(bounds.w, bounds.h).title(title);
        let step = config.step();
        let mut clock = std::time::Duration::ZERO;
        let mut frames = headless_record::FrameSink::new(config.frames_dir.clone())?;
        let first = self.headless_frame(bounds);
        cast.push_frame(0.0, &first);
        frames.capture(&first)?;

        for action in &config.actions {
            // A wait spends timeline rather than taking a step plus a pause.
            if let Some(dt) = action.advance_duration() {
                self.headless_hold(&mut cast, &mut frames, &mut clock, dt, step, bounds)?;
                continue;
            }
            self.headless_action(action, bounds)?;
            clock += step;
            let frame = self.headless_frame(bounds);
            cast.push_frame(clock.as_secs_f64(), &frame);
            frames.capture(&frame)?;
            self.headless_hold(
                &mut cast,
                &mut frames,
                &mut clock,
                config.key_delay,
                step,
                bounds,
            )?;
        }

        self.headless_hold(
            &mut cast,
            &mut frames,
            &mut clock,
            config.settle,
            step,
            bounds,
        )?;
        // Identical frames are dropped, so without this the cast would end at the
        // last visible change and a player would cut the final hold short.
        cast.mark_time(clock.as_secs_f64());

        cast.write(&config.path)?;
        println!(
            "wrote {} ({} events, {:.1}s)",
            config.path.display(),
            cast.len(),
            cast.duration_secs()
        );
        frames.report(config.fps);

        Ok(())
    }

    /// Advance the virtual clock by `total`, running the animation ticker in
    /// frame-sized steps so time-gated UI (chord reveal, transitions, spinners)
    /// settles before a headless capture.
    pub(super) fn headless_advance_clock(
        &mut self,
        total: std::time::Duration,
        bounds: crate::style::Rect,
    ) -> Result<()> {
        const STEP: std::time::Duration = std::time::Duration::from_millis(16);

        let mut remaining = total;
        while !remaining.is_zero() {
            let step = remaining.min(STEP);
            self.core.ctx.env().advance_clock(step);
            let mut dirty = DirtyTracker::default();
            self.advance_timers(&mut dirty);
            self.drain_messages_and_commands(&mut dirty)?;
            if dirty.is_dirty() {
                self.headless_render(bounds);
            }
            remaining = remaining.saturating_sub(step);
        }

        // One more ticker pass so a reveal that landed on the last step still
        // rebuilds the view, then a settle render for the capture.
        let mut dirty = DirtyTracker::default();
        self.advance_timers(&mut dirty);
        self.drain_messages_and_commands(&mut dirty)?;
        self.headless_render(bounds);
        Ok(())
    }

    /// Wait `total` of *real* time, pumping messages, so asynchronous work can land.
    ///
    /// The counterpart to [`headless_advance_clock`](Self::headless_advance_clock), and needed because
    /// a virtual clock cannot make a child process answer, a socket deliver, or a background thread
    /// finish. An app whose content arrives that way - a terminal multiplexer's panes, anything behind
    /// a spawned process or a network read - captures as empty chrome without this, and nothing in the
    /// widget tree explains why.
    ///
    /// Real time passing is enough on its own for animation: `clock_now` already combines the wall
    /// clock with the virtual offset, so the ticker sees the elapsed time and advances transitions
    /// without a separate nudge.
    pub(super) fn headless_settle(
        &mut self,
        total: std::time::Duration,
        bounds: crate::style::Rect,
    ) -> Result<()> {
        const STEP: std::time::Duration = std::time::Duration::from_millis(16);

        let deadline = std::time::Instant::now() + total;
        loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            std::thread::sleep(remaining.min(STEP));
            let mut dirty = DirtyTracker::default();
            self.advance_timers(&mut dirty);
            self.drain_messages_and_commands(&mut dirty)?;
            if dirty.is_dirty() {
                self.headless_render(bounds);
            }
        }
        Ok(())
    }

    /// Render one off-screen snapshot, write it, and return without opening a terminal.
    ///
    /// Mirrors the root-init sequence of [`Self::run`] - set viewport, `init()`,
    /// render, resolve focus - then settles for the requested number of frames so
    /// work started in `init()` lands before the capture.
    pub(super) fn run_headless_snapshot(
        mut self,
        config: headless_snapshot::HeadlessSnapshotConfig,
    ) -> Result<()> {
        crate::debug::init_logging();

        let viewports = config.viewports.clone();
        let bounds = config.primary_viewport();
        self.core.ctx.set_viewport(bounds);
        self.last_bounds = bounds;
        self.core.init();
        self.sync_runtime_config_after_init();

        for frame in 0..config.frames {
            self.headless_render(bounds);

            // Focus stepping and the key script need a laid-out tree, so they run
            // after the first render rather than before the loop.
            if frame == 0 {
                // Before the script only, so it acts on an application that has finished starting: a
                // key sent into a half-initialised app is dispatched against the wrong state, and no
                // amount of settling afterwards recovers it. Waiting *within* the script is the
                // script's own `sleep:` action, which keeps placement with the author - settling again
                // here would run every animation the script triggered to completion, making a
                // mid-animation capture impossible.
                // Focus callbacks for the widget `init()` focused, and the messages they send,
                // belong to startup. A live event loop delivers them before any input arrives;
                // deferred, they would land after the script's first key and undo it.
                self.notify_focus_change();
                let mut startup = DirtyTracker::default();
                self.drain_messages_and_commands(&mut startup)?;
                if startup.is_dirty() {
                    self.headless_render(bounds);
                }
                if !config.settle.is_zero() {
                    self.headless_settle(config.settle, bounds)?;
                }
                for _ in 0..config.focus_steps {
                    self.framework_focus_step(focus::FocusDirection::Next);
                }
                for action in &config.actions {
                    self.headless_action(action, bounds)?;
                }
            }

            let mut dirty = DirtyTracker::default();
            self.drain_messages_and_commands(&mut dirty)?;
        }

        if !config.advance.is_zero() {
            self.headless_advance_clock(config.advance, bounds)?;
        }

        // Settle once more so state changed by the key script, drained messages,
        // or the virtual-clock advance is reflected in the tree that gets captured.
        self.headless_render(bounds);

        let mut wrote = Vec::new();
        for viewport in &viewports {
            if *viewport != self.last_bounds {
                self.core.ctx.set_viewport(*viewport);
                self.last_bounds = *viewport;
                self.headless_render(*viewport);
            }
            let _animations = self.core.capture_animations();
            let snapshot = crate::ui_snapshot::build_ui_snapshot(
                &self.core.tree,
                *viewport,
                self.headless_interaction(),
                self.core.ctx.env().effect_phase.get(),
                self.resolved_screen_background(),
                &config.snapshot_options(),
            );
            let path = config.output_path(*viewport);
            crate::ui_snapshot::write_snapshot(&snapshot, &path, config.format)?;
            wrote.push(path);
        }
        for path in &wrote {
            println!("wrote {}", path.display());
        }
        if let Some(feature) = config.missing_format_feature() {
            eprintln!(
                "warning: wrote markdown to {} - rebuild with `--features {feature}` for that format",
                config.path.display()
            );
        }

        Ok(())
    }

    /// Keep an off-screen controlled session alive for external automation clients.
    pub(super) fn run_headless_automation(mut self) -> Result<()> {
        crate::debug::init_logging();
        let path = control::control_path().ok_or_else(|| {
            std::io::Error::other(
                "TUI_LIPAN_AUTOMATION_HEADLESS requires TUI_LIPAN_CONTROL=<socket-path>",
            )
        })?;
        let bounds = headless_automation_viewport()?;
        self.core.set_viewport(bounds);
        self.last_bounds = bounds;
        self.core.init();
        self.sync_runtime_config_after_init();
        self.headless_render(bounds);

        let (event_tx, event_rx) = mpsc::channel();
        let _control_guard = control::spawn(path, self.control_queue.clone(), event_tx)?;
        while !self.core.ctx.env().quit.get() {
            match event_rx.recv_timeout(Duration::from_millis(10)) {
                Ok(RunnerEvent::Control) => {
                    if self.drain_control_requests() {
                        let viewport = self.core.viewport();
                        self.headless_render(viewport);
                    }
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }

            self.core.drain_due_timers();
            let mut dirty = DirtyTracker::default();
            self.drain_messages_and_commands(&mut dirty)?;
            if dirty.is_dirty() {
                let viewport = self.core.viewport();
                self.headless_render(viewport);
            }
        }
        self.core.shutdown();
        Ok(())
    }
}
