use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::app::App;
use crate::core::component::Component;
use crate::core::event::{KeyEvent, MouseEvent};
use crate::style::Rect;
use crate::test_backend::TestBackend;

#[cfg(feature = "ui-snapshot-png")]
use super::CheckpointBaseline;
use super::checkpoint::{
    semantic_json, semantic_markdown, validate_checkpoint_name, validate_checkpoint_support,
};
use super::{
    AutomationError, AutomationStep, AutomationStepResult, Checkpoint, CheckpointArtifact,
    CheckpointFormat, CheckpointSink, ClockMode, FocusDirection, IdleReport, Selector,
    SelectorMatch, SemanticTree, WaitCondition, resolve_selector,
};

/// Configuration fixed when an automation session starts.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct AutomationOptions {
    /// Synthetic viewport used by the headless session.
    pub viewport: Rect,
    /// Session clock behavior.
    pub clock_mode: ClockMode,
    /// Evidence sinks run by checkpoint operations.
    pub checkpoint_sinks: Vec<CheckpointSink>,
}

impl Default for AutomationOptions {
    fn default() -> Self {
        Self {
            viewport: Rect {
                x: 0,
                y: 0,
                w: 80,
                h: 24,
            },
            clock_mode: ClockMode::Controlled,
            checkpoint_sinks: Vec::new(),
        }
    }
}

impl AutomationOptions {
    /// Set the synthetic viewport.
    #[must_use]
    pub fn viewport(mut self, width: u16, height: u16) -> Self {
        self.viewport = Rect {
            x: 0,
            y: 0,
            w: width.max(1),
            h: height.max(1),
        };
        self
    }

    /// Select realtime or controlled logical time.
    #[must_use]
    pub fn clock_mode(mut self, mode: ClockMode) -> Self {
        self.clock_mode = mode;
        self
    }

    /// Add a checkpoint sink.
    #[must_use]
    pub fn checkpoint_sink(mut self, sink: CheckpointSink) -> Self {
        self.checkpoint_sinks.push(sink);
        self
    }
}

/// Viewport, semantics, interaction result, and pixels from one coherent commit.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AutomationSnapshot {
    /// Monotonic session generation.
    pub generation: u64,
    /// Viewport used by this commit.
    pub viewport: Rect,
    /// Hierarchical semantic projection.
    pub semantics: SemanticTree,
    /// Rendered frame.
    pub frame: crate::CapturedFrame,
}

/// Shared UI-thread session implementation used by headless automation.
struct AutomationEngine<C: Component> {
    backend: TestBackend<C>,
    clock_mode: ClockMode,
    generation: u64,
    committed: AutomationSnapshot,
    windowed_tables: bool,
    checkpoint_sinks: Vec<CheckpointSink>,
    closed: bool,
}

impl<C: Component> AutomationEngine<C> {
    fn new(
        app: App,
        component: C,
        props: C::Properties,
        options: AutomationOptions,
        windowed_tables: bool,
    ) -> Result<Self, AutomationError> {
        validate_checkpoint_support(&options.checkpoint_sinks)?;
        let backend = TestBackend::new_with_app_clock(
            app,
            component,
            props,
            options.clock_mode,
            options.viewport,
        );
        if let Some(id) = backend.runner.core.duplicate_automation_id() {
            return Err(AutomationError::DuplicateAutomationId { id: id.clone() });
        }
        let generation = backend.runner.core.generation();
        let semantics = backend
            .runner
            .core
            .table_projection(backend.runner.focus.focused, windowed_tables);
        let committed = AutomationSnapshot {
            generation,
            viewport: options.viewport,
            semantics,
            frame: backend.capture_frame(),
        };
        Ok(Self {
            backend,
            clock_mode: options.clock_mode,
            generation,
            committed,
            windowed_tables,
            checkpoint_sinks: options.checkpoint_sinks,
            closed: false,
        })
    }

    fn ensure_open(&self) -> Result<(), AutomationError> {
        if self.closed || self.backend.runner.core.is_shutdown() {
            Err(AutomationError::SessionClosed)
        } else {
            Ok(())
        }
    }

    fn commit(&mut self) -> Result<(), AutomationError> {
        self.backend.render();
        if let Some(id) = self.backend.runner.core.duplicate_automation_id() {
            return Err(AutomationError::DuplicateAutomationId { id: id.clone() });
        }
        self.generation = self.backend.runner.core.generation();
        let viewport = self.backend.viewport();
        let semantics = self
            .backend
            .runner
            .core
            .table_projection(self.backend.runner.focus.focused, self.windowed_tables);
        self.committed = AutomationSnapshot {
            generation: self.generation,
            viewport,
            semantics,
            frame: self.backend.capture_frame(),
        };
        Ok(())
    }

    fn drain_ready(&mut self) -> Result<IdleReport, AutomationError> {
        self.ensure_open()?;
        crate::session::drain_to_fixed_point(self)
    }

    fn idle_report(&self, dirty: bool) -> IdleReport {
        let (due_timers, future_timers) = self.backend.runner.core.deferred_timer_counts();
        IdleReport {
            queued_messages: self.backend.runner.core.queue.borrow().len(),
            due_timers,
            future_timers,
            dirty,
            tracked_commands: self
                .backend
                .runner
                .core
                .ctx
                .env()
                .activity
                .tracked_commands(),
            external_links_untracked: true,
        }
    }

    fn checkpoint(&mut self, name: &str) -> Result<Checkpoint, AutomationError> {
        self.ensure_open()?;
        validate_checkpoint_name(name)?;
        validate_checkpoint_support(&self.checkpoint_sinks)?;
        #[cfg(feature = "ui-snapshot-png")]
        let snapshot = self.backend.capture_ui_snapshot();
        let artifacts = self
            .checkpoint_sinks
            .iter()
            .map(|sink| {
                self.checkpoint_artifact(
                    name,
                    sink,
                    #[cfg(feature = "ui-snapshot-png")]
                    &snapshot,
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Checkpoint {
            name: Arc::from(name),
            generation: self.generation,
            artifacts,
        })
    }

    fn checkpoint_artifact(
        &self,
        name: &str,
        sink: &CheckpointSink,
        #[cfg(feature = "ui-snapshot-png")] snapshot: &crate::ui_snapshot::UiSnapshot,
    ) -> Result<CheckpointArtifact, AutomationError> {
        match sink {
            CheckpointSink::Markdown { directory } => self.file_artifact(
                directory,
                name,
                "md",
                CheckpointFormat::Markdown,
                semantic_markdown(&self.committed.semantics),
            ),
            CheckpointSink::Json { directory } => self.file_artifact(
                directory,
                name,
                "json",
                CheckpointFormat::Json,
                semantic_json(&self.committed.semantics),
            ),
            CheckpointSink::Png { directory } => {
                #[cfg(feature = "ui-snapshot-png")]
                {
                    let bytes = snapshot.to_png_default()?;
                    self.file_artifact(directory, name, "png", CheckpointFormat::Png, bytes)
                }
                #[cfg(not(feature = "ui-snapshot-png"))]
                {
                    let _ = directory;
                    Err(AutomationError::UnsupportedFormat("PNG"))
                }
            }
            CheckpointSink::RecordingMarker => Ok(CheckpointArtifact {
                format: CheckpointFormat::RecordingMarker,
                bytes: Some(Arc::from(
                    format!("{name}@{}", self.generation).into_bytes(),
                )),
                path: None,
                baseline: None,
            }),
            CheckpointSink::Baseline {
                directory,
                tolerance,
            } => {
                #[cfg(feature = "ui-snapshot-png")]
                {
                    self.baseline_artifact(name, directory, *tolerance, snapshot)
                }
                #[cfg(not(feature = "ui-snapshot-png"))]
                {
                    let _ = (directory, tolerance);
                    Err(AutomationError::UnsupportedFormat("PNG baseline"))
                }
            }
        }
    }

    fn file_artifact(
        &self,
        directory: &std::path::Path,
        name: &str,
        extension: &str,
        format: CheckpointFormat,
        bytes: impl AsRef<[u8]>,
    ) -> Result<CheckpointArtifact, AutomationError> {
        let path = directory.join(format!("{name}.{extension}"));
        crate::utils::atomic_file::write(&path, bytes.as_ref())?;
        Ok(CheckpointArtifact {
            format,
            bytes: None,
            path: Some(path),
            baseline: None,
        })
    }

    #[cfg(feature = "ui-snapshot-png")]
    fn baseline_artifact(
        &self,
        name: &str,
        directory: &std::path::Path,
        tolerance: f64,
        snapshot: &crate::ui_snapshot::UiSnapshot,
    ) -> Result<CheckpointArtifact, AutomationError> {
        let comparison = snapshot
            .clone()
            .baseline(directory)
            .name(name)
            .tolerance(tolerance)
            .check()?;
        let baseline = match comparison.outcome {
            crate::ui_snapshot::BaselineOutcome::Created => CheckpointBaseline::Created,
            crate::ui_snapshot::BaselineOutcome::Match { ratio } => {
                CheckpointBaseline::Matched { ratio }
            }
            crate::ui_snapshot::BaselineOutcome::Updated => CheckpointBaseline::Updated,
            outcome => {
                return Err(AutomationError::BaselineMismatch {
                    summary: outcome.summary(name),
                });
            }
        };
        Ok(CheckpointArtifact {
            format: CheckpointFormat::Baseline,
            bytes: None,
            path: Some(comparison.baseline_path),
            baseline: Some(baseline),
        })
    }

    fn shutdown(&mut self) {
        if !self.closed {
            self.backend.runner.core.shutdown();
            self.closed = true;
        }
    }
}

impl<C: Component> crate::session::OperationHost for AutomationEngine<C> {
    fn duplicate_automation_id(&self) -> Option<super::AutomationId> {
        self.backend.runner.core.duplicate_automation_id().cloned()
    }

    fn semantics(&self) -> SemanticTree {
        self.committed.semantics.clone()
    }

    fn is_pointer_taken_from(
        &self,
        node: crate::core::node::NodeId,
        pointer: crate::core::node::PointerUse,
        cell: (i16, i16),
    ) -> bool {
        self.backend
            .runner
            .is_pointer_taken_from(node, pointer, cell)
    }

    fn current_pointer(&self) -> Option<(u16, u16)> {
        self.backend.runner.mouse.last_mouse.get()
    }

    fn clock_mode(&self) -> ClockMode {
        self.clock_mode
    }

    fn send_key(&mut self, key: KeyEvent) -> crate::Result<()> {
        self.backend.send_key(key).map(|_| ())
    }

    fn send_mouse(&mut self, event: MouseEvent) -> crate::Result<()> {
        self.backend.send_mouse(event).map(|_| ())
    }

    fn focus_node(&mut self, node: crate::core::node::NodeId) -> crate::Result<bool> {
        if !self.backend.runner.core.tree.can_take_focus(node) {
            return Ok(false);
        }
        self.backend.set_focused(node);
        Ok(true)
    }

    fn focus_step(&mut self, direction: FocusDirection) -> crate::Result<()> {
        match direction {
            FocusDirection::Next => self.backend.focus_next(),
            FocusDirection::Previous => self.backend.focus_prev(),
        }
        Ok(())
    }

    fn resize(&mut self, width: u16, height: u16) -> Result<(), AutomationError> {
        self.backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: width,
            h: height,
        });
        Ok(())
    }

    fn advance(&mut self, duration: Duration) -> Result<(), AutomationError> {
        self.backend.advance(duration);
        Ok(())
    }

    fn sleep(&mut self, duration: Duration) -> Result<(), AutomationError> {
        self.backend.settle(duration).map_err(AutomationError::from)
    }

    fn drain_round(&mut self) -> Result<bool, AutomationError> {
        self.backend.runner.core.drain_due_timers();
        self.backend.pump().map_err(AutomationError::from)
    }

    fn idle_report(&self, dirty: bool) -> IdleReport {
        AutomationEngine::idle_report(self, dirty)
    }

    fn logical_elapsed(&self) -> Duration {
        self.backend.runner.core.ctx.env().clock.elapsed()
    }

    fn wait_for_activity(&mut self, timeout: Duration) {
        let _ = self.backend.runner.core.wait_for_command(timeout);
    }

    fn commit_after_drain(&mut self) -> Result<(), AutomationError> {
        self.commit()
    }

    fn checkpoint(&mut self, name: &str) -> Result<Checkpoint, AutomationError> {
        AutomationEngine::checkpoint(self, name)
    }
}

impl<C: Component> Drop for AutomationEngine<C> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// In-process typed control of one persistent mounted application.
pub struct AutomationSession<C: Component> {
    engine: AutomationEngine<C>,
}

impl<C: Component> AutomationSession<C> {
    fn execute_operation(
        &mut self,
        step: &AutomationStep,
    ) -> Result<Option<Checkpoint>, AutomationError> {
        crate::session::execute_operation(&mut self.engine, &step.kind)
    }

    /// Mount with explicit app configuration and component properties.
    pub fn with_app(
        app: App,
        component: C,
        props: C::Properties,
        options: AutomationOptions,
    ) -> Result<Self, AutomationError> {
        Ok(Self {
            engine: AutomationEngine::new(app, component, props, options, false)?,
        })
    }

    /// Mount with table semantics limited to visible rows and cells plus the active cursor.
    /// Scroll or send navigation keys to retrieve additional rows. Other widgets are unchanged.
    pub fn with_windowed_tables(
        app: App,
        component: C,
        props: C::Properties,
        options: AutomationOptions,
    ) -> Result<Self, AutomationError> {
        Ok(Self {
            engine: AutomationEngine::new(app, component, props, options, true)?,
        })
    }

    /// Execute one typed operation.
    pub fn execute(
        &mut self,
        step: AutomationStep,
    ) -> Result<AutomationStepResult, AutomationError> {
        let checkpoint = self.execute_operation(&step)?;
        Ok(AutomationStepResult {
            step_index: 0,
            generation: self.engine.generation,
            checkpoint,
        })
    }

    /// Execute operations in order and stop on the first error.
    pub fn execute_all(
        &mut self,
        steps: impl IntoIterator<Item = AutomationStep>,
    ) -> Result<Vec<AutomationStepResult>, AutomationError> {
        let mut results = Vec::new();
        for (step_index, step) in steps.into_iter().enumerate() {
            let checkpoint =
                self.execute_operation(&step)
                    .map_err(|source| AutomationError::Step {
                        step_index,
                        source: Box::new(source),
                    })?;
            results.push(AutomationStepResult {
                step_index,
                generation: self.engine.generation,
                checkpoint,
            });
        }
        Ok(results)
    }

    /// Compile and execute a textual action script.
    ///
    /// `#name` selects an app-authored [`super::AutomationId`], never a reconciliation key.
    pub fn execute_script(
        &mut self,
        script: &str,
    ) -> Result<Vec<AutomationStepResult>, AutomationError> {
        self.execute_all(crate::ui_snapshot::compile_script(script)?)
    }

    /// Drain work runnable at the current logical time.
    pub fn drain_ready(&mut self) -> Result<IdleReport, AutomationError> {
        self.engine.drain_ready()
    }

    /// Wait for bounded realtime quiescence of tracked session work.
    pub fn wait_for_idle(
        &mut self,
        timeout: Duration,
        quiet_window: Duration,
    ) -> Result<IdleReport, AutomationError> {
        let start = Instant::now();
        let deadline = start.checked_add(timeout).unwrap_or(start);
        let mut quiet_since = None;
        loop {
            let report = self.engine.drain_ready()?;
            if report.is_idle() {
                let since = quiet_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= quiet_window {
                    return Ok(report);
                }
            } else {
                quiet_since = None;
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(AutomationError::IdleTimeout {
                    wall_elapsed: now.saturating_duration_since(start),
                    idle: report,
                });
            }
            let wait = quiet_since
                .map(|since| quiet_window.saturating_sub(since.elapsed()))
                .unwrap_or_else(|| deadline.saturating_duration_since(now))
                .min(deadline.saturating_duration_since(now));
            let _ = self.engine.backend.runner.core.wait_for_command(wait);
        }
    }

    /// Wait for a semantic condition. Controlled time stays frozen.
    pub fn wait_for(
        &mut self,
        condition: WaitCondition,
        timeout: Duration,
    ) -> Result<AutomationStepResult, AutomationError> {
        crate::session::wait_for(&mut self.engine, &condition, timeout)?;
        Ok(AutomationStepResult {
            step_index: 0,
            generation: self.engine.generation,
            checkpoint: None,
        })
    }

    /// Return all matches without requiring uniqueness.
    pub fn discover(&self, selector: &Selector) -> Vec<SelectorMatch> {
        resolve_selector(&self.engine.committed.semantics, selector)
            .into_iter()
            .map(SelectorMatch::from)
            .collect()
    }

    /// Return the latest coherent committed generation.
    pub fn snapshot(&self) -> &AutomationSnapshot {
        &self.engine.committed
    }

    /// Clock behavior selected when this session was mounted.
    pub fn clock_mode(&self) -> ClockMode {
        self.engine.clock_mode
    }

    /// Elapsed logical application time.
    pub fn logical_elapsed(&self) -> Duration {
        self.engine.backend.runner.core.ctx.env().clock.elapsed()
    }

    /// Run configured checkpoint sinks for the current generation.
    pub fn checkpoint(&mut self, name: &str) -> Result<Checkpoint, AutomationError> {
        match self.execute_operation(&AutomationStep::checkpoint(name))? {
            Some(checkpoint) => Ok(checkpoint),
            None => unreachable!("checkpoint operations always return checkpoint evidence"),
        }
    }

    /// Shut down and unmount exactly once.
    pub fn shutdown(&mut self) {
        self.engine.shutdown();
    }
}

impl<C> AutomationSession<C>
where
    C: Component,
    C::Properties: Default,
{
    /// Mount a component with default app and properties.
    pub fn new(component: C, options: AutomationOptions) -> Result<Self, AutomationError> {
        Self::with_app(App::new(), component, C::Properties::default(), options)
    }
}

pub(crate) fn evaluate_wait_condition(
    condition: &WaitCondition,
    tree: &SemanticTree,
) -> (bool, Vec<SelectorMatch>) {
    let selector = match condition {
        WaitCondition::Exists(selector)
        | WaitCondition::Missing(selector)
        | WaitCondition::InView(selector)
        | WaitCondition::Focused(selector) => selector,
        WaitCondition::Enabled { selector, .. }
        | WaitCondition::Selected { selector, .. }
        | WaitCondition::ValueEquals { selector, .. }
        | WaitCondition::TextContains { selector, .. }
        | WaitCondition::Count { selector, .. } => selector,
    };
    let nodes = resolve_selector(tree, selector);
    let met = match condition {
        WaitCondition::Exists(_) => !nodes.is_empty(),
        WaitCondition::Missing(_) => nodes.is_empty(),
        WaitCondition::InView(_) => nodes.len() == 1 && nodes[0].in_view,
        WaitCondition::Focused(_) => nodes.len() == 1 && nodes[0].focused,
        WaitCondition::Enabled { enabled, .. } => nodes.len() == 1 && nodes[0].enabled == *enabled,
        WaitCondition::Selected { selected, .. } => {
            nodes.len() == 1 && nodes[0].selected == Some(*selected)
        }
        WaitCondition::ValueEquals { value, .. } => {
            nodes.len() == 1
                && nodes[0]
                    .value
                    .as_ref()
                    .and_then(|value| value.text.as_deref())
                    == Some(value.as_ref())
        }
        WaitCondition::TextContains { text, .. } => nodes
            .iter()
            .any(|node| node.searchable_text().contains(text.as_ref())),
        WaitCondition::Count { count, .. } => nodes.len() == *count,
    };
    (met, nodes.into_iter().map(SelectorMatch::from).collect())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread::JoinHandle;

    use crate::automation::{AutomationId, SemanticRole};
    use crate::core::component::{Context, Update};
    use crate::core::element::{Element, IntoElement};
    use crate::widgets::{Button, Input, List, ListItem, Tab, Table, TableRow, Tabs, Text, VStack};

    use super::*;

    struct Counter {
        unmounts: Rc<Cell<usize>>,
    }

    #[derive(Clone, Copy)]
    enum CounterMsg {
        Increment,
    }

    impl Component for Counter {
        type Message = CounterMsg;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                CounterMsg::Increment => ctx.state += 1,
            }
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            VStack::new()
                .child(
                    Button::new("Increment")
                        .on_click(ctx.link().callback(|_| CounterMsg::Increment))
                        .automation_id("increment"),
                )
                .child(Button::new("Other").automation_id("other"))
                .child(Text::new(format!("count={}", ctx.state)).automation_id("count"))
                .into()
        }

        fn unmount(&mut self, _ctx: &mut Context<Self>) {
            self.unmounts.set(self.unmounts.get() + 1);
        }
    }

    #[test]
    fn click_commits_state_and_shutdown_unmounts_once() {
        let unmounts = Rc::new(Cell::new(0));
        let mut session = AutomationSession::new(
            Counter {
                unmounts: Rc::clone(&unmounts),
            },
            AutomationOptions::default(),
        )
        .unwrap();

        let result = session
            .execute(AutomationStep::click(Selector::id("increment")))
            .unwrap();
        assert!(result.generation > 1);
        assert_eq!(
            session.discover(&Selector::text_contains("count=1")).len(),
            1
        );

        session.shutdown();
        session.shutdown();
        drop(session);
        assert_eq!(unmounts.get(), 1);
    }

    #[test]
    fn focus_only_operation_commits_a_new_generation() {
        let mut session = AutomationSession::new(
            Counter {
                unmounts: Rc::new(Cell::new(0)),
            },
            AutomationOptions::default(),
        )
        .unwrap();
        let before = session.snapshot().generation;

        let result = session
            .execute(AutomationStep::focus(Selector::id("increment")))
            .unwrap();

        assert!(result.generation > before);
        assert!(
            session
                .snapshot()
                .semantics
                .by_id(&crate::automation::AutomationId::try_new("increment").unwrap())
                .first()
                .is_some_and(|node| node.focused)
        );
    }

    struct DisabledButton;

    impl Component for DisabledButton {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Button::new("Disabled")
                .disabled(true)
                .automation_id("disabled")
        }
    }

    #[test]
    fn disabled_semantic_target_is_not_actionable() {
        let mut session =
            AutomationSession::new(DisabledButton, AutomationOptions::default()).unwrap();

        let error = session
            .execute(AutomationStep::click(Selector::id("disabled")))
            .expect_err("disabled buttons must reject click operations");

        std::assert_matches!(error, AutomationError::NotActionable);
    }

    struct Timer;

    #[derive(Clone, Copy)]
    enum TimerMsg {
        Fired,
    }

    impl Component for Timer {
        type Message = TimerMsg;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            false
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            Update::command_only(ctx.link().command_after(Duration::from_millis(50), |link| {
                link.send(TimerMsg::Fired);
            }))
        }

        fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = true;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(if ctx.state { "fired" } else { "waiting" }).into()
        }
    }

    #[test]
    fn controlled_timer_only_fires_after_explicit_advance() {
        let mut session = AutomationSession::new(Timer, AutomationOptions::default()).unwrap();
        std::thread::sleep(Duration::from_millis(60));
        session.drain_ready().unwrap();
        assert!(
            session
                .discover(&Selector::text_contains("fired"))
                .is_empty()
        );
        assert_eq!(session.drain_ready().unwrap().future_timers, 1);

        session
            .execute(AutomationStep::advance(Duration::from_millis(50)))
            .unwrap();
        assert_eq!(session.discover(&Selector::text_contains("fired")).len(), 1);
    }

    #[derive(Clone, Copy)]
    enum RoutedCommandMsg {
        Start,
        Unmount,
        Received(u8),
    }

    #[derive(Default)]
    struct CommandRecipient {
        child_link: Rc<RefCell<Option<crate::Link<RoutedCommandMsg>>>>,
        received: Rc<RefCell<[Vec<u8>; 2]>>,
        is_child: bool,
    }

    impl Component for CommandRecipient {
        type Message = RoutedCommandMsg;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _: &()) -> bool {
            !self.is_child
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            if self.is_child {
                *self.child_link.borrow_mut() = Some(ctx.link().clone());
            }
            Update::none()
        }

        fn update(&mut self, msg: RoutedCommandMsg, ctx: &mut Context<Self>) -> Update {
            match msg {
                RoutedCommandMsg::Start => {
                    let child_link = self.child_link.borrow();
                    let child = child_link.as_ref().expect("child link saved on mount");
                    let root = ctx.link();
                    Update::command_only(
                        child.command(|link| link.send(RoutedCommandMsg::Received(1))),
                    )
                    .merge(Update::command_only(
                        child.command_after(Duration::from_millis(1), |link| {
                            link.send(RoutedCommandMsg::Received(2))
                        }),
                    ))
                    .merge(Update::command_only(child.command_keyed(
                        "route",
                        crate::TaskPolicy::LatestOnly,
                        |link| link.send(RoutedCommandMsg::Received(3)),
                    )))
                    .merge(Update::command_only(root.command(|link| {
                        link.send(RoutedCommandMsg::Received(4));
                    })))
                }
                RoutedCommandMsg::Unmount => {
                    ctx.state = false;
                    Update::render()
                }
                RoutedCommandMsg::Received(value) => {
                    self.received.borrow_mut()[usize::from(self.is_child)].push(value);
                    Update::none()
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            if ctx.state {
                let child_link = self.child_link.clone();
                let received = self.received.clone();
                crate::child(
                    move || Self {
                        child_link: child_link.clone(),
                        received: received.clone(),
                        is_child: true,
                    },
                    (),
                )
            } else {
                Text::new("recipient").into()
            }
        }
    }

    #[test]
    fn merged_background_commands_deliver_to_their_links() {
        let recipient = CommandRecipient::default();
        let received = recipient.received.clone();
        let mut session = AutomationSession::new(recipient, AutomationOptions::default()).unwrap();
        session
            .engine
            .backend
            .dispatch(RoutedCommandMsg::Start)
            .unwrap();
        session
            .execute(AutomationStep::advance(Duration::from_millis(1)))
            .unwrap();
        session
            .wait_for_idle(Duration::from_secs(5), Duration::ZERO)
            .unwrap();
        session.drain_ready().unwrap();
        received.borrow_mut()[1].sort_unstable();
        assert_eq!(*received.borrow(), [vec![4], vec![1, 2, 3]]);

        session
            .engine
            .backend
            .dispatch(RoutedCommandMsg::Unmount)
            .unwrap();
        session
            .engine
            .backend
            .dispatch(RoutedCommandMsg::Start)
            .unwrap();
        session
            .execute(AutomationStep::advance(Duration::from_millis(1)))
            .unwrap();
        session
            .wait_for_idle(Duration::from_secs(5), Duration::ZERO)
            .unwrap();
        session.drain_ready().unwrap();
        assert_eq!(*received.borrow(), [vec![4, 4], vec![1, 2, 3]]);
    }

    #[derive(Default)]
    struct RuntimeCommandProbe {
        foreign: Option<crate::Link<RuntimeCommandMsg>>,
        foreign_runs: Arc<AtomicUsize>,
    }

    enum RuntimeCommandMsg {
        Start,
        Done(u8),
    }

    impl Component for RuntimeCommandProbe {
        type Message = RuntimeCommandMsg;
        type Properties = ();
        type State = Vec<u8>;

        fn create_state(&self, _: &()) -> Self::State {
            Vec::new()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                RuntimeCommandMsg::Start => {
                    let foreign = self.foreign.as_ref().expect("foreign link installed");
                    let send_foreign = |value| {
                        let runs = self.foreign_runs.clone();
                        move |link: crate::CommandLink<RuntimeCommandMsg>| {
                            runs.fetch_add(1, Ordering::Relaxed);
                            link.send(RuntimeCommandMsg::Done(value));
                        }
                    };
                    Update::command_only(foreign.command(send_foreign(1)))
                        .merge(Update::command_only(
                            foreign.command_after(Duration::from_millis(1), send_foreign(2)),
                        ))
                        .merge(Update::command_only(foreign.command_keyed(
                            "foreign",
                            crate::TaskPolicy::LatestOnly,
                            send_foreign(3),
                        )))
                        .merge(Update::command_only(ctx.link().command(|link| {
                            link.send(RuntimeCommandMsg::Done(4));
                        })))
                }
                RuntimeCommandMsg::Done(value) => {
                    ctx.state.push(value);
                    Update::none()
                }
            }
        }

        fn view(&self, _: &Context<Self>) -> Element {
            Text::new("runtime command probe").into()
        }
    }

    #[test]
    fn merged_commands_skip_links_from_another_runtime() {
        let mut source =
            AutomationSession::new(RuntimeCommandProbe::default(), AutomationOptions::default())
                .unwrap();
        let probe = RuntimeCommandProbe {
            foreign: Some(source.engine.backend.runner.core.ctx.link().clone()),
            ..RuntimeCommandProbe::default()
        };
        let foreign_runs = probe.foreign_runs.clone();
        let mut receiver = AutomationSession::new(probe, AutomationOptions::default()).unwrap();

        receiver
            .engine
            .backend
            .dispatch(RuntimeCommandMsg::Start)
            .unwrap();
        receiver
            .execute(AutomationStep::advance(Duration::from_millis(1)))
            .unwrap();
        receiver
            .wait_for_idle(Duration::from_secs(5), Duration::ZERO)
            .unwrap();
        receiver.drain_ready().unwrap();
        source.drain_ready().unwrap();

        let runs = foreign_runs.load(Ordering::Relaxed);
        assert_eq!(
            (runs, receiver.engine.backend.state().as_slice()),
            (0, &[4][..])
        );
        assert!(source.engine.backend.state().is_empty());
    }

    struct DetachedCommand {
        release: Option<mpsc::Receiver<()>>,
        thread: mpsc::Sender<JoinHandle<()>>,
    }

    impl Component for DetachedCommand {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, (): (), ctx: &mut Context<Self>) -> Update {
            let release = self.release.take().expect("command starts once");
            let thread = self.thread.clone();
            Update::command_only(ctx.link().command(move |link| {
                let busy: crate::BusyGuard = link.busy();
                let worker = std::thread::spawn(move || {
                    let _busy = busy;
                    let _ = release.recv();
                });
                thread.send(worker).unwrap();
            }))
        }

        fn view(&self, _: &Context<Self>) -> Element {
            Text::new("detached work").into()
        }
    }

    #[test]
    fn detached_command_work_keeps_automation_busy() {
        let (release_tx, release_rx) = mpsc::channel();
        let (thread_tx, thread_rx) = mpsc::channel();
        let mut session = AutomationSession::new(
            DetachedCommand {
                release: Some(release_rx),
                thread: thread_tx,
            },
            AutomationOptions::default(),
        )
        .unwrap();

        let wake = session.engine.backend.runner.core.command_wake.clone();
        session.engine.backend.dispatch(()).unwrap();
        let worker = thread_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // The closure sends no UI messages. This wake comes from its activity guard dropping.
        assert!(wake.wait(Duration::from_secs(5)));

        let while_running = session.wait_for_idle(Duration::ZERO, Duration::ZERO);
        drop(release_tx);
        worker.join().unwrap();
        let after_drop = session
            .wait_for_idle(Duration::ZERO, Duration::ZERO)
            .unwrap();

        std::assert_matches!(
            while_running,
            Err(AutomationError::IdleTimeout { idle, .. }) if idle.tracked_commands == 1
        );
        assert!(after_drop.is_idle());
    }

    struct CommandLinkTimer;

    impl Component for CommandLinkTimer {
        type Message = TimerMsg;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            false
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            Update::command_only(ctx.link().command(|link| {
                link.send_after(Duration::from_millis(50), TimerMsg::Fired);
            }))
        }

        fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = true;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(if ctx.state { "fired" } else { "waiting" }).into()
        }
    }

    #[test]
    fn command_link_delays_use_the_controlled_clock() {
        let mut session =
            AutomationSession::new(CommandLinkTimer, AutomationOptions::default()).unwrap();
        session
            .wait_for_idle(Duration::from_secs(1), Duration::from_millis(5))
            .unwrap();
        std::thread::sleep(Duration::from_millis(60));
        session.drain_ready().unwrap();
        assert!(
            session
                .discover(&Selector::text_contains("fired"))
                .is_empty()
        );

        session
            .execute(AutomationStep::advance(Duration::from_millis(50)))
            .unwrap();
        assert_eq!(session.discover(&Selector::text_contains("fired")).len(), 1);
    }

    #[derive(Clone, Copy)]
    enum TimerChainMsg {
        First,
        Second,
    }

    struct TimerChain;

    impl Component for TimerChain {
        type Message = TimerChainMsg;
        type Properties = ();
        type State = u8;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            Update::command_only(ctx.link().command_after(Duration::ZERO, |link| {
                link.send(TimerChainMsg::First);
            }))
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                TimerChainMsg::First => {
                    ctx.state = 1;
                    Update::full_with_command(ctx.link().command_after(Duration::ZERO, |link| {
                        link.send(TimerChainMsg::Second);
                    }))
                }
                TimerChainMsg::Second => {
                    ctx.state = 2;
                    Update::full()
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(if ctx.state == 2 { "done" } else { "pending" }).into()
        }
    }

    #[test]
    fn one_drain_reaches_timers_scheduled_by_messages() {
        let mut session = AutomationSession::new(TimerChain, AutomationOptions::default()).unwrap();
        session.drain_ready().unwrap();
        assert!(
            session
                .snapshot()
                .semantics
                .nodes()
                .any(|node| node.searchable_text().contains("done"))
        );
    }

    struct NonConvergingTimer;

    impl Component for NonConvergingTimer {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            Update::command_only(
                ctx.link()
                    .command_after(Duration::ZERO, |link| link.send(())),
            )
        }

        fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            Update::full_with_command(
                ctx.link()
                    .command_after(Duration::ZERO, |link| link.send(())),
            )
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("loop").into()
        }
    }

    #[test]
    fn non_converging_ready_work_reports_the_bound() {
        let mut session =
            AutomationSession::new(NonConvergingTimer, AutomationOptions::default()).unwrap();
        let error = session.drain_ready().unwrap_err();
        std::assert_matches!(
            error,
            AutomationError::DrainDidNotConverge { rounds: 1024, .. }
        );
    }

    struct External;

    #[derive(Clone, Copy)]
    enum ExternalMsg {
        Done,
    }

    impl Component for External {
        type Message = ExternalMsg;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            false
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            Update::command_only(ctx.link().command(|link| {
                std::thread::sleep(Duration::from_millis(10));
                link.send(ExternalMsg::Done);
            }))
        }

        fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = true;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(if ctx.state { "done" } else { "pending" }).into()
        }
    }

    #[test]
    fn controlled_wait_wakes_for_external_command_without_advancing_time() {
        let mut session = AutomationSession::new(External, AutomationOptions::default()).unwrap();
        let before = session.engine.backend.runner.core.ctx.env().clock.elapsed();
        session
            .wait_for(
                WaitCondition::exists(Selector::text_contains("done")),
                Duration::from_secs(1),
            )
            .unwrap();
        let after = session.engine.backend.runner.core.ctx.env().clock.elapsed();
        assert_eq!(before, after);
    }

    struct DuplicateIds;

    impl Component for DuplicateIds {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            VStack::new()
                .child(Button::new("A").automation_id("same"))
                .child(Button::new("B").automation_id("same"))
                .into()
        }
    }

    #[test]
    fn duplicate_ids_fail_in_all_builds() {
        let error = match AutomationSession::new(DuplicateIds, AutomationOptions::default()) {
            Ok(_) => panic!("duplicate IDs must reject the session"),
            Err(error) => error,
        };
        std::assert_matches!(error, AutomationError::DuplicateAutomationId { .. });
    }

    #[test]
    fn ambiguous_selectors_do_not_choose_the_first_match() {
        let unmounts = Rc::new(Cell::new(0));
        let mut session =
            AutomationSession::new(Counter { unmounts }, AutomationOptions::default()).unwrap();
        let error = session
            .execute(AutomationStep::click(Selector::role(
                super::super::SemanticRole::Button,
            )))
            .unwrap_err();
        std::assert_matches!(error, AutomationError::AmbiguousMatch { .. });
    }

    #[test]
    fn resize_preserves_session_and_changes_capture_viewport() {
        let unmounts = Rc::new(Cell::new(0));
        let mut session =
            AutomationSession::new(Counter { unmounts }, AutomationOptions::default()).unwrap();
        session.execute(AutomationStep::resize(120, 40)).unwrap();
        assert_eq!(session.snapshot().viewport.w, 120);
        assert_eq!(session.snapshot().viewport.h, 40);
        assert_eq!(session.snapshot().frame.width, 120);
        assert_eq!(session.snapshot().frame.height, 40);
    }

    struct Sensitive;

    impl Component for Sensitive {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Input::new("super-secret")
                .automation_id("password")
                .sensitive_value(true)
        }
    }

    #[test]
    fn sensitive_values_are_redacted_from_semantics_and_markdown() {
        let directory = std::env::temp_dir().join(format!(
            "tui-lipan-sensitive-checkpoint-{}",
            std::process::id()
        ));
        let mut session = AutomationSession::new(
            Sensitive,
            AutomationOptions::default().checkpoint_sink(CheckpointSink::Markdown {
                directory: directory.clone(),
            }),
        )
        .unwrap();

        let value = session
            .snapshot()
            .semantics
            .by_id(&super::super::AutomationId::from("password"))[0]
            .value
            .as_ref()
            .unwrap();
        assert_eq!(value.text, None);
        assert_eq!(value.sensitivity, super::super::ValueSensitivity::Sensitive);

        let checkpoint = session.checkpoint("redacted").unwrap();
        let markdown =
            std::fs::read_to_string(checkpoint.artifacts[0].path.as_ref().unwrap()).unwrap();
        assert!(!markdown.contains("super-secret"));
        assert!(markdown.contains("redacted:Sensitive"));
        let _ = std::fs::remove_dir_all(directory);
    }

    struct Dialog;

    impl Component for Dialog {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            VStack::new()
                .child(Text::new("behind"))
                .child(
                    crate::widgets::Modal::new()
                        .title("Confirm Delete")
                        .child(
                            Button::new("Delete")
                                .on_click(ctx.link().callback(|_| ()))
                                .automation_id("confirm-delete"),
                        )
                        .automation_id("confirm"),
                )
                .into()
        }
    }

    #[test]
    fn a_hoisted_portal_declares_its_role_on_the_content_that_has_area() {
        let session = AutomationSession::new(Dialog, AutomationOptions::default()).unwrap();
        let semantics = &session.snapshot().semantics;

        // The empty placeholder the portal left behind must not shadow the dialog: exactly one
        // node answers to the modal, and it is the one a selector can act on.
        let dialogs: Vec<_> = semantics
            .nodes()
            .filter(|node| node.role == SemanticRole::Dialog)
            .collect();
        assert_eq!(dialogs.len(), 1, "{dialogs:#?}");
        let dialog = dialogs[0];
        assert_eq!(dialog.name.as_deref(), Some("Confirm Delete"));
        assert_eq!(
            dialog.automation_id.as_ref().map(AutomationId::as_ref),
            Some("confirm")
        );
        assert!(dialog.in_view, "{dialog:#?}");
        assert!(dialog.clipped_bounds.w > 0 && dialog.clipped_bounds.h > 0);
        assert!(dialog.overlay_order.is_some());
        assert_eq!(semantics.by_id(&AutomationId::from("confirm")).len(), 1);

        // The dialog's own content is still reachable underneath it.
        let button = semantics.by_id(&AutomationId::from("confirm-delete"));
        assert_eq!(button.len(), 1);
        assert!(button[0].actionable, "{:#?}", button[0]);
        assert_eq!(button[0].overlay_order, dialog.overlay_order);
    }

    #[test]
    fn a_hoisted_portal_is_addressable_by_its_declared_identity() {
        let mut session = AutomationSession::new(Dialog, AutomationOptions::default()).unwrap();
        // The placeholder has no area, so an operation aimed at the modal's own ID used to fail
        // as out of view no matter where the dialog was on screen.
        session
            .execute(AutomationStep::hover(Selector::id("confirm")))
            .expect("the modal's declared ID points at the content on screen");
        session
            .execute(AutomationStep::click(Selector::id("confirm-delete")))
            .expect("the dialog button is actionable");
    }

    struct CollectionRoles;

    impl Component for CollectionRoles {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            VStack::new()
                .child(List::new().items([ListItem::new("Alpha")]))
                .child(Table::new().rows([TableRow::new(["A", "B"])]))
                .child(Tabs::new().tabs([Tab::new("Overview")]))
                .into()
        }
    }

    #[test]
    fn collections_project_item_row_cell_and_tab_roles() {
        let mut session =
            AutomationSession::new(CollectionRoles, AutomationOptions::default()).unwrap();
        for role in [
            SemanticRole::ListItem,
            SemanticRole::Row,
            SemanticRole::Cell,
            SemanticRole::Tab,
        ] {
            assert!(
                !session.discover(&Selector::role(role)).is_empty(),
                "missing {role:?}"
            );
        }
        let error = session
            .execute(AutomationStep::click(
                Selector::role(SemanticRole::Cell).name("A"),
            ))
            .unwrap_err();
        std::assert_matches!(error, AutomationError::NotActionable);
    }

    #[cfg(not(feature = "ui-snapshot-png"))]
    #[test]
    fn unsupported_png_sink_creates_no_directory() {
        let directory = std::env::temp_dir().join(format!(
            "tui-lipan-unsupported-checkpoint-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        let result = AutomationSession::new(
            Sensitive,
            AutomationOptions::default().checkpoint_sink(CheckpointSink::Png {
                directory: directory.clone(),
            }),
        );
        assert!(matches!(
            result,
            Err(AutomationError::UnsupportedFormat("PNG"))
        ));
        assert!(!directory.exists());
    }
}

#[cfg(test)]
mod wrapper_click_tests {
    use super::*;
    use crate::core::component::{Context, Update};
    use crate::core::element::{Element, IntoElement};
    use crate::style::Length;
    use crate::widgets::{
        DragSource, DropTarget, Frame, List, ListItem, MouseRegion, PanView, Text, VStack,
    };

    struct Wrapped;

    impl Component for Wrapped {
        type Message = &'static str;
        type Properties = ();
        type State = Vec<&'static str>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let region = |label: &'static str| {
                MouseRegion::new()
                    .on_click(ctx.link().callback(move |_| label))
                    .child(Text::new(label))
            };
            VStack::new()
                .child(
                    Frame::new()
                        .child(DropTarget::new().child(DragSource::new().child(region("row"))))
                        .automation_id("panel"),
                )
                .child(
                    VStack::new()
                        .child(region("left"))
                        .child(region("right"))
                        .automation_id("pair"),
                )
                .child(
                    PanView::new()
                        .width(Length::Px(3))
                        .height(Length::Px(1))
                        .child(region("pan"))
                        .automation_id("pan-view"),
                )
                .child(
                    Frame::new()
                        .height(Length::Px(3))
                        .child(
                            MouseRegion::new()
                                .on_click(ctx.link().callback(|_| "edge"))
                                .hit_test(|x, _| x == 0)
                                .child(Text::new("edge")),
                        )
                        .automation_id("edge-panel"),
                )
                .child(Text::new(format!("clicked={}", ctx.state.join(","))))
                .into()
        }
    }

    #[test]
    fn click_passes_through_single_child_wrappers() {
        let mut session = AutomationSession::new(Wrapped, AutomationOptions::default()).unwrap();
        session
            .execute(AutomationStep::click(Selector::id("panel")))
            .unwrap();
        assert_eq!(
            session
                .discover(&Selector::text_contains("clicked=row"))
                .len(),
            1
        );
    }

    #[test]
    fn containers_with_several_children_are_not_clickable() {
        let mut session = AutomationSession::new(Wrapped, AutomationOptions::default()).unwrap();
        let error = session
            .execute(AutomationStep::click(Selector::id("pair")))
            .unwrap_err();
        std::assert_matches!(error, AutomationError::NotActionable);
    }

    #[test]
    fn click_passes_through_pan_view() {
        let mut session = AutomationSession::new(Wrapped, AutomationOptions::default()).unwrap();
        session
            .execute(AutomationStep::click(Selector::id("pan-view")))
            .unwrap();
        assert_eq!(
            session
                .discover(&Selector::text_contains("clicked=pan"))
                .len(),
            1
        );
    }

    #[test]
    fn wrapper_is_not_clickable_where_child_hit_test_rejects_the_point() {
        let mut session = AutomationSession::new(Wrapped, AutomationOptions::default()).unwrap();
        let error = session
            .execute(AutomationStep::click(Selector::id("edge-panel")))
            .unwrap_err();
        std::assert_matches!(error, AutomationError::NotActionable);
    }

    struct Covered;

    impl Component for Covered {
        type Message = &'static str;
        type Properties = ();
        type State = Vec<&'static str>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            VStack::new()
                .child(
                    MouseRegion::new()
                        .on_click(ctx.link().callback(|_| "under"))
                        .child(
                            VStack::new()
                                .height(Length::Flex(1))
                                .child(Text::new("under")),
                        ),
                )
                .child(
                    crate::widgets::Modal::new().child(
                        MouseRegion::new()
                            .on_click(ctx.link().callback(|_| "overlay"))
                            .child(
                                VStack::new()
                                    .height(Length::Px(5))
                                    .child(Text::new("overlay")),
                            ),
                    ),
                )
                .automation_id("panel")
        }
    }

    #[test]
    fn wrapper_is_not_clickable_where_a_hoisted_portal_covers_the_point() {
        let mut session = AutomationSession::new(Covered, AutomationOptions::default()).unwrap();
        // The modal's content covers the panel's centre. It is a runtime descendant of the
        // panel but not a semantic child, so the one semantic child left is the region beneath.
        let error = session
            .execute(AutomationStep::click(Selector::id("panel")))
            .unwrap_err();
        std::assert_matches!(error, AutomationError::NotActionable);
    }

    struct Captured;

    impl Component for Captured {
        type Message = &'static str;
        type Properties = ();
        type State = Vec<&'static str>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            MouseRegion::new()
                .on_click(ctx.link().callback(|_| "outer"))
                .capture_click(true)
                .child(
                    Frame::new()
                        .child(
                            MouseRegion::new()
                                .on_click(ctx.link().callback(|_| "inner"))
                                .child(Text::new("inner")),
                        )
                        .automation_id("panel"),
                )
                .into()
        }
    }

    #[test]
    fn wrapper_is_not_clickable_when_a_capturing_ancestor_takes_the_click() {
        let mut session = AutomationSession::new(Captured, AutomationOptions::default()).unwrap();
        // The deepest hit is the inner region, but dispatch hands the click to the outer
        // capturing region, so a click on the panel never reaches its child.
        let error = session
            .execute(AutomationStep::click(Selector::id("panel")))
            .unwrap_err();
        std::assert_matches!(error, AutomationError::NotActionable);
    }

    struct Scrolled {
        items: usize,
    }

    impl Component for Scrolled {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            // A two-cell interior puts the panel's centre on the list's scrollbar column.
            VStack::new()
                .child(
                    Frame::new()
                        .width(Length::Px(4))
                        .height(Length::Px(6))
                        .child(
                            List::new()
                                .items((0..self.items).map(|i| ListItem::new(i.to_string())))
                                .scrollbar(true)
                                .on_select(ctx.link().callback(|_| ())),
                        )
                        .automation_id("panel"),
                )
                .into()
        }
    }

    #[test]
    fn wrapper_is_not_clickable_where_a_usable_scrollbar_takes_the_press() {
        let mut session =
            AutomationSession::new(Scrolled { items: 50 }, AutomationOptions::default()).unwrap();
        let error = session
            .execute(AutomationStep::click(Selector::id("panel")))
            .unwrap_err();
        std::assert_matches!(error, AutomationError::NotActionable);
    }

    #[test]
    fn the_same_centre_is_clickable_when_the_list_does_not_overflow() {
        // Positive control for the test above: without overflow the list has no usable
        // scrollbar there, so the centre cell is an ordinary list click.
        let mut session =
            AutomationSession::new(Scrolled { items: 1 }, AutomationOptions::default()).unwrap();
        session
            .execute(AutomationStep::click(Selector::id("panel")))
            .unwrap();
    }
}

#[cfg(test)]
mod closing_overlay_focus_tests {
    use super::*;
    use crate::animation::{Easing, TransitionConfig, VisibilityAnimation};
    use crate::automation::AutomationId;
    use crate::core::component::{Context, Update};
    use crate::core::element::{Element, IntoElement};
    use crate::style::Length;
    use crate::widgets::{Button, Modal, VStack, ZStack};

    /// `open` raises a modal with an exit animation; its `close` button starts that animation.
    struct Host;

    impl Component for Host {
        type Message = bool;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            false
        }

        fn update(&mut self, open: bool, ctx: &mut Context<Self>) -> Update {
            ctx.state = open;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let buttons = VStack::new()
                .child(
                    Button::new("open")
                        .on_click(ctx.link().callback(|_| true))
                        .automation_id("open"),
                )
                .child(Button::new("after").automation_id("after"));
            let mut root = ZStack::new().child(buttons);
            if ctx.state {
                let modal: Element = Modal::new()
                    .width(Length::Px(20))
                    .height(Length::Px(5))
                    .animation(
                        VisibilityAnimation::new()
                            .enter(TransitionConfig {
                                duration: Duration::ZERO,
                                easing: Easing::Linear,
                            })
                            .exit(TransitionConfig {
                                duration: Duration::from_millis(200),
                                easing: Easing::Linear,
                            }),
                    )
                    .child(
                        Button::new("close")
                            .on_click(ctx.link().callback(|_| false))
                            .automation_id("close"),
                    )
                    .into();
                root = root.child(modal.key("modal"));
            }
            root.into()
        }
    }

    fn focused(session: &AutomationSession<Host>, id: &str) -> bool {
        session
            .snapshot()
            .semantics
            .by_id(&AutomationId::try_new(id).unwrap())
            .first()
            .is_some_and(|node| node.focused)
    }

    #[test]
    fn scripted_focus_during_an_exit_animation_outlasts_it() {
        let mut session = AutomationSession::new(Host, AutomationOptions::default()).unwrap();
        session
            .execute(AutomationStep::click(Selector::id("open")))
            .unwrap();
        session
            .execute(AutomationStep::click(Selector::id("close")))
            .unwrap();

        session
            .execute(AutomationStep::focus(Selector::id("after")))
            .unwrap();
        assert!(focused(&session, "after"));

        session
            .execute(AutomationStep::advance(Duration::from_millis(250)))
            .unwrap();
        assert!(
            focused(&session, "after"),
            "the modal's saved focus must not come back once it is gone"
        );
    }
}
