//! Shared runtime environment passed to every component.

use rustc_hash::FxHashMap;
use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;
use web_time::Instant;

use smallvec::SmallVec;

use crate::animation::AnimationRegistry;
use crate::app::context::SurfaceMode;
use crate::app::input::command_registry::CommandRegistry;
use crate::app::input::keymap::FrameworkKeymap;
use crate::automation::ClockMode;
use crate::callback::ScopeId;
use crate::clipboard::{ClipboardConfig, ClipboardService};
use crate::core::component::{FocusContext, HoverContext, ScrollContext};
use crate::core::element::Element;
use crate::core::element::Key;
use crate::core::node::NodeId;
use crate::host::PixelSize;
use crate::runtime::FocusRequest;
use crate::style::{HostTerminalColors, Rect, RichText, TerminalCursorStyle, Theme};
use crate::utils::GridSelection;

/// A change to the app-wide theme requested by a component.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ThemeRequest {
    /// Use this theme and stop following the host palette.
    Fixed(Box<Theme>),
    /// Follow the host terminal palette, as `App::system_theme()` does.
    System,
}

/// A queued copy-flash request: the target node and, optionally, an explicit range
/// to paint instead of the node's live selection.
pub(crate) type CopyFeedbackRequest = (NodeId, Option<GridSelection>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DevToolsRequest {
    Show,
    Hide,
    Toggle,
}

#[cfg(feature = "devtools")]
#[derive(Debug, Default, PartialEq)]
pub(crate) struct DevToolsMetrics {
    pub(crate) rows: RefCell<Vec<crate::app::DevToolsMetric>>,
    visible: Cell<bool>,
    /// Set when [`replace`](Self::replace) stores rows that differ from the ones it replaced.
    changed: Cell<bool>,
}

#[cfg(feature = "devtools")]
impl DevToolsMetrics {
    pub(crate) fn replace(&self, rows: Vec<crate::app::DevToolsMetric>) {
        let mut current = self.rows.borrow_mut();
        if *current != rows {
            *current = rows;
            self.changed.set(true);
        }
    }

    /// Whether the rows changed since the last call.
    pub(crate) fn take_changed(&self) -> bool {
        self.changed.replace(false)
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        self.visible.set(visible);
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible.get()
    }
}

#[derive(Clone)]
pub(crate) enum TranscriptEntry {
    Lines(Vec<RichText>),
    Element(Box<Element>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MemoDependencies {
    pub(crate) theme: bool,
    pub(crate) focus: bool,
    pub(crate) hover: bool,
    pub(crate) scroll: SmallVec<[ScrollDependency; 2]>,
    pub(crate) mouse_capture: bool,
    pub(crate) viewport: bool,
    pub(crate) transition: bool,
    pub(crate) host_terminal_colors: bool,
    pub(crate) host_cell: bool,
    pub(crate) contexts: SmallVec<[(TypeId, &'static str); 2]>,
}

impl MemoDependencies {
    fn note(&mut self, dependency: MemoDependency) {
        match dependency {
            MemoDependency::Theme => self.theme = true,
            MemoDependency::Context { type_id, name } => {
                if !self.contexts.iter().any(|(id, _)| *id == type_id) {
                    self.contexts.push((type_id, name));
                }
            }
            MemoDependency::Focus => self.focus = true,
            MemoDependency::Hover => self.hover = true,
            MemoDependency::Scroll(dependency) => {
                if !self.scroll.contains(&dependency) {
                    self.scroll.push(dependency);
                }
            }
            MemoDependency::MouseCapture => self.mouse_capture = true,
            MemoDependency::Viewport => self.viewport = true,
            MemoDependency::Transition => self.transition = true,
            MemoDependency::HostTerminalColors => self.host_terminal_colors = true,
            MemoDependency::HostCell => self.host_cell = true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MemoDependencySnapshot {
    pub(crate) dependencies: MemoDependencies,
    pub(crate) theme_generation: u64,
    pub(crate) focus_generation: u64,
    pub(crate) hover_generation: u64,
    pub(crate) scroll_generations: SmallVec<[(ScrollDependency, u64); 2]>,
    pub(crate) mouse_capture_generation: u64,
    pub(crate) transition_generation: u64,
    pub(crate) host_terminal_color_generation: u64,
    pub(crate) host_cell: Option<PixelSize>,
    pub(crate) viewport: Rect,
    pub(crate) context_generations: SmallVec<[(TypeId, &'static str, u64); 2]>,
}

impl MemoDependencySnapshot {
    /// Whether the view asked where focus is and was answered before focus reached `generation`.
    pub(crate) fn read_focus_before(&self, generation: u64) -> bool {
        self.dependencies.focus && self.focus_generation != generation
    }

    pub(crate) fn matches(&self, env: &RuntimeEnv, viewport: Rect) -> bool {
        let context_generations = env.context_generations.borrow();
        (!self.dependencies.theme || self.theme_generation == env.active_theme_generation.get())
            && (!self.dependencies.focus || self.focus_generation == env.focus.generation())
            && (!self.dependencies.hover || self.hover_generation == env.hover.generation())
            && self
                .scroll_generations
                .iter()
                .all(|(dependency, generation)| {
                    env.scroll.dependency_generation(dependency) == *generation
                })
            && (!self.dependencies.mouse_capture
                || self.mouse_capture_generation == env.mouse_capture_generation.get())
            && (!self.dependencies.viewport || self.viewport == viewport)
            && (!self.dependencies.transition
                || self.transition_generation == env.animations.generation())
            && (!self.dependencies.host_terminal_colors
                || self.host_terminal_color_generation == env.host_terminal_color_generation.get())
            && (!self.dependencies.host_cell || self.host_cell == env.host_cell.get())
            && self
                .context_generations
                .iter()
                .all(|(type_id, _name, generation)| {
                    context_generations.get(type_id).copied().unwrap_or(0) == *generation
                })
    }

    /// First dependency that fails the retain check (devtools diagnostics only).
    #[cfg(feature = "devtools")]
    pub(crate) fn first_mismatch(
        &self,
        env: &RuntimeEnv,
        viewport: Rect,
    ) -> Option<crate::core::nested::MemoDependencyKind> {
        use crate::core::nested::MemoDependencyKind;

        if self.dependencies.theme && self.theme_generation != env.active_theme_generation.get() {
            return Some(MemoDependencyKind::Theme);
        }
        if self.dependencies.focus && self.focus_generation != env.focus.generation() {
            return Some(MemoDependencyKind::Focus);
        }
        if self.dependencies.hover && self.hover_generation != env.hover.generation() {
            return Some(MemoDependencyKind::Hover);
        }
        if self
            .scroll_generations
            .iter()
            .any(|(dependency, generation)| {
                env.scroll.dependency_generation(dependency) != *generation
            })
        {
            return Some(MemoDependencyKind::Scroll);
        }
        if self.dependencies.mouse_capture
            && self.mouse_capture_generation != env.mouse_capture_generation.get()
        {
            return Some(MemoDependencyKind::MouseCapture);
        }
        if self.dependencies.viewport && self.viewport != viewport {
            return Some(MemoDependencyKind::Viewport);
        }
        if self.dependencies.transition && self.transition_generation != env.animations.generation()
        {
            return Some(MemoDependencyKind::Transition);
        }
        if self.dependencies.host_terminal_colors
            && self.host_terminal_color_generation != env.host_terminal_color_generation.get()
        {
            return Some(MemoDependencyKind::HostTerminalColors);
        }
        if self.dependencies.host_cell && self.host_cell != env.host_cell.get() {
            return Some(MemoDependencyKind::HostCell);
        }
        let context_generations = env.context_generations.borrow();
        for &(type_id, name, generation) in &self.context_generations {
            if context_generations.get(&type_id).copied().unwrap_or(0) != generation {
                return Some(MemoDependencyKind::Context(name));
            }
        }
        None
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MemoDependency {
    Theme,
    Context { type_id: TypeId, name: &'static str },
    Focus,
    Hover,
    Scroll(ScrollDependency),
    MouseCapture,
    Viewport,
    Transition,
    HostTerminalColors,
    HostCell,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScrollIdentity {
    pub(crate) scope: ScopeId,
    pub(crate) key: Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ScrollDependencyKind {
    Metrics,
    Scrollbars,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ScrollDependency {
    pub(crate) identity: ScrollIdentity,
    pub(crate) kind: ScrollDependencyKind,
}

/// Logical clock owned by one mounted runtime.
#[derive(Clone)]
pub(crate) struct SessionClock {
    inner: Arc<SessionClockInner>,
}

struct SessionClockInner {
    mode: ClockMode,
    origin: Instant,
    controlled_nanos: AtomicU64,
}

pub(crate) struct RuntimeActivity {
    tracked_commands: AtomicUsize,
    wake: Option<crate::callback::CommandWake>,
}

impl RuntimeActivity {
    pub(crate) fn new(wake: crate::callback::CommandWake) -> Self {
        Self {
            tracked_commands: AtomicUsize::new(0),
            wake: Some(wake),
        }
    }

    pub(crate) fn track(self: &Arc<Self>) -> RuntimeActivityGuard {
        self.tracked_commands.fetch_add(1, Ordering::AcqRel);
        RuntimeActivityGuard {
            activity: Arc::clone(self),
        }
    }

    pub(crate) fn tracked_commands(&self) -> usize {
        self.tracked_commands.load(Ordering::Acquire)
    }
}

pub(crate) struct RuntimeActivityGuard {
    activity: Arc<RuntimeActivity>,
}

impl Drop for RuntimeActivityGuard {
    fn drop(&mut self) {
        self.activity
            .tracked_commands
            .fetch_sub(1, Ordering::AcqRel);
        if let Some(wake) = &self.activity.wake {
            wake.notify();
        }
    }
}

impl Default for RuntimeActivity {
    fn default() -> Self {
        Self {
            tracked_commands: AtomicUsize::new(0),
            wake: None,
        }
    }
}

impl SessionClock {
    pub(crate) fn new(mode: ClockMode) -> Self {
        Self {
            inner: Arc::new(SessionClockInner {
                mode,
                origin: Instant::now(),
                controlled_nanos: AtomicU64::new(0),
            }),
        }
    }

    pub(crate) fn mode(&self) -> ClockMode {
        self.inner.mode
    }

    pub(crate) fn now(&self) -> Instant {
        self.inner
            .origin
            .checked_add(self.elapsed())
            .unwrap_or(self.inner.origin)
    }

    pub(crate) fn elapsed(&self) -> Duration {
        let controlled = Duration::from_nanos(self.inner.controlled_nanos.load(Ordering::Acquire));
        match self.inner.mode {
            ClockMode::Realtime => {
                controlled.max(Instant::now().saturating_duration_since(self.inner.origin))
            }
            ClockMode::Controlled => controlled,
        }
    }

    pub(crate) fn advance(&self, dt: Duration) {
        let nanos = u64::try_from(dt.as_nanos()).unwrap_or(u64::MAX);
        self.inner
            .controlled_nanos
            .update(Ordering::AcqRel, Ordering::Acquire, |current| {
                current.saturating_add(nanos)
            });
    }
}

/// Bundle of shared runtime handles cloned into every component context.
///
/// All `Rc`-wrapped fields are cheap to clone; `inline_mode` is `Copy`.
#[derive(Clone)]
pub(crate) struct RuntimeEnv {
    pub command_registry: CommandRegistry,
    pub quit: Rc<Cell<bool>>,
    pub focus: Rc<FocusContext>,
    pub hover: Rc<HoverContext>,
    pub scroll: Rc<ScrollContext>,
    pub animations: Rc<AnimationRegistry>,
    pub overlay_manager: Rc<RefCell<crate::overlay::OverlayManager>>,
    pub focus_request: Rc<RefCell<Option<FocusRequest>>>,
    pub mouse_capture: Rc<Cell<bool>>,
    pub pointer_mode: Rc<Cell<crate::PointerMode>>,
    pub modifier_key_reporting: Rc<Cell<bool>>,
    pub modifier_key_reporting_keeps_shift: Rc<Cell<bool>>,
    pub surface_mode: SurfaceMode,
    pub transcript_history: Rc<RefCell<Vec<TranscriptEntry>>>,
    pub pending_transcript_entries: Rc<RefCell<VecDeque<TranscriptEntry>>>,
    pub clipboard: Rc<ClipboardService>,
    pub clipboard_config: Rc<RefCell<ClipboardConfig>>,
    /// Set when a component changes clipboard policy and the runner must refresh derived state.
    pub clipboard_config_changed: Rc<Cell<bool>>,
    /// Pending replacement for the Rust [`FrameworkKeymap`] overlay.
    pub framework_keymap_request: Rc<RefCell<Option<FrameworkKeymap>>>,
    /// Pending change to the app-wide theme, from `Context::set_theme`.
    pub theme_request: Rc<RefCell<Option<ThemeRequest>>>,
    pub active_theme: Rc<RefCell<Theme>>,
    pub active_theme_generation: Rc<Cell<u64>>,
    /// Whether `active_theme` is overridden by an enclosing `ThemeProvider` rather than inheriting
    /// the app-wide theme.
    pub has_provider_theme: Rc<Cell<bool>>,
    pub effect_phase: Rc<Cell<u64>>,
    pub contexts: Rc<RefCell<FxHashMap<TypeId, Arc<dyn Any>>>>,
    pub context_generations: Rc<RefCell<FxHashMap<TypeId, u64>>>,
    pub host_terminal_colors: Rc<Cell<Option<HostTerminalColors>>>,
    /// Light or dark preference the host terminal reported (DEC mode 2031, `CSI ? 996 n`).
    pub host_color_scheme: Rc<Cell<Option<crate::style::ColorScheme>>>,
    pub host_terminal_color_generation: Rc<Cell<u64>>,
    pub host_terminal_color_refresh_requested: Rc<Cell<bool>>,
    pub host_terminal_color_refresh_enabled: bool,
    /// Host cursor style read by the startup probe, before any component initializes.
    pub host_cursor_style: Rc<Cell<Option<TerminalCursorStyle>>>,
    pub mouse_capture_generation: Rc<Cell<u64>>,
    pub memo_dependency_recorder: Rc<RefCell<Option<MemoDependencies>>>,
    /// When set, the next frame performs a full reconcile and draw (e.g. after an external
    /// program repainted the host terminal).
    pub full_repaint: Rc<Cell<bool>>,
    /// Pending request to change devtools visibility on the UI thread.
    pub devtools_request: Rc<RefCell<Option<DevToolsRequest>>>,
    /// Pending host terminal window title set through [`crate::Context::set_title`].
    pub title_request: Rc<RefCell<Option<String>>>,
    /// The app's current announcement, from [`crate::Context::announce`].
    pub announcement: Rc<RefCell<Option<(String, crate::automation::SemanticLive)>>>,
    /// The announcement changed since a host last took it; see
    /// [`crate::host::HostedApp::take_semantics_changed`].
    pub announcement_changed: Rc<Cell<bool>>,
    /// Background color written as the host's default background; see
    /// [`crate::Context::set_host_default_background`].
    pub host_default_background: Rc<Cell<Option<crate::style::Color>>>,
    /// Drag-and-drop commands queued for the host terminal; see [`crate::dnd::HostDragAndDrop`].
    pub host: Rc<crate::host::HostGate>,
    /// The host's cell size, when it has told.
    pub host_cell: Rc<Cell<Option<PixelSize>>>,
    pub host_surface_limit: Rc<Cell<usize>>,
    pub host_drag_and_drop: Rc<crate::dnd::host::HostChannel>,
    /// Set while the app runs in a native terminal, the only host that writes OSC 7577 reports.
    /// Elsewhere [`crate::Context::set_program_resume`] does nothing.
    pub program_resume_host: Rc<Cell<bool>>,
    /// Host-application metric rows shown by the DevTools App tab.
    #[cfg(feature = "devtools")]
    pub devtools_metrics: Rc<DevToolsMetrics>,
    /// Pending UI snapshot export/delivery after the next render.
    pub pending_ui_snapshot: Rc<RefCell<crate::ui_snapshot::PendingUiSnapshot>>,
    /// Subscribers to every normally painted frame.
    pub paint_observers: Rc<crate::capture::PaintObservers>,
    #[cfg(feature = "terminal-core")]
    pub terminal_presentation_observers: Rc<crate::widgets::presentation::PresentationObservers>,
    /// Pending requests to flash copy feedback on specific nodes.
    pub copy_feedback_request: Rc<RefCell<Vec<CopyFeedbackRequest>>>,
    /// When the currently pending multi-step command chord started, or `None` when no chord is
    /// pending. Carrying the instant rather than a flag is what lets an app defer chord chrome
    /// (a which-key panel, a hint bar) until the chord has been held for a while, instead of
    /// flashing it on every chord the user completes from muscle memory.
    pub command_chord_pending_since: Rc<std::cell::Cell<Option<Instant>>>,
    /// The keys of the pending command chord accepted so far, or `None` when none is pending.
    pub command_chord_prefix: Rc<RefCell<Option<crate::input::KeyBinding>>>,
    /// How long a chord must stay pending before [`Context::command_chord_revealed`] reports it.
    /// Zero (the default) reveals immediately.
    pub command_chord_reveal_delay: Rc<std::cell::Cell<Duration>>,
    /// The app asked to end the pending command chord; the runner does so after the update.
    pub command_chord_cancel: Rc<std::cell::Cell<bool>>,
    /// When a delayed [`crate::widgets::Tooltip`] last closed in each warm-up group (`None` is the
    /// default group), so the next one in that group can skip its delay.
    pub tooltip_closed_at: Rc<RefCell<FxHashMap<Option<Arc<str>>, Instant>>>,
    /// Tooltips still fading out, each reached through a callback that ends its fade. A tooltip
    /// that opens ends them all, so tooltips never fade over one another.
    pub tooltip_fading: Rc<RefCell<Vec<crate::callback::Callback<()>>>>,
    /// Which tooltip last opened, and when. Another tooltip that starts fading out right after is
    /// being swapped out, whichever of the two rendered first, so it disappears at once.
    pub tooltip_opened_at: Rc<Cell<Option<(usize, Instant)>>>,
    /// The trail drawn behind the host caret when it jumps, from [`crate::App::cursor_trail`] and
    /// [`crate::Context::set_cursor_trail`]. `None` draws none.
    pub cursor_trail: Rc<Cell<Option<crate::app::CursorTrail>>>,
    /// Set by [`crate::Context::skip_cursor_trail`] until the runner hands it to the trail, which
    /// then draws none for the caret's next move.
    pub cursor_trail_skip: Rc<Cell<bool>>,
    /// App-wide discrete and precision scroll multipliers, initialized from
    /// [`crate::App::scroll_multiplier`] / [`crate::App::scroll_wheel_multiplier`] and
    /// adjustable at runtime through [`crate::Context::set_scroll_multiplier`] /
    /// [`crate::Context::set_scroll_wheel_multiplier`].
    pub scroll_multiplier: Rc<Cell<crate::app::ScrollMultiplier>>,
    /// Session-owned logical clock.
    pub(crate) clock: SessionClock,
    /// Background commands submitted by this runtime and not yet completed.
    pub(crate) activity: Arc<RuntimeActivity>,
    /// Last pointer in terminal content coordinates, shared with the runner's mouse state.
    ///
    /// Updated on motion even when the event is forwarded to a tracking terminal, so an app can
    /// place something at the pointer from a key binding without having seen a move callback.
    pub last_mouse: Rc<Cell<Option<(u16, u16)>>>,
    /// Identity of the runtime this env belongs to.
    ///
    /// Carried here because the delayed-task queue is process-wide while runtimes are not, so a clock
    /// advance has to name whose timers it may fire. Copied into every clone, which all describe the
    /// same runtime.
    pub runtime_id: crate::core::component::RuntimeId,
}

impl RuntimeEnv {
    /// Record the pending command chord's keys so far, stamping the start instant when a chord
    /// starts. `None` means no chord is pending; `started` says the chord was started by the
    /// key just dispatched, even when it replaced another chord in the same dispatch.
    ///
    /// Returns whether the state changed, which is what tells the caller that chord chrome needs a
    /// redraw: entering, leaving or restarting a chord, or advancing it by a step. Advancing keeps
    /// the original instant, so a chord that runs through several steps is timed from the first
    /// one.
    pub(crate) fn set_command_chord(
        &self,
        prefix: Option<crate::input::KeyBinding>,
        started: bool,
    ) -> bool {
        let pending = prefix.is_some();
        let prefix_changed = *self.command_chord_prefix.borrow() != prefix;
        if prefix_changed {
            self.command_chord_prefix.replace(prefix);
        }
        let was_pending = self.command_chord_pending_since.get().is_some();
        if was_pending == pending && !(pending && started) {
            return prefix_changed;
        }
        self.command_chord_pending_since
            .set(pending.then(|| self.now()));
        true
    }

    /// Current time as seen by the runtime, including any virtual-clock offset.
    ///
    /// Live apps keep the offset at zero, so this is wall-clock time. Headless capture and
    /// [`TestBackend::advance`](crate::TestBackend::advance) shift it forward so delays can
    /// elapse without sleeping.
    pub(crate) fn now(&self) -> Instant {
        self.clock.now()
    }

    /// Elapsed time since `start`, honouring the virtual-clock offset.
    pub(crate) fn elapsed(&self, start: Instant) -> Duration {
        self.now().saturating_duration_since(start)
    }

    /// Shift the virtual clock forward by `dt`.
    ///
    /// This also brings [`Link::command_after`](crate::Link::command_after) timers forward by the same amount,
    /// running whatever becomes due. A clock that moved without firing the timers hung off it left a
    /// gap no caller could close: the deferred command is framework-owned, so an application could
    /// not settle it itself, and the harness had no wall clock for it to wait on. Deferred tasks run
    /// inline here, so the messages they send are queued before this returns.
    pub(crate) fn advance_clock(&self, dt: Duration) {
        self.clock.advance(dt);
        crate::core::component::advance_deferred_commands(self.now(), self.runtime_id);
    }

    /// How long until a pending chord becomes revealed, or `None` when nothing is pending or it is
    /// revealed already. The event loop uses this to schedule the frame that draws the reveal.
    pub(crate) fn command_chord_reveal_due_in(&self) -> Option<Duration> {
        let since = self.command_chord_pending_since.get()?;
        self.command_chord_reveal_delay
            .get()
            .checked_sub(self.elapsed(since))
            .filter(|remaining| !remaining.is_zero())
    }

    pub(crate) fn set_effect_phase(&self, phase: u64) {
        self.effect_phase.set(phase);
    }

    pub(crate) fn note_memo_dependency(&self, dependency: MemoDependency) {
        if let Some(recorder) = self.memo_dependency_recorder.borrow_mut().as_mut() {
            recorder.note(dependency);
        }
    }

    pub(crate) fn begin_memo_dependency_capture(&self) {
        *self.memo_dependency_recorder.borrow_mut() = Some(MemoDependencies::default());
    }

    pub(crate) fn finish_memo_dependency_capture(&self, viewport: Rect) -> MemoDependencySnapshot {
        let dependencies = self
            .memo_dependency_recorder
            .borrow_mut()
            .take()
            .unwrap_or_default();
        let context_generations_map = self.context_generations.borrow();
        let mut context_generations = SmallVec::new();
        for &(type_id, name) in &dependencies.contexts {
            context_generations.push((
                type_id,
                name,
                context_generations_map.get(&type_id).copied().unwrap_or(0),
            ));
        }
        let scroll_generations = dependencies
            .scroll
            .iter()
            .cloned()
            .map(|dependency| {
                let generation = self.scroll.dependency_generation(&dependency);
                (dependency, generation)
            })
            .collect();

        MemoDependencySnapshot {
            dependencies,
            theme_generation: self.active_theme_generation.get(),
            focus_generation: self.focus.generation(),
            hover_generation: self.hover.generation(),
            scroll_generations,
            mouse_capture_generation: self.mouse_capture_generation.get(),
            transition_generation: self.animations.generation(),
            host_terminal_color_generation: self.host_terminal_color_generation.get(),
            host_cell: self.host_cell.get(),
            viewport,
            context_generations,
        }
    }

    pub(crate) fn host_terminal_colors(&self) -> Option<HostTerminalColors> {
        self.note_memo_dependency(MemoDependency::HostTerminalColors);
        self.host_terminal_colors.get()
    }

    /// Whether something was asked for that the next frame carries.
    pub(crate) fn asks_for_a_frame(&self) -> bool {
        self.full_repaint.get()
            || self.title_request.borrow().is_some()
            || self.focus_request.borrow().is_some()
            || self.devtools_request.borrow().is_some()
    }

    pub(crate) fn host_cell(&self) -> Option<PixelSize> {
        self.note_memo_dependency(MemoDependency::HostCell);
        self.host_cell.get()
    }

    pub(crate) fn host_cursor_style(&self) -> Option<TerminalCursorStyle> {
        self.host_cursor_style.get()
    }

    pub(crate) fn host_terminal_color_generation(&self) -> u64 {
        self.note_memo_dependency(MemoDependency::HostTerminalColors);
        self.host_terminal_color_generation.get()
    }

    pub(crate) fn request_host_terminal_color_refresh(&self) {
        if self.host_terminal_color_refresh_enabled {
            self.host_terminal_color_refresh_requested.set(true);
        }
    }

    pub(crate) fn request_copy_feedback(&self, node_id: NodeId, range: Option<GridSelection>) {
        self.copy_feedback_request
            .borrow_mut()
            .push((node_id, range));
    }

    pub(crate) fn take_copy_feedback_requests(&self) -> Vec<CopyFeedbackRequest> {
        std::mem::take(&mut *self.copy_feedback_request.borrow_mut())
    }

    pub(crate) fn take_theme_request(&self) -> Option<ThemeRequest> {
        self.theme_request.borrow_mut().take()
    }

    pub(crate) fn take_framework_keymap_request(&self) -> Option<FrameworkKeymap> {
        self.framework_keymap_request.borrow_mut().take()
    }

    pub(crate) fn take_host_terminal_color_refresh_request(&self) -> bool {
        self.host_terminal_color_refresh_requested.replace(false)
    }

    pub(crate) fn host_color_scheme(&self) -> Option<crate::style::ColorScheme> {
        self.note_memo_dependency(MemoDependency::HostTerminalColors);
        self.host_color_scheme.get()
    }

    /// Record the host's reported color scheme; a change advances the host color generation.
    pub(crate) fn set_host_color_scheme(&self, scheme: crate::style::ColorScheme) -> bool {
        if self.host_color_scheme.get() == Some(scheme) {
            return false;
        }
        self.host_color_scheme.set(Some(scheme));
        self.advance_host_terminal_color_generation();
        true
    }

    pub(crate) fn set_host_terminal_colors(&self, colors: Option<HostTerminalColors>) -> bool {
        if self.host_terminal_colors.get() == colors {
            return false;
        }

        self.host_terminal_colors.set(colors);
        self.advance_host_terminal_color_generation();
        true
    }

    fn advance_host_terminal_color_generation(&self) {
        self.host_terminal_color_generation.set(
            self.host_terminal_color_generation
                .get()
                .wrapping_add(1)
                .max(1),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{ClockMode, Duration, SessionClock};

    #[test]
    fn controlled_clock_saturates_without_wrapping() {
        let clock = SessionClock::new(ClockMode::Controlled);
        clock.advance(Duration::from_nanos(u64::MAX - 1));
        clock.advance(Duration::from_nanos(2));
        assert_eq!(clock.elapsed(), Duration::from_nanos(u64::MAX));
        clock.advance(Duration::MAX);
        assert_eq!(clock.elapsed(), Duration::from_nanos(u64::MAX));
    }

    #[test]
    fn controlled_clock_preserves_concurrent_advances() {
        let clock = SessionClock::new(ClockMode::Controlled);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let clock = &clock;
                scope.spawn(move || {
                    for _ in 0..1_000 {
                        clock.advance(Duration::from_nanos(1));
                    }
                });
            }
        });
        assert_eq!(clock.elapsed(), Duration::from_nanos(4_000));
    }
}
