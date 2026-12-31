use rustc_hash::{FxHashMap, FxHashSet};
use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::marker::PhantomData;
use std::sync::Arc;
use web_time::Instant;

use crate::app::context::SurfaceMode;
use crate::app::input::command_registry::CommandEntry;
use crate::app::input::command_registry::CommandRegistry;
use crate::callback::{
    Callback, CancellationToken, CommandLink, CommandTx, Dispatcher, Link, ScopeId,
};
use crate::core::context_value::{ContextRead, ContextValue};
use crate::core::element::{Element, Key};
use crate::core::event::{KeyEvent, KeyMods};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::core::runtime_env::{
    CopyFeedbackRequest, DevToolsRequest, MemoDependency, MemoDependencySnapshot, RuntimeEnv,
    ScrollDependency, ScrollDependencyKind, ScrollIdentity, TranscriptEntry,
};
use crate::runtime::FocusRequest;
use crate::style::{Color, HostTerminalColors, Rect, RichText, Theme, ThemeExtension};
use crate::utils::GridSelection;

/// Side-effect command returned from `Component::update`.
///
/// A `Command` represents work that should happen *outside* the synchronous `update` call
/// (HTTP/IO/timers), typically executed by the runtime and eventually producing more messages.
///
/// Build background work with [`Link::command`], [`Link::command_after`], or
/// [`Link::command_keyed`].
#[non_exhaustive]
pub struct Command {
    action: Box<dyn CommandAction>,
}

/// Coalescing behavior for keyed background tasks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskPolicy {
    /// Always enqueue every task.
    QueueAll,
    /// If a task with the same key is already active, drop the new one.
    DropIfRunning,
    /// Keep only the latest pending task for the key.
    LatestOnly,
}

mod task_policy;

use task_policy::{Task, TaskKey};

#[cfg(not(target_arch = "wasm32"))]
mod executor_native;
#[cfg(target_arch = "wasm32")]
mod executor_wasm;
#[cfg(not(target_arch = "wasm32"))]
mod timer_native;
#[cfg(target_arch = "wasm32")]
mod timer_wasm;

#[cfg(not(target_arch = "wasm32"))]
use executor_native::TaskExecutor;
#[cfg(target_arch = "wasm32")]
use executor_wasm::TaskExecutor;
#[cfg(not(target_arch = "wasm32"))]
use timer_native::TimerService;
#[cfg(target_arch = "wasm32")]
use timer_wasm::TimerService;

/// Skip `dt` of virtual time in the [`Link::command_after`] scheduler, running whatever becomes due.
///
/// Called from [`RuntimeEnv::advance_clock`](crate::core::runtime_env::RuntimeEnv::advance_clock), so
/// every harness that drives the virtual clock settles deferred commands without asking. Returns how
/// many tasks ran, which the tests use to assert the plumbing rather than a wall-clock coincidence.
pub(crate) fn advance_deferred_commands(horizon: Instant, runtime_id: RuntimeId) -> usize {
    TimerService::global().advance_owned(horizon, runtime_id)
}

pub(crate) fn deferred_command_counts(horizon: Instant, runtime_id: RuntimeId) -> (usize, usize) {
    TimerService::global().pending_owned(horizon, runtime_id)
}

pub(crate) fn cancel_deferred_commands(runtime_id: RuntimeId) {
    TimerService::global().cancel_owned(runtime_id);
}

impl std::fmt::Debug for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Command").finish_non_exhaustive()
    }
}

impl Command {
    /// Run a one-shot action synchronously on the UI thread.
    ///
    /// The event loop waits for the action to return. Use this for operations such as
    /// [`terminal_handoff`](crate::terminal_handoff) to run an interactive editor or pager.
    pub fn on_ui_thread(action: impl FnOnce() + 'static) -> Self {
        Self {
            action: Box::new(RunAction(Some(action))),
        }
    }

    pub(crate) fn run(self, runtime: CommandRuntime) {
        self.action.run(runtime);
    }
}

#[derive(Clone)]
pub(crate) struct CommandRuntime {
    pub(crate) tx: CommandTx,
    /// Which runtime is running this command, so a deferred timer can be attributed to it.
    pub(crate) runtime_id: RuntimeId,
    /// Logical time at command submission.
    pub(crate) now: Instant,
    /// Whether this runtime follows wall time.
    pub(crate) clock_mode: crate::automation::ClockMode,
    /// Session clock shared with links retained by command code.
    pub(crate) clock: crate::core::runtime_env::SessionClock,
    /// Per-runtime accounting for background work.
    pub(crate) activity: Arc<crate::core::runtime_env::RuntimeActivity>,
}

impl CommandRuntime {
    fn accepts_link(&self, link_runtime_id: RuntimeId) -> bool {
        if self.runtime_id == link_runtime_id {
            return true;
        }
        crate::debug::internal_log!(
            "[tui-lipan] dropped command from runtime {:?} submitted to runtime {:?}",
            link_runtime_id,
            self.runtime_id
        );
        false
    }
}

struct MergedCommands(Command, Command);

impl CommandAction for MergedCommands {
    fn run(self: Box<Self>, runtime: CommandRuntime) {
        self.0.run(runtime.clone());
        self.1.run(runtime);
    }
}

/// Identity of one runtime within the process.
///
/// The delayed-task queue is process-wide while runtimes are not - a test binary runs several in
/// parallel - so a timer records the runtime that armed it and a virtual advance claims only its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RuntimeId(u64);

impl RuntimeId {
    #[cfg(test)]
    pub(crate) fn from_raw_for_tests(raw: u64) -> Self {
        Self(raw)
    }

    /// Mint an id no live runtime shares.
    pub(crate) fn next() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

trait CommandAction {
    fn run(self: Box<Self>, runtime: CommandRuntime);
}

struct RunAction<F>(Option<F>);

impl<F> CommandAction for RunAction<F>
where
    F: FnOnce() + 'static,
{
    fn run(mut self: Box<Self>, _runtime: CommandRuntime) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}

struct SpawnAction<Msg, F> {
    scope: ScopeId,
    runtime_id: RuntimeId,
    f: Option<F>,
    _marker: PhantomData<fn(Msg)>,
}

struct SpawnKeyedAction<Msg, F> {
    scope: ScopeId,
    runtime_id: RuntimeId,
    key: Arc<str>,
    policy: TaskPolicy,
    token: CancellationToken,
    f: Option<F>,
    _marker: PhantomData<fn(Msg)>,
}

/// Run `f` on the executor after `delay`, for crate code that already holds its own channel and so
/// has no [`CommandRuntime`] to build a [`Command`] against (see [`CommandLink::send_after`]).
///
/// [`CommandLink::send_after`]: crate::callback::CommandLink::send_after
pub(crate) fn schedule_after_for_session(
    delay: std::time::Duration,
    clock: crate::core::runtime_env::SessionClock,
    runtime_id: RuntimeId,
    token: CancellationToken,
    f: impl FnOnce() + Send + 'static,
) {
    TimerService::global().schedule_session_owned(
        delay,
        clock.now(),
        clock.mode(),
        Task::with_token(f, token),
        Some(runtime_id),
    );
}

struct AfterAction<Msg, F> {
    scope: ScopeId,
    runtime_id: RuntimeId,
    delay: std::time::Duration,
    f: Option<F>,
    _marker: PhantomData<fn(Msg)>,
}

impl<Msg, F> CommandAction for AfterAction<Msg, F>
where
    Msg: Send + 'static,
    F: FnOnce(CommandLink<Msg>) + Send + 'static,
{
    fn run(mut self: Box<Self>, runtime: CommandRuntime) {
        if !runtime.accepts_link(self.runtime_id) {
            return;
        }
        let Some(f) = self.f.take() else {
            return;
        };

        let token = CancellationToken::default();
        let link = CommandLink::new(
            self.scope,
            runtime.tx,
            token.clone(),
            runtime.clock.clone(),
            runtime.runtime_id,
            runtime.activity.clone(),
        );
        let activity = runtime.activity;
        TimerService::global().schedule_session_owned(
            self.delay,
            runtime.now,
            runtime.clock_mode,
            Task::with_token(
                move || {
                    let _guard = activity.track();
                    f(link);
                },
                token,
            ),
            Some(runtime.runtime_id),
        );
    }
}

impl<Msg, F> CommandAction for SpawnAction<Msg, F>
where
    Msg: Send + 'static,
    F: FnOnce(CommandLink<Msg>) + Send + 'static,
{
    fn run(mut self: Box<Self>, runtime: CommandRuntime) {
        if !runtime.accepts_link(self.runtime_id) {
            return;
        }
        let Some(f) = self.f.take() else {
            return;
        };

        let token = CancellationToken::default();
        let link = CommandLink::new(
            self.scope,
            runtime.tx,
            token.clone(),
            runtime.clock.clone(),
            runtime.runtime_id,
            runtime.activity.clone(),
        );
        let guard = runtime.activity.track();
        TaskExecutor::global().execute(Task::with_token(
            move || {
                let _guard = guard;
                f(link);
            },
            token,
        ));
    }
}

impl<Msg, F> CommandAction for SpawnKeyedAction<Msg, F>
where
    Msg: Send + 'static,
    F: FnOnce(CommandLink<Msg>) + Send + 'static,
{
    fn run(mut self: Box<Self>, runtime: CommandRuntime) {
        if !runtime.accepts_link(self.runtime_id) {
            return;
        }
        if self.token.is_cancelled() {
            return;
        }
        let Some(f) = self.f.take() else {
            return;
        };

        let key = TaskKey {
            runtime_id: runtime.runtime_id,
            scope: self.scope,
            name: Arc::clone(&self.key),
        };
        let policy = self.policy;
        let token = self.token;
        let link = CommandLink::new(
            self.scope,
            runtime.tx,
            token.clone(),
            runtime.clock.clone(),
            runtime.runtime_id,
            runtime.activity.clone(),
        );
        let guard = runtime.activity.track();
        TaskExecutor::global().execute_keyed(
            key,
            policy,
            Task::with_token(
                move || {
                    let _guard = guard;
                    f(link);
                },
                token,
            ),
        );
    }
}

impl<Msg: 'static> Link<Msg> {
    /// Create a background command that sends messages to this link's component.
    ///
    /// The command runs only in this link's runtime.
    pub fn command<F>(&self, f: F) -> Command
    where
        Msg: Send + 'static,
        F: FnOnce(CommandLink<Msg>) + Send + 'static,
    {
        Command {
            action: Box::new(SpawnAction::<Msg, F> {
                scope: self.scope,
                runtime_id: self.runtime_id,
                f: Some(f),
                _marker: PhantomData,
            }),
        }
    }

    /// Create a background command that runs after `delay` on the session clock.
    ///
    /// The command runs only in this link's runtime and sends messages to its component.
    ///
    /// Use this for debounces, retries, or recurring ticks. A shared timer waits for the
    /// deadline before submitting the closure to the executor. If the target has no timer
    /// source (wasm without the `web` feature), the command runs without the delay.
    ///
    /// ```no_run
    /// use std::time::Duration;
    /// use tui_lipan::{Command, Link};
    ///
    /// enum Msg { Tick }
    ///
    /// fn next_tick(link: &Link<Msg>) -> Command {
    ///     link.command_after(Duration::from_secs(1), |link| link.send(Msg::Tick))
    /// }
    /// ```
    pub fn command_after<F>(&self, delay: std::time::Duration, f: F) -> Command
    where
        Msg: Send + 'static,
        F: FnOnce(CommandLink<Msg>) + Send + 'static,
    {
        Command {
            action: Box::new(AfterAction::<Msg, F> {
                scope: self.scope,
                runtime_id: self.runtime_id,
                delay,
                f: Some(f),
                _marker: PhantomData,
            }),
        }
    }

    /// Create a keyed background command with the given coalescing policy.
    ///
    /// The command runs only in this link's runtime and sends messages to its component.
    /// Coalescing applies to commands with the same key bound to this component within the
    /// session. The key can be any value convertible to `Arc<str>`, such as a string literal or
    /// an owned `String`.
    pub fn command_keyed<F>(&self, key: impl Into<Arc<str>>, policy: TaskPolicy, f: F) -> Command
    where
        Msg: Send + 'static,
        F: FnOnce(CommandLink<Msg>) + Send + 'static,
    {
        self.command_keyed_with_token(key, policy, CancellationToken::default(), f)
    }

    pub(crate) fn command_keyed_with_token<F>(
        &self,
        key: impl Into<Arc<str>>,
        policy: TaskPolicy,
        token: CancellationToken,
        f: F,
    ) -> Command
    where
        Msg: Send + 'static,
        F: FnOnce(CommandLink<Msg>) + Send + 'static,
    {
        Command {
            action: Box::new(SpawnKeyedAction::<Msg, F> {
                scope: self.scope,
                runtime_id: self.runtime_id,
                key: key.into(),
                policy,
                token,
                f: Some(f),
                _marker: PhantomData,
            }),
        }
    }
}

/// How much refresh work an [`Update`] asks the runtime for.
///
/// Ordered by cost. Worth asserting on in tests for messages that arrive at high frequency — the
/// difference between [`Paint`](Self::Paint) and [`Full`](Self::Full) on a message that fires per
/// keystroke or per chunk of streamed output is the difference between a repaint and rebuilding the
/// whole window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum UpdateLevel {
    /// Nothing changed; no frame.
    #[default]
    None,
    /// Present retained terminal graphics without repainting cells when native rendering permits it.
    #[cfg(feature = "terminal")]
    TerminalGraphics,
    /// Redraw from the node tree as it stands, where the only thing that changed is content in
    /// one or more live terminal screens or fixed-allocation text sources. Strictly narrower than
    /// [`Paint`](Self::Paint): the runtime may repaint only the rows that moved.
    #[cfg(feature = "terminal")]
    TerminalPaint,
    /// Redraw from the node tree as it stands: no `view()`, no layout.
    Paint,
    /// Re-run `view()` and reconcile layout for the dirty scope.
    Render,
    /// Re-run `view()`, expand, reconcile and repaint everything.
    Full,
}

pub(crate) struct TextAreaEdit {
    pub identity: ScrollIdentity,
    pub value: String,
    pub cursor: usize,
    pub anchor: Option<usize>,
}

/// Component update result with optional side-effect command.
pub struct Update {
    /// Granularity of the requested refresh.
    level: UpdateLevel,
    /// An optional async command to execute.
    command: Option<Command>,
    pub(crate) text_area_edit: Option<Box<TextAreaEdit>>,
}

impl Update {
    /// Request a frame whose only visual changes are retained terminal graphics.
    ///
    /// The runtime reuses the last successful native presentation plan. A changed layout,
    /// unavailable plan or scene requiring composition automatically widens to terminal paint.
    #[cfg(feature = "terminal")]
    pub fn terminal_graphics() -> Self {
        Self {
            text_area_edit: None,
            level: UpdateLevel::TerminalGraphics,
            command: None,
        }
    }

    /// Request a repaint whose only visual change is live terminal or fixed-allocation text content.
    ///
    /// This is a promise, not a hint. Returning it asserts that nothing else in the tree looks
    /// different from the last frame except these live sources - no indicator or animation step.
    /// The runtime asks each live [`TerminalScreen`](crate::widgets::TerminalScreen) which rows moved
    /// and repaint only those, together with changed [`TextSource`](crate::widgets::TextSource)
    /// rows. A caller that is unsure, or that also changed something outside a live source, wants
    /// [`paint`](Self::paint), which promises nothing and repaints everything.
    ///
    /// Anything else marking the same frame dirty - an animation tick, another component's
    /// `paint()` - widens the frame back to an ordinary repaint on its own, so a wrong answer here
    /// costs correctness only when this is the sole update in a frame.
    #[cfg(feature = "terminal")]
    pub fn terminal_paint() -> Self {
        Self {
            text_area_edit: None,
            level: UpdateLevel::TerminalPaint,
            command: None,
        }
    }

    /// Request a paint-only update.
    pub fn paint() -> Self {
        Self {
            text_area_edit: None,
            level: UpdateLevel::Paint,
            command: None,
        }
    }

    /// Repaint the existing tree and optionally run a command, without rebuilding the view.
    /// Commands that change view or layout inputs must send a message requesting that work.
    pub fn paint_with_command(command: impl Into<Option<Command>>) -> Self {
        Self {
            command: command.into(),
            ..Self::paint()
        }
    }

    /// Combine updates, keeping the strongest refresh and every command.
    /// Commands are submitted in left-to-right order, in the same component scope.
    /// Background tasks may complete in any order.
    ///
    /// A command widens terminal-only refreshes to `Paint`: arbitrary command effects cannot
    /// promise that only terminal damage changed. No view or layout work is implied.
    pub fn merge(self, other: Self) -> Self {
        let level = self.level.max(other.level);
        let command = match (self.command, other.command) {
            (Some(left), Some(right)) => Some(Command {
                action: Box::new(MergedCommands(left, right)),
            }),
            (left, right) => left.or(right),
        };
        #[cfg(feature = "terminal")]
        let level = if command.is_some()
            && matches!(
                level,
                UpdateLevel::TerminalGraphics | UpdateLevel::TerminalPaint
            ) {
            UpdateLevel::Paint
        } else {
            level
        };
        // A merged update can change more than the editor.
        Self {
            level,
            command,
            text_area_edit: None,
        }
    }

    /// Rebuild this component's view and reconcile its subtree.
    pub fn render() -> Self {
        Self {
            text_area_edit: None,
            level: UpdateLevel::Render,
            command: None,
        }
    }

    /// Rebuild this component's view and optionally run a command.
    pub fn render_with_command(command: impl Into<Option<Command>>) -> Self {
        Self {
            command: command.into(),
            ..Self::render()
        }
    }

    /// Request a rebuild from the application root.
    pub fn full() -> Self {
        Self {
            text_area_edit: None,
            level: UpdateLevel::Full,
            command: None,
        }
    }

    /// Run a command without marking the component dirty (e.g. background fetch with a follow-up message).
    pub fn command_only(command: Command) -> Self {
        Self {
            text_area_edit: None,
            level: UpdateLevel::None,
            command: Some(command),
        }
    }

    /// Nothing changed, no command.
    pub fn none() -> Self {
        Self {
            text_area_edit: None,
            level: UpdateLevel::None,
            command: None,
        }
    }

    /// Full refresh, and optionally run a command when [`Some`]; when [`None`], same as [`Self::full`].
    pub fn full_with_command(command: impl Into<Option<Command>>) -> Self {
        Self {
            command: command.into(),
            ..Self::full()
        }
    }

    /// The refresh level this update asks for.
    pub fn level(&self) -> UpdateLevel {
        self.level
    }

    /// Whether this update starts a command, for a caller that batches several updates and must
    /// stop where background work begins.
    pub fn has_command(&self) -> bool {
        self.command.is_some()
    }

    pub(crate) fn run(self, tx: &CommandTx, env: &RuntimeEnv) -> UpdateLevel {
        let level = self.level;
        if let Some(command) = self.into_command() {
            command.run(CommandRuntime {
                tx: tx.clone(),
                runtime_id: env.runtime_id,
                now: env.now(),
                clock_mode: env.clock.mode(),
                clock: env.clock.clone(),
                activity: Arc::clone(&env.activity),
            });
        }
        level
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.level != UpdateLevel::None
    }

    pub(crate) fn into_command(self) -> Option<Command> {
        self.command
    }
}

/// The return type of `Component::on_key` and `Component::on_paste`.
///
/// `handled` is independent of the refresh and command in `update`.
pub struct KeyUpdate {
    /// Whether the input event was handled.
    pub handled: bool,
    /// State change and side-effect work, same as `Update`.
    pub update: Update,
}

impl KeyUpdate {
    /// Mark the input event as handled.
    pub fn handled(update: Update) -> Self {
        Self {
            handled: true,
            update,
        }
    }

    /// Mark the input event as unhandled.
    pub fn unhandled(update: Update) -> Self {
        Self {
            handled: false,
            update,
        }
    }
}

/// A stateful, reusable UI component.
///
/// Components own their dependencies via the struct instance (dependency injection),
/// while all UI state mutations happen through `update()` via `Context`.
pub trait Component: Sized + 'static {
    /// Messages (events) that can be sent to this component.
    type Message: 'static;

    /// Properties passed from the parent.
    type Properties: Clone + PartialEq + 'static;

    /// Local state owned by the runtime.
    type State: 'static;

    /// Create the initial state for this component.
    fn create_state(&self, props: &Self::Properties) -> Self::State;

    /// Save selected local state for a development reload, or return `None` to opt out.
    ///
    /// The native runner with `dev-reload` invokes this hook before replacing the
    /// process. Save only data that is safe to write to a temporary file. Give
    /// nested components a [state key](crate::Element::component_state_key)
    /// or a stable key within their parent.
    fn save_reload_state(&self, _ctx: &Context<Self>) -> Option<Vec<u8>> {
        None
    }

    /// Apply bytes from [`Self::save_reload_state`] before [`Self::init`].
    ///
    /// Validate the format and the current props before committing changes.
    /// Return `true` on success. On `false`, the runtime recreates `ctx.state`
    /// from the current properties. It cannot undo changes to injected resources.
    fn restore_reload_state(&mut self, _ctx: &mut Context<Self>, _bytes: &[u8]) -> bool {
        false
    }

    /// Stable memo key used to retain this component's previously expanded subtree.
    ///
    /// Return `Some(key)` to opt into retained subtree reuse. When the key is unchanged,
    /// the runtime may skip `view()` and reuse the prior expanded subtree until local state,
    /// props, or observed context dependencies require a refresh.
    fn memo_key(&self, _props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
        None
    }

    /// Called once when the component is first mounted.
    ///
    /// Return [`Update::command_only`] to start background work. The first view already sees
    /// state initialized here.
    fn init(&mut self, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    /// Declarative UI definition.
    fn view(&self, ctx: &Context<Self>) -> Element;

    /// Handle a keyboard event that was not handled by the focused node.
    ///
    /// This enables global shortcuts (e.g. `Ctrl+S`) without attaching handlers to every widget.
    /// Return `KeyUpdate::handled` to stop bubbling.
    fn on_key(&mut self, _key: KeyEvent, _ctx: &mut Context<Self>) -> KeyUpdate {
        KeyUpdate::unhandled(Update::none())
    }

    /// Handle pasted text declined by the focused widget.
    ///
    /// Bubbles from the focused component to its ancestors. Editable children receive the
    /// paste first. Return `KeyUpdate::handled` to stop bubbling.
    fn on_paste(
        &mut self,
        _text: &str,
        _origin: crate::PasteOrigin,
        _ctx: &mut Context<Self>,
    ) -> KeyUpdate {
        KeyUpdate::unhandled(Update::none())
    }

    /// Called on mounted components when the set of physically held modifier keys changes.
    ///
    /// Host terminals report standalone modifier press/release events only when an enhanced
    /// keyboard protocol is active. Combined key events remain available through [`Self::on_key`]
    /// on every terminal. Parents receive the event before their children.
    fn on_modifiers_changed(&mut self, _modifiers: KeyMods, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    /// **Root only.** Called for every drag-and-drop event the host sends.
    ///
    /// Hosts that speak the protocol (see [`crate::dnd`]) report drags over the window, drops, the
    /// data the app asked for, and the progress of drags the app started. Answer through
    /// [`Context::host_drag_and_drop`]. Nested components do not receive this callback.
    fn on_host_drag_and_drop(
        &mut self,
        _event: crate::dnd::HostEvent,
        _ctx: &mut Context<Self>,
    ) -> Update {
        Update::none()
    }

    /// **Root only.** Allow a native pane host to forward positioned copies of
    /// text and files to [`Self::on_direct_drop`]. Return true only if the
    /// application handles both. Repaint when this answer changes.
    fn accepts_direct_drops(&self, _ctx: &Context<Self>) -> bool {
        false
    }

    /// **Root only.** A host handles negotiation and delivers a positioned copy directly.
    /// The default forwards files to [`Self::on_files_dropped`] and ignores text and previews.
    /// No content is pasted into a focused widget or a terminal automatically.
    fn on_direct_drop(&mut self, event: crate::dnd::DirectDrop, ctx: &mut Context<Self>) -> Update {
        match event {
            crate::dnd::DirectDrop::Files { paths, .. } => self.on_files_dropped(&paths, ctx),
            _ => Update::none(),
        }
    }

    /// **Root only.** Called when files are dropped on a host that does not say where, as most windows
    /// do not. One that does sends [`Self::on_host_drag_and_drop`] instead.
    fn on_files_dropped(
        &mut self,
        _paths: &[std::path::PathBuf],
        _ctx: &mut Context<Self>,
    ) -> Update {
        Update::none()
    }

    /// **Root only.** Called when the host is asked to close, as by a window's close button.
    ///
    /// Quits by default. An app that has something to ask or save first implements this without
    /// quitting, and calls [`Context::quit`] once it is done. A terminal has no such request.
    fn on_close_requested(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.quit();
        Update::none()
    }

    /// **Root only.** Called when a host scroll event has an unhandled axis (for example a
    /// horizontal trackpad swipe over a terminal pane that only scrolls vertically).
    ///
    /// Return [`Update::none`] to ignore the scroll.
    fn on_unhandled_scroll(
        &mut self,
        _event: crate::core::event::UnhandledScrollEvent,
        _ctx: &mut Context<Self>,
    ) -> Update {
        Update::none()
    }

    /// Called on mounted components when the host terminal/window gains or loses focus.
    ///
    /// This is distinct from widget focus. Parents receive the event before their children.
    fn on_window_focus_changed(&mut self, _focused: bool, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    /// Called on mounted components when the root viewport changes size or position, before any
    /// view reads the new one.
    ///
    /// Use it for runtime effects of a resize that [`view`](Self::view) may not perform, such as
    /// [`Context::snap_transition`]. Parents receive the event before their children.
    fn on_viewport_changed(&mut self, _viewport: Rect, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    /// Called on mounted components when the host terminal reports new colors or a new
    /// light/dark color scheme (when [`App::system_theme`](crate::App::system_theme) or
    /// [`App::live_host_terminal_colors`](crate::App::live_host_terminal_colors) is enabled).
    ///
    /// Read [`Context::host_terminal_colors`] and [`Context::host_color_scheme`] for the latest
    /// values. When the app is currently following the system theme, the framework updates its
    /// default theme before calling this hook; call [`Context::set_theme`] to customize or
    /// replace it. Parents receive the event before their children.
    fn on_host_theme_changed(&mut self, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    /// Observe a completed widget focus transition after widget callbacks are emitted.
    ///
    /// Parents receive the event before their children. Widget callbacks that send messages
    /// leave those messages in the normal queue.
    fn on_focus_changed(
        &mut self,
        _change: &crate::FocusChanged,
        _ctx: &mut Context<Self>,
    ) -> Update {
        Update::none()
    }

    /// Update state in response to a message.
    ///
    /// Return an [`Update`] to choose a refresh level and optionally run a command.
    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update;

    /// Called when properties have changed, before the view uses the new values.
    ///
    /// Return an [`Update`] with a command if the property change starts background work.
    fn on_props_changed(
        &mut self,
        _old_props: &Self::Properties,
        _ctx: &mut Context<Self>,
    ) -> Update {
        Update::none()
    }

    /// Called once when the component is being unmounted.
    fn unmount(&mut self, _ctx: &mut Context<Self>) {}
}

/// Width category for a viewport or a container.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Breakpoint {
    /// Narrow terminal / compact layout.
    Small,
    /// Medium-width terminal.
    Medium,
    /// Wide terminal.
    Large,
}

impl Breakpoint {
    /// Classify a container width in cells with the same thresholds as [`Context::breakpoint`].
    ///
    /// The lower threshold starts [`Medium`](Self::Medium) and the higher one
    /// starts [`Large`](Self::Large). Passing equal thresholds skips the medium range.
    pub const fn for_width(width: u16, medium: u16, large: u16) -> Self {
        let (medium, large) = if medium <= large {
            (medium, large)
        } else {
            (large, medium)
        };
        if width < medium {
            Self::Small
        } else if width < large {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

/// Resolved scrollbar visibility for a keyed [`TextArea`](crate::widgets::TextArea).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollbarVisibility {
    /// Whether the vertical scrollbar is visible.
    pub v: bool,
    /// Whether the horizontal scrollbar is visible.
    pub h: bool,
}

/// Shared ancestor-walk state used by both [`FocusContext`] and [`HoverContext`].
#[derive(Default)]
struct NodeChainState {
    current_node: Cell<Option<NodeId>>,
    chain_scopes: RefCell<Vec<ScopeId>>,
    chain_keys: RefCell<Vec<Key>>,
    generation: Cell<u64>,
}

impl NodeChainState {
    fn node_id(&self) -> Option<NodeId> {
        self.current_node.get()
    }

    fn has_within_scope(&self, scope: ScopeId) -> bool {
        self.chain_scopes.borrow().contains(&scope)
    }

    fn has_within_key(&self, key: &Key) -> bool {
        self.chain_keys
            .borrow()
            .iter()
            .any(|candidate| candidate == key)
    }

    fn push_scope_if_missing(scopes: &mut Vec<ScopeId>, scope: ScopeId) {
        if !scopes.contains(&scope) {
            scopes.push(scope);
        }
    }

    fn push_key_if_missing(keys: &mut Vec<Key>, key: &Key) {
        if !keys.iter().any(|candidate| candidate == key) {
            keys.push(key.clone());
        }
    }

    fn replace_snapshot(&self, node: Option<NodeId>, scopes: Vec<ScopeId>, keys: Vec<Key>) {
        let mut scope_ref = self.chain_scopes.borrow_mut();
        let mut key_ref = self.chain_keys.borrow_mut();
        let changed = self.current_node.get() != node || *scope_ref != scopes || *key_ref != keys;

        self.current_node.set(node);
        *scope_ref = scopes;
        *key_ref = keys;

        if changed {
            self.bump_generation();
        }
    }

    fn bump_generation(&self) {
        self.generation
            .set(self.generation.get().wrapping_add(1).max(1));
    }

    /// Walk the ancestor chain from `node` upward, collecting the scopes and keys that contain it.
    fn chain_for(tree: &NodeTree, node: Option<NodeId>) -> (Vec<ScopeId>, Vec<Key>) {
        let mut scopes = Vec::new();
        let mut keys = Vec::new();

        if let Some(mut cur) = node {
            loop {
                if !tree.is_valid(cur) {
                    break;
                }

                let node_ref = tree.node(cur);

                if let Some(k) = &node_ref.key {
                    Self::push_key_if_missing(&mut keys, k);
                }

                if let NodeKind::Group(group) = &node_ref.kind {
                    Self::push_scope_if_missing(&mut scopes, group.scope);
                }

                let Some(parent) = node_ref.parent else {
                    break;
                };
                cur = parent;
            }
            // Nearest scope first, with the root owning any ungrouped target.
            Self::push_scope_if_missing(&mut scopes, ScopeId(1));
        }

        (scopes, keys)
    }

    /// Walk the ancestor chain from `node` upward, populating scopes and keys.
    fn update_chain(&self, tree: &NodeTree, node: Option<NodeId>) {
        let (scopes, keys) = Self::chain_for(tree, node);
        self.replace_snapshot(node, scopes, keys);
    }

    fn generation(&self) -> u64 {
        self.generation.get()
    }
}

/// Shared focus information for component queries.
///
/// Rebuilt before each view pass and refreshed before key bubbling, so `on_key` observes the
/// current focus. Focus resolved after the views ran bumps the generation, and the runner rebuilds
/// the views that read it before drawing.
#[derive(Default)]
pub(crate) struct FocusContext {
    hidden: Cell<bool>,
    inner: NodeChainState,
}

impl FocusContext {
    pub(crate) fn update_from_tree(
        &self,
        tree: &NodeTree,
        focused: Option<NodeId>,
        focused_key: Option<&Key>,
    ) {
        let hidden = tree.visible_focus(focused) != focused;
        if self.hidden.replace(hidden) != hidden {
            self.inner.bump_generation();
        }
        let mut cur = focused.filter(|id| tree.is_valid(*id));

        if cur.is_none()
            && let Some(key) = focused_key
        {
            if let Some(id) = tree
                .iter()
                .find(|n| !n.inert && n.key.as_ref() == Some(key))
                .map(|n| n.id)
            {
                cur = Some(id);
            } else {
                self.inner
                    .replace_snapshot(None, Vec::new(), vec![key.clone()]);
                return;
            }
        }

        self.inner.update_chain(tree, cur);
    }

    pub(crate) fn focused_scope(&self) -> Option<ScopeId> {
        self.inner.chain_scopes.borrow().first().copied()
    }

    pub(crate) fn focused_node_id(&self) -> Option<NodeId> {
        self.inner.node_id()
    }

    pub(crate) fn has_focus_within_scope(&self, scope: ScopeId) -> bool {
        self.inner.has_within_scope(scope)
    }

    pub(crate) fn has_focus_within_key(&self, key: &Key) -> bool {
        self.inner.has_within_key(key)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.inner.generation()
    }
}

/// Shared render-time hover information from the previous frame.
///
/// Also records *which* hover questions the last view asked, so a hover change can be answered with
/// a repaint unless one of those questions would now answer differently. Knowing only that some view
/// reads hover is far too coarse: a single `has_hover_within_key` call anywhere — one keyed close
/// button in a sidebar row, say — would otherwise promote every pointer crossing anywhere in the
/// window to a full rebuild.
#[derive(Default)]
pub(crate) struct HoverContext {
    inner: NodeChainState,
    /// One hover question, and the component scope that asked it. The scope is what makes a changed
    /// answer refreshable on its own, rather than by rebuilding the whole tree.
    queries: RefCell<Vec<(ScopeId, HoverQuery)>>,
}

/// A hover question a view asked, recorded so its answer can be re-evaluated later.
#[derive(Clone, PartialEq, Eq)]
enum HoverQuery {
    /// `has_hover_within`: is hover inside this scope's subtree?
    WithinScope(ScopeId),
    /// `has_hover_within_key`: is hover inside the subtree of this key?
    WithinKey(Key),
    /// `hovered_node_id`: which node exactly? Any change of node changes this answer.
    NodeId,
}

impl HoverContext {
    pub(crate) fn update_from_tree(&self, tree: &NodeTree, hovered: Option<NodeId>) {
        // Start of a full view pass: every question asked from here on is this frame's. A paint-only
        // frame never gets here, so the previous frame's questions stay in force — which is exactly
        // what they must do, since its element tree is still the one on screen.
        self.queries.borrow_mut().clear();
        self.update_chain(tree, hovered);
    }

    /// Point the chain at `hovered` without disturbing the recorded questions.
    ///
    /// A frame that only reconciles an already-built element tree must land here rather than in
    /// [`Self::update_from_tree`]: no view ran, so the questions still on file are the ones the tree
    /// on screen depends on, and dropping them would price the next crossing as a repaint and leave
    /// that tree stale.
    pub(crate) fn update_chain(&self, tree: &NodeTree, hovered: Option<NodeId>) {
        let cur = hovered.filter(|id| tree.is_valid(*id));
        self.inner.update_chain(tree, cur);
    }

    /// Start of a *partial* view pass: only `scopes` are about to run, so only their questions are
    /// this frame's to re-ask. Every other scope keeps the tree — and the questions — it already had.
    ///
    /// The chain has to move here rather than after the refresh: the views being re-run are being
    /// re-run precisely because their hover answers changed, so they must see the new hover position
    /// while they build, not the one that made them dirty.
    pub(crate) fn begin_scoped_view(
        &self,
        tree: &NodeTree,
        hovered: Option<NodeId>,
        scopes: &[ScopeId],
    ) {
        self.queries
            .borrow_mut()
            .retain(|(asker, _)| !scopes.contains(asker));
        self.update_chain(tree, hovered);
    }

    fn record(&self, asker: ScopeId, query: HoverQuery) {
        let mut queries = self.queries.borrow_mut();
        if !queries
            .iter()
            .any(|(scope, recorded)| *scope == asker && *recorded == query)
        {
            queries.push((asker, query));
        }
    }

    pub(crate) fn hovered_node_id(&self, asker: ScopeId) -> Option<NodeId> {
        self.record(asker, HoverQuery::NodeId);
        self.inner.node_id()
    }

    pub(crate) fn has_hover_within_scope(&self, scope: ScopeId) -> bool {
        self.record(scope, HoverQuery::WithinScope(scope));
        self.inner.has_within_scope(scope)
    }

    pub(crate) fn has_hover_within_key(&self, asker: ScopeId, key: &Key) -> bool {
        self.record(asker, HoverQuery::WithinKey(key.clone()));
        self.inner.has_within_key(key)
    }

    /// The scopes whose recorded hover answers would change if hover moved to `hovered`.
    ///
    /// Empty means the element tree on screen is still correct and the frame can be a repaint.
    /// A non-empty result names exactly the views that have to run, so the frame can be a layout
    /// pass over those scopes instead of a rebuild of everything. Compares against the chain
    /// captured at the last view pass; both chains are ancestor walks, so this costs one walk.
    pub(crate) fn scopes_needing_view(
        &self,
        tree: &NodeTree,
        hovered: Option<NodeId>,
    ) -> Vec<ScopeId> {
        let queries = self.queries.borrow();
        if queries.is_empty() {
            return Vec::new();
        }
        let cur = hovered.filter(|id| tree.is_valid(*id));
        let (scopes, keys) = NodeChainState::chain_for(tree, cur);

        let mut affected = Vec::new();
        for (asker, query) in queries.iter() {
            let changed = match query {
                HoverQuery::WithinScope(scope) => {
                    scopes.contains(scope) != self.inner.has_within_scope(*scope)
                }
                HoverQuery::WithinKey(key) => {
                    keys.iter().any(|candidate| candidate == key) != self.inner.has_within_key(key)
                }
                HoverQuery::NodeId => self.inner.node_id() != cur,
            };
            if changed && !affected.contains(asker) {
                affected.push(*asker);
            }
        }
        affected
    }

    pub(crate) fn generation(&self) -> u64 {
        self.inner.generation()
    }
}

/// Shared render-time scrollable information from the previous frame.
#[derive(Default)]
pub(crate) struct ScrollContext {
    by_key: RefCell<FxHashMap<ScrollIdentity, ScrollbarVisibility>>,
    text_area_metrics_by_key: RefCell<FxHashMap<ScrollIdentity, crate::widgets::TextAreaMetrics>>,
    metrics_generations: RefCell<FxHashMap<ScrollIdentity, u64>>,
    scrollbar_generations: RefCell<FxHashMap<ScrollIdentity, u64>>,
    metrics_view_dependencies: RefCell<FxHashSet<ScrollIdentity>>,
    scrollbar_view_dependencies: RefCell<FxHashSet<ScrollIdentity>>,
}

/// Snapshot of [`ScrollContext`] generations taken before a reconcile pass,
/// used to decide whether cached views became stale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScrollGenerations {
    metrics: FxHashMap<ScrollIdentity, u64>,
    scrollbars: FxHashMap<ScrollIdentity, u64>,
}

impl ScrollContext {
    pub(crate) fn update_from_tree(&self, tree: &NodeTree) {
        let mut map = self.by_key.borrow_mut();
        let prev = std::mem::take(&mut *map);
        let mut metrics_map = self.text_area_metrics_by_key.borrow_mut();
        let prev_metrics = std::mem::take(&mut *metrics_map);

        for node in tree.iter_with_overlays() {
            if let (Some(key), NodeKind::TextArea(text_area)) = (&node.key, &node.kind) {
                let identity = ScrollIdentity {
                    scope: node_scope(tree, node.id),
                    key: key.clone(),
                };
                let metrics = text_area.metrics(node.rect);
                map.insert(identity.clone(), metrics.scrollbars);
                metrics_map.insert(identity, metrics);
            }
        }

        advance_changed_generations(&prev, &map, &self.scrollbar_generations);
        advance_changed_generations(&prev_metrics, &metrics_map, &self.metrics_generations);
    }

    pub(crate) fn get(&self, identity: &ScrollIdentity) -> Option<ScrollbarVisibility> {
        self.by_key.borrow().get(identity).copied()
    }

    pub(crate) fn text_area_metrics(
        &self,
        identity: &ScrollIdentity,
    ) -> Option<crate::widgets::TextAreaMetrics> {
        self.text_area_metrics_by_key
            .borrow()
            .get(identity)
            .cloned()
    }

    pub(crate) fn refresh_editor_metrics(
        &self,
        identity: ScrollIdentity,
        tree: &NodeTree,
        id: NodeId,
    ) {
        let node = tree.node(id);
        if let NodeKind::TextArea(ta) = &node.kind {
            let metrics = ta.metrics(node.rect);
            let mut stored = self.text_area_metrics_by_key.borrow_mut();
            if stored.get(&identity) != Some(&metrics) {
                stored.insert(identity.clone(), metrics);
                let mut generations = self.metrics_generations.borrow_mut();
                let generation = generations.entry(identity).or_default();
                *generation = generation.wrapping_add(1).max(1);
            }
        }
    }

    pub(crate) fn begin_view(&self, scope: ScopeId) {
        self.metrics_view_dependencies
            .borrow_mut()
            .retain(|identity| identity.scope != scope);
        self.scrollbar_view_dependencies
            .borrow_mut()
            .retain(|identity| identity.scope != scope);
    }

    pub(crate) fn remove_scope(&self, scope: ScopeId) {
        self.begin_view(scope);
        self.by_key
            .borrow_mut()
            .retain(|identity, _| identity.scope != scope);
        self.text_area_metrics_by_key
            .borrow_mut()
            .retain(|identity, _| identity.scope != scope);
        self.metrics_generations
            .borrow_mut()
            .retain(|identity, _| identity.scope != scope);
        self.scrollbar_generations
            .borrow_mut()
            .retain(|identity, _| identity.scope != scope);
    }

    pub(crate) fn mark_view_dependency(&self, dependency: &ScrollDependency) {
        match dependency.kind {
            ScrollDependencyKind::Metrics => {
                self.metrics_view_dependencies
                    .borrow_mut()
                    .insert(dependency.identity.clone());
            }
            ScrollDependencyKind::Scrollbars => {
                self.scrollbar_view_dependencies
                    .borrow_mut()
                    .insert(dependency.identity.clone());
            }
        }
    }

    pub(crate) fn dependency_generation(&self, dependency: &ScrollDependency) -> u64 {
        let generations = match dependency.kind {
            ScrollDependencyKind::Metrics => &self.metrics_generations,
            ScrollDependencyKind::Scrollbars => &self.scrollbar_generations,
        };
        generations
            .borrow()
            .get(&dependency.identity)
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn view_generations(&self) -> ScrollGenerations {
        ScrollGenerations {
            metrics: self.metrics_generations.borrow().clone(),
            scrollbars: self.scrollbar_generations.borrow().clone(),
        }
    }

    /// Whether a change since `prev` can affect the output of any cached
    /// `view()`, given which accessors views have actually used.
    pub(crate) fn view_dependencies_stale(&self, prev: &ScrollGenerations) -> bool {
        self.metrics_view_dependencies
            .borrow()
            .iter()
            .any(|identity| {
                self.metrics_generations
                    .borrow()
                    .get(identity)
                    .copied()
                    .unwrap_or(0)
                    != prev.metrics.get(identity).copied().unwrap_or(0)
            })
            || self
                .scrollbar_view_dependencies
                .borrow()
                .iter()
                .any(|identity| {
                    self.scrollbar_generations
                        .borrow()
                        .get(identity)
                        .copied()
                        .unwrap_or(0)
                        != prev.scrollbars.get(identity).copied().unwrap_or(0)
                })
    }
}

pub(crate) fn node_scope(tree: &NodeTree, mut id: NodeId) -> ScopeId {
    loop {
        let node = tree.node(id);
        if let NodeKind::Group(group) = &node.kind {
            return group.scope;
        }
        let Some(parent) = node.parent.filter(|parent| tree.is_valid(*parent)) else {
            return ScopeId(1);
        };
        id = parent;
    }
}

fn advance_changed_generations<T: PartialEq>(
    previous: &FxHashMap<ScrollIdentity, T>,
    current: &FxHashMap<ScrollIdentity, T>,
    generations: &RefCell<FxHashMap<ScrollIdentity, u64>>,
) {
    let identities: FxHashSet<_> = previous.keys().chain(current.keys()).cloned().collect();
    let mut generations = generations.borrow_mut();
    for identity in identities {
        if previous.get(&identity) != current.get(&identity) {
            let generation = generations.entry(identity).or_default();
            *generation = generation.wrapping_add(1).max(1);
        }
    }
    generations.retain(|identity, _| current.contains_key(identity));
}

/// Per-component runtime context.
pub struct Context<C: Component> {
    /// Component-local state.
    pub state: C::State,

    /// Component properties.
    pub props: C::Properties,

    viewport: Rect,
    link: Link<C::Message>,
    env: RuntimeEnv,
    scope: ScopeId,
}

impl<C: Component> Context<C> {
    pub(crate) fn new(
        component: &C,
        scope: ScopeId,
        dispatcher: Dispatcher,
        props: C::Properties,
        env: RuntimeEnv,
        viewport: Rect,
    ) -> Self {
        let state = component.create_state(&props);
        Self {
            state,
            props,
            viewport,
            link: Link::new(scope, env.runtime_id, dispatcher),
            env,
            scope,
        }
    }

    /// Link used to create callbacks.
    pub fn link(&self) -> &Link<C::Message> {
        &self.link
    }

    /// Access the toast notification API.
    pub fn toast(&self) -> crate::overlay::ToastHandle {
        crate::overlay::ToastHandle::new(self.env.overlay_manager.clone())
    }

    /// The host terminal's drag-and-drop channel.
    ///
    /// Events arrive at the root component's
    /// [`Component::on_host_drag_and_drop`]; this sends commands back. See [`crate::dnd`].
    pub fn host_drag_and_drop(&self) -> crate::dnd::HostDragAndDrop {
        crate::dnd::HostDragAndDrop::new(std::rc::Rc::clone(&self.env.host_drag_and_drop))
    }

    /// Ask the host the app runs on for things, such as to open a URL.
    pub fn host(&self) -> crate::host::HostHandle {
        crate::host::HostHandle::new(
            self.env.host.clone(),
            self.clipboard(),
            self.env.title_request.clone(),
        )
    }

    /// Access the clipboard API.
    pub fn clipboard(&self) -> crate::clipboard::ClipboardHandle {
        crate::clipboard::ClipboardHandle::new(
            self.env.clipboard.clone(),
            self.env.clipboard_config.clone(),
        )
    }

    /// Return the effective clipboard policy currently used by the runtime.
    ///
    /// The value may differ from a previously requested configuration when the active clipboard
    /// provider does not support primary selection.
    pub fn clipboard_config(&self) -> crate::clipboard::ClipboardConfig {
        self.env.clipboard_config.borrow().clone()
    }

    /// Change clipboard behavior for the running application.
    ///
    /// The requested configuration is normalized against the active clipboard provider before it
    /// becomes visible. The runtime then updates mouse behavior, programmatic clipboard handles,
    /// and clipboard-derived key bindings together at the end of the current update.
    pub fn set_clipboard_config(&mut self, config: crate::clipboard::ClipboardConfig) {
        let config = crate::clipboard::normalize_config_for_primary_support(
            config,
            self.env.clipboard.supports_primary_selection(),
        );
        *self.env.clipboard_config.borrow_mut() = config;
        self.env.clipboard_config_changed.set(true);
    }

    /// Replace the Rust [`FrameworkKeymap`](crate::FrameworkKeymap) overlay for the running
    /// application.
    ///
    /// This replaces the complete Rust overlay rather than merging with the previous one, using the
    /// same precedence as [`App::framework_keymap`](crate::App::framework_keymap): Rust overrides
    /// win over the startup `keymap.conf` snapshot and built-in defaults, and removing a Rust
    /// override reveals the file or default binding underneath without re-reading `keymap.conf`.
    /// Any pending framework chord is cancelled when the replacement takes effect.
    pub fn set_framework_keymap(&mut self, keymap: crate::FrameworkKeymap) {
        *self.env.framework_keymap_request.borrow_mut() = Some(keymap);
    }

    /// Replace the app-wide theme, the one [`App::theme`](crate::App::theme) set at startup.
    ///
    /// Takes effect immediately for [`theme`](Self::theme) / [`theme_ref`](Self::theme_ref) when
    /// this component inherits the app-wide theme (subtrees under their own
    /// [`ThemeProvider`](crate::widgets::ThemeProvider) keep their scoped provider theme), and
    /// applies across the whole app — including toasts, portals, and every subtree without its
    /// own `ThemeProvider` — before the next render (including frame 0 when called from root or
    /// nested [`Component::init`]). The app stops following the host palette if it was;
    /// [`follow_system_theme`](Self::follow_system_theme) goes back.
    pub fn set_theme(&mut self, theme: Theme) {
        if !self.env.has_provider_theme.get() {
            self.set_active_theme(&theme);
        }
        *self.env.theme_request.borrow_mut() = Some(crate::core::runtime_env::ThemeRequest::Fixed(
            Box::new(theme),
        ));
    }

    /// Follow the host terminal palette from now on, as [`App::system_theme`](crate::App::system_theme)
    /// does.
    ///
    /// Host colors are only probed when the app was started with `App::system_theme()` or
    /// `App::live_host_terminal_colors(true)`; otherwise the current theme stays. Until the first
    /// probe answers, the current theme stays too.
    pub fn follow_system_theme(&mut self) {
        if !self.env.has_provider_theme.get()
            && let Some(colors) = self.env.host_terminal_colors()
        {
            self.set_active_theme(&Theme::from_host_colors(colors));
        }
        *self.env.theme_request.borrow_mut() = Some(crate::core::runtime_env::ThemeRequest::System);
    }

    /// Access the command registry API.
    pub fn command_registry(&self) -> CommandRegistry {
        self.env.command_registry.clone()
    }

    /// Check if an app command chord is currently pending.
    ///
    /// True from the moment the first chord step is accepted. Use this for chrome that must react
    /// instantly - a mode badge, suppressing a caret - and
    /// [`command_chord_revealed`](Self::command_chord_revealed) for chrome that should wait out a
    /// quickly completed chord.
    pub fn command_chord_pending(&self) -> bool {
        self.env.command_chord_pending_since.get().is_some()
    }

    /// The keys of the pending command chord accepted so far, or `None` when none is pending.
    ///
    /// After `ctrl+x g` of `ctrl+x g c` this is `ctrl+x g`. A which-key panel lists the
    /// commands whose shortcuts [start with](crate::input::KeyBinding::starts_with) it.
    pub fn command_chord_prefix(&self) -> Option<crate::input::KeyBinding> {
        self.env.command_chord_prefix.borrow().clone()
    }

    /// End the pending command chord, as if the user pressed a key that continues no command.
    ///
    /// Takes effect once the current update returns, and does nothing when no chord is pending.
    /// An app that lets a chord wait only so long schedules this with a delayed message, such as
    /// [`Link::command_after`](crate::Link::command_after), checking
    /// [`command_chord_pending_since`](Self::command_chord_pending_since) so a later chord is not
    /// ended by an earlier chord's timer.
    pub fn cancel_command_chord(&self) {
        self.env.command_chord_cancel.set(true);
    }

    /// When the currently pending command chord started, or `None` when none is pending.
    pub fn command_chord_pending_since(&self) -> Option<Instant> {
        self.env.command_chord_pending_since.get()
    }

    /// Change the reveal delay set by
    /// [`App::command_chord_reveal_delay`](crate::App::command_chord_reveal_delay) at runtime, for
    /// an app whose delay comes from a config file it reloads while running. Takes effect on the
    /// next chord; a chord already pending keeps being measured against the new value.
    pub fn set_command_chord_reveal_delay(&mut self, delay: std::time::Duration) {
        self.env.command_chord_reveal_delay.set(delay);
    }

    /// The preference set by [`App::motion`](crate::App::motion), including in nested components.
    pub fn motion(&self) -> crate::MotionPreference {
        self.env.animations.motion
    }

    /// The trail drawn behind the host caret when it jumps, or `None` when there is none.
    pub fn cursor_trail(&self) -> Option<crate::app::CursorTrail> {
        self.env.cursor_trail.get()
    }

    /// Change the trail set by [`App::cursor_trail`](crate::App::cursor_trail) at runtime, for an
    /// app whose setting comes from a config file it reloads while running. `None` turns trails
    /// off; a trail already on screen stops with the next frame.
    pub fn set_cursor_trail(&mut self, trail: Option<crate::app::CursorTrail>) {
        if self.motion().full() {
            self.env.cursor_trail.set(trail);
        }
    }

    /// Draw no trail for the caret's next move, and stop a trail already on screen with the next
    /// frame. For a transition the app animates itself, such as switching to a different screen,
    /// where a smear from the caret on the old screen to the caret on the new one would connect
    /// two unrelated places. The skip waits for that move: frames that still show the caret where
    /// it was, or carry it with its widget, keep it pending. Later moves trail as usual.
    ///
    /// Unlike other runtime requests this may be called from [`Component::view`]: whether a frame
    /// shows a different screen is often known only once its view is built, and the skip applies
    /// to the frame that view becomes.
    pub fn skip_cursor_trail(&self) {
        self.env.cursor_trail_skip.set(true);
    }

    /// Current app-wide discrete and precision scroll multipliers.
    pub fn scroll_multiplier(&self) -> crate::app::ScrollMultiplier {
        self.env.scroll_multiplier.get()
    }

    /// Change the app-wide discrete and precision scroll multipliers set by
    /// [`App::scroll_multiplier`](crate::App::scroll_multiplier) at runtime.
    ///
    /// Non-finite values default to `1.0` and finite values are clamped to
    /// [`ScrollMultiplier::MIN`](crate::ScrollMultiplier::MIN)..=[`ScrollMultiplier::MAX`](crate::ScrollMultiplier::MAX).
    /// Per-widget `scroll_wheel_multiplier` overrides continue to take precedence for discrete
    /// wheel events on the widgets that set them.
    pub fn set_scroll_multiplier(&mut self, multiplier: crate::app::ScrollMultiplier) {
        self.env.scroll_multiplier.set(multiplier.sanitized());
    }

    /// Current app-wide mouse wheel step multiplier (discrete scale rounded to at least `1`).
    pub fn scroll_wheel_multiplier(&self) -> u16 {
        (self.env.scroll_multiplier.get().discrete.round() as u16).max(1)
    }

    /// Change the app-wide discrete mouse wheel step multiplier set by
    /// [`App::scroll_wheel_multiplier`](crate::App::scroll_wheel_multiplier) at runtime, for an app
    /// whose multiplier comes from a config file or settings UI it updates while running.
    ///
    /// Values below `1` are clamped to `1`. Precision scrolling keeps its current factor; use
    /// [`Self::set_scroll_multiplier`] to change fractional discrete or precision scaling.
    /// Per-widget `scroll_wheel_multiplier` overrides continue to take precedence on the widgets
    /// that set them.
    pub fn set_scroll_wheel_multiplier(&mut self, multiplier: u16) {
        let mut current = self.env.scroll_multiplier.get();
        current.discrete = f32::from(multiplier.max(1));
        self.env.scroll_multiplier.set(current);
    }

    /// Whether a command chord has been pending for at least
    /// [`App::command_chord_reveal_delay`](crate::App::command_chord_reveal_delay).
    ///
    /// This is the signal for a which-key panel or any other chord affordance that should appear
    /// only when the user hesitates: with the default zero delay it matches
    /// [`command_chord_pending`](Self::command_chord_pending) exactly, and with a delay set the
    /// runtime schedules a frame at the moment it becomes true, so a view reading it does not need
    /// a timer of its own.
    pub fn command_chord_revealed(&self) -> bool {
        self.env
            .command_chord_pending_since
            .get()
            .is_some_and(|since| {
                self.env.elapsed(since) >= self.env.command_chord_reveal_delay.get()
            })
    }

    /// Register a command scoped to this component instance.
    pub fn register_command(&mut self, entry: CommandEntry) {
        self.env
            .command_registry
            .register_for_scope(self.scope, entry);
    }

    /// Current viewport bounds (content area) for this render.
    pub fn viewport(&self) -> Rect {
        self.env.note_memo_dependency(MemoDependency::Viewport);
        self.viewport
    }

    /// Returns the active theme for this component's subtree.
    pub fn theme(&self) -> Theme {
        self.theme_ref().clone()
    }

    /// Borrow the active theme for this component's subtree without cloning.
    pub fn theme_ref(&self) -> std::cell::Ref<'_, Theme> {
        self.env.note_memo_dependency(MemoDependency::Theme);
        self.env.active_theme.borrow()
    }

    /// Run `f` with a reference to the active theme for this component's subtree without cloning.
    pub fn with_theme<R>(&self, f: impl FnOnce(&Theme) -> R) -> R {
        let theme = self.theme_ref();
        f(&theme)
    }

    /// Returns a cloned typed theme extension from the active theme.
    pub fn theme_extension<T>(&self) -> Option<T>
    where
        T: ThemeExtension,
    {
        self.env.note_memo_dependency(MemoDependency::Theme);
        self.env.active_theme.borrow().extension_cloned::<T>()
    }

    /// Returns a cloned typed value from the nearest active `ContextProvider<T>`.
    pub fn use_context<T>(&self) -> Option<T>
    where
        T: ContextValue,
    {
        let provider = self.env.contexts.lookup(TypeId::of::<T>());
        if let Some(deps) = self.env.memo_dependency_recorder.borrow_mut().as_mut()
            && !deps.contexts.iter().any(|read| read.reads_whole::<T>())
        {
            deps.contexts
                .push(ContextRead::whole::<T>(provider.as_ref()));
        }
        provider.as_ref()?.get::<T>().cloned()
    }

    /// Read a derived value from the nearest provider without cloning its contents.
    ///
    /// A [memoized component](Component::memo_key) that reads only this selection
    /// can reuse its view when unrelated fields change. A missing provider returns
    /// `None`. Adding or removing the provider invalidates the selection.
    ///
    /// Keep the selector cheap and pure. The runtime can evaluate it during
    /// a retain check without calling `view`. Capture owned inputs and include
    /// changes to them in the component's props, state or memo key.
    ///
    /// ```
    /// use tui_lipan::prelude::*;
    /// #[derive(Clone, PartialEq)]
    /// struct Session { unread: usize, messages: Vec<String> }
    ///
    /// fn badge<C: Component>(ctx: &Context<C>) -> usize {
    ///     ctx.select_context(|session: &Session| session.unread).unwrap_or(0)
    /// }
    /// ```
    pub fn select_context<T, S>(&self, project: impl Fn(&T) -> S + 'static) -> Option<S>
    where
        T: ContextValue,
        S: Clone + PartialEq + 'static,
    {
        let provider = self.env.contexts.lookup(TypeId::of::<T>());
        let selected = provider.as_ref().and_then(|p| p.get::<T>()).map(&project);
        if let Some(deps) = self.env.memo_dependency_recorder.borrow_mut().as_mut()
            && !deps.contexts.iter().any(|read| read.reads_whole::<T>())
        {
            deps.contexts.push(ContextRead::selected(
                provider.as_ref(),
                project,
                selected.clone(),
            ));
        }
        selected
    }

    /// Returns `true` when the app runs in inline viewport mode.
    pub fn is_inline(&self) -> bool {
        self.env.surface_mode.is_inline()
    }

    /// Returns the app surface mode.
    pub fn surface_mode(&self) -> SurfaceMode {
        self.env.surface_mode
    }

    /// Returns the current renderer animation phase used by built-in visual effects.
    ///
    /// Capture this value when starting a one-shot phase-based effect such as
    /// [`VisualEffect::centered_burst_ripple`](crate::style::VisualEffect::centered_burst_ripple).
    pub fn effect_phase(&self) -> u64 {
        self.env.effect_phase.get()
    }

    /// Return the latest host terminal colors known to the runner.
    ///
    /// Values are available after `App::system_theme()` or
    /// `App::live_host_terminal_colors(true)` is enabled and the runner completes
    /// at least one successful OSC 4/10/11 probe. The cache is updated on the UI
    /// thread, not by app background tasks.
    pub fn host_terminal_colors(&self) -> Option<HostTerminalColors> {
        self.env.host_terminal_colors()
    }

    /// Return the host terminal's cursor shape and blink, read once at startup.
    ///
    /// `None` when the host did not answer, on Windows, and in headless runs. Live
    /// `Terminal::screen` widgets inherit this on their own once attached; a screen that parses
    /// child output before it is attached should pass it to
    /// `TerminalScreen::set_default_cursor_style` first, so cursor-mode queries see the host's
    /// preference from the first byte.
    pub fn host_cursor_style(&self) -> Option<crate::style::TerminalCursorStyle> {
        self.env.host_cursor_style()
    }

    /// The host's cell size in pixels, for a host that draws pixels itself.
    ///
    /// `None` in a terminal: see `host_cell_size` (with `terminal-images`) there. It can change while
    /// the app runs, as when the user zooms.
    pub fn cell_size(&self) -> Option<crate::host::PixelSize> {
        self.env.host_cell()
    }

    /// Maximum number of presentation surfaces supported by the host, including the base
    /// surface. This is fixed at mount and returns one in a terminal.
    pub fn host_surface_limit(&self) -> usize {
        self.env.host_surface_limit.get().max(1)
    }

    /// Allow or suppress native drawing for this app. Enabled by default.
    ///
    /// Call from the root view to apply the choice to the current paint, including
    /// embedded panes. Enabling restores only the host's configured capabilities.
    /// Terminal output is unchanged.
    #[cfg(feature = "native-render")]
    pub fn set_native_rendering(&self, enabled: bool) {
        self.env.native_disabled.set(!enabled);
    }

    /// Return the generation for the cached host terminal colors.
    ///
    /// Starts at `0` and increments whenever the runner observes a different
    /// host terminal palette. Components can compare this value to decide when
    /// to rebuild app-specific theme tokens.
    pub fn host_terminal_color_generation(&self) -> u64 {
        self.env.host_terminal_color_generation()
    }

    /// Return the light or dark preference the host terminal reported, if it did.
    ///
    /// Terminals implementing DEC private mode 2031 answer a query sent at startup and report
    /// each change while the app runs; a change also advances
    /// [`host_terminal_color_generation`](Self::host_terminal_color_generation). `None` means
    /// the terminal has not reported one: fall back to the
    /// [host background](Self::host_terminal_colors). Requires
    /// `App::live_host_terminal_colors(true)` or `App::system_theme()` on a Unix fullscreen
    /// surface.
    pub fn host_color_scheme(&self) -> Option<crate::style::ColorScheme> {
        self.env.host_color_scheme()
    }

    /// Return the platform-independent appearance reported by the host, including light/dark
    /// preference and any optional accent color.
    pub fn host_appearance(&self) -> crate::style::HostAppearance {
        crate::style::HostAppearance {
            color_scheme: self.env.host_color_scheme(),
            accent: None,
        }
    }

    /// Ask the runner to refresh host terminal colors on the UI thread.
    ///
    /// This is a no-op unless `App::system_theme()` or
    /// `App::live_host_terminal_colors(true)` was enabled. Those app settings
    /// also refresh on focus gained. The actual OSC query is performed later by
    /// the runner while coordinating with its input reader, so apps should call
    /// this instead of polling
    /// [`query_host_colors`](crate::style::query_host_colors) from background
    /// threads.
    pub fn request_host_terminal_color_refresh(&mut self) {
        self.env.request_host_terminal_color_refresh();
    }

    /// Last pointer position in terminal content coordinates.
    ///
    /// `None` until a mouse event has been seen this run. Coordinates match
    /// [`MouseEvent`](crate::core::event::MouseEvent): the same space widgets and `MouseRegion`
    /// callbacks receive, including after inline-mode content-offset adjustment. Motion that is
    /// forwarded to a tracking terminal still updates this value, so a key binding can place UI at
    /// the pointer without a move listener.
    pub fn last_mouse(&self) -> Option<(u16, u16)> {
        self.env.last_mouse.get()
    }

    /// Returns whether terminal mouse capture is currently enabled.
    pub fn mouse_capture_enabled(&self) -> bool {
        self.env.note_memo_dependency(MemoDependency::MouseCapture);
        self.env.mouse_capture.get()
    }

    /// Enable or disable terminal mouse capture at runtime.
    pub fn set_mouse_capture(&mut self, enabled: bool) {
        if self.env.mouse_capture.get() != enabled {
            self.env.mouse_capture.set(enabled);
            self.env.mouse_capture_generation.set(
                self.env
                    .mouse_capture_generation
                    .get()
                    .wrapping_add(1)
                    .max(1),
            );
        }
    }

    /// Choose mouse pointer feedback without changing mouse input or widget actions.
    pub fn set_pointer_mode(&mut self, mode: crate::PointerMode) {
        self.env.pointer_mode.set(mode);
    }

    /// Current mouse pointer feedback policy.
    pub fn pointer_mode(&self) -> crate::PointerMode {
        self.env.pointer_mode.get()
    }

    /// Toggle terminal mouse capture at runtime and return the new state.
    pub fn toggle_mouse_capture(&mut self) -> bool {
        let next = !self.env.mouse_capture.get();
        self.set_mouse_capture(next);
        next
    }

    /// Request standalone modifier press/release events from the host terminal.
    ///
    /// Enable while an overlay needs physical modifier identity or records shortcuts, and
    /// disable when it closes. On Unix, associated text is decoded before key conversion so
    /// composed text remains usable in fullscreen apps. Unix inline surfaces and unsupported
    /// terminals ignore the request; modifier sides then remain unknown. Keys already held when
    /// reporting starts may also be unknown until released and pressed again.
    pub fn set_modifier_key_reporting(&mut self, enabled: bool) {
        self.env.modifier_key_reporting.set(enabled);
    }

    /// Returns whether standalone modifier-key reporting is requested.
    pub fn modifier_key_reporting_enabled(&self) -> bool {
        self.env.modifier_key_reporting.get()
    }

    /// Choose whether modifier-key reporting stays active while Shift is held. Defaults to `true`.
    ///
    /// Pass `false` while users may select host text with Shift+drag, such as in a picker. A lone
    /// Shift press then pauses reporting until Shift is released, the next key, or a mouse event
    /// without Shift. Some hosts treat a reported Shift release as typing and clear that selection.
    /// Modifiers pressed after Shift are not reported during the pause, so keep the default while
    /// recording shortcuts.
    pub fn set_modifier_key_reporting_keeps_shift(&mut self, keep: bool) {
        self.env.modifier_key_reporting_keeps_shift.set(keep);
    }

    /// Returns whether modifier-key reporting stays active while Shift is held.
    pub fn modifier_key_reporting_keeps_shift(&self) -> bool {
        self.env.modifier_key_reporting_keeps_shift.get()
    }

    /// Stop the app to the shell, the way `ctrl+z` does in an ordinary program.
    ///
    /// Wire this to whatever key your app uses for suspend: raw mode clears the
    /// tty's `ISIG` flag, so the terminal driver never generates `SIGTSTP`
    /// while the app runs and nothing happens unless the app asks for it.
    ///
    /// At the next frame boundary the runner hands the terminal back — raw
    /// mode, alternate screen, mouse tracking — stops the process group with
    /// `SIGTSTP`, and restores the terminal with a full repaint once the job is
    /// foregrounded again. An external `SIGTSTP` (`kill -TSTP`, a parent shell)
    /// takes the same path, so the shell never inherits a terminal that is
    /// still in raw mode.
    ///
    /// No-op on targets without POSIX job control (Windows, wasm).
    pub fn suspend_to_shell(&mut self) {
        crate::app::job_control::request_suspend();
    }

    /// Append plain rich-text lines to transcript history above the inline viewport.
    ///
    /// This is a no-op outside inline transcript mode.
    pub fn append_transcript_lines<I, L>(&mut self, lines: I)
    where
        I: IntoIterator<Item = L>,
        L: Into<RichText>,
    {
        if !matches!(self.env.surface_mode, SurfaceMode::InlineTranscript { .. }) {
            return;
        }

        let lines: Vec<RichText> = lines.into_iter().map(Into::into).collect();
        if lines.is_empty() {
            return;
        }

        self.env
            .transcript_history
            .borrow_mut()
            .push(TranscriptEntry::Lines(lines.clone()));
        self.env
            .pending_transcript_entries
            .borrow_mut()
            .push_back(TranscriptEntry::Lines(lines));
    }

    /// Append a rendered element to transcript history above the inline viewport.
    ///
    /// This is a no-op outside inline transcript mode. The appended subtree must
    /// already be expanded: this API accepts widget trees, not `Component` elements.
    pub fn append_transcript_element(&mut self, element: impl Into<Element>) {
        if !matches!(self.env.surface_mode, SurfaceMode::InlineTranscript { .. }) {
            return;
        }

        let element = element.into();
        if element.contains_unexpanded_component() {
            crate::debug::internal_log!(
                "[tui-lipan] append_transcript_element ignored an element containing Component nodes"
            );
            return;
        }

        self.env
            .transcript_history
            .borrow_mut()
            .push(TranscriptEntry::Element(Box::new(element.clone())));
        self.env
            .pending_transcript_entries
            .borrow_mut()
            .push_back(TranscriptEntry::Element(Box::new(element)));
    }

    /// Returns `true` if the currently focused node is inside this component's subtree.
    ///
    /// In `view` this is the previous frame's focus; in `on_key` it is the current focus.
    pub fn has_focus_within(&self) -> bool {
        self.env.note_memo_dependency(MemoDependency::Focus);
        self.env.focus.has_focus_within_scope(self.scope)
    }

    /// Returns `true` if the currently focused node is inside the subtree of the element
    /// identified by `key`.
    ///
    /// In `view` this is the previous frame's focus; in `on_key` it is the current focus.
    pub fn has_focus_within_key(&self, key: impl Into<Key>) -> bool {
        let key = key.into();
        self.env.note_memo_dependency(MemoDependency::Focus);
        self.env.focus.has_focus_within_key(&key)
    }

    /// Like [`Self::has_focus_within`], but only while the control shows keyboard focus.
    pub fn has_visible_focus_within(&self) -> bool {
        self.has_focus_within() && !self.env.focus.hidden.get()
    }

    /// Like [`Self::has_focus_within_key`], respecting [`crate::FocusVisibility`].
    pub fn has_visible_focus_within_key(&self, key: impl Into<Key>) -> bool {
        self.has_focus_within_key(key) && !self.env.focus.hidden.get()
    }

    /// Accept a controlled [`TextArea`](crate::TextArea) change as the only view change.
    ///
    /// Call this from the owning component's `update` after applying an `on_change` event.
    /// The runtime may update the keyed editor and repaint its rows without calling
    /// `view`. It falls back to [`Update::render`] on reflow or when it cannot match
    /// the change to the focused editor. The returned update has [`UpdateLevel::Render`].
    ///
    /// Use a unique key and an allocated width independent of the text. The surrounding
    /// layout, callback behavior, styles and all other view inputs must remain current
    /// without rebuilding the view. If the edit also changes a hint, a popup, or a
    /// captured shortcut condition, return [`Update::render`] instead.
    pub fn text_area_edit(&self, key: impl Into<Key>, editor: &crate::TextEditor) -> Update {
        let identity = ScrollIdentity {
            scope: self.scope,
            key: key.into(),
        };
        // A popup can depend on the exact caret position. Scrollbar-only
        // readers are safe because a local commit preserves both scrollbars.
        if self
            .env
            .scroll
            .metrics_view_dependencies
            .borrow()
            .contains(&identity)
            || editor.anchor().is_some()
            || !editor.secondary_cursors().is_empty()
            || editor.text().contains(['\n', '\r'])
        {
            return Update::render();
        }
        Update {
            text_area_edit: Some(Box::new(TextAreaEdit {
                identity,
                value: editor.text().to_owned(),
                cursor: editor.cursor(),
                anchor: editor.anchor(),
            })),
            ..Update::render()
        }
    }

    /// Returns resolved scrollbar visibility for the keyed `TextArea` from the previous frame.
    ///
    /// The `TextArea` element must have an `Element::key`; missing or first-frame entries return
    /// `ScrollbarVisibility::default()`.
    pub fn text_area_scrollbars(&self, key: impl Into<Key>) -> ScrollbarVisibility {
        let dependency = ScrollDependency {
            identity: ScrollIdentity {
                scope: self.scope,
                key: key.into(),
            },
            kind: ScrollDependencyKind::Scrollbars,
        };
        self.env
            .note_memo_dependency(MemoDependency::Scroll(dependency.clone()));
        self.env.scroll.mark_view_dependency(&dependency);
        self.env
            .scroll
            .text_area_metrics(&dependency.identity)
            .map(|metrics| metrics.scrollbars)
            .or_else(|| self.env.scroll.get(&dependency.identity))
            .unwrap_or_default()
    }

    /// Returns previous-frame metrics for a keyed `TextArea`.
    pub fn text_area_metrics(
        &self,
        key: impl Into<Key>,
    ) -> Option<crate::widgets::TextAreaMetrics> {
        let dependency = ScrollDependency {
            identity: ScrollIdentity {
                scope: self.scope,
                key: key.into(),
            },
            kind: ScrollDependencyKind::Metrics,
        };
        self.env
            .note_memo_dependency(MemoDependency::Scroll(dependency.clone()));
        self.env.scroll.mark_view_dependency(&dependency);
        self.env.scroll.text_area_metrics(&dependency.identity)
    }

    /// Returns `true` if the hovered node (from the previous frame) is inside this
    /// component's subtree.
    pub fn has_hover_within(&self) -> bool {
        self.env.note_memo_dependency(MemoDependency::Hover);
        self.env.hover.has_hover_within_scope(self.scope)
    }

    /// Returns `true` if the hovered node (from the previous frame) is inside the
    /// subtree of the element identified by `key`.
    pub fn has_hover_within_key(&self, key: impl Into<Key>) -> bool {
        let key = key.into();
        self.env.note_memo_dependency(MemoDependency::Hover);
        self.env.hover.has_hover_within_key(self.scope, &key)
    }

    /// Returns the focused node id, if any.
    ///
    /// In `view` this is the previous frame's focus; in `on_key` it is the current focus.
    pub fn focused_node_id(&self) -> Option<NodeId> {
        self.env.note_memo_dependency(MemoDependency::Focus);
        self.env.focus.focused_node_id()
    }

    /// Returns the hovered node id from the previous frame, if any.
    pub fn hovered_node_id(&self) -> Option<NodeId> {
        self.env.note_memo_dependency(MemoDependency::Hover);
        self.env.hover.hovered_node_id(self.scope)
    }

    /// Tell the animation registry this instance's `view()` is running, so animation GC can tell
    /// the keys it stops asking for from those of an instance whose view did not run.
    pub(crate) fn note_view_for_animations(&self) {
        self.env.animations.note_view(self.scope);
    }

    /// The registry identity of this component instance's animation `key`.
    ///
    /// Animation keys are component-local, like the rest of a component's keyed state: two
    /// instances of the same component using the same literal key animate independently.
    fn animation_key(&self, key: impl Into<Key>) -> crate::animation::registry::AnimationKey {
        crate::animation::registry::AnimationKey::new(self.scope, key)
    }

    /// Property-scoped transition for a single style value.
    ///
    /// Pass the desired *final* `target` each frame. The first call for a given
    /// `key` records the target as the resting value. When `target` differs
    /// from the previously stored target, a transition starts from the current
    /// value to the new target using `config`. Returns the current interpolated
    /// value for this frame — embed it directly in a `Style` slot.
    ///
    /// Animations are driven by the runtime: while a transition is in flight,
    /// the component re-renders each animation tick (~16 ms) so the new value
    /// flows into the style. Keys not read during a frame are dropped, so
    /// transitions for hidden elements are automatically cleaned up.
    ///
    /// Keys are local to this component instance, like the rest of its keyed state: two
    /// instances of the same component can both use `"prompt-edge"` and animate independently.
    /// A memoized instance whose cached subtree is reused without running `view()` keeps its
    /// animations; they are dropped once its `view()` runs without asking for them, or it unmounts.
    /// The same holds for [`animated_color`](Self::animated_color),
    /// [`animated_amount`](Self::animated_amount), and [`pulsing_amount`](Self::pulsing_amount).
    ///
    /// ```ignore
    /// let edge_fg = ctx.transition(
    ///     "prompt-edge",
    ///     if focused { theme.primary } else { theme.muted },
    ///     TransitionConfig::default(),
    /// );
    /// EdgeDecoration::new(Edge::Left).style(Style::new().fg(edge_fg))
    /// ```
    ///
    /// # Panics
    /// Panics if the same `key` is used with two different value types.
    pub fn transition<T>(
        &self,
        key: impl Into<Key>,
        target: T,
        config: crate::animation::TransitionConfig,
    ) -> T
    where
        T: crate::animation::Lerp + PartialEq + 'static,
    {
        let key = self.animation_key(key);
        self.env.note_memo_dependency(MemoDependency::Transition);
        self.env.animations.transition(key, target, config)
    }

    /// Restart timing from the current value toward `target`, even when the target is unchanged.
    /// Call once for a lifecycle event, then use the ordinary transition/animated methods to read.
    /// This does not turn a render-resolved animation into a view-resolved one.
    /// Panics if this key already holds a different value type.
    pub fn restart_transition<T: crate::animation::Lerp + PartialEq + 'static>(
        &mut self,
        key: impl Into<Key>,
        target: T,
        config: crate::animation::TransitionConfig,
    ) {
        self.env
            .animations
            .restart_transition(self.animation_key(key), None, target, config);
    }

    /// Seed the current value and restart timing toward `target`, including for a new key.
    /// Call once at a handoff, rather than on every view. Existing render handles remain valid.
    /// Panics if this key already holds a different value type.
    pub fn restart_transition_from<T: crate::animation::Lerp + PartialEq + 'static>(
        &mut self,
        key: impl Into<Key>,
        from: T,
        target: T,
        config: crate::animation::TransitionConfig,
    ) {
        self.env
            .animations
            .restart_transition(self.animation_key(key), Some(from), target, config);
    }

    /// Set both current value and target immediately, cancelling any transition or pulse.
    /// Unlike an ordinary zero-duration request, this also snaps an unchanged target.
    /// Panics if this key already holds a different value type.
    pub fn snap_transition<T: crate::animation::Lerp + PartialEq + 'static>(
        &mut self,
        key: impl Into<Key>,
        value: T,
    ) {
        self.env
            .animations
            .snap_transition(self.animation_key(key), value);
    }

    /// Transition a colour that only ever feeds a style, as a [`Paint`] the renderer resolves.
    ///
    /// Prefer this over [`transition`](Self::transition) for chrome that merely fades — focus
    /// borders, titles, badges. Because the returned paint *names* the transition instead of carrying
    /// its current colour, the element tree holds still for the whole fade, and the runtime advances
    /// it with a repaint rather than re-running `view()` for every one of its frames. A 160 ms fade at
    /// 60 fps is ten rebuilds of the window versus ten repaints.
    ///
    /// The trade is that the caller never sees the interpolated colour, so it cannot be used for
    /// anything but a style — which is exactly what makes skipping `view()` sound. Reach for
    /// [`transition`](Self::transition) when the value has to inform layout, text, or a decision.
    ///
    /// ```no_run
    /// # use tui_lipan::prelude::*;
    /// # use tui_lipan::animation::TransitionConfig;
    /// # fn example(ctx: &Context<impl Component>, focused: bool, cfg: TransitionConfig) -> Element {
    /// let border = ctx.animated_color(
    ///     "pane-border",
    ///     if focused { Color::Rgb(120, 200, 255) } else { Color::Rgb(70, 80, 90) },
    ///     cfg,
    /// );
    /// Frame::new().border(true).style(Style::new().fg(border)).into()
    /// # }
    /// ```
    ///
    /// [`Paint`]: crate::style::Paint
    pub fn animated_color(
        &self,
        key: impl Into<Key>,
        target: crate::style::Color,
        config: crate::animation::TransitionConfig,
    ) -> crate::style::Paint {
        // Deliberately no `MemoDependency::Transition`: nothing a view produces depends on where this
        // fade currently is, so a memoized subtree must not be invalidated as it advances.
        self.env
            .animations
            .animated_paint(self.animation_key(key), target, config, None)
    }

    /// Transition a style-only colour at a caller-selected repaint cadence.
    ///
    /// This has the same paint-only behavior as [`animated_color`](Self::animated_color), but is
    /// intended for long-running, subtle animation such as a breathing status marker. Such an
    /// effect can use fewer frames than short focus feedback without lowering
    /// [`App::color_animation_frame_rate`](crate::App::color_animation_frame_rate) for every colour
    /// transition in the application.
    ///
    /// The rate is clamped to 1-480 fps and never exceeds the app-wide
    /// [`App::frame_rate`](crate::App::frame_rate). Overlapping transitions share the fastest active
    /// cadence, so the runtime still uses one animation clock.
    pub fn animated_color_with_frame_rate(
        &self,
        key: impl Into<Key>,
        target: crate::style::Color,
        config: crate::animation::TransitionConfig,
        frame_rate: u16,
    ) -> crate::style::Paint {
        let interval = crate::app::context::frame_interval(frame_rate.clamp(1, 480));
        self.env
            .animations
            .animated_paint(self.animation_key(key), target, config, Some(interval))
    }

    /// Transition the strength of a render-time color transform, as an [`EffectAmount`] the
    /// renderer resolves.
    ///
    /// The scalar counterpart of [`animated_color`](Self::animated_color). Pass the returned amount
    /// to [`EffectScope::tint_by`](crate::widgets::EffectScope::tint_by),
    /// [`dim_by`](crate::widgets::EffectScope::dim_by),
    /// [`lighten_by`](crate::widgets::EffectScope::lighten_by), or any [`ColorTransform`]: the
    /// element tree holds the same amount for the whole transition, and the runtime advances it
    /// with repaints instead of re-running `view()` on every frame.
    ///
    /// As with `animated_color`, the caller never sees the interpolated number, which is what makes
    /// skipping `view()` sound. Use [`transition`](Self::transition) when the value has to inform
    /// layout, text, or a decision. For an amount that should oscillate indefinitely - a breathing
    /// alert - use [`pulsing_amount`](Self::pulsing_amount) instead of retargeting this on a timer.
    ///
    /// Images under the scope are recolored at the transition's target rather than following it,
    /// so a fade costs one image re-encode instead of one per frame.
    ///
    /// ```no_run
    /// # use tui_lipan::prelude::*;
    /// # use tui_lipan::animation::TransitionConfig;
    /// # fn example(ctx: &Context<impl Component>, alerting: bool, pane: Element) -> Element {
    /// let alpha = ctx.animated_amount(
    ///     "pane-alert-tint",
    ///     if alerting { 0.2 } else { 0.0 },
    ///     TransitionConfig::default(),
    /// );
    /// EffectScope::new()
    ///     .tint_by(Color::Rgb(220, 60, 60), alpha)
    ///     .child(pane)
    ///     .into()
    /// # }
    /// ```
    ///
    /// [`EffectAmount`]: crate::style::EffectAmount
    /// [`ColorTransform`]: crate::style::ColorTransform
    ///
    /// # Panics
    /// Panics if the same `key` is used with two different value types.
    pub fn animated_amount(
        &self,
        key: impl Into<Key>,
        target: f32,
        config: crate::animation::TransitionConfig,
    ) -> crate::style::EffectAmount {
        // Deliberately no `MemoDependency::Transition`, for the reason given on `animated_color`.
        self.env
            .animations
            .animated_amount(self.animation_key(key), target, config, None)
    }

    /// A render-time effect amount that pulses for as long as the view keeps asking for it.
    ///
    /// The pulse starts at [`EffectPulse`]'s `from` the first time `key` appears and is then owned
    /// by the runtime's animation registry, like the transition behind
    /// [`animated_amount`](Self::animated_amount): the element tree holds the same amount, the
    /// registry samples the pulse at its [`frame_rate`](crate::style::EffectPulse::frame_rate), and
    /// each sample costs a paint and no `view()` pass. Between samples every paint - including a
    /// partial repaint of a few damaged terminal rows - sees the same value.
    ///
    /// The pulse's timeline is the runtime clock, so a stalled loop never slows it: the first sample
    /// after a stall lands where the real elapsed time says. The key is local to this component
    /// instance, so every instance of a pane can use the same literal key and breathe on its own.
    ///
    /// The amount works wherever an [`EffectAmount`] does - an
    /// [`EffectScope`](crate::widgets::EffectScope), a [`ColorTransform`] on a `Style`, a hover
    /// effect - because the registry, not the element it lands in, schedules the repaints. Stop
    /// asking for the key and the pulse stops; ask for it with
    /// [`animated_amount`](Self::animated_amount) instead and it settles from where it is.
    ///
    /// A pulse only asks for paints while something on screen reads it. After a full paint in
    /// which nothing did - a hover effect nobody hovers, content scrolled or clipped away - it is
    /// suspended until a paint reads it again, so an idle app does not keep repainting at the
    /// pulse's rate. Its timeline keeps running meanwhile. Even so, request a pulse only while it
    /// is meant to show: a suspended one still costs a registry entry and each full paint.
    ///
    /// ```no_run
    /// # use std::time::Duration;
    /// # use tui_lipan::EffectPulse;
    /// # use tui_lipan::prelude::*;
    /// # fn example(ctx: &Context<impl Component>, pane: Element) -> Element {
    /// let alpha = ctx.pulsing_amount(
    ///     "pane-alert-tint",
    ///     EffectPulse::new(0.08, 0.20)
    ///         .period(Duration::from_millis(1400))
    ///         .frame_rate(10),
    /// );
    /// EffectScope::new()
    ///     .tint_by(Color::Rgb(220, 60, 60), alpha)
    ///     .child(pane)
    ///     .into()
    /// # }
    /// ```
    ///
    /// Image pixels are not recolored by a pulse; re-encoding a picture on every sample is the cost
    /// the pulse exists to avoid.
    ///
    /// [`EffectPulse`]: crate::style::EffectPulse
    /// [`EffectAmount`]: crate::style::EffectAmount
    /// [`ColorTransform`]: crate::style::ColorTransform
    ///
    /// # Panics
    /// Panics if the same `key` is used with two different value types.
    pub fn pulsing_amount(
        &self,
        key: impl Into<Key>,
        pulse: crate::style::EffectPulse,
    ) -> crate::style::EffectAmount {
        // Deliberately no `MemoDependency::Transition`, for the reason given on `animated_color`.
        self.env
            .animations
            .pulsing_amount(self.animation_key(key), pulse, self.env.clock.elapsed())
    }

    /// Time elapsed on this runtime's clock since it started.
    ///
    /// This is the clock that [`pulsing_amount`](Self::pulsing_amount) pulses run on and
    /// [`Link::command_after`] and [`CommandLink::send_after`](crate::CommandLink::send_after) delays are
    /// measured against. It is monotonic, and virtual under a
    /// [`TestBackend`](crate::TestBackend) or a controlled automation session: it moves only when
    /// the test advances it.
    ///
    /// Read it to keep an app-side timer in step with a registry pulse. Schedule each tick at a fixed
    /// deadline measured from one anchor rather than one delay after the previous tick was handled,
    /// and handling latency cannot accumulate into drift:
    ///
    /// ```no_run
    /// # use std::time::Duration;
    /// # use tui_lipan::prelude::*;
    /// # fn example(ctx: &Context<impl Component>, anchor: Duration, beat: Duration, turn: u32) {
    /// let deadline = anchor + beat * (turn + 1);
    /// let delay = deadline.saturating_sub(ctx.elapsed());
    /// # let _ = delay;
    /// # }
    /// ```
    pub fn elapsed(&self) -> std::time::Duration {
        self.env.clock.elapsed()
    }

    /// Transition a render-time effect amount at a caller-selected repaint cadence.
    ///
    /// The scalar counterpart of
    /// [`animated_color_with_frame_rate`](Self::animated_color_with_frame_rate), with the same
    /// clamping and cadence sharing.
    pub fn animated_amount_with_frame_rate(
        &self,
        key: impl Into<Key>,
        target: f32,
        config: crate::animation::TransitionConfig,
        frame_rate: u16,
    ) -> crate::style::EffectAmount {
        let interval = crate::app::context::frame_interval(frame_rate.clamp(1, 480));
        self.env
            .animations
            .animated_amount(self.animation_key(key), target, config, Some(interval))
    }

    /// Convenience helper for responsive layouts based on viewport width.
    ///
    /// The two thresholds can be given in either order. To classify an
    /// individual pane, pass its width to [`Breakpoint::for_width`].
    pub fn breakpoint(&self, medium: u16, large: u16) -> Breakpoint {
        Breakpoint::for_width(self.viewport().w, medium, large)
    }

    pub(crate) fn env(&self) -> &RuntimeEnv {
        &self.env
    }

    pub(crate) fn set_viewport(&mut self, viewport: Rect) {
        self.viewport = viewport;
    }

    pub(crate) fn set_scoped_theme(&mut self, theme: &Theme, has_provider: bool) {
        self.env.has_provider_theme.set(has_provider);
        self.set_active_theme(theme);
    }

    pub(crate) fn set_active_theme(&mut self, theme: &Theme) {
        let mut active_theme = self.env.active_theme.borrow_mut();
        if &*active_theme != theme {
            *active_theme = theme.clone();
            self.env.active_theme_generation.set(
                self.env
                    .active_theme_generation
                    .get()
                    .wrapping_add(1)
                    .max(1),
            );
        }
    }

    pub(crate) fn memo_key(&self, component: &C) -> Option<u64> {
        component.memo_key(&self.props, self)
    }

    pub(crate) fn begin_memo_dependency_capture(&self) {
        self.env.scroll.begin_view(self.scope);
        self.env.begin_memo_dependency_capture();
    }

    pub(crate) fn finish_memo_dependency_capture(&self) -> MemoDependencySnapshot {
        self.env.finish_memo_dependency_capture(self.viewport)
    }

    pub(crate) fn memo_dependencies_match(&self, snapshot: &MemoDependencySnapshot) -> bool {
        snapshot.matches(&self.env, self.viewport)
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn memo_dependency_mismatch(
        &self,
        snapshot: &MemoDependencySnapshot,
    ) -> Option<crate::core::nested::MemoDependencyKind> {
        snapshot.first_mismatch(&self.env, self.viewport)
    }

    /// Request application shutdown.
    pub fn quit(&mut self) {
        self.env.quit.set(true);
    }

    /// Request shutdown without holding a unique borrow.
    ///
    /// [`Self::quit`] is the app-facing form; the runner holds its context
    /// shared and needs the same effect from `&self`.
    #[cfg(any(unix, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn request_quit(&self) {
        self.env.quit.set(true);
    }

    /// Request focus to move to the focusable node with `key`.
    ///
    /// This takes effect on the next event loop tick / render.
    pub fn request_focus(&mut self, key: impl Into<Key>) {
        *self.env.focus_request.borrow_mut() = Some(FocusRequest::Key(key.into()));
    }

    /// Clear the current focus.
    ///
    /// Under [`crate::FocusPolicy::Auto`], the next render restores the default focus target.
    pub fn blur(&mut self) {
        *self.env.focus_request.borrow_mut() = Some(FocusRequest::Clear);
    }

    /// Request focus to move to the next tab stop.
    pub fn focus_next(&mut self) {
        *self.env.focus_request.borrow_mut() = Some(FocusRequest::Next);
    }

    /// Request focus to move to the previous tab stop.
    pub fn focus_prev(&mut self) {
        *self.env.focus_request.borrow_mut() = Some(FocusRequest::Prev);
    }

    /// Request a full layout and paint pass on the next frame.
    ///
    /// Use after the host terminal was repainted by another process (external editor,
    /// pager, etc.) so nested components are not stuck on a layout-only update path.
    pub fn request_full_repaint(&mut self) {
        self.env.full_repaint.set(true);
    }

    /// Set the host terminal window title (via OSC 2), replacing the one from
    /// [`App::title`](crate::App::title).
    ///
    /// The title is written with the next frame, which this schedules. Setting the title the host
    /// already shows writes nothing, so calling this on every update is cheap. The latest call
    /// before a frame wins. Control characters are dropped, so text taken from a child program
    /// cannot end the escape sequence early.
    pub fn set_title(&mut self, title: impl Into<String>) {
        let mut title = title.into();
        title.retain(|ch| !ch.is_control());
        *self.env.title_request.borrow_mut() = Some(title);
    }

    /// Tell the terminal how to start this program again after the terminal restarts, through the
    /// Program Resume Protocol (OSC 7577).
    ///
    /// Call it again whenever the answer changes: a new, switched or forked session. The report is
    /// written between frames, only when it changed, and again after the terminal was handed to
    /// another program and back. A terminal that does not support the protocol gives the process no
    /// token, and nothing is written. Outside a native terminal, in a desktop host or headless, the
    /// call does nothing. A command that cannot be reported, being too long or
    /// containing a control character, withdraws the previous one instead.
    ///
    /// The program in `resume` should be safe to start more than once, and keep every option that
    /// limits what it may do. See [`ProgramResume`](crate::program_resume::ProgramResume).
    pub fn set_program_resume(&mut self, resume: crate::program_resume::ProgramResume) {
        if self.env().program_resume_host.get() {
            crate::program_resume::reporter::set(resume);
        }
    }

    /// Withdraw the command from [`set_program_resume`](Self::set_program_resume), so the
    /// terminal does not start this program again.
    ///
    /// Call it when the user ends the program, for example from the key that quits; it is written
    /// before the terminal is restored even if the app quits in the same update. Never call it
    /// because the process is exiting on `SIGHUP` or `SIGTERM`: that is how a terminal shuts down,
    /// and the command is what brings the program back afterwards.
    pub fn clear_program_resume(&mut self) {
        if self.env().program_resume_host.get() {
            crate::program_resume::reporter::clear();
        }
    }

    /// Tell assistive technology `message`, for status that no widget on screen carries, such as
    /// a mode with no indicator of its own.
    ///
    /// The message is the app's current announcement until the next call replaces it. It is a
    /// status node at the top of the [semantic tree](crate::automation::SemanticTree) with `live`
    /// politeness, and occupies no cells. Hosts announce a live node when its text changes, so
    /// repeating the same message announces nothing. [`SemanticLive::Off`] withdraws it.
    ///
    /// An announcement needs no frame: a host that mirrors the tree to assistive technology learns
    /// of it from [`HostedApp::take_semantics_changed`](crate::host::HostedApp::take_semantics_changed).
    ///
    /// [`SemanticLive::Off`]: crate::automation::SemanticLive::Off
    pub fn announce(&mut self, message: impl Into<String>, live: crate::automation::SemanticLive) {
        let next = (live != crate::automation::SemanticLive::Off).then(|| (message.into(), live));
        let mut current = self.env.announcement.borrow_mut();
        if *current != next {
            *current = next;
            self.env.announcement_changed.set(true);
        }
    }

    /// Write cells whose background is `color` as the host terminal's default background.
    ///
    /// Pass the host's own background (from [`Context::host_terminal_colors`]) to let a
    /// translucent terminal show through wherever the UI paints that color, as it does for an
    /// unstyled cell. Cells keep their concrete color for blending and capture; only the bytes
    /// sent to the host change. Regions under a pulsing background
    /// [`EffectScope`](crate::widgets::EffectScope) keep the concrete color for the duration of
    /// the pulse so the trough frame does not snap translucent between tinted frames. `None`
    /// turns this off.
    ///
    /// Set the initial value in [`Component::init`] and refresh it in
    /// [`Component::on_host_theme_changed`] to track the host background. Changing the value
    /// redraws every cell in the next frame.
    pub fn set_host_default_background(&mut self, color: Option<Color>) {
        self.env
            .host_default_background
            .set(color.filter(|color| !color.is_sentinel()));
    }

    pub(crate) fn host_default_background(&self) -> Option<Color> {
        self.env.host_default_background.get()
    }

    /// Flash the active copy-feedback style on [`NodeId`] `node_id`.
    ///
    /// The flash uses the duration and style from [`ClipboardConfig`](crate::ClipboardConfig).
    /// The request is delivered to the runner at the next animation boundary, so this method is
    /// safe to call from a component update without mutating renderer-owned state directly. The
    /// target is captured when this method is called; later focus changes cannot redirect it. The
    /// request is ignored if the node is no longer valid or copy feedback is disabled with a zero
    /// duration.
    pub fn flash_copy_feedback(&mut self, node_id: NodeId) {
        self.env.request_copy_feedback(node_id, None);
    }

    /// Flash the copy-feedback style over an explicit grid `range` on `node_id`.
    ///
    /// [`Context::flash_copy_feedback`] paints whatever the node currently has selected, so a
    /// caller that copies and immediately leaves its selection mode has to keep the selection
    /// alive purely so the flash has something to draw. Passing the copied range instead lets
    /// the selection be cleared straight away. When the runner drains the request, it captures
    /// the terminal rows covered by the range and paints that snapshot for the flash's duration,
    /// independently of later selection or terminal-content changes.
    ///
    /// Columns are display columns, matching the terminal renderer. Only widgets that render a
    /// grid selection honor the range; elsewhere this behaves like
    /// [`Context::flash_copy_feedback`].
    pub fn flash_copy_feedback_range(&mut self, node_id: NodeId, range: GridSelection) {
        self.env.request_copy_feedback(node_id, Some(range));
    }

    /// Lazily replace the host-application metric rows shown in the DevTools `App` tab.
    ///
    /// The factory is invoked only when the `devtools` feature is enabled. Its
    /// input order is preserved, and returning an empty iterator clears all
    /// application rows. This stores only the supplied values; it never invokes
    /// host callbacks while DevTools renders.
    ///
    /// Publishing never schedules an app frame. Rows that differ from the
    /// previous ones reach an open `App` tab on DevTools' next panel refresh,
    /// which rebuilds only the panel. Publish initial values from `init()`
    /// and publish new values from `update()`.
    ///
    /// Without the `devtools` feature this is a no-op, so the same application
    /// code continues to compile without constructing or formatting metrics.
    pub fn set_devtools_metrics<F, I>(&mut self, metrics: F)
    where
        F: FnOnce() -> I,
        I: IntoIterator<Item = crate::DevToolsMetric>,
    {
        #[cfg(feature = "devtools")]
        {
            self.env
                .devtools_metrics
                .replace(metrics().into_iter().collect());
        }
        #[cfg(not(feature = "devtools"))]
        {
            let _ = metrics;
        }
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn devtools_metrics(
        &self,
    ) -> std::rc::Rc<crate::core::runtime_env::DevToolsMetrics> {
        std::rc::Rc::clone(&self.env.devtools_metrics)
    }

    /// Return whether the built-in DevTools panel is currently visible.
    ///
    /// This reports the runner-synchronized state after panel key handling and
    /// queued visibility requests have been applied. It returns `false` when
    /// the `devtools` feature is disabled.
    pub fn devtools_visible(&self) -> bool {
        #[cfg(feature = "devtools")]
        {
            self.env.devtools_metrics.is_visible()
        }
        #[cfg(not(feature = "devtools"))]
        {
            false
        }
    }

    /// Request that the built-in devtools panel becomes visible.
    pub fn show_devtools(&mut self) {
        *self.env.devtools_request.borrow_mut() = Some(DevToolsRequest::Show);
    }

    /// Request that the built-in devtools panel becomes hidden.
    pub fn hide_devtools(&mut self) {
        *self.env.devtools_request.borrow_mut() = Some(DevToolsRequest::Hide);
    }

    /// Request that the built-in devtools panel toggles visibility.
    pub fn toggle_devtools(&mut self) {
        *self.env.devtools_request.borrow_mut() = Some(DevToolsRequest::Toggle);
    }

    pub(crate) fn take_focus_request(&self) -> Option<FocusRequest> {
        self.env.focus_request.borrow_mut().take()
    }

    pub(crate) fn take_full_repaint_request(&self) -> bool {
        self.env.full_repaint.replace(false)
    }

    pub(crate) fn take_copy_feedback_requests(&self) -> Vec<CopyFeedbackRequest> {
        self.env.take_copy_feedback_requests()
    }

    pub(crate) fn take_devtools_request(&self) -> Option<DevToolsRequest> {
        self.env.devtools_request.borrow_mut().take()
    }

    pub(crate) fn take_title_request(&self) -> Option<String> {
        self.env.title_request.borrow_mut().take()
    }

    /// Queue a UI snapshot write to `path` after the next render.
    ///
    /// Uses JSON when `path` ends with `.json` and the `ui-snapshot-json` feature is
    /// enabled, or PNG when `path` ends with `.png` and the `ui-snapshot-png` feature
    /// is enabled; otherwise writes markdown.
    ///
    /// A pending request replaces any earlier one (last writer wins). Triggers a full
    /// repaint so idle apps still deliver the snapshot.
    pub fn request_ui_snapshot_to(&mut self, path: impl AsRef<std::path::Path>) {
        let path = path.as_ref().to_path_buf();
        let format = crate::ui_snapshot::UiSnapshotFileFormat::from_path(&path);
        self.env.pending_ui_snapshot.borrow_mut().request =
            Some(crate::ui_snapshot::UiSnapshotRequest::Write { path, format });
        self.request_full_repaint();
    }

    /// Queue delivery of a UI snapshot into `slot` after the next render.
    ///
    /// A pending request replaces any earlier one (last writer wins). Triggers a full
    /// repaint so idle apps still deliver the snapshot.
    pub fn request_ui_snapshot_to_slot(&mut self, slot: &crate::ui_snapshot::UiSnapshotSlot) {
        self.env.pending_ui_snapshot.borrow_mut().request = Some(
            crate::ui_snapshot::UiSnapshotRequest::Deliver(slot.shared()),
        );
        self.request_full_repaint();
    }

    /// Call `callback` with a UI snapshot of the next painted frame.
    ///
    /// Unlike [`Self::request_ui_snapshot_to`] and [`Self::request_ui_snapshot_to_slot`],
    /// callbacks accumulate instead of replacing each other: every callback registered before
    /// the next paint receives that paint's snapshot. Independent callers can therefore each
    /// ask for the screen without coordinating. Triggers a full repaint so idle apps still
    /// deliver the snapshot.
    ///
    /// The callback runs after the frame is drawn, outside `update()`. Route it back into the
    /// component with a [`Link`] callback; the runner processes that message without waiting
    /// for further input:
    ///
    /// ```ignore
    /// ctx.request_ui_snapshot(ctx.link().callback(Msg::Captured));
    /// ```
    pub fn request_ui_snapshot(&mut self, callback: Callback<crate::ui_snapshot::UiSnapshot>) {
        self.env
            .pending_ui_snapshot
            .borrow_mut()
            .callbacks
            .push(callback);
        self.request_full_repaint();
    }

    /// Call `callback` with every frame the runtime paints until the returned subscription is
    /// dropped.
    ///
    /// Passive, unlike [`Self::request_ui_snapshot`]: subscribing does not request a render, and
    /// the callback runs only after a paint the app caused anyway. An idle app therefore delivers
    /// nothing, and consecutive frames may be identical, since a paint can change nothing visible.
    /// The frame is drawn again off-screen from the paint's own render state (cursor blink,
    /// effect phase, contrast, selections, copy feedback, drag previews), so it matches what the
    /// terminal received. Every subscriber of one paint receives the same shared
    /// [`crate::CapturedFrame`]; with no subscriber the runtime captures and allocates nothing.
    ///
    /// Each delivered paint costs one headless render of the tree, so throttle on the receiving
    /// side if you keep only some frames. The frame carries no semantic widget tree; ask for one
    /// with [`Self::request_ui_snapshot`] when needed.
    ///
    /// The callback runs after the frame is drawn, outside `update()`. A [`Link`] callback's
    /// message is processed without waiting for further input. Return [`Update::none`] from the
    /// handler unless the view really changed, or every frame will paint the next one:
    ///
    /// ```ignore
    /// state.painted = Some(ctx.observe_painted_frames(ctx.link().callback(Msg::Painted)));
    /// ```
    ///
    /// Served by the native runner and [`crate::TestBackend`].
    pub fn observe_painted_frames(
        &mut self,
        callback: Callback<crate::capture::PaintedFrame>,
    ) -> crate::capture::PaintSubscription {
        self.env.paint_observers.subscribe(callback)
    }

    /// Observe application terminal tokens only after a successful, undiscarded host frame.
    /// Reports are batched per frame. Parsing, software captures and recordings do not acknowledge
    /// tokens. Dropping the subscription unsubscribes; subscribing does not request a frame.
    #[cfg(feature = "terminal")]
    pub fn observe_terminal_presentations(
        &mut self,
        callback: Callback<Vec<crate::widgets::PresentedTerminal>>,
    ) -> crate::widgets::TerminalPresentationSubscription {
        self.env.terminal_presentation_observers.subscribe(callback)
    }

    pub(crate) fn take_pending_ui_snapshot(&self) -> crate::ui_snapshot::PendingUiSnapshot {
        std::mem::take(&mut *self.env.pending_ui_snapshot.borrow_mut())
    }

    pub(crate) fn should_quit(&self) -> bool {
        self.env.quit.get()
    }
}

#[cfg(test)]
mod tests;
