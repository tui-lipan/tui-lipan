use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::Cell;
#[cfg(feature = "devtools")]
use std::cell::RefCell;
#[cfg(feature = "devtools")]
use std::collections::VecDeque;
use std::io::Write;
use std::ops::Range;
use std::rc::Rc;
#[cfg(feature = "devtools")]
use std::sync::Mutex;
#[cfg(feature = "image")]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
#[cfg(feature = "devtools")]
use std::time::SystemTime;
use web_time::Instant;

use crate::Result;
use crate::backend::ratatui_backend::TerminalGuard;
use crate::backend::ratatui_backend::render::JoinIndex;
#[cfg(feature = "image")]
use crate::backend::ratatui_backend::renderers::image::image_protocol_ready_epoch;
#[cfg(not(unix))]
use crate::backend::ratatui_backend::terminal_handoff::stdin_reader_is_paused;
use crate::backend::ratatui_backend::terminal_handoff::take_handoff_full_repaint_request;
use crate::callback::{Callback, ScopeId};
#[cfg(not(feature = "clipboard"))]
use crate::clipboard::NoOpClipboardProvider;
#[cfg(feature = "clipboard")]
use crate::clipboard::SystemClipboardProvider;
use crate::clipboard::{ClipboardConfig, ClipboardProvider, ClipboardService};
use crate::core::component::{Component, Context};
use crate::core::element::Element;
use crate::core::event::KeyMods;
use crate::core::event::{KeyCode, MouseEvent, MouseKind};
use crate::core::nested::ComponentEvent;
use crate::core::node::NodeId;
use crate::runtime::{RuntimeCore, RuntimeCoreConfig};
use crate::style::{HostTerminalColors, Rect, Theme, query_host_colors};
use crate::widgets::SpinnerSpeed;
use crossterm::event::Event as CEvent;
use crossterm::{cursor::MoveTo, execute, style::Print};
use ratatui::Terminal as RatatuiTerminal;

#[cfg(feature = "devtools")]
use crate::app::context::DevToolsConfig;
use crate::app::context::{App, ContrastPolicy, SurfaceMode, TextAreaNewlineBinding};
use crate::app::input::command_registry::CommandEntry;
#[cfg(feature = "terminal")]
use crate::app::input::convert::{key_modifier_state, modifier_key_state};
use crate::app::input::convert::{to_key_event, to_mouse_event};
use crate::app::input::focus;
use crate::app::input::keyboard;
use crate::app::input::keymap::{Action, Keymap, KeymapConfig, KeymapRuntime};
use crate::app::input::runtime_dispatch::{
    FrameworkSideEffect, RuntimeKeyDispatchConfig, RuntimeKeyDispatchState,
};

mod animation;
mod animation_ticker;
mod control;
mod drag;
pub(crate) mod events;
mod exit_view;
mod focus_events;
mod frame_clock;
#[cfg(feature = "terminal-images")]
mod graphics_plan;
mod headless_record;
mod headless_snapshot;
#[cfg(unix)]
pub(crate) mod input_coordinator;
mod key_dispatch;
mod messages;
mod mouse_clicks;
mod overlay;
mod render_service;
mod scroll_optimize;
mod surface_driver;
mod terminal;
mod terminal_service;

pub(crate) use crate::app::interaction_state::{
    ActiveDrag, AnimationState, DirtyLevel, DirtyTracker, DragState, FocusState,
    MouseTrackingState, ViewportMetrics, WidgetState,
};
use surface_driver::SurfaceDriver;
pub(crate) use terminal::TerminalManager;

#[derive(Clone, Debug, PartialEq, Eq)]
enum RunnerEvent {
    Terminal(CEvent),
    /// A pointer event the host reported in pixels: the cell it landed in, plus where inside that
    /// cell it was. Only the latter distinguishes it from [`Self::Terminal`], and only a terminal
    /// widget forwarding to a child that asked for pixels has any use for it.
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    Pointer {
        event: CEvent,
        sub_cell: (u16, u16),
    },
    /// Wakeup for a queued live-control request.
    Control,
    /// A background command queued a message or finished.
    Command,
    #[cfg(feature = "terminal")]
    TerminalMutation,
    /// The input reader resumed after an external handoff, or the host asked for a re-probe.
    HostTerminalColorRefreshRequested,
    /// The host reported its light or dark preference (DEC mode 2031).
    HostColorScheme(crate::style::ColorScheme),
    /// A live color query completed inside the persistent input worker.
    HostTerminalColors(HostTerminalColors),
    /// A drag-and-drop event from the host terminal.
    #[cfg(unix)]
    HostDragAndDrop(crate::dnd::TaggedEvent),
    /// The host terminal has gone away. Input has stopped; see [`HOST_HANG_UP_GRACE`].
    #[cfg(unix)]
    HostHungUp,
    InputError(String),
}

type ExitViewFn<C> = dyn Fn(&C, &Context<C>) -> Element;

const HOST_COLOR_REFRESH_QUIET_WINDOW: Duration = Duration::from_millis(50);
/// How often the run loop checks the host size for a resize whose event never arrived. A fallback,
/// so it may lag a little; the host's own resize notification remains the prompt path.
const SIZE_POLL_INTERVAL: Duration = Duration::from_millis(100);
/// How long queued keyboard input may hold back a frame. A burst (an unbracketed paste,
/// key repeat, scripted input) shows once at its end; a stream that never empties the
/// queue still presents at least this often.
const INPUT_BATCH_BUDGET: Duration = Duration::from_millis(8);
const HEADLESS_AUTOMATION_ENV: &str = "TUI_LIPAN_AUTOMATION_HEADLESS";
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

fn automation_error_code(error: &crate::automation::AutomationError) -> &'static str {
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

#[allow(deprecated)]
fn invalidate_previous_frame<B: ratatui::backend::Backend>(terminal: &mut RatatuiTerminal<B>) {
    terminal.swap_buffers();
    for cell in &mut terminal.current_buffer_mut().content {
        // `skip` participates in equality but suppresses output only on the
        // next/current buffer. Setting it on the previous buffer therefore
        // guarantees every drawable cell in the next frame differs.
        cell.skip = true;
    }
    terminal.swap_buffers();
}

fn invalidate_previous_frame_mask<B: ratatui::backend::Backend>(
    terminal: &mut RatatuiTerminal<B>,
    previous: &crate::backend::ratatui_backend::SolidBackgroundMask,
    next: &crate::backend::ratatui_backend::SolidBackgroundMask,
) {
    terminal.swap_buffers();
    crate::backend::ratatui_backend::SolidBackgroundMask::invalidate_changed_cells(
        previous,
        next,
        terminal.current_buffer_mut(),
    );
    terminal.swap_buffers();
}

pub(super) fn spinner_frame_for_speed(frame: usize, speed: SpinnerSpeed) -> usize {
    const TICK_MS: usize = 50;

    match speed {
        SpinnerSpeed::Fast => frame,
        SpinnerSpeed::Normal => frame / 2,
        SpinnerSpeed::Slow => frame / 4,
        SpinnerSpeed::Custom { frame_ms } => {
            let frame_ms = usize::from(frame_ms).max(1);
            frame.saturating_mul(TICK_MS) / frame_ms
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FrameworkCommandAction {
    Quit,
    #[cfg(feature = "devtools")]
    ToggleDevtools,
    FocusNext,
    FocusPrev,
    DismissOverlay,
}

fn framework_command_handler(
    queue: Rc<std::cell::RefCell<Vec<FrameworkCommandAction>>>,
    action: FrameworkCommandAction,
) -> Callback<()> {
    Callback::new(move |_| {
        queue.borrow_mut().push(action);
    })
}

#[derive(Clone, Debug)]
pub(crate) struct ScrollFrameSnapshot {
    pub(crate) node_id: NodeId,
    pub(crate) scroll_offset: u16,
    pub(crate) content_height: u16,
    pub(crate) content_hash: Option<u64>,
    pub(crate) viewport_height: u16,
    pub(crate) scroll_rows: Range<u16>,
    pub(crate) scrollbar_rect: Option<Rect>,
    pub(crate) show_scroll_indicators: bool,
}

fn active_drag_dirty_level(drag: &ActiveDrag) -> Option<DirtyLevel> {
    match drag {
        ActiveDrag::Scrollbar(drag) if drag.paint_only => Some(DirtyLevel::PaintOnly),
        ActiveDrag::Scrollbar(_) | ActiveDrag::Splitter(_) => Some(DirtyLevel::LayoutOnly),
        ActiveDrag::DragDrop(_) => Some(DirtyLevel::PaintOnly),
        ActiveDrag::TextArea(_)
        | ActiveDrag::DocumentView(_)
        | ActiveDrag::Input(_)
        | ActiveDrag::HexArea(_) => Some(DirtyLevel::PaintOnly),
        #[cfg(feature = "terminal")]
        ActiveDrag::Terminal(_) => Some(DirtyLevel::PaintOnly),
        _ => None,
    }
}

fn effective_active_drag_dirty_level(drag: &DragState) -> Option<DirtyLevel> {
    let base = active_drag_dirty_level(&drag.active);
    if drag.autoscroll_layout_dirty {
        Some(DirtyLevel::LayoutOnly)
    } else {
        base
    }
}

fn mouse_dispatch_dirty_level(
    kind: MouseKind,
    before: Option<DirtyLevel>,
    after: Option<DirtyLevel>,
    hover_level: DirtyLevel,
) -> DirtyLevel {
    if matches!(kind, MouseKind::Moved) {
        // Motion costs exactly what the hover change costs; see `motion_hover_dirty_level`.
        return hover_level;
    }

    after
        .or({
            if matches!(kind, MouseKind::Up(_)) {
                before
            } else {
                None
            }
        })
        // Mouse-down can change focus, and component views/layout policies may
        // depend on focus (for example accordion panels and hint bars).
        .unwrap_or(if matches!(kind, MouseKind::Down(_)) {
            DirtyLevel::Full
        } else {
            DirtyLevel::PaintOnly
        })
}

/// When a frame of continuous pointer input should draw instead of now, or `None` to draw now.
///
/// A fast wheel or drag reports hundreds of times a second, and each report used to cost a whole
/// frame - several times what any display can show. Only a paint-only frame from a pass that
/// handled nothing but motion, drags, and the wheel is held back, and only until one frame
/// interval after the last paint of any kind: a report that finds the last frame at least that old
/// draws at once, and the rest draw together in the next frame-rate slot. The deadline is fixed by
/// the last paint, so sustained input cannot push it back. Keys, clicks, releases, and anything
/// needing layout or a rebuild always draw immediately.
#[cfg(test)]
fn paced_pointer_frame_due(
    level: DirtyLevel,
    pointer_motion_only: bool,
    last_paint_at: Option<Instant>,
    frame_interval: Duration,
    now: Instant,
) -> Option<Instant> {
    #[cfg(feature = "terminal")]
    let paint_only = matches!(
        level,
        DirtyLevel::PaintOnly
            | DirtyLevel::DamagePaintOnly
            | DirtyLevel::TerminalPaintOnly
            | DirtyLevel::TerminalGraphicsOnly
    );
    #[cfg(not(feature = "terminal"))]
    let paint_only = matches!(level, DirtyLevel::PaintOnly | DirtyLevel::DamagePaintOnly);
    if !pointer_motion_only || !paint_only {
        return None;
    }
    let due = last_paint_at? + frame_interval;
    (now < due).then_some(due)
}

fn apply_dirty_level(dirty: &mut DirtyTracker, level: DirtyLevel) {
    match level {
        DirtyLevel::None => {}
        DirtyLevel::PaintOnly => dirty.mark_paint(),
        DirtyLevel::DamagePaintOnly => dirty.mark_damage_paint(),
        #[cfg(feature = "terminal")]
        DirtyLevel::TerminalGraphicsOnly => dirty.mark_terminal_graphics(),
        #[cfg(feature = "terminal")]
        DirtyLevel::TerminalPaintOnly => dirty.mark_terminal_paint(),
        DirtyLevel::LayoutOnly => dirty.mark_layout(),
        DirtyLevel::Full => dirty.mark_full(),
    }
}

/// What [`AppRunner::end_devtools_event`] needs to tell whether an input event went to the
/// DevTools panel.
#[derive(Clone, Copy, Debug)]
struct DevtoolsEvent {
    #[cfg_attr(not(feature = "devtools"), allow(dead_code))]
    app_work_before: bool,
    #[cfg(feature = "devtools")]
    to_focus: bool,
    #[cfg(feature = "devtools")]
    pointer: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct KeyDispatchResult {
    handled: bool,
    /// Dirty level requested by a specific handler. `Some(DirtyLevel::None)` is
    /// meaningful: the key was handled but no render is needed (for example a
    /// copy with feedback disabled or a clipboard no-op).
    dirty_override: Option<DirtyLevel>,
}

/// Whether the next event, already queued, is a key press or a paste: the input a burst is
/// made of, which acts on the reconciled tree rather than on what was last drawn. Never
/// waits: `try_recv` must not block, and an empty queue answers `false`. A received event is
/// kept in `pending_event` for the next pass.
fn keyboard_input_queued(
    pending_event: &mut Option<RunnerEvent>,
    try_recv: impl FnOnce() -> Result<Option<RunnerEvent>>,
) -> Result<bool> {
    if pending_event.is_none() {
        *pending_event = try_recv()?;
    }
    Ok(matches!(
        pending_event,
        Some(RunnerEvent::Terminal(CEvent::Key(_) | CEvent::Paste(_)))
    ))
}

fn preserve_pending_event(pending_event: &mut Option<RunnerEvent>, event: RunnerEvent) {
    if pending_event.is_none() {
        *pending_event = Some(event);
    }
}

/// A pointer report, and where inside its cell it landed when the host reports pixels.
type PointerReport = (CEvent, Option<(u16, u16)>);

/// A coalesced host pointer mapped into app coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CoalescedPointer {
    Inside(MouseEvent),
    OutsideViewport,
    Ignored,
}

/// A pointer report in whichever spelling the running decoder produces; anything else is handed back
/// untouched to be preserved.
///
/// The coalescing loops below have to accept both spellings. A host reporting pixels reports every
/// pixel of motion rather than every cell crossing, so it produces roughly an order of magnitude
/// more events during a drag - which is when coalescing matters most, and exactly when a loop
/// matching only [`RunnerEvent::Terminal`] would stop doing it. Left uncoalesced, each report is
/// dispatched, forwarded to a child, and rendered, so a fast drag runs the child a backlog behind
/// the pointer: the grip trails the mouse and arrives in visible jumps.
fn split_pointer_event(event: RunnerEvent) -> std::result::Result<PointerReport, Box<RunnerEvent>> {
    match event {
        RunnerEvent::Terminal(event @ CEvent::Mouse(_)) => Ok((event, None)),
        #[cfg(all(unix, not(target_arch = "wasm32")))]
        RunnerEvent::Pointer { event, sub_cell } if matches!(event, CEvent::Mouse(_)) => {
            Ok((event, Some(sub_cell)))
        }
        other => Err(Box::new(other)),
    }
}

fn deferred_host_color_refresh_deadline(now: Instant) -> Instant {
    now + HOST_COLOR_REFRESH_QUIET_WINDOW
}

fn host_color_refresh_wait_remaining(
    quiet_until: Option<Instant>,
    now: Instant,
) -> Option<Duration> {
    quiet_until
        .filter(|deadline| now < *deadline)
        .map(|deadline| deadline.saturating_duration_since(now))
}

/// How long a run keeps going after its terminal hangs up.
///
/// An app that handles `SIGHUP` is usually still tidying up when its input reports the hang-up,
/// and ending the run at once would cut that short. One that ignores the signal would otherwise wait
/// forever for input that cannot arrive, so the run ends once this has passed.
#[cfg(unix)]
const HOST_HANG_UP_GRACE: Duration = Duration::from_secs(10);

/// The one reader of the host terminal for a run.
///
/// On Unix that is Termina, whose event source ends a read at end-of-file where crossterm's spins
/// forever. A fullscreen run reads through a managed worker thread. An inline run reads on the UI
/// thread instead, because ratatui's inline viewport asks the terminal where the cursor is, and a
/// second reader running alongside would take the reply. Termina is also the only decoder that can
/// read a pixel pointer report: mode 1016 puts pixels where a report's cells go, and a decoder that
/// does not know that lands every click hundreds of columns away.
///
/// Windows reads console input through crossterm on a managed worker thread.
struct PlatformInputCoordinator {
    #[cfg(unix)]
    termina: Option<input_coordinator::TerminaInputCoordinator>,
    #[cfg(unix)]
    inline: Option<crate::backend::ratatui_backend::host_input::InlineHostReader>,
    #[cfg(not(unix))]
    crossterm: Option<CrosstermReader>,
}

impl PlatformInputCoordinator {
    fn start(
        surface: &SurfaceDriver,
        host_color_refresh_enabled: bool,
        initial_colors: Option<HostTerminalColors>,
        panic_input_control: crate::backend::ratatui_backend::terminal_handoff::InputHandoffSlot,
    ) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            if surface.is_inline() {
                let _ = (
                    host_color_refresh_enabled,
                    initial_colors,
                    panic_input_control,
                );
                return Ok(Self {
                    termina: None,
                    inline: Some(
                        crate::backend::ratatui_backend::host_input::InlineHostReader::start()?,
                    ),
                });
            }
            let _ = (host_color_refresh_enabled, initial_colors);
            let termina = input_coordinator::TerminaInputCoordinator::start(panic_input_control)?;
            Ok(Self {
                termina: Some(termina),
                inline: None,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (
                host_color_refresh_enabled,
                initial_colors,
                panic_input_control,
            );
            let crossterm = (!surface.is_inline())
                .then(CrosstermReader::start)
                .transpose()?;
            Ok(Self { crossterm })
        }
    }

    fn owns_fullscreen_input(&self) -> bool {
        cfg_select! {
            unix => self.termina.is_some(),
            _ => false,
        }
    }

    fn receiver(&self) -> Option<&mpsc::Receiver<RunnerEvent>> {
        cfg_select! {
            unix => self.termina.as_ref().map(|coordinator| coordinator.receiver()),
            _ => self.crossterm.as_ref().map(|reader| &reader.events),
        }
    }

    /// A sender into the channel [`Self::receiver`] drains, so the control channel wakes the loop.
    fn sender(&self) -> Option<mpsc::Sender<RunnerEvent>> {
        cfg_select! {
            unix => self.termina.as_ref().map(|coordinator| coordinator.sender()),
            _ => self.crossterm.as_ref().map(|reader| reader.sender.clone()),
        }
    }

    fn request_host_colors(&self, previous: Option<HostTerminalColors>) -> std::io::Result<bool> {
        #[cfg(unix)]
        if let Some(coordinator) = &self.termina {
            coordinator.request_host_colors(previous)?;
            return Ok(true);
        }
        let _ = previous;
        Ok(false)
    }

    /// Whether the reader checks the host size itself, sending a resize when it changes. The Termina
    /// worker does, so a second check on the UI thread would only repeat its system call.
    fn watches_window_size(&self) -> bool {
        #[cfg(unix)]
        return self.termina.is_some();
        #[cfg(not(unix))]
        false
    }

    /// Ask the host for pixel-precise pointer reports exactly while some terminal on screen will
    /// read them. Only the Termina worker can decode them, so every other reader leaves the host
    /// reporting cells.
    #[cfg(feature = "terminal")]
    fn sync_pixel_mouse(&self, wanted: bool) {
        #[cfg(unix)]
        if crate::app::input::pixel_mouse::note_wanted(wanted)
            && let Some(coordinator) = &self.termina
            && let Err(err) = coordinator.sync_pixel_mouse()
        {
            crate::debug::internal_log!(
                "[tui-lipan] pixel pointer sync failed (non-fatal): {}",
                err
            );
        }
        #[cfg(not(unix))]
        let _ = wanted;
    }
}

/// crossterm's console reader on a thread the run stops and joins before it restores the terminal.
#[cfg(not(unix))]
struct CrosstermReader {
    events: mpsc::Receiver<RunnerEvent>,
    sender: mpsc::Sender<RunnerEvent>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(unix))]
impl CrosstermReader {
    fn start() -> std::io::Result<Self> {
        let (sender, events) = mpsc::channel::<RunnerEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = std::thread::Builder::new()
            .name("crossterm-reader".into())
            .spawn({
                let tx = sender.clone();
                let stop = Arc::clone(&stop);
                move || {
                    while !stop.load(Ordering::SeqCst) {
                        if stdin_reader_is_paused() {
                            std::thread::sleep(Duration::from_millis(25));
                            continue;
                        }
                        match crossterm::event::poll(Duration::from_millis(100)) {
                            Ok(true) => match crossterm::event::read() {
                                Ok(ev) => {
                                    if tx.send(RunnerEvent::Terminal(ev)).is_err() {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    let _ = tx.send(RunnerEvent::InputError(err.to_string()));
                                    break;
                                }
                            },
                            Ok(false) => {}
                            Err(err) => {
                                let _ = tx.send(RunnerEvent::InputError(err.to_string()));
                                break;
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            events,
            sender,
            stop,
            worker: Some(worker),
        })
    }
}

#[cfg(not(unix))]
impl Drop for CrosstermReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// A mounted and runnable app.
pub struct AppRunner<C: Component> {
    pub(crate) title: Option<String>,
    pub(crate) surface: SurfaceDriver,
    pub(crate) core: crate::session::SessionEngine<C>,
    pub(crate) focus: FocusState,
    held_modifiers: KeyMods,
    alt_tracker: crate::app::input::convert::AltTracker,
    shift_pause: crate::app::input::convert::ShiftPause,
    pointer_modifiers: crate::app::input::convert::PointerModifiers,
    pub(crate) drag: DragState,
    pub(crate) mouse: MouseTrackingState,
    pub(crate) animation: AnimationState,
    pub(crate) copy_feedback: crate::app::copy_feedback::CopyFeedbackState,
    /// The trail drawn behind the host caret when it jumps.
    pub(crate) cursor_trail: crate::app::cursor_trail::CursorTrailState,
    pub(crate) widgets: WidgetState,
    pub(crate) terminal: TerminalManager,
    pub(crate) clipboard: Rc<ClipboardService>,
    pub(crate) clipboard_config: ClipboardConfig,
    pub(crate) keymap: Keymap,
    pub(crate) keymap_runtime: KeymapRuntime,
    key_dispatch_config: RuntimeKeyDispatchConfig,
    key_dispatch_state: RuntimeKeyDispatchState,
    framework_effects: Vec<FrameworkSideEffect>,
    framework_command_queue: Rc<std::cell::RefCell<Vec<FrameworkCommandAction>>>,
    pub(crate) text_area_newline_binding: TextAreaNewlineBinding,
    pub(crate) contrast_policy: ContrastPolicy,
    pub(crate) mouse_enabled: bool,
    require_utf8: bool,
    /// How often the loop wakes for content nothing asked it to draw - a terminal's child program
    /// writing, or geometry/layout animation advancing. See [`crate::app::App::frame_rate`].
    pub(crate) frame_interval: Duration,
    /// Slower repaint cadence for late-bound style colors when no view/layout animation is active.
    /// See [`crate::app::App::color_animation_frame_rate`].
    pub(crate) color_animation_interval: Duration,
    pub(crate) mouse_capture_requested: Rc<Cell<bool>>,
    pub(crate) mouse_capture_active: bool,
    pub(crate) mouse_all_motion_enabled: bool,
    /// Persistent JoinIndex for frame-adjacency lookups - rebuilt after
    /// reconciliation, reused for paint-only frames.
    pub(crate) cached_join_index: JoinIndex,
    /// Persistent cache for scrollbar metrics - survives across paint-only
    /// frames so that scrollbar thumb positions are not recomputed when only
    /// cosmetic properties (blink, spinner) change.
    pub(crate) scrollbar_metrics_cache:
        std::cell::RefCell<crate::utils::scrollbar::ScrollbarMetricsCache>,
    /// Per-draw Spinner/ProgressBar glyph memo slab (borrowed via `RenderContext`).
    pub(crate) paint_glyph_caches: std::rc::Rc<
        std::cell::RefCell<crate::backend::ratatui_backend::glyph_paint_cache::PaintGlyphCaches>,
    >,
    /// Reusable overlay cell snapshot buffer for transparent overlays.
    pub(crate) overlay_bg_snapshot: std::cell::RefCell<Vec<ratatui::buffer::Cell>>,
    /// Live-control requests waiting to be answered on the UI thread.
    control_queue: control::ControlQueue,
    /// Widget outlined by the inspector highlight, if any.
    highlight: Option<crate::style::Rect>,
    /// Bounds of the most recent layout pass.
    ///
    /// The control channel captures between frames, where the context's viewport
    /// is not a dependable source, so the runner records what it last laid out at.
    last_bounds: crate::style::Rect,
    /// Cached terminal cells for `DragPreview::SourceSnapshot` after the source subtree is collapsed.
    pub(crate) dnd_snapshot_cells:
        std::cell::RefCell<Option<(u16, u16, Vec<ratatui::buffer::Cell>)>>,
    /// Copy of the last presented terminal buffer for scroll fast paths.
    frame_rendered: bool,
    /// Reconcile without drawing: more keyboard input is queued, and this pass's frame
    /// is presented together with that input's.
    skip_draw: bool,
    host_frame_presented: bool,
    pub(crate) last_frame_snapshot: Option<ratatui::buffer::Buffer>,
    #[cfg(feature = "terminal-images")]
    graphics_plan_epoch: Option<graphics_plan::GraphicsPresentationEpochs>,
    #[cfg(feature = "terminal-images")]
    native_terminal_plans: std::collections::HashSet<NodeId>,
    /// Scratch buffer used to build the pre-scroll diff baseline.
    pub(crate) scroll_diff_snapshot: Option<ratatui::buffer::Buffer>,
    /// Physical rows a terminal-damage repaint wrote straight to the host.
    ///
    /// Those writes bypass Ratatui's own previous buffer, which then claims the host still shows
    /// what the last full draw put there. The next ordinary draw diffs against that stale record
    /// and would skip a cell whose new content happens to match it, leaving the patch on screen.
    /// The rows are replayed against the retained frame once, on that draw, and forgotten.
    pub(crate) host_patched_rows: Vec<u16>,
    /// Where the latest draw's paint asked for the caret, before any cursor trail hid it.
    ///
    /// A repaint of nothing but animation areas changes no content, focus or layout, so the caret
    /// stays where this says, and that repaint re-places it here instead of painting its row.
    pub(crate) recorded_caret: Option<ratatui::layout::Position>,
    /// Reusable scratch terminal for inline transcript element commits.
    pub(crate) inline_commit_scratch:
        Option<ratatui::Terminal<ratatui::backend::CrosstermBackend<Vec<u8>>>>,
    /// ScrollView geometry captured from the last presented frame.
    pub(crate) last_scroll_frames: Vec<ScrollFrameSnapshot>,
    /// Tracks the last tree epoch for post-reconcile cache pruning.
    pub(crate) last_post_reconcile_epoch: u32,
    /// Nested component scopes whose cached subtree must be refreshed before
    /// the next layout-only reconcile. Preparation filters scopes covered by a queued ancestor.
    dirty_component_scopes: Vec<ScopeId>,
    /// Tracks which scopes are already in `dirty_component_scopes` for O(1) dedup.
    dirty_scope_set: FxHashSet<ScopeId>,
    /// Previous list `selected` index per node (for pointer-hover suppression).
    pub(crate) last_seen_list_selection: FxHashMap<NodeId, Option<usize>>,
    /// Previous table `selected` index per node.
    pub(crate) last_seen_table_selection: FxHashMap<NodeId, Option<usize>>,
    /// Resolved terminal background color for opacity blending through
    /// `Color::Reset` backgrounds.
    pub(crate) terminal_bg: Option<crate::style::Color>,
    /// Opt-in root viewport background painted before the UI tree each frame.
    pub(crate) screen_background: crate::app::ScreenBackground,
    #[cfg(feature = "devtools")]
    pub(crate) devtools_state: Rc<RefCell<crate::devtools::DevToolsState>>,
    #[cfg(feature = "devtools")]
    pub(crate) devtools_log_queue: Arc<Mutex<VecDeque<crate::debug::DevLogEntry>>>,
    #[cfg(feature = "devtools")]
    pub(crate) devtools_config: DevToolsConfig,
    /// Whether the DevTools panel shows something older than what it would show if rebuilt now:
    /// a frame was recorded, a log line arrived, or the app published new rows since the panel
    /// last ran its view. The panel is rebuilt on its own, never with the app (see
    /// `render_devtools_panel_refresh`), and at most once per `DEVTOOLS_PANEL_REFRESH_INTERVAL`.
    #[cfg(feature = "devtools")]
    pub(crate) devtools_panel_stale: bool,
    /// When the panel was last rebuilt on its own, which paces the next rebuild.
    #[cfg(feature = "devtools")]
    pub(crate) devtools_panel_refreshed_at: Option<Instant>,
    /// The panel handled a message of its own (a tab, the log filter, pause): rebuild it now,
    /// without waiting out the refresh interval and without an app frame.
    #[cfg(feature = "devtools")]
    pub(crate) devtools_panel_refresh_now: bool,
    /// The frame about to be drawn was dirtied only by input aimed at the panel (see
    /// `DirtyTracker::devtools_input_only`). Such input still takes the ordinary path, since it can
    /// move focus or hover off the app, but the frame is not the app's and is not recorded.
    #[cfg(feature = "devtools")]
    pub(crate) devtools_input_frame: bool,
    /// True only while the panel is rebuilt on its own. That frame is DevTools' own work, not the
    /// app's, so it records no metrics, attributions or view timings.
    #[cfg(feature = "devtools")]
    devtools_metrics_suppressed: bool,
    /// Pending update attributions coalesced until the next recorded metrics frame.
    #[cfg(feature = "devtools")]
    pending_attributions: Vec<crate::devtools::state::UpdateAttribution>,
    /// Lazy cache of the root component's short display name for attribution.
    #[cfg(feature = "devtools")]
    root_component_display_name: Option<Arc<str>>,
    pub(crate) exit_view_fn: Option<Box<ExitViewFn<C>>>,
    #[cfg(debug_assertions)]
    debug_paint_claim_root: bool,
    /// A render-time update arrived on the final bounded reconciliation pass.
    render_stability_pending: bool,
}

impl<C: Component> AppRunner<C> {
    fn sync_clipboard_config(&mut self) {
        if !self.core.ctx.env().clipboard_config_changed.replace(false) {
            return;
        }
        let config = self.core.ctx.env().clipboard_config.borrow().clone();
        self.clipboard_config = config.clone();
        self.keymap.reconfigure_clipboard(&config);
        self.keymap_runtime = KeymapRuntime::new(&self.keymap);
    }

    fn sync_framework_keymap(&mut self) {
        let Some(keymap) = self.core.ctx.env().take_framework_keymap_request() else {
            return;
        };
        self.keymap.reconfigure_framework_keymap(keymap);
        self.keymap_runtime = KeymapRuntime::new(&self.keymap);
    }

    pub(crate) fn sync_runtime_keymap_config(&mut self) {
        self.sync_clipboard_config();
        self.sync_framework_keymap();
        self.sync_theme_request(true);
    }

    pub(crate) fn sync_runtime_config_after_init(&mut self) {
        self.sync_clipboard_config();
        self.sync_framework_keymap();
        self.sync_theme_request(false);
    }

    pub(super) fn sync_theme_request(&mut self, request_repaint: bool) -> bool {
        self.core.sync_theme_request(request_repaint)
    }

    pub(crate) fn new(app: App, component: C, props: C::Properties) -> Self {
        #[cfg(feature = "devtools")]
        crate::debug::set_devtools_logs_enabled(app.devtools_config.logs);

        let surface = SurfaceDriver::new(app.surface_mode);
        let inline_mode = surface.is_inline();
        let mouse_enabled = app.mouse_enabled.unwrap_or(!inline_mode);
        let mouse_capture_requested = Rc::new(Cell::new(mouse_enabled));
        let host_terminal_color_refresh_enabled = app.live_host_terminal_colors || app.system_theme;
        let clock_mode = if std::env::var_os("TUI_LIPAN_SNAPSHOT").is_some()
            || std::env::var_os("TUI_LIPAN_RECORD").is_some()
            || std::env::var_os(HEADLESS_AUTOMATION_ENV).is_some()
        {
            crate::automation::ClockMode::Controlled
        } else {
            crate::automation::ClockMode::Realtime
        };

        let clipboard_config = app.clipboard_config;
        let system_provider: Box<dyn ClipboardProvider> =
            app.clipboard_provider.unwrap_or_else(|| {
                #[cfg(feature = "clipboard")]
                {
                    Box::new(SystemClipboardProvider::new())
                }
                #[cfg(not(feature = "clipboard"))]
                {
                    Box::new(NoOpClipboardProvider)
                }
            });
        let clipboard_config = crate::clipboard::normalize_config_for_primary_support(
            clipboard_config,
            system_provider.supports_primary_selection(),
        );

        let clipboard_reporter = app.clipboard_reporter;
        let clipboard = Rc::new(ClipboardService::new(
            system_provider,
            clipboard_reporter.clone(),
        ));

        let core = RuntimeCore::new(
            component,
            props,
            RuntimeCoreConfig {
                viewport: Rect::default(),
                theme: app.theme.clone(),
                system_theme: app.system_theme,
                surface_mode: app.surface_mode,
                clock_mode,
                mouse_capture: mouse_capture_requested.clone(),
                clipboard: clipboard.clone(),
                clipboard_config: clipboard_config.clone(),
                host_terminal_color_refresh_enabled,
            },
        );
        core.overlay_manager
            .borrow_mut()
            .set_toast_placement(app.toast_placement);
        core.overlay_manager
            .borrow_mut()
            .set_toast_gap(app.toast_gap);
        core.overlay_manager
            .borrow_mut()
            .set_toast_margin(app.toast_margin);
        // The handler needs the toast layer, which exists only once the core does.
        clipboard.replace_reporter(crate::app::context::clipboard_reporter_with_handler(
            clipboard_reporter,
            app.clipboard_error_handler.clone(),
            core.overlay_manager.clone(),
        ));
        let mut keymap_config = KeymapConfig::from_clipboard_config(&clipboard_config);
        if let Some(path) = app.keymap_path.clone() {
            keymap_config = keymap_config.keymap_path(path);
        }
        keymap_config = keymap_config
            .framework_keymap(app.framework_keymap.clone())
            .user_keymap_policy(app.user_keymap_policy);
        let keymap = Keymap::new(keymap_config);
        let keymap_runtime = KeymapRuntime::new(&keymap);
        core.ctx
            .env()
            .command_chord_reveal_delay
            .set(app.command_chord_reveal_delay);
        core.ctx.env().cursor_trail.set(app.cursor_trail);
        core.ctx
            .env()
            .scroll_wheel_multiplier
            .set(app.scroll_wheel_multiplier.max(1));
        let key_dispatch_config = RuntimeKeyDispatchConfig {
            focus_policy: app.focus_policy,
            key_dispatch_policy: app.key_dispatch_policy,
            terminal_key_policy: app.terminal_key_policy,
            command_conflict_policy: app.command_conflict_policy,
            chord_mismatch_policy: app.chord_mismatch_policy,
        };
        let framework_command_queue = Rc::new(std::cell::RefCell::new(Vec::new()));

        let command_registry = core.ctx.command_registry();
        command_registry.register(
            CommandEntry::builder("app.quit")
                .label("Quit application")
                .description("Exit the current app")
                .category("Application")
                .keybinding_from_keymap(&keymap, Action::Quit)
                .handler(framework_command_handler(
                    framework_command_queue.clone(),
                    FrameworkCommandAction::Quit,
                ))
                .build(),
        );
        // Without the feature there is no panel to show, so the palette offers nothing.
        #[cfg(feature = "devtools")]
        command_registry.register(
            CommandEntry::builder("app.toggle-devtools")
                .label("Toggle DevTools")
                .description("Show or hide the built-in DevTools panel")
                .category("Application")
                .keybinding_from_keymap(&keymap, Action::ToggleDevTools)
                .handler(framework_command_handler(
                    framework_command_queue.clone(),
                    FrameworkCommandAction::ToggleDevtools,
                ))
                .build(),
        );
        command_registry.register(
            CommandEntry::builder("app.focus-next")
                .label("Focus next")
                .description("Move focus to the next focusable widget")
                .category("Application")
                .keybinding_from_keymap(&keymap, Action::FocusNext)
                .handler(framework_command_handler(
                    framework_command_queue.clone(),
                    FrameworkCommandAction::FocusNext,
                ))
                .build(),
        );
        command_registry.register(
            CommandEntry::builder("app.focus-prev")
                .label("Focus previous")
                .description("Move focus to the previous focusable widget")
                .category("Application")
                .keybinding_from_keymap(&keymap, Action::FocusPrev)
                .handler(framework_command_handler(
                    framework_command_queue.clone(),
                    FrameworkCommandAction::FocusPrev,
                ))
                .build(),
        );
        command_registry.register(
            CommandEntry::builder("app.dismiss-overlay")
                .label("Dismiss overlay")
                .description("Close the top-most dismissible overlay")
                .category("Application")
                .keybinding_from_keymap(&keymap, Action::DismissOverlay)
                .handler(framework_command_handler(
                    framework_command_queue.clone(),
                    FrameworkCommandAction::DismissOverlay,
                ))
                .build(),
        );
        let key_dispatch_state =
            RuntimeKeyDispatchState::new(&command_registry, app.command_conflict_policy);

        #[cfg(feature = "image")]
        let animation = AnimationState {
            last_image_protocol_epoch: image_protocol_ready_epoch(),
            ..AnimationState::new(core.ctx.env().clock.clone())
        };
        #[cfg(not(feature = "image"))]
        let animation = AnimationState::new(core.ctx.env().clock.clone());

        #[cfg(feature = "devtools")]
        let devtools_log_queue = Arc::new(Mutex::new(VecDeque::new()));
        #[cfg(feature = "devtools")]
        let devtools_state = Rc::new(RefCell::new({
            let mut state =
                crate::devtools::DevToolsState::with_app_metrics(core.ctx.devtools_metrics());
            state.set_hide_framework_logs(!app.devtools_config.show_framework_logs);
            state
        }));

        let focus = FocusState {
            policy: app.focus_policy,
            ..FocusState::default()
        };
        let last_mouse = core.ctx.env().last_mouse.clone();
        let drag = DragState::with_clock(core.ctx.env().clock.clone());
        let copy_feedback =
            crate::app::copy_feedback::CopyFeedbackState::new(core.ctx.env().clock.clone());
        let frame_interval = crate::app::context::frame_interval(app.frame_rate);
        // A style-only fade is a subset of self-driven frames and must never outrun the app-wide
        // ceiling, even when the two setters are called in the opposite order.
        let color_animation_interval = frame_interval.max(crate::app::context::frame_interval(
            app.color_animation_frame_rate,
        ));

        AppRunner {
            title: app.title,
            surface,
            core: core.into(),
            focus,
            held_modifiers: KeyMods::NONE,
            alt_tracker: Default::default(),
            shift_pause: Default::default(),
            pointer_modifiers: Default::default(),
            drag,
            mouse: MouseTrackingState::with_pointer_cell(last_mouse),
            animation,
            copy_feedback,
            cursor_trail: Default::default(),
            widgets: WidgetState::default(),
            terminal: TerminalManager::default(),
            clipboard,
            clipboard_config,
            keymap,
            keymap_runtime,
            key_dispatch_config,
            key_dispatch_state,
            framework_effects: Vec::new(),
            framework_command_queue,
            text_area_newline_binding: app.text_area_newline_binding,
            contrast_policy: app.contrast_policy,
            mouse_enabled,
            require_utf8: app.require_utf8,
            frame_interval,
            color_animation_interval,
            mouse_capture_requested,
            mouse_capture_active: mouse_enabled,
            mouse_all_motion_enabled: false,
            cached_join_index: JoinIndex::default(),
            scrollbar_metrics_cache: std::cell::RefCell::new(Default::default()),
            paint_glyph_caches: std::rc::Rc::new(std::cell::RefCell::new(Default::default())),
            overlay_bg_snapshot: std::cell::RefCell::new(Vec::new()),
            control_queue: control::ControlQueue::default(),
            highlight: None,
            last_bounds: crate::style::Rect::default(),
            dnd_snapshot_cells: std::cell::RefCell::new(None),
            frame_rendered: false,
            skip_draw: false,
            host_frame_presented: false,
            last_frame_snapshot: None,
            #[cfg(feature = "terminal-images")]
            graphics_plan_epoch: None,
            #[cfg(feature = "terminal-images")]
            native_terminal_plans: Default::default(),
            scroll_diff_snapshot: None,
            host_patched_rows: Vec::new(),
            recorded_caret: None,
            inline_commit_scratch: None,
            last_scroll_frames: Vec::new(),
            last_post_reconcile_epoch: 0,
            dirty_component_scopes: Vec::new(),
            dirty_scope_set: FxHashSet::default(),
            last_seen_list_selection: FxHashMap::default(),
            last_seen_table_selection: FxHashMap::default(),
            terminal_bg: app.terminal_bg,
            screen_background: app.screen_background,
            #[cfg(feature = "devtools")]
            devtools_state,
            #[cfg(feature = "devtools")]
            devtools_log_queue,
            #[cfg(feature = "devtools")]
            devtools_config: app.devtools_config,
            #[cfg(feature = "devtools")]
            devtools_panel_stale: false,
            #[cfg(feature = "devtools")]
            devtools_panel_refreshed_at: None,
            #[cfg(feature = "devtools")]
            devtools_panel_refresh_now: false,
            #[cfg(feature = "devtools")]
            devtools_input_frame: false,
            #[cfg(feature = "devtools")]
            devtools_metrics_suppressed: false,
            #[cfg(feature = "devtools")]
            pending_attributions: Vec::new(),
            #[cfg(feature = "devtools")]
            root_component_display_name: None,
            exit_view_fn: None,
            #[cfg(debug_assertions)]
            debug_paint_claim_root: false,
            render_stability_pending: false,
        }
    }

    /// Render a final one-shot view to stdout after the app exits.
    ///
    /// The callback runs before component unmount while state is still alive,
    /// and the returned `Element` is rendered after terminal teardown.
    pub fn exit_view(mut self, f: impl Fn(&C, &Context<C>) -> Element + 'static) -> Self {
        self.exit_view_fn = Some(Box::new(f));
        self
    }

    fn host_terminal_color_refresh_enabled(&self) -> bool {
        self.core.ctx.env().host_terminal_color_refresh_enabled
    }

    fn refresh_host_terminal_colors(
        &mut self,
        request_repaint: bool,
        platform_input: Option<&PlatformInputCoordinator>,
    ) -> bool {
        if !self.host_terminal_color_refresh_enabled() {
            return false;
        }

        let previous = self.core.ctx.host_terminal_colors();
        if let Some(platform_input) = platform_input {
            match platform_input.request_host_colors(previous) {
                Ok(true) => return false,
                Ok(false) => {}
                Err(err) => {
                    crate::debug::internal_log!(
                        "[tui-lipan] host color refresh request failed (non-fatal): {}",
                        err
                    );
                    return false;
                }
            }
        }

        let Some(colors) = query_host_colors() else {
            return false;
        };

        self.apply_host_terminal_colors(colors, request_repaint)
    }

    fn apply_host_terminal_colors(
        &mut self,
        colors: HostTerminalColors,
        request_repaint: bool,
    ) -> bool {
        let colors_changed = self.core.ctx.env().set_host_terminal_colors(Some(colors));
        let terminal_bg_changed = self.terminal_bg != Some(colors.bg);
        let mut theme_changed = false;

        if terminal_bg_changed {
            self.terminal_bg = Some(colors.bg);
        }
        if self.core.system_theme {
            theme_changed = self
                .core
                .set_app_theme(Theme::from_host_colors(colors), false);
        }
        if colors_changed && self.core.is_initialized() {
            self.core
                .broadcast_component_event(ComponentEvent::HostTheme);
            theme_changed |= self.sync_theme_request(false);
        }

        if !(colors_changed || terminal_bg_changed || theme_changed) {
            return false;
        }
        if request_repaint {
            self.core.ctx.request_full_repaint();
        }
        true
    }

    fn apply_host_color_scheme(&mut self, scheme: crate::style::ColorScheme) -> bool {
        if !self.core.ctx.env().set_host_color_scheme(scheme) {
            return false;
        }
        if self.core.is_initialized() {
            self.core
                .broadcast_component_event(ComponentEvent::HostTheme);
            self.sync_theme_request(false);
        }
        true
    }

    fn request_host_terminal_color_refresh_from_event(&self) {
        self.core.ctx.env().request_host_terminal_color_refresh();
    }

    fn take_host_terminal_color_refresh_request(&self) -> bool {
        self.core
            .ctx
            .env()
            .take_host_terminal_color_refresh_request()
    }

    #[cfg(test)]
    fn dispatch_focused_key(&mut self, key: crate::core::event::KeyEvent) -> KeyDispatchResult {
        let focused = self.focus.focused;
        let mut key_ctx = crate::app::input::handlers::KeyCtx {
            read_only_selection: Some(&self.widgets.read_only_selection),
            input_history: &mut self.widgets.input_history,
            textarea_history: &mut self.widgets.textarea_history,
            text_area_vim_state: &mut self.widgets.text_area_vim_state,
            hex_history: &mut self.widgets.hex_history,
            hex_pending_edit: &mut self.widgets.hex_pending_edit,
            keymap: &self.keymap,
            text_area_newline_binding: self.text_area_newline_binding,
            clipboard: &self.clipboard,
            clipboard_config: &self.clipboard_config,
            copy_feedback: &mut self.copy_feedback,
            dirty_override: None,
            chord_action: None,
        };
        let handled = keyboard::dispatch_key(&mut self.core.tree, focused, key, &mut key_ctx);
        KeyDispatchResult {
            handled,
            dirty_override: key_ctx.dirty_override,
        }
    }

    fn dispatch_selection_clipboard_shortcut(
        &mut self,
        key: crate::core::event::KeyEvent,
    ) -> KeyDispatchResult {
        let mut key_ctx = crate::app::input::handlers::KeyCtx {
            read_only_selection: Some(&self.widgets.read_only_selection),
            input_history: &mut self.widgets.input_history,
            textarea_history: &mut self.widgets.textarea_history,
            text_area_vim_state: &mut self.widgets.text_area_vim_state,
            hex_history: &mut self.widgets.hex_history,
            hex_pending_edit: &mut self.widgets.hex_pending_edit,
            keymap: &self.keymap,
            text_area_newline_binding: self.text_area_newline_binding,
            clipboard: &self.clipboard,
            clipboard_config: &self.clipboard_config,
            copy_feedback: &mut self.copy_feedback,
            dirty_override: None,
            chord_action: None,
        };
        let handled = keyboard::dispatch_selection_clipboard_shortcut(
            &mut self.core.tree,
            self.focus.focused,
            key,
            &mut key_ctx,
        );
        KeyDispatchResult {
            handled,
            dirty_override: key_ctx.dirty_override,
        }
    }

    fn dispatch_focused_paste(&mut self, text: &str, origin: crate::PasteOrigin) -> bool {
        let focused = self.focus.focused;
        let mut key_ctx = crate::app::input::handlers::KeyCtx {
            read_only_selection: Some(&self.widgets.read_only_selection),
            input_history: &mut self.widgets.input_history,
            textarea_history: &mut self.widgets.textarea_history,
            text_area_vim_state: &mut self.widgets.text_area_vim_state,
            hex_history: &mut self.widgets.hex_history,
            hex_pending_edit: &mut self.widgets.hex_pending_edit,
            keymap: &self.keymap,
            text_area_newline_binding: self.text_area_newline_binding,
            clipboard: &self.clipboard,
            clipboard_config: &self.clipboard_config,
            copy_feedback: &mut self.copy_feedback,
            dirty_override: None,
            chord_action: None,
        };
        if keyboard::dispatch_paste(&mut self.core.tree, focused, text, origin, &mut key_ctx) {
            return true;
        }
        let result = self
            .core
            .bubble_paste(focused, self.focus.focused_key.as_ref(), text, origin);
        result.handled || result.dirty
    }

    pub(crate) fn paste_from_source(&mut self, source: crate::clipboard::PasteSource) -> bool {
        let Some(text) =
            crate::ui::router::read_paste_source(source, &self.clipboard, &self.clipboard_config)
        else {
            return false;
        };
        self.dispatch_focused_paste(&text, crate::PasteOrigin::Clipboard)
    }

    pub(crate) fn copy_active_selection(
        &mut self,
        target: crate::clipboard::CopyOnSelect,
        intent: keyboard::CopyIntent,
        scope: keyboard::SelectionScope,
    ) -> bool {
        let mut key_ctx = crate::app::input::handlers::KeyCtx {
            read_only_selection: Some(&self.widgets.read_only_selection),
            input_history: &mut self.widgets.input_history,
            textarea_history: &mut self.widgets.textarea_history,
            text_area_vim_state: &mut self.widgets.text_area_vim_state,
            hex_history: &mut self.widgets.hex_history,
            hex_pending_edit: &mut self.widgets.hex_pending_edit,
            keymap: &self.keymap,
            text_area_newline_binding: self.text_area_newline_binding,
            clipboard: &self.clipboard,
            clipboard_config: &self.clipboard_config,
            copy_feedback: &mut self.copy_feedback,
            dirty_override: None,
            chord_action: None,
        };
        keyboard::copy_active_selection(&mut self.core.tree, scope, target, intent, &mut key_ctx)
    }

    /// Copy the selection a terminal drag made, measured against `lineage`, on release.
    ///
    /// A controlled terminal holds its parent's selection, so the drag's own selection is copied
    /// and flashed; an uncontrolled one holds the drag's selection and takes the usual path.
    #[cfg(feature = "terminal")]
    pub(crate) fn copy_terminal_drag_selection(
        &mut self,
        id: crate::core::node::NodeId,
        selection: crate::widgets::TerminalSelection,
        lineage: crate::widgets::ScrollbackLineage,
    ) -> bool {
        if !self.core.tree.is_valid(id) {
            return false;
        }
        let crate::core::node::NodeKind::Terminal(node) = &self.core.tree.node(id).kind else {
            return false;
        };
        let target = self.clipboard_config.copy_on_mouse_select;
        if !node.selection_controlled {
            // The widget holds this selection itself, so the usual path copies, flashes, and
            // clears it.
            return self.copy_active_selection(
                target,
                keyboard::CopyIntent::Implicit,
                keyboard::SelectionScope::Anywhere {
                    preferred: Some(id),
                },
            );
        }
        let Some(selection) =
            crate::widgets::internal::rebase_selection(Some(selection), lineage, node.lineage)
        else {
            return false;
        };
        let mut key_ctx = crate::app::input::handlers::KeyCtx {
            read_only_selection: Some(&self.widgets.read_only_selection),
            input_history: &mut self.widgets.input_history,
            textarea_history: &mut self.widgets.textarea_history,
            text_area_vim_state: &mut self.widgets.text_area_vim_state,
            hex_history: &mut self.widgets.hex_history,
            hex_pending_edit: &mut self.widgets.hex_pending_edit,
            keymap: &self.keymap,
            text_area_newline_binding: self.text_area_newline_binding,
            clipboard: &self.clipboard,
            clipboard_config: &self.clipboard_config,
            copy_feedback: &mut self.copy_feedback,
            dirty_override: None,
            chord_action: None,
        };
        keyboard::copy_terminal_selection(
            &self.core.tree,
            id,
            &selection,
            target,
            keyboard::CopyIntent::Implicit,
            &mut key_ctx,
        )
    }

    #[cfg(feature = "devtools")]
    fn setup_devtools_log_sink(&mut self) {
        let queue = Arc::clone(&self.devtools_log_queue);
        crate::debug::set_devtools_log_sink(move |entry| {
            if let Ok(mut pending) = queue.lock() {
                pending.push_back(entry);
            }
        });
    }

    #[cfg(feature = "devtools")]
    fn ingest_pending_devtools_logs(&mut self) {
        let Ok(mut pending) = self.devtools_log_queue.try_lock() else {
            return;
        };

        if !self.devtools_config.logs {
            // Belt-and-suspenders: the sink is unregistered when logs is false,
            // so the queue should already be empty. Clear defends against the
            // atomic being flipped mid-run or tests pushing directly.
            pending.clear();
            return;
        }

        let visible = self.devtools_state.borrow().visible;
        // New lines only change what the panel shows on the Logs tab, and only while it follows
        // them; a paused log keeps its rows.
        if visible && !pending.is_empty() {
            let state = self.devtools_state.borrow();
            if state.is_logs_tab_active() && !state.log_paused {
                self.devtools_panel_stale = true;
            }
        }

        while let Some(entry) = pending.pop_front() {
            let mut state = self.devtools_state.borrow_mut();
            let entry = crate::devtools::DevLogEntry {
                timestamp: SystemTime::now(),
                message: entry.message,
                source: entry.source,
            };
            if visible {
                state.push_log_entry(entry);
            } else {
                state.push_log_entry_hidden(entry);
            }
        }
    }

    #[cfg(feature = "devtools")]
    fn set_devtools_visible(&mut self, visible: bool) -> bool {
        let mut state = self.devtools_state.borrow_mut();
        let was_visible = state.visible;
        if was_visible == visible {
            return false;
        }

        state.set_visible(visible);
        if visible && !state.log_paused {
            state.sync_logs();
        }
        true
    }

    /// Apply queued framework side effects, reporting whether the UI changed.
    fn drain_framework_effects(&mut self) -> bool {
        #[cfg(feature = "devtools")]
        {
            let effects = std::mem::take(&mut self.framework_effects);
            let mut changed = false;
            for effect in effects {
                if matches!(effect, FrameworkSideEffect::ToggleDevtools) {
                    let visible = self.devtools_state.borrow().visible;
                    changed |= self.set_devtools_visible(!visible);
                }
            }
            changed
        }
        #[cfg(not(feature = "devtools"))]
        {
            self.framework_effects.clear();
            false
        }
    }

    #[cfg(feature = "devtools")]
    fn note_attribution(
        &mut self,
        source: crate::devtools::state::UpdateSource,
        level: DirtyLevel,
    ) {
        if matches!(level, DirtyLevel::None) {
            return;
        }
        if !self.devtools_config.metrics {
            return;
        }
        if !self.devtools_state.borrow().visible {
            return;
        }
        if self.devtools_metrics_suppressed {
            return;
        }
        crate::devtools::state::note_update_attribution(
            &mut self.pending_attributions,
            source,
            level,
        );
    }

    #[cfg(feature = "devtools")]
    fn apply_input_dirty(
        &mut self,
        dirty: &mut DirtyTracker,
        level: DirtyLevel,
        label: &'static str,
    ) {
        apply_dirty_level(dirty, level);
        self.note_attribution(crate::devtools::state::UpdateSource::Input(label), level);
    }

    /// Start an input event, noting what decides whether it goes to the DevTools panel: keys and
    /// pastes by the focus they arrive at, read now, before they can move it.
    #[cfg_attr(not(feature = "devtools"), allow(unused_variables))]
    fn begin_devtools_event(&self, event: &CEvent, dirty: &DirtyTracker) -> DevtoolsEvent {
        DevtoolsEvent {
            app_work_before: dirty.begin_devtools_input(),
            #[cfg(feature = "devtools")]
            to_focus: matches!(event, CEvent::Key(_) | CEvent::Paste(_))
                && self.focus_in_devtools(),
            #[cfg(feature = "devtools")]
            pointer: matches!(event, CEvent::Mouse(_)),
        }
    }

    /// Finish an input event: whatever it dirtied is DevTools' own when it went to the panel. The
    /// pointer is judged where the event left it.
    fn end_devtools_event(&self, event: DevtoolsEvent, dirty: &mut DirtyTracker) {
        #[cfg(feature = "devtools")]
        if event.to_focus || (event.pointer && self.pointer_over_devtools()) {
            dirty.end_devtools_input(event.app_work_before);
        }
        #[cfg(not(feature = "devtools"))]
        let _ = (event, dirty);
    }

    /// Whether the focused widget is inside the DevTools panel, so keys and pastes go to it.
    #[cfg(feature = "devtools")]
    fn focus_in_devtools(&self) -> bool {
        self.devtools_state.borrow().visible
            && self
                .focus
                .focused
                .is_some_and(|focused| self.devtools_panel_contains(focused))
    }

    /// Whether the pointer is over the DevTools panel. The panel is the top layer, so pointer
    /// input there cannot be reaching the app.
    #[cfg(feature = "devtools")]
    fn pointer_over_devtools(&self) -> bool {
        if !self.devtools_state.borrow().visible {
            return false;
        }
        let Some((x, y)) = self.mouse.last_mouse.get() else {
            return false;
        };
        self.devtools_panel_rect().is_some_and(|rect| {
            let (x, y) = (i32::from(x), i32::from(y));
            x >= i32::from(rect.x)
                && x < i32::from(rect.x) + i32::from(rect.w)
                && y >= i32::from(rect.y)
                && y < i32::from(rect.y) + i32::from(rect.h)
        })
    }

    /// Update host-window focus and notify mounted components exactly once per transition.
    fn set_window_focused(&mut self, focused: bool, dirty: &mut DirtyTracker) -> bool {
        if self.focus.window_focused == focused {
            return false;
        }

        self.focus.window_focused = focused;
        if !focused {
            self.apply_pointer_leave(dirty);
        }
        self.core
            .broadcast_component_event(ComponentEvent::WindowFocus(focused));
        self.apply_lifecycle_updates(dirty);
        true
    }

    /// Follow modifier-key reporting turning on or off. On, the held set starts from the latest
    /// mouse report. Off, it empties and that report is forgotten: a release while reporting is off
    /// sends nothing, so the report could name a key that is no longer held when reporting resumes.
    fn modifier_reporting_changed(&mut self, reporting: bool, dirty: &mut DirtyTracker) {
        self.alt_tracker = Default::default();
        let held = if reporting {
            self.pointer_modifiers.initial()
        } else {
            self.pointer_modifiers.forget();
            KeyMods::NONE
        };
        self.set_held_modifiers(held, dirty);
    }

    /// Record a mouse report's modifiers, including one consumed by coalescing.
    fn observe_pointer_modifiers(&mut self, modifiers: crossterm::event::KeyModifiers) {
        self.shift_pause.observe_mouse(modifiers);
        self.pointer_modifiers.observe_mouse(modifiers);
    }

    /// Bring held Ctrl and Shift in line with the latest mouse report while modifiers are reported.
    fn sync_pointer_modifiers(&mut self, dirty: &mut DirtyTracker) {
        if self.core.ctx.modifier_key_reporting_enabled() && !self.shift_pause.paused() {
            let held = self.pointer_modifiers.reconcile(self.held_modifiers);
            self.set_held_modifiers(held, dirty);
        }
    }

    fn set_held_modifiers(&mut self, modifiers: KeyMods, dirty: &mut DirtyTracker) {
        if self.held_modifiers == modifiers {
            return;
        }
        self.held_modifiers = modifiers;
        self.core
            .broadcast_component_event(ComponentEvent::Modifiers(modifiers));
        self.apply_lifecycle_updates(dirty);
    }

    /// Adopt a title requested through [`crate::Context::set_title`], returning whether it
    /// differs from the current one and so needs a frame to reach the host.
    fn apply_pending_title_request(&mut self) -> bool {
        match self.core.ctx.take_title_request() {
            Some(title) if self.title.as_deref() != Some(title.as_str()) => {
                self.title = Some(title);
                true
            }
            _ => false,
        }
    }

    #[cfg(feature = "devtools")]
    fn apply_pending_devtools_request(&mut self) -> bool {
        match self.core.ctx.take_devtools_request() {
            Some(crate::core::runtime_env::DevToolsRequest::Show) => {
                self.set_devtools_visible(true)
            }
            Some(crate::core::runtime_env::DevToolsRequest::Hide) => {
                self.set_devtools_visible(false)
            }
            Some(crate::core::runtime_env::DevToolsRequest::Toggle) => {
                let visible = self.devtools_state.borrow().visible;
                self.set_devtools_visible(!visible)
            }
            None => false,
        }
    }

    #[cfg(not(feature = "devtools"))]
    fn apply_pending_devtools_request(&mut self) -> bool {
        self.core.ctx.take_devtools_request().is_some()
    }

    /// Resolve the opt-in root viewport background to a concrete fill style.
    ///
    /// `ScreenBackground::Theme` tracks the *active root theme* — the theme of
    /// the realized root node — so apps that swap themes via a root
    /// `ThemeProvider` (rather than re-building the `App`) keep the backdrop in
    /// sync. Falls back to the startup app theme before the first reconcile.
    pub(crate) fn resolved_screen_background(&self) -> Option<ratatui::style::Style> {
        let app_root = self.app_content_root_node();
        let theme = if self.core.tree.is_valid(app_root) {
            self.core.tree.node(app_root).active_theme()
        } else {
            &self.core.theme
        };
        self.screen_background
            .resolve(theme)
            .map(crate::backend::ratatui_backend::common::to_ratatui_style)
    }

    fn app_content_root_node(&self) -> crate::core::node::NodeId {
        let root = self.core.tree.root;
        if self.core.extra_root_element.is_some() && self.core.tree.is_valid(root) {
            let node = self.core.tree.node(root);
            if matches!(node.kind, crate::core::node::NodeKind::ZStack(_))
                && let Some(&base) = node.children.first()
            {
                return base;
            }
        }
        root
    }

    /// Serve pending snapshot requests from the frame just painted. Returns whether any callback
    /// ran, since a callback's message is queued outside the loop's usual drain.
    fn apply_pending_ui_snapshot_request(&mut self) -> crate::Result<bool> {
        let pending = self.core.ctx.take_pending_ui_snapshot();
        if pending.is_empty() {
            return Ok(false);
        }
        let ran_callbacks = !pending.callbacks.is_empty();
        let screen_background = self.resolved_screen_background();
        let interaction = self.headless_interaction();
        let _animations = self.core.capture_animations();
        let snapshot = crate::ui_snapshot::build_ui_snapshot(
            &self.core.tree,
            self.core.ctx.viewport(),
            interaction,
            self.core.ctx.env().effect_phase.get(),
            screen_background,
            &crate::ui_snapshot::UiSnapshotOptions::default(),
        );
        pending.deliver(snapshot)?;
        Ok(ran_callbacks)
    }

    /// Hand the frame just painted to `Context::observe_painted_frames` subscribers. Returns
    /// whether any callback ran.
    fn deliver_painted_frame(&self) -> bool {
        let env = self.core.ctx.env();
        env.paint_observers
            .deliver(env.now(), || self.capture_painted_frame())
    }

    /// Rect of the widget carrying `key`, if it is in the current tree.
    #[cfg(test)]
    fn rect_for_key(&self, key: &crate::core::element::Key) -> Option<crate::style::Rect> {
        self.core
            .tree
            .iter()
            .find(|node| node.key.as_ref() == Some(key))
            .map(|node| node.rect)
    }

    fn rect_for_automation_id(
        &self,
        automation_id: &crate::automation::AutomationId,
    ) -> Option<crate::style::Rect> {
        self.core
            .tree
            .iter()
            .find(|node| node.automation_id.as_ref() == Some(automation_id))
            .map(|node| node.rect)
    }

    /// Run one scripted action, then settle the frame it produced.
    fn headless_action(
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

    /// Answer every queued control request. Returns whether the UI changed.
    fn drain_control_requests(&mut self) -> bool {
        let mut dirty = false;
        loop {
            let Some(request) = self.control_queue.pop() else {
                return dirty;
            };
            dirty |= self.handle_control(request);
        }
    }

    /// Run one control command on the UI thread and reply to the client.
    ///
    /// Returns whether the UI changed and needs repainting.
    fn handle_control(&mut self, request: control::ControlRequest) -> bool {
        use control::{ControlCommand, ControlReply};

        if request.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            let _ = request.reply.send(ControlReply::Err {
                code: "CANCELLED",
                message: format!("request `{}` was cancelled", request.id),
            });
            return false;
        }
        if std::time::Instant::now() >= request.deadline {
            let _ = request.reply.send(ControlReply::Err {
                code: "DEADLINE_EXCEEDED",
                message: format!("request `{}` expired before execution", request.id),
            });
            return false;
        }
        let command = match control::parse_command(&request.command) {
            Ok(command) => command,
            Err(message) => {
                let _ = request.reply.send(ControlReply::Err {
                    code: "MALFORMED_REQUEST",
                    message,
                });
                return false;
            }
        };

        let mut dirty = false;
        let reply = match command {
            ControlCommand::Hello => ControlReply::Ok(
                format!(
                    "{{\"protocol\":1,\"max_request_bytes\":65536,\"max_response_bytes\":16777216,\
                     \"semantic_json\":{},\"png\":{},\"semantic_value_redaction\":true,\
                     \"pixel_redaction\":false,\
                     \"semantic_selectors\":true,\"persistent_operations\":true,\
                     \"controlled_clock\":{}}}",
                    cfg!(feature = "ui-snapshot-json"),
                    cfg!(feature = "ui-snapshot-png"),
                    self.core.ctx.env().clock.mode() == crate::automation::ClockMode::Controlled
                )
                .into_bytes(),
            ),
            ControlCommand::Ping => ControlReply::Ok(b"pong".to_vec()),
            ControlCommand::Keys => ControlReply::Ok(self.control_keys().into_bytes()),
            ControlCommand::Quit => {
                self.core.ctx.request_quit();
                ControlReply::Ok(Vec::new())
            }
            ControlCommand::Highlight(target) => match self.control_highlight(target.as_ref()) {
                Ok(message) => {
                    dirty = true;
                    ControlReply::Ok(message.into_bytes())
                }
                Err(err) => ControlReply::Err {
                    code: "TARGET_ERROR",
                    message: err.to_string(),
                },
            },
            ControlCommand::Act(script) => {
                match self.control_act(&script, request.deadline, &request.cancelled) {
                    Ok(payload) => {
                        dirty = true;
                        ControlReply::Ok(payload)
                    }
                    Err(err) => ControlReply::Err {
                        code: automation_error_code(&err),
                        message: err.to_string(),
                    },
                }
            }
            ControlCommand::Snapshot(format) => match self.control_snapshot(format) {
                Ok(payload) if payload.len() <= control::MAX_RESPONSE_BYTES => {
                    ControlReply::Ok(payload)
                }
                Ok(payload) => ControlReply::Err {
                    code: "RESPONSE_TOO_LARGE",
                    message: format!(
                        "response is {} bytes; limit is {}",
                        payload.len(),
                        control::MAX_RESPONSE_BYTES
                    ),
                },
                Err(err) => ControlReply::Err {
                    code: "SNAPSHOT_ERROR",
                    message: err.to_string(),
                },
            },
        };

        let _ = request.reply.send(reply);
        dirty
    }

    /// Newline-separated automation IDs currently in the tree.
    ///
    /// This is the client's index of what it can target, the way a browser tool
    /// lists element refs.
    fn control_keys(&self) -> String {
        let semantic_tree = self.core.semantic_tree(self.focus.focused);
        let mut ids: Vec<String> = semantic_tree
            .nodes()
            .filter_map(|node| node.automation_id.as_ref().map(|id| id.as_ref().to_owned()))
            .collect();
        ids.sort();
        ids.dedup();
        ids.join("\n")
    }

    /// Run an action script against the live tree.
    fn control_act(
        &mut self,
        script: &str,
        deadline: std::time::Instant,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> std::result::Result<Vec<u8>, crate::automation::AutomationError> {
        let actions = crate::ui_snapshot::compile_script(script)?;
        let mut checkpoint_results = Vec::new();
        for action in &actions {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Err(crate::automation::AutomationError::Cancelled);
            }
            if std::time::Instant::now() >= deadline {
                return Err(crate::automation::AutomationError::DeadlineExceeded);
            }
            let bounds = self.core.viewport();
            if let Some(checkpoint) = self.control_action(action, bounds, deadline, cancelled)? {
                for artifact in checkpoint.artifacts {
                    if let Some(path) = artifact.path {
                        checkpoint_results.push(path.display().to_string());
                    } else if let Some(bytes) = artifact.bytes {
                        checkpoint_results.push(String::from_utf8_lossy(&bytes).into_owned());
                    }
                }
            }
        }
        Ok(checkpoint_results.join("\n").into_bytes())
    }

    /// Run one action against the live tree.
    fn control_action(
        &mut self,
        action: &crate::automation::AutomationStep,
        bounds: crate::style::Rect,
        deadline: std::time::Instant,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> std::result::Result<
        Option<crate::automation::Checkpoint>,
        crate::automation::AutomationError,
    > {
        let mut host = HeadlessActionHost {
            runner: self,
            bounds,
            deadline: Some(deadline),
            cancelled: Some(cancelled),
            controlled_operations: false,
        };
        crate::session::execute_operation(&mut host, &action.kind)
    }

    /// The inspector highlight rect, if one is set.
    pub(crate) fn highlight(&self) -> Option<crate::style::Rect> {
        self.highlight
    }

    /// Outline a widget by automation ID, or clear the outline.
    fn control_highlight(&mut self, target: Option<&control::HighlightTarget>) -> Result<String> {
        let Some(target) = target else {
            self.highlight = None;
            return Ok(String::new());
        };
        let rect = match target {
            control::HighlightTarget::AutomationId(id) => {
                let id = crate::automation::AutomationId::try_new(id.clone()).map_err(|error| {
                    std::io::Error::other(format!("invalid automation ID: {error}"))
                })?;
                self.rect_for_automation_id(&id).ok_or_else(|| {
                    std::io::Error::other(format!(
                        "no widget with automation ID `{}` is currently rendered",
                        id.as_ref()
                    ))
                })?
            }
            control::HighlightTarget::Cell(x, y) => self
                .smallest_rect_at(*x, *y)
                .ok_or_else(|| std::io::Error::other(format!("no widget covers cell {x},{y}")))?,
        };
        self.highlight = Some(rect);
        Ok(format!("{},{} {}x{}", rect.x, rect.y, rect.w, rect.h))
    }

    /// Rect of the smallest widget covering a cell.
    ///
    /// Smallest rather than topmost: an inspector should land on the leaf a user
    /// would say they are pointing at, not the panel that happens to contain it.
    fn smallest_rect_at(&self, x: u16, y: u16) -> Option<crate::style::Rect> {
        let (x, y) = (i16::try_from(x).ok()?, i16::try_from(y).ok()?);
        self.core
            .tree
            .iter()
            .map(|node| node.rect)
            .filter(|rect| {
                rect.w > 0
                    && rect.h > 0
                    && x >= rect.x
                    && y >= rect.y
                    && x < rect.x.saturating_add(rect.w as i16)
                    && y < rect.y.saturating_add(rect.h as i16)
            })
            .min_by_key(|rect| u32::from(rect.w) * u32::from(rect.h))
    }

    /// Capture the live UI in the requested format.
    fn control_snapshot(&mut self, format: control::SnapshotFormat) -> Result<Vec<u8>> {
        if let Some(id) = self.core.duplicate_automation_id() {
            return Err(std::io::Error::other(format!("duplicate automation ID `{id}`")).into());
        }
        let _highlight =
            crate::backend::ratatui_backend::common::push_render_highlight(self.highlight);
        let _animations = self.core.capture_animations();
        let _snapshot = crate::ui_snapshot::build_ui_snapshot(
            &self.core.tree,
            self.core.viewport(),
            self.headless_interaction(),
            self.core.ctx.env().effect_phase.get(),
            self.resolved_screen_background(),
            &crate::ui_snapshot::UiSnapshotOptions::default(),
        );
        let semantics = self.core.semantic_tree(self.focus.focused);

        match format {
            control::SnapshotFormat::Markdown => {
                Ok(crate::automation::semantic_markdown(&semantics))
            }
            control::SnapshotFormat::Json => {
                #[cfg(feature = "ui-snapshot-json")]
                {
                    Ok(crate::automation::semantic_json(&semantics))
                }
                #[cfg(not(feature = "ui-snapshot-json"))]
                {
                    Err(
                        std::io::Error::other("JSON snapshots need `--features ui-snapshot-json`")
                            .into(),
                    )
                }
            }
            control::SnapshotFormat::Png => {
                #[cfg(feature = "ui-snapshot-png")]
                {
                    _snapshot.to_png_default()
                }
                #[cfg(not(feature = "ui-snapshot-png"))]
                {
                    Err(
                        std::io::Error::other("PNG snapshots need `--features ui-snapshot-png`")
                            .into(),
                    )
                }
            }
        }
    }

    /// Lay out and resolve focus for one off-screen frame.
    ///
    /// Mirrors the root-init sequence of [`Self::run`] without touching a
    /// terminal, and is the unit both headless capture paths build on.
    fn headless_render(&mut self, bounds: crate::style::Rect) {
        // Mount or unmount the panel exactly as the terminal render paths do,
        // so a snapshot or recording that toggles DevTools actually captures it.
        #[cfg(feature = "devtools")]
        self.install_devtools_overlay();
        self.push_drag_layout_collapse_hint();
        self.core.render_element(
            bounds,
            None,
            self.focus.focused_key.as_ref(),
            self.mouse.hovered,
        );
        self.pop_drag_layout_collapse_hint();
        self.sync_runtime_keymap_config();
        self.restore_focus_after_closed_overlays();
        self.apply_pending_focus_request();
        focus::restore_focus(
            &self.core.tree,
            &mut self.focus.focused,
            &mut self.focus.focused_key,
            &mut self.focus.focused_tag,
            self.focus.policy,
        );
        crate::app::focus_service::classify_focus_request(&self.core.tree, &mut self.focus.refs());
        self.ensure_overlay_focus();
        self.core.focus.update_from_tree(
            &self.core.tree,
            self.focus.focused,
            self.focus.focused_key.as_ref(),
        );
    }

    /// Dispatch one scripted key and settle the frame it produced.
    ///
    /// Each key gets its own dispatch, message drain, and re-render, mirroring
    /// the event loop. Batching them instead makes every keystroke act on a stale
    /// tree, so a typed string collapses to its last character.
    fn headless_dispatch_key(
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

    /// Focus and pointer state for an off-screen capture.
    fn headless_interaction(
        &self,
    ) -> crate::backend::ratatui_backend::capture_render::CaptureInteraction<'_> {
        let (drag_preview_node, drag_preview_grab_offset) = match &self.drag.active {
            ActiveDrag::DragDrop(d)
                if d.started && matches!(d.preview, crate::widgets::DragPreview::Element) =>
            {
                let node = self
                    .core
                    .tree
                    .is_valid(d.source_id)
                    .then(|| self.core.tree.node(d.source_id).kind.drag_preview_child())
                    .flatten();
                let grab_offset = d.preview_snapshot_anchor.and_then(|r| {
                    if r.x < 0 || r.y < 0 || r.w == 0 || r.h == 0 {
                        return None;
                    }
                    let gx = (i32::from(d.start_x) - i32::from(r.x))
                        .clamp(0, i32::from(r.w.saturating_sub(1)))
                        as u16;
                    let gy = (i32::from(d.start_y) - i32::from(r.y))
                        .clamp(0, i32::from(r.h.saturating_sub(1)))
                        as u16;
                    Some((gx, gy))
                });
                (node, grab_offset)
            }
            _ => (None, None),
        };
        let static_caret_node = self.preserved_caret_node();
        let caret_node = crate::app::caret::caret_owner_node(
            &self.core.tree,
            self.focus.focused,
            static_caret_node,
        );
        crate::backend::ratatui_backend::capture_render::CaptureInteraction {
            copy_feedback: Some(&self.copy_feedback),
            focused: self.focus.focused,
            static_caret_node,
            hovered: self.mouse.hovered,
            mouse_pos: self.mouse.last_mouse.get(),
            vim_mode: caret_node
                .and_then(|id| self.widgets.text_area_vim_state.get(&id))
                .map(|state| state.mode),
            drag_preview_node,
            drag_preview_grab_offset,
        }
    }

    /// Capture the current tree as a frame, without a terminal.
    fn headless_frame(&self, bounds: crate::style::Rect) -> crate::capture::CapturedFrame {
        let _animations = crate::animation::registry::set_render_registry(
            std::rc::Rc::clone(&self.core.ctx.env().animations),
            self.core.ctx.env().clock.elapsed(),
            crate::animation::registry::PaintExtent::Full,
        );
        let _highlight =
            crate::backend::ratatui_backend::common::push_render_highlight(self.highlight);
        crate::backend::ratatui_backend::capture_render::render_to_captured_frame_with_interaction(
            &self.core.tree,
            bounds,
            self.headless_interaction(),
            self.core.ctx.env().effect_phase.get(),
            self.resolved_screen_background(),
        )
    }

    /// Advance the synthetic clock by `total`, capturing a frame every `step`.
    ///
    /// Animations tick in clamped increments so a long hold cannot skip a
    /// transition, matching how the event loop paces its own frames.
    fn headless_hold(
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
    fn run_headless_record(mut self, config: headless_record::HeadlessRecordConfig) -> Result<()> {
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
    fn headless_advance_clock(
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
            self.update_animation_cycle(&mut dirty);
            self.drain_messages_and_commands(&mut dirty)?;
            if dirty.is_dirty() {
                self.headless_render(bounds);
            }
            remaining = remaining.saturating_sub(step);
        }

        // One more ticker pass so a reveal that landed on the last step still
        // rebuilds the view, then a settle render for the capture.
        let mut dirty = DirtyTracker::default();
        self.update_animation_cycle(&mut dirty);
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
    fn headless_settle(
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
            self.update_animation_cycle(&mut dirty);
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
    fn run_headless_snapshot(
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
    fn run_headless_automation(mut self) -> Result<()> {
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

    /// Run the application event loop.
    ///
    /// With `TUI_LIPAN_SNAPSHOT` set, this instead renders one frame off-screen,
    /// writes a snapshot artifact to that path, and returns without entering raw
    /// mode. `TUI_LIPAN_SNAPSHOT_VIEWPORT`, `_VIEWPORTS`, `_FRAMES`, `_FOCUS`,
    /// `_ADVANCE_MS`, and `_DIAGNOSTIC` tune the capture; see `docs/testing.md`.
    pub fn run(mut self) -> Result<()> {
        if let Some(config) = headless_record::HeadlessRecordConfig::from_env() {
            return self.run_headless_record(config?);
        }
        if let Some(config) = headless_snapshot::HeadlessSnapshotConfig::from_env() {
            return self.run_headless_snapshot(config?);
        }
        if std::env::var_os(HEADLESS_AUTOMATION_ENV).is_some() {
            return self.run_headless_automation();
        }
        crate::debug::init_logging();
        #[cfg(feature = "devtools")]
        {
            // The atomic was already set from config in AppRunner::new.
            // We only register the sink here because it needs the queue
            // which is owned by the runner and not available earlier.
            if self.devtools_config.logs {
                self.setup_devtools_log_sink();
            }
        }
        let debug_enabled = crate::debug::enabled();
        let panic_surface_mode = self.surface.mode();
        let mut exit_element: Option<Element> = None;
        let contrast_policy = self.contrast_policy;
        let panic_keyboard_enhancement = Arc::new(AtomicBool::new(false));
        let panic_theme_notifications = Arc::new(AtomicBool::new(false));
        let panic_input_control =
            crate::backend::ratatui_backend::terminal_handoff::input_handoff_slot();
        let hook_keyboard_enhancement = Arc::clone(&panic_keyboard_enhancement);
        let hook_theme_notifications = Arc::clone(&panic_theme_notifications);
        let hook_input_control = Arc::clone(&panic_input_control);
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            crate::backend::ratatui_backend::terminal_handoff::pause_input_from_slot(
                &hook_input_control,
            );
            crate::backend::ratatui_backend::restore_terminal_on_panic(
                panic_surface_mode,
                hook_keyboard_enhancement.load(Ordering::SeqCst),
                hook_theme_notifications.load(Ordering::SeqCst),
            );
            if debug_enabled {
                crate::debug::internal_log!("[tui-lipan] panic: {}", info);
            }
            default_hook(info);
        }));

        let result = (|| -> Result<()> {
            let (mut terminal, guard) = TerminalGuard::enter(
                self.surface.mode(),
                self.mouse_enabled,
                self.require_utf8,
                panic_keyboard_enhancement.as_ref(),
            )?;
            self.core
                .ctx
                .env()
                .host_cursor_style
                .set(guard.host_cursor_style);
            self.core
                .ctx
                .env()
                .host_drag_and_drop
                .set_supported(crate::style::host_speaks_drag_and_drop());
            #[cfg(feature = "terminal")]
            {
                self.core.tree.host_cursor_style = guard.host_cursor_style;
            }
            let mut guard = guard;
            // Route the stop signals through the loop for as long as we own the
            // terminal, so a stop — ours, an external `kill -TSTP`, or a tty
            // access from the background — releases it first.
            let _stop_signal_guard =
                crate::app::job_control::install_stop_handler(!self.surface.mode().is_inline());
            self.refresh_host_terminal_colors(false, None);

            // Startup probing above deliberately finishes before the platform reader takes
            // ownership of terminal input.
            let platform_input = PlatformInputCoordinator::start(
                &self.surface,
                self.host_terminal_color_refresh_enabled(),
                self.core.ctx.host_terminal_colors(),
                Arc::clone(&panic_input_control),
            )?;
            if platform_input.owns_fullscreen_input() && self.host_terminal_color_refresh_enabled()
            {
                let notifications_enabled = guard.enable_theme_notifications()?;
                panic_theme_notifications.store(notifications_enabled, Ordering::SeqCst);
            }

            // Root init runs once with the initial viewport.
            {
                let size = terminal.size()?;

                let bounds = self.content_bounds(size.width, size.height);
                self.core.ctx.set_viewport(bounds);
                self.last_bounds = bounds;
                self.core.init();
                self.sync_runtime_config_after_init();

                if self.apply_pending_devtools_request() {
                    self.core.ctx.request_full_repaint();
                }

                // Perform an initial render pass to build the tree and resolve focus.
                self.core.note_layout_host_size(size.width, size.height);
                self.push_drag_layout_collapse_hint();
                self.core.render_element(
                    bounds,
                    None,
                    self.focus.focused_key.as_ref(),
                    self.mouse.hovered,
                );
                self.pop_drag_layout_collapse_hint();
                // Honor a focus request issued during the initial expand
                // (root `init()` or any child component's `init()`) before
                // falling back to the first focusable node.
                self.restore_focus_after_closed_overlays();
                self.apply_pending_focus_request();
                focus::restore_focus(
                    &self.core.tree,
                    &mut self.focus.focused,
                    &mut self.focus.focused_key,
                    &mut self.focus.focused_tag,
                    self.focus.policy,
                );
                crate::app::focus_service::classify_focus_request(
                    &self.core.tree,
                    &mut self.focus.refs(),
                );
                self.ensure_overlay_focus();
                self.core.focus.update_from_tree(
                    &self.core.tree,
                    self.focus.focused,
                    self.focus.focused_key.as_ref(),
                );
            }

            // Initial render.
            self.render(&mut terminal)?;

            // Held only for its Drop, which unlinks the socket when run() ends.
            let mut _control_guard = None;
            if let Some(path) = control::control_path() {
                // Send into the channel the loop actually drains, so a request wakes it.
                match platform_input.sender() {
                    Some(sender) => {
                        _control_guard = Some(control::spawn(
                            path.clone(),
                            self.control_queue.clone(),
                            sender,
                        )?);
                        crate::debug::internal_log!(
                            "[tui-lipan] control socket at {}",
                            path.display()
                        );
                    }
                    None => {
                        crate::debug::internal_log!(
                            "[tui-lipan] control socket disabled: no input channel to wake"
                        );
                    }
                }
            }

            #[cfg(feature = "terminal")]
            let terminal_wake_pending = Rc::new(std::cell::Cell::new(false));
            #[cfg(feature = "terminal")]
            let terminal_waker: Option<Rc<dyn Fn()>> = platform_input.sender().map(|sender| {
                let pending = terminal_wake_pending.clone();
                Rc::new(move || {
                    if !pending.replace(true) && sender.send(RunnerEvent::TerminalMutation).is_err()
                    {
                        pending.set(false);
                    }
                }) as Rc<dyn Fn()>
            });
            let event_rx = &platform_input;
            // Background commands wake the loop through its event channel; without this, their
            // messages would wait for the next unrelated event or idle timeout.
            let command_wake_pending = Arc::new(AtomicBool::new(false));
            let _command_wake_hook = platform_input.sender().map(|sender| {
                CommandWakeHook::install(&self.core.command_wake, &command_wake_pending, sender)
            });
            #[cfg(feature = "image")]
            let _image_ready_wake =
                crate::backend::ratatui_backend::renderers::image::wake_on_protocol_ready(
                    &self.core.command_wake,
                );
            #[cfg(unix)]
            let mut host_hung_up_at: Option<Instant> = None;

            let mut pending_event: Option<RunnerEvent> = None;
            let mut host_color_refresh_quiet_until: Option<Instant> = None;
            // The dirty level of a pass whose draw waits for queued input, and whether it
            // was continuous work.
            // A held-back frame: its level, whether it is continuous, and whether only input
            // aimed at the DevTools panel dirtied it.
            let mut deferred_frame: Option<(DirtyLevel, bool, bool)> = None;
            // When queued input first held back a frame; cleared once one is presented.
            let mut input_batch_started: Option<Instant> = None;
            // Continuous work shares one phase-preserving presentation deadline.
            // A frame held for the frame clock: its level, when it is due, and whether only input
            // aimed at the DevTools panel dirtied it.
            let mut paced_frame: Option<(DirtyLevel, Instant, bool)> = None;
            let mut frame_clock = frame_clock::FrameClock::new(self.frame_interval);
            let mut input_answer_until: Option<Instant> = None;
            // A snapshot callback ran after the last paint and may have queued a message.
            let mut snapshot_answered = false;
            // Last terminal size we observed. Used as a fallback for missed
            // SIGWINCH/Resize events (see the size-poll check below).
            let mut last_known_size = terminal.size().unwrap_or_default();
            let mut last_size_poll = Instant::now();

            while !self.core.ctx.should_quit() {
                #[cfg(feature = "profiling-tracing")]
                let frame_start = Instant::now();

                let mut dirty = DirtyTracker::default();
                self.apply_lifecycle_updates(&mut dirty);
                if std::mem::take(&mut self.render_stability_pending) {
                    dirty.merge_continuous_level(DirtyLevel::Full);
                }
                // Whether this pass handled nothing but pointer motion, a drag, or the wheel.
                let mut pointer_motion_only = false;
                let modifier_reporting = self.core.ctx.modifier_key_reporting_enabled();
                if !modifier_reporting || self.core.ctx.modifier_key_reporting_keeps_shift() {
                    self.shift_pause.reset();
                }
                let modifier_reporting = modifier_reporting && !self.shift_pause.paused();
                if guard.set_modifier_key_reporting(modifier_reporting)? {
                    self.modifier_reporting_changed(modifier_reporting, &mut dirty);
                }
                #[cfg(feature = "devtools")]
                self.ingest_pending_devtools_logs();
                if let Some((level, continuous, devtools_only)) = deferred_frame.take() {
                    dirty.merge_held_frame(level, continuous, devtools_only);
                }
                // The last partial paint kept a terminal's previous native image. Present the
                // pending replacement now rather than when unrelated input next arrives.
                #[cfg(feature = "terminal-images")]
                if crate::backend::ratatui_backend::renderers::image::take_deferred_presentation() {
                    dirty.mark_paint();
                }
                #[cfg(feature = "terminal")]
                if let Some(wake) = &terminal_waker {
                    self.core.tree.set_terminal_mutation_waker(wake.clone());
                }
                let mut poll_timeout = self.update_animation_cycle(&mut dirty);
                if let Some((_, due, _)) = paced_frame {
                    poll_timeout = poll_timeout.min(due.saturating_duration_since(Instant::now()));
                }
                if let Some(remaining) = host_color_refresh_wait_remaining(
                    host_color_refresh_quiet_until,
                    Instant::now(),
                ) {
                    poll_timeout = poll_timeout.min(remaining);
                }

                // Fallback for missed Resize events. In fullscreen mode the
                // loop relies on crossterm delivering a Resize event (driven by
                // SIGWINCH) to redraw. Some compositors — e.g. a tiling WM
                // reflowing our window after a neighbor closes — resize the PTY
                // without that event reaching us, so the UI stays at the old
                // size until the next unrelated input. Poll the real size and
                // force a full redraw when it drifts. Only relevant on the
                // background-reader (fullscreen) path; inline mode reads events
                // on the main thread and relies on ratatui autoresize.
                //
                // The poll keeps its own cadence rather than the loop's. Asking the host for its
                // size is not free - crossterm opens and closes `/dev/tty` for every answer - and
                // this loop turns once per input event, which pointer motion alone can make
                // hundreds of times a second. A reader that watches the size itself needs no poll.
                let size_poll_due = event_rx.receiver().is_some()
                    && !platform_input.watches_window_size()
                    && last_size_poll.elapsed() >= SIZE_POLL_INTERVAL;
                if size_poll_due {
                    last_size_poll = Instant::now();
                }
                if size_poll_due
                    && let Ok(size) = terminal.size()
                    && size != last_known_size
                {
                    last_known_size = size;
                    host_color_refresh_quiet_until =
                        Some(deferred_host_color_refresh_deadline(Instant::now()));
                    crate::debug::internal_log!("[tui-lipan] dirty: resize (size poll)");
                    dirty.mark_full();
                }

                if self.sync_mouse_capture_preference(&mut terminal)? {
                    dirty.mark_full();
                }
                #[cfg(feature = "terminal")]
                platform_input.sync_pixel_mouse(self.core.tree.has_terminal_pixel_mouse());

                #[cfg_attr(not(unix), allow(unused_mut))]
                // The message a snapshot callback sent is its caller's answer; it must not wait for
                // unrelated input.
                let mut actual_timeout = if dirty.is_dirty()
                    || pending_event.is_some()
                    || !self.core.queue.borrow().is_empty()
                    || std::mem::take(&mut snapshot_answered)
                {
                    Duration::from_millis(0)
                } else {
                    poll_timeout.max(Duration::from_millis(1))
                };
                #[cfg(unix)]
                if let Some(hung_up_at) = host_hung_up_at {
                    let remaining = HOST_HANG_UP_GRACE.saturating_sub(hung_up_at.elapsed());
                    if remaining.is_zero() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "the host terminal hung up",
                        )
                        .into());
                    }
                    actual_timeout = actual_timeout.min(remaining);
                }

                let maybe_event = if let Some(ev) = pending_event.take() {
                    Some(ev)
                } else {
                    self.recv_event(actual_timeout, event_rx)?
                };
                let maybe_event = match maybe_event {
                    Some(RunnerEvent::HostTerminalColorRefreshRequested) => {
                        host_color_refresh_quiet_until =
                            Some(deferred_host_color_refresh_deadline(Instant::now()));
                        self.request_host_terminal_color_refresh_from_event();
                        None
                    }
                    Some(RunnerEvent::HostColorScheme(scheme)) => {
                        // A scheme change usually comes with a new palette: keep the re-probe.
                        if self.apply_host_color_scheme(scheme) {
                            dirty.mark_full();
                        }
                        host_color_refresh_quiet_until =
                            Some(deferred_host_color_refresh_deadline(Instant::now()));
                        self.request_host_terminal_color_refresh_from_event();
                        None
                    }
                    Some(RunnerEvent::HostTerminalColors(colors)) => {
                        if self.apply_host_terminal_colors(colors, true) {
                            dirty.mark_full();
                        }
                        None
                    }
                    Some(RunnerEvent::InputError(message)) => {
                        return Err(std::io::Error::other(message).into());
                    }
                    #[cfg(unix)]
                    Some(RunnerEvent::HostDragAndDrop(event)) => {
                        let (update_level, started) = self.core.on_host_drag_and_drop(event);
                        self.apply_root_update(&mut dirty, update_level);
                        if started {
                            self.end_pointer_gesture_for_host_drag();
                            dirty.mark_paint();
                        }
                        None
                    }
                    #[cfg(unix)]
                    Some(RunnerEvent::HostHungUp) => {
                        host_hung_up_at.get_or_insert_with(Instant::now);
                        None
                    }
                    #[cfg(feature = "terminal")]
                    Some(RunnerEvent::TerminalMutation) => {
                        terminal_wake_pending.set(false);
                        dirty.mark_terminal_graphics();
                        None
                    }
                    Some(RunnerEvent::Command) => {
                        // Cleared before this pass drains commands, so a later send wakes again.
                        command_wake_pending.store(false, Ordering::Release);
                        None
                    }
                    Some(RunnerEvent::Control) => {
                        if self.drain_control_requests() {
                            dirty.mark_full();
                        }
                        None
                    }
                    #[cfg(all(unix, not(target_arch = "wasm32")))]
                    Some(RunnerEvent::Pointer { event, sub_cell }) => {
                        self.mouse.sub_cell.set(Some(sub_cell));
                        Some(event)
                    }
                    Some(RunnerEvent::Terminal(event)) => {
                        if matches!(event, CEvent::Mouse(_)) {
                            self.mouse.sub_cell.set(None);
                        }
                        Some(event)
                    }
                    None => None,
                };
                if let Some(event) = maybe_event {
                    let answer_window = match &event {
                        CEvent::Key(_) | CEvent::Paste(_) => true,
                        CEvent::Mouse(mouse) => !matches!(
                            mouse.kind,
                            crossterm::event::MouseEventKind::Moved
                                | crossterm::event::MouseEventKind::Drag(_)
                        ),
                        _ => false,
                    };
                    if answer_window {
                        input_answer_until = Some(Instant::now() + Duration::from_millis(50));
                    }
                    // Whatever this event dirties is DevTools' own when it goes to the panel.
                    let devtools_event = self.begin_devtools_event(&event, &dirty);
                    match event {
                        CEvent::FocusGained => {
                            self.set_window_focused(true, &mut dirty);
                            self.animation.reset_blink();
                            host_color_refresh_quiet_until =
                                Some(deferred_host_color_refresh_deadline(Instant::now()));
                            self.request_host_terminal_color_refresh_from_event();
                            dirty.mark_paint();
                        }
                        CEvent::FocusLost => {
                            self.set_window_focused(false, &mut dirty);
                            self.alt_tracker = Default::default();
                            self.shift_pause.reset();
                            self.pointer_modifiers.forget();
                            self.set_held_modifiers(KeyMods::NONE, &mut dirty);
                            self.animation.reset_blink();
                            dirty.mark_paint();
                        }
                        CEvent::Key(k) => {
                            let alt_side = self.alt_tracker.update(k);
                            self.shift_pause.observe_key(k);
                            self.pointer_modifiers.forget();
                            #[cfg(feature = "terminal")]
                            if let Some(mods) = modifier_key_state(k)
                                && self.refresh_terminal_link_hover_at_pointer(mods)
                            {
                                dirty.mark_paint();
                            }
                            #[cfg(feature = "terminal")]
                            if self.core.ctx.modifier_key_reporting_enabled() {
                                let mut mods = key_modifier_state(k);
                                mods.alt_side = alt_side;
                                if matches!(
                                    k.code,
                                    crossterm::event::KeyCode::Modifier(
                                        crossterm::event::ModifierKeyCode::LeftAlt
                                            | crossterm::event::ModifierKeyCode::RightAlt
                                            | crossterm::event::ModifierKeyCode::IsoLevel3Shift
                                    )
                                ) {
                                    mods.alt = alt_side != crate::AltSide::Unknown;
                                }
                                self.set_held_modifiers(mods, &mut dirty);
                            }
                            let repeat = k.kind == crossterm::event::KeyEventKind::Repeat;
                            if let Some(mut key) = to_key_event(k) {
                                key.mods.alt_side = alt_side;
                                if matches!(key.code, KeyCode::Esc)
                                    && matches!(self.drag.active, ActiveDrag::DragDrop(_))
                                    && self.cancel_drag_drop()
                                {
                                    self.animation.reset_blink();
                                    dirty.mark_full();
                                    continue;
                                }

                                self.animation.reset_blink();

                                #[cfg(feature = "devtools")]
                                let _devtools_guard = self
                                    .focus
                                    .focused
                                    .filter(|id| self.core.tree.is_valid(*id))
                                    .is_some_and(|id| {
                                        self.core.tree.node_has_ancestor_with_key(
                                            id,
                                            crate::devtools::DEVTOOLS_KEY,
                                        )
                                    })
                                    .then(crate::debug::suppress_devtools_log);

                                crate::debug::internal_log!(
                                    "[tui-lipan] event: key {:?}",
                                    key.code
                                );

                                let key_result = self.dispatch_layered_key_event(key, repeat);
                                self.notify_focus_change();

                                if self.drain_framework_effects() {
                                    dirty.mark_full();
                                }

                                if key_result.quit {
                                    crate::debug::internal_log!(
                                        "[tui-lipan] action: quit via key {:?}",
                                        key.code
                                    );
                                    self.core.ctx.quit();
                                    dirty.mark_full();
                                } else if let Some(level) = key_result.dirty_override {
                                    #[cfg(feature = "devtools")]
                                    self.apply_input_dirty(&mut dirty, level, "input:key");
                                    #[cfg(not(feature = "devtools"))]
                                    apply_dirty_level(&mut dirty, level);
                                } else if key_result.mark_full {
                                    #[cfg(feature = "devtools")]
                                    self.apply_input_dirty(
                                        &mut dirty,
                                        DirtyLevel::Full,
                                        "input:key",
                                    );
                                    #[cfg(not(feature = "devtools"))]
                                    dirty.mark_full();
                                } else if key_result.mark_layout {
                                    #[cfg(feature = "devtools")]
                                    self.apply_input_dirty(
                                        &mut dirty,
                                        DirtyLevel::LayoutOnly,
                                        "input:key",
                                    );
                                    #[cfg(not(feature = "devtools"))]
                                    dirty.mark_layout();
                                }

                                if key_result.terminal_shift_navigation {
                                    dirty.mark_layout();
                                }
                            }
                        }
                        CEvent::Paste(text) => {
                            self.animation.reset_blink();
                            if self
                                .dispatch_focused_paste(text.as_str(), crate::PasteOrigin::Terminal)
                            {
                                dirty.mark_layout();
                            }
                        }
                        CEvent::Mouse(m) if self.mouse_enabled => {
                            crate::debug::increment_mouse_events();
                            self.observe_pointer_modifiers(m.modifiers);

                            match self.classify_host_mouse(m) {
                                CoalescedPointer::Ignored => {}
                                CoalescedPointer::OutsideViewport => {
                                    self.apply_pointer_leave(&mut dirty);
                                }
                                CoalescedPointer::Inside(mut mouse) => {
                                    pointer_motion_only = matches!(
                                        mouse.kind,
                                        MouseKind::Moved
                                            | MouseKind::Drag(_)
                                            | MouseKind::ScrollUp
                                            | MouseKind::ScrollDown
                                    );
                                    let mut handled = false;

                                    let needs_motion = self.needs_mouse_motion();
                                    if matches!(mouse.kind, MouseKind::Moved) && !needs_motion {
                                        let (x, y) = self.to_content_coords(mouse.x, mouse.y);
                                        self.mouse.last_mouse.set(Some((x, y)));
                                        handled = true;
                                    }

                                    if !handled && matches!(mouse.kind, MouseKind::Drag(_)) {
                                        let mut sub_cell = self.mouse.sub_cell.get();
                                        let mut pending_non_drag: Option<(
                                            MouseEvent,
                                            Option<(u16, u16)>,
                                        )> = None;
                                        let mut left_viewport = false;
                                        while let Some(next_ev) = self.try_recv_event(event_rx)? {
                                            match split_pointer_event(next_ev) {
                                                Ok((next_ev, next_sub_cell)) => {
                                                    match self.convert_coalesced_pointer(
                                                        next_ev,
                                                        next_sub_cell,
                                                    ) {
                                                        CoalescedPointer::Inside(next_mouse) => {
                                                            if matches!(
                                                                next_mouse.kind,
                                                                MouseKind::Drag(_)
                                                            ) {
                                                                mouse = next_mouse;
                                                                sub_cell = next_sub_cell;
                                                            } else {
                                                                pending_non_drag = Some((
                                                                    next_mouse,
                                                                    next_sub_cell,
                                                                ));
                                                                break;
                                                            }
                                                        }
                                                        CoalescedPointer::OutsideViewport => {
                                                            left_viewport = true;
                                                            break;
                                                        }
                                                        CoalescedPointer::Ignored => {}
                                                    }
                                                }
                                                Err(other) => {
                                                    preserve_pending_event(
                                                        &mut pending_event,
                                                        *other,
                                                    );
                                                    break;
                                                }
                                            }
                                        }

                                        // Dispatch the (possibly coalesced) drag event.
                                        // This is important for forwarding drag events to
                                        // terminal PTY applications that have mouse mode enabled.
                                        self.mouse.sub_cell.set(sub_cell);
                                        let drag_before =
                                            effective_active_drag_dirty_level(&self.drag);
                                        if self.dispatch_mouse(mouse) {
                                            let after =
                                                effective_active_drag_dirty_level(&self.drag);
                                            let hover_level = self.motion_hover_dirty_level();
                                            let level = mouse_dispatch_dirty_level(
                                                mouse.kind,
                                                drag_before,
                                                after,
                                                hover_level,
                                            );
                                            #[cfg(feature = "devtools")]
                                            self.apply_input_dirty(&mut dirty, level, "input:drag");
                                            #[cfg(not(feature = "devtools"))]
                                            apply_dirty_level(&mut dirty, level);
                                        }

                                        if left_viewport {
                                            self.apply_pointer_leave(&mut dirty);
                                        }

                                        if let Some((non_drag, non_drag_sub_cell)) =
                                            pending_non_drag
                                        {
                                            pointer_motion_only = false;
                                            self.mouse.sub_cell.set(non_drag_sub_cell);
                                            let drag_before =
                                                effective_active_drag_dirty_level(&self.drag);
                                            if self.dispatch_mouse(non_drag) {
                                                let after =
                                                    effective_active_drag_dirty_level(&self.drag);
                                                let hover_level = self.motion_hover_dirty_level();
                                                let level = mouse_dispatch_dirty_level(
                                                    non_drag.kind,
                                                    drag_before,
                                                    after,
                                                    hover_level,
                                                );
                                                #[cfg(feature = "devtools")]
                                                self.apply_input_dirty(
                                                    &mut dirty,
                                                    level,
                                                    "input:drag",
                                                );
                                                #[cfg(not(feature = "devtools"))]
                                                apply_dirty_level(&mut dirty, level);
                                            }
                                        }
                                        handled = true;
                                    }

                                    if !handled {
                                        if matches!(mouse.kind, MouseKind::Moved) {
                                            let mut sub_cell = self.mouse.sub_cell.get();
                                            let mut dispatched_coalesced_move = false;
                                            let mut left_viewport = false;
                                            while let Some(next_ev) =
                                                self.try_recv_event(event_rx)?
                                            {
                                                match split_pointer_event(next_ev) {
                                                    Ok((next_ev, next_sub_cell)) => {
                                                        match self.convert_coalesced_pointer(
                                                            next_ev,
                                                            next_sub_cell,
                                                        ) {
                                                            CoalescedPointer::Inside(
                                                                next_mouse,
                                                            ) => {
                                                                if matches!(
                                                                    next_mouse.kind,
                                                                    MouseKind::Moved
                                                                ) {
                                                                    mouse = next_mouse;
                                                                    sub_cell = next_sub_cell;
                                                                } else {
                                                                    self.mouse
                                                                        .sub_cell
                                                                        .set(sub_cell);
                                                                    if self.dispatch_mouse(mouse) {
                                                                        let hover_level = self
                                                                        .motion_hover_dirty_level();
                                                                        apply_dirty_level(
                                                                        &mut dirty,
                                                                        mouse_dispatch_dirty_level(
                                                                            mouse.kind,
                                                                            None,
                                                                            None,
                                                                            hover_level,
                                                                        ),
                                                                    );
                                                                    }
                                                                    dispatched_coalesced_move =
                                                                        true;
                                                                    pointer_motion_only = false;
                                                                    self.mouse
                                                                        .sub_cell
                                                                        .set(next_sub_cell);
                                                                    let drag_before =
                                                                        active_drag_dirty_level(
                                                                            &self.drag.active,
                                                                        );
                                                                    if self
                                                                        .dispatch_mouse(next_mouse)
                                                                    {
                                                                        let after =
                                                                            active_drag_dirty_level(
                                                                                &self.drag.active,
                                                                            );
                                                                        let hover_level = self
                                                                        .motion_hover_dirty_level();
                                                                        let level =
                                                                        mouse_dispatch_dirty_level(
                                                                            next_mouse.kind,
                                                                            drag_before,
                                                                            after,
                                                                            hover_level,
                                                                        );
                                                                        #[cfg(
                                                                            feature = "devtools"
                                                                        )]
                                                                        self.apply_input_dirty(
                                                                            &mut dirty,
                                                                            level,
                                                                            "input:mouse",
                                                                        );
                                                                        #[cfg(not(
                                                                            feature = "devtools"
                                                                        ))]
                                                                        apply_dirty_level(
                                                                            &mut dirty, level,
                                                                        );
                                                                    }
                                                                    break;
                                                                }
                                                            }
                                                            CoalescedPointer::OutsideViewport => {
                                                                left_viewport = true;
                                                                break;
                                                            }
                                                            CoalescedPointer::Ignored => {}
                                                        }
                                                    }
                                                    Err(other) => {
                                                        preserve_pending_event(
                                                            &mut pending_event,
                                                            *other,
                                                        );
                                                        break;
                                                    }
                                                }
                                            }
                                            if left_viewport {
                                                self.apply_pointer_leave(&mut dirty);
                                            } else if !dispatched_coalesced_move {
                                                self.mouse.sub_cell.set(sub_cell);
                                                if self.dispatch_mouse(mouse) {
                                                    let hover_level =
                                                        self.motion_hover_dirty_level();
                                                    apply_dirty_level(
                                                        &mut dirty,
                                                        mouse_dispatch_dirty_level(
                                                            mouse.kind,
                                                            None,
                                                            None,
                                                            hover_level,
                                                        ),
                                                    );
                                                }
                                            }
                                        } else if matches!(
                                            mouse.kind,
                                            MouseKind::ScrollUp | MouseKind::ScrollDown
                                        ) {
                                            // Coalesce consecutive scroll events of the
                                            // same direction into a single dispatch.  A
                                            // fast scroll wheel can emit many events
                                            // between frames; processing each one
                                            // individually triggers a full render per tick.
                                            let mut count: u16 = 1;
                                            let direction = mouse.kind;
                                            let mut left_viewport = false;
                                            while let Some(next_ev) =
                                                self.try_recv_event(event_rx)?
                                            {
                                                match split_pointer_event(next_ev) {
                                                    Ok((next_ev, next_sub_cell)) => {
                                                        match self.convert_coalesced_pointer(
                                                            next_ev,
                                                            next_sub_cell,
                                                        ) {
                                                            CoalescedPointer::Inside(
                                                                next_mouse,
                                                            ) => {
                                                                if next_mouse.kind == direction {
                                                                    count = count.saturating_add(1);
                                                                    // Keep the latest position
                                                                    mouse = MouseEvent {
                                                                        kind: direction,
                                                                        ..next_mouse
                                                                    };
                                                                } else {
                                                                    // Different event - dispatch the
                                                                    // coalesced scroll first, then handle
                                                                    // the non-scroll event.
                                                                    let level = self
                                                                        .dispatch_mouse_scroll_level(
                                                                            mouse, count,
                                                                        );
                                                                    if level.is_dirty() {
                                                                        // Neither a scrolled view nor a
                                                                        // scrolled terminal reruns view().
                                                                        apply_dirty_level(
                                                                            &mut dirty, level,
                                                                        );
                                                                        #[cfg(feature = "devtools")]
                                                            self.note_attribution(
                                                                crate::devtools::state::UpdateSource::Input(
                                                                    "input:scroll",
                                                                ),
                                                                level,
                                                            );
                                                                    }
                                                                    if self
                                                                        .dispatch_mouse(next_mouse)
                                                                    {
                                                                        #[cfg(
                                                                            feature = "devtools"
                                                                        )]
                                                                        self.apply_input_dirty(
                                                                            &mut dirty,
                                                                            DirtyLevel::Full,
                                                                            "input:mouse",
                                                                        );
                                                                        #[cfg(not(
                                                                            feature = "devtools"
                                                                        ))]
                                                                        dirty.mark_full();
                                                                    }
                                                                    count = 0; // Already dispatched
                                                                    pointer_motion_only = false;
                                                                    break;
                                                                }
                                                            }
                                                            CoalescedPointer::OutsideViewport => {
                                                                left_viewport = true;
                                                                break;
                                                            }
                                                            CoalescedPointer::Ignored => {}
                                                        }
                                                    }
                                                    Err(other) => {
                                                        preserve_pending_event(
                                                            &mut pending_event,
                                                            *other,
                                                        );
                                                        break;
                                                    }
                                                }
                                            }
                                            let level = if count > 0 {
                                                self.dispatch_mouse_scroll_level(mouse, count)
                                            } else {
                                                DirtyLevel::None
                                            };
                                            if level.is_dirty() {
                                                // A scrolled view is re-reconciled from the
                                                // cached element tree so newly visible children
                                                // are laid out, and a scrolled terminal is only
                                                // repainted; neither reruns view().
                                                apply_dirty_level(&mut dirty, level);
                                                #[cfg(feature = "devtools")]
                                                self.note_attribution(
                                                    crate::devtools::state::UpdateSource::Input(
                                                        "input:scroll",
                                                    ),
                                                    level,
                                                );
                                            }
                                            if left_viewport {
                                                self.apply_pointer_leave(&mut dirty);
                                            }
                                        } else {
                                            let drag_before =
                                                effective_active_drag_dirty_level(&self.drag);
                                            if self.dispatch_mouse(mouse) {
                                                let after =
                                                    effective_active_drag_dirty_level(&self.drag);
                                                let hover_level = self.motion_hover_dirty_level();
                                                let level = mouse_dispatch_dirty_level(
                                                    mouse.kind,
                                                    drag_before,
                                                    after,
                                                    hover_level,
                                                );
                                                #[cfg(feature = "devtools")]
                                                self.apply_input_dirty(
                                                    &mut dirty,
                                                    level,
                                                    "input:mouse",
                                                );
                                                #[cfg(not(feature = "devtools"))]
                                                apply_dirty_level(&mut dirty, level);
                                            }
                                        }
                                    }
                                }
                            }
                            // After coalescing, so Ctrl and Shift follow the newest report.
                            self.sync_pointer_modifiers(&mut dirty);
                        }
                        CEvent::Resize(_, _) => {
                            host_color_refresh_quiet_until =
                                Some(deferred_host_color_refresh_deadline(Instant::now()));
                            // Coalesce consecutive resize events, keeping only
                            // the final dimensions.  A window drag can flood the
                            // channel with many Resize events between frames;
                            // processing each one individually triggers a full
                            // render per tick.
                            while let Some(next_ev) = self.try_recv_event(event_rx)? {
                                if matches!(next_ev, RunnerEvent::Terminal(CEvent::Resize(_, _))) {
                                    // Discard intermediate resize - the terminal
                                    // backend will query the real size on draw.
                                    continue;
                                }
                                // Non-resize event: stop coalescing and preserve
                                // the event for the next loop iteration.
                                preserve_pending_event(&mut pending_event, next_ev);
                                break;
                            }

                            // In inline mode, ratatui computes the next viewport from the
                            // previous cursor offset plus the live backend cursor. Repositioning
                            // the cursor before draw pins the viewport and breaks shell reflow
                            // following (fzf-style behavior).
                            if matches!(self.drag.active, ActiveDrag::Scrollbar(_)) {
                                self.drag.scrollbar_recalc = true;
                            }
                            #[cfg(feature = "image")]
                            self.pause_images_after_resize();
                            if matches!(self.surface.mode(), SurfaceMode::InlineTranscript { .. }) {
                                self.surface.inline.transcript_expanded = true;
                                self.surface.inline.transcript_reset_pending = true;
                                self.surface.inline.expanded_live_viewport_height = 0;
                                self.surface.inline.last_terminal_size = (0, 0);
                                self.last_frame_snapshot = None;
                                self.scroll_diff_snapshot = None;
                                self.last_scroll_frames.clear();
                                crate::debug::internal_log!(
                                    "[tui-lipan] dirty: resize (transcript expand)"
                                );
                                dirty.mark_full();
                            } else {
                                crate::debug::internal_log!("[tui-lipan] dirty: resize");
                                dirty.mark_full();
                            }
                        }
                        _ => {}
                    }
                    self.end_devtools_event(devtools_event, &mut dirty);
                }

                self.drain_messages_and_commands(&mut dirty)?;

                if self.apply_framework_commands() {
                    dirty.mark_full();
                }

                // A FocusIn refresh is commonly followed by resize events. Keep
                // the request pending until queued events drain and focus/resize
                // activity has been quiet briefly, then pause whichever input
                // reader owns the terminal and perform one complete OSC 4/10/11
                // probe.
                let host_color_refresh = if pending_event.is_some() {
                    false
                } else if let Some(next) = self.try_recv_event(event_rx)? {
                    preserve_pending_event(&mut pending_event, next);
                    false
                } else if host_color_refresh_wait_remaining(
                    host_color_refresh_quiet_until,
                    Instant::now(),
                )
                .is_some()
                {
                    false
                } else {
                    host_color_refresh_quiet_until = None;
                    if self.take_host_terminal_color_refresh_request() {
                        self.refresh_host_terminal_colors(true, Some(&platform_input))
                    } else {
                        false
                    }
                };

                // Suspend between frames, before anything is drawn. The resume
                // arms the handoff repaint, so the next iteration redraws over
                // whatever the shell left behind.
                if self.run_pending_suspend() {
                    continue;
                }

                self.update_mouse_pointer(terminal.backend_mut())?;
                self.flush_host_drag_and_drop(terminal.backend_mut())?;
                let ctx_repaint = self.core.take_full_repaint_request();
                let devtools_request = self.apply_pending_devtools_request();
                let handoff_repaint = take_handoff_full_repaint_request();
                if handoff_repaint {
                    // Basic capture comes back with the terminal, but all-motion
                    // tracking (1003) does not: forget it so the next render
                    // re-enables it and hover keeps working.
                    self.mouse_all_motion_enabled = false;
                    self.terminal.pointer.invalidate();
                }
                let force_host_redraw =
                    ctx_repaint || handoff_repaint || devtools_request || host_color_refresh;
                if force_host_redraw {
                    dirty.mark_full();
                }

                if self.core.ctx.env().focus_request.borrow().is_some() {
                    dirty.mark_full();
                }

                if self.apply_pending_title_request()
                    || terminal
                        .backend()
                        .default_background_differs(self.core.ctx.host_default_background())
                {
                    dirty.mark_paint();
                }

                if self.sync_mouse_capture_preference(&mut terminal)? {
                    dirty.mark_full();
                }

                if self.core.has_pending_transcript_entries() {
                    dirty.mark_paint();
                }

                if self.surface.is_transcript() && self.surface.inline.transcript_reset_pending {
                    dirty.mark_full();
                }

                let now = Instant::now();
                // A held-back frame joins whatever this pass dirtied, or draws on its own once due.
                if let Some((level, _, devtools_only)) =
                    paced_frame.take_if(|(_, due, _)| dirty.is_dirty() || now >= *due)
                {
                    dirty.merge_held_frame(level, true, devtools_only);
                }
                let frame_level = dirty.level();

                // When keyboard input is already queued, bring the tree up to date but
                // present this pass's frame together with the next one, so a burst of
                // keys (an unbracketed paste, key repeat) draws once. The tree must
                // still be reconciled per event: the next key acts on the props, focus
                // and overlays this one produced, and a controlled input fed a stale
                // value would collapse a typed string to its last character. Only the
                // draw waits. Forced repaints and inline surfaces are never held back,
                // and the budget keeps a stream that never drains from starving frames.
                if frame_level.is_dirty()
                    && !force_host_redraw
                    && !self.surface.is_inline()
                    && !self.core.ctx.should_quit()
                    && input_batch_started
                        .is_none_or(|started| now.duration_since(started) < INPUT_BATCH_BUDGET)
                    && keyboard_input_queued(&mut pending_event, || self.try_recv_event(event_rx))?
                {
                    input_batch_started.get_or_insert(now);
                    let carried = self.reconcile_for_queued_input(&mut terminal, frame_level)?;
                    deferred_frame = Some((
                        carried,
                        dirty.continuous_frame() || pointer_motion_only,
                        dirty.devtools_input_only(),
                    ));
                    #[cfg(feature = "profiling-tracing")]
                    tracing::trace!(
                        target: "tui_lipan::perf",
                        "frame draw deferred: keyboard input queued",
                    );
                    continue;
                }
                input_batch_started = None;

                let input_answering = input_answer_until.is_some_and(|until| now < until);
                let continuous = (dirty.continuous_frame() || pointer_motion_only)
                    && !force_host_redraw
                    && !input_answering;
                if let Some(due) = frame_clock.due(continuous, now) {
                    paced_frame = Some((frame_level, due, dirty.devtools_input_only()));
                    continue;
                }

                self.frame_rendered = false;
                self.host_frame_presented = false;
                #[cfg(feature = "devtools")]
                self.note_devtools_frame_provenance(&dirty);
                match frame_level {
                    DirtyLevel::Full => {
                        if force_host_redraw {
                            if ctx_repaint || handoff_repaint {
                                terminal.backend_mut().invalidate_host_state();
                            }
                            invalidate_previous_frame(&mut terminal);
                            self.last_frame_snapshot = None;
                            self.scroll_diff_snapshot = None;
                        }
                        self.render(&mut terminal)?;
                    }
                    DirtyLevel::LayoutOnly => self.render_layout_only(&mut terminal)?,
                    DirtyLevel::PaintOnly => {
                        self.render_paint_only(&mut terminal)?;
                    }
                    DirtyLevel::DamagePaintOnly => {
                        self.render_damage_paint_only(&mut terminal)?;
                    }
                    #[cfg(feature = "terminal")]
                    DirtyLevel::TerminalGraphicsOnly => {
                        self.render_terminal_graphics_only(&mut terminal)?;
                    }
                    #[cfg(feature = "terminal")]
                    DirtyLevel::TerminalPaintOnly => {
                        self.render_terminal_paint_only(&mut terminal)?;
                    }
                    DirtyLevel::None => {}
                }

                #[cfg(feature = "devtools")]
                if self.devtools_panel_refresh_wait(Instant::now()) == Some(Duration::ZERO) {
                    self.render_devtools_panel_refresh(&mut terminal)?;
                }

                if self.host_frame_presented {
                    frame_clock.presented(Instant::now());
                }
                if self.frame_rendered {
                    snapshot_answered = self.apply_pending_ui_snapshot_request()?;
                    snapshot_answered |= self.deliver_painted_frame();
                    #[cfg(feature = "terminal")]
                    {
                        snapshot_answered |= self
                            .core
                            .ctx
                            .env()
                            .terminal_presentation_observers
                            .take_delivered();
                    }
                }

                #[cfg(feature = "profiling-tracing")]
                tracing::trace!(
                    target: "tui_lipan::perf",
                    frame_ms = frame_start.elapsed().as_secs_f64() * 1000.0,
                    dirty = ?frame_level
                );
            }

            if let Some(f) = &self.exit_view_fn {
                exit_element = Some((f)(&self.core.component, &self.core.ctx));
            }

            // Exit path has two branches:
            // - Transcript mode: finish_inline_exit replays the full committed
            //   document (history only, no live viewport), then if an exit view
            //   was provided it is appended as the final transcript entry.
            // - Ephemeral / Fullscreen: finish_inline_exit positions the cursor
            //   below the viewport and prints a newline to scroll it into view.
            let include_live_viewport = exit_element.is_none();

            self.terminal.reset_cursor(terminal.backend_mut())?;
            self.finish_inline_exit(&mut terminal, include_live_viewport)?;

            if self.surface.is_transcript()
                && let Some(element) = exit_element.take()
            {
                self.clear_inline_transcript_surface_for_exit(&mut terminal)?;
                self.flush_inline_element_commit(&mut terminal, element)?;
                terminal.backend_mut().flush()?;
            }

            self.core.shutdown();
            Ok(())
        })();

        panic_keyboard_enhancement.store(false, Ordering::SeqCst);
        panic_theme_notifications.store(false, Ordering::SeqCst);

        if result.is_ok()
            && let Some(element) = exit_element
            && let Err(err) = exit_view::render(element, contrast_policy, self.terminal_bg)
        {
            crate::debug::internal_log!("[tui-lipan] exit view error: {}", err);
        }

        if let Err(err) = &result {
            crate::debug::internal_log!("[tui-lipan] error: {}", err);
        }

        #[cfg(feature = "devtools")]
        crate::debug::clear_devtools_log_sink();

        result
    }

    /// Set focus to the given node, updating the focused id, key, tag, and
    /// resetting the blink animation so the cursor is immediately visible.
    pub(crate) fn set_focus(&mut self, id: NodeId) {
        self.focus.focused = Some(id);
        self.focus.focused_key = self.core.tree.node(id).key.clone();
        self.focus.focused_tag = Some(crate::layout::tag::tag_of_node(self.core.tree.node(id)));
        self.animation.reset_blink();
    }

    pub(crate) fn content_bounds(&self, width: u16, height: u16) -> Rect {
        self.surface.content_bounds(width, height)
    }

    pub(crate) fn overlay_bounds(&self, width: u16, height: u16) -> Rect {
        self.surface.overlay_bounds(width, height)
    }

    pub(crate) fn sync_runtime_overlay_bounds(&mut self, width: u16, height: u16) {
        self.core.note_layout_host_size(width, height);
        self.core.set_inline_overlay_bounds(
            Some(self.surface.overlay_bounds(width, height)),
            self.surface.auto_popover_expand_bounds(width, height),
        );
    }

    #[cfg(test)]
    pub(crate) fn convert_mouse_event(
        &self,
        event: crossterm::event::MouseEvent,
    ) -> Option<MouseEvent> {
        match self.classify_host_mouse(event) {
            CoalescedPointer::Inside(mouse) => Some(mouse),
            CoalescedPointer::OutsideViewport | CoalescedPointer::Ignored => None,
        }
    }

    fn classify_host_mouse(&self, event: crossterm::event::MouseEvent) -> CoalescedPointer {
        let Some(mouse) = to_mouse_event(event) else {
            return CoalescedPointer::Ignored;
        };
        match self
            .surface
            .convert_mouse_event(mouse, self.surface.inline.viewport_metrics)
        {
            Some(mouse) => CoalescedPointer::Inside(mouse),
            None => CoalescedPointer::OutsideViewport,
        }
    }

    /// A coalesced pointer report, with its sub-cell position recorded as the one a forwarded report
    /// should carry.
    ///
    /// Coalescing keeps the newest report and drops the ones behind it, so the sub-cell position has
    /// to follow the report that is kept: it travels beside the event rather than inside it, and
    /// stale pixels within the right cell are a pointer that jitters where it should glide. Its
    /// modifiers are recorded for the same reason.
    fn convert_coalesced_pointer(
        &mut self,
        event: CEvent,
        sub_cell: Option<(u16, u16)>,
    ) -> CoalescedPointer {
        let CEvent::Mouse(event) = event else {
            return CoalescedPointer::Ignored;
        };
        self.observe_pointer_modifiers(event.modifiers);
        let converted = self.classify_host_mouse(event);
        if matches!(converted, CoalescedPointer::Inside(_)) {
            self.mouse.sub_cell.set(sub_cell);
        }
        converted
    }

    pub(crate) fn set_viewport_metrics(&mut self, area: ratatui::layout::Rect) {
        self.surface.inline.viewport_metrics = ViewportMetrics {
            x: area.x,
            y: area.y,
            width: area.width,
            height: area.height,
        };
        if self.surface.is_transcript() && self.surface.inline.transcript_expanded {
            self.surface.inline.expanded_live_viewport_height = area.height.max(1);
        }
    }

    fn finish_inline_exit(
        &mut self,
        terminal: &mut crate::backend::ratatui_backend::Terminal,
        include_live_viewport: bool,
    ) -> Result<()> {
        if !self.surface.is_inline() || self.surface.inline.viewport_metrics.height == 0 {
            return Ok(());
        }

        if self.surface.is_transcript() {
            self.replay_inline_transcript_document(terminal, include_live_viewport)?;
            terminal.backend_mut().flush()?;
            return Ok(());
        }

        let size = terminal.size()?;
        if size.height == 0 {
            return Ok(());
        }

        let below_viewport = self
            .surface
            .inline
            .viewport_metrics
            .y
            .saturating_add(self.surface.inline.viewport_metrics.height);
        let row = below_viewport.min(size.height.saturating_sub(1));

        execute!(terminal.backend_mut(), MoveTo(0, row), Print("\n"))?;
        terminal.backend_mut().flush()?;
        Ok(())
    }

    /// Read one inline-surface event on the UI thread, waiting at most `timeout`.
    fn recv_inline_event(
        input: &PlatformInputCoordinator,
        timeout: Duration,
    ) -> Result<Option<RunnerEvent>> {
        #[cfg(unix)]
        {
            use crate::backend::ratatui_backend::host_input::HostEvent;

            let Some(reader) = &input.inline else {
                return Ok(None);
            };
            Ok(match reader.read(timeout)? {
                HostEvent::Input(event) => Some(RunnerEvent::Terminal(event)),
                HostEvent::Pointer(event, sub_cell) => {
                    Some(RunnerEvent::Pointer { event, sub_cell })
                }
                HostEvent::HungUp => Some(RunnerEvent::HostHungUp),
                HostEvent::ThemeRefresh | HostEvent::Quiet => None,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = input;
            if crossterm::event::poll(timeout)? {
                return Ok(Some(RunnerEvent::Terminal(crossterm::event::read()?)));
            }
            Ok(None)
        }
    }

    fn recv_event(
        &self,
        timeout: Duration,
        input: &PlatformInputCoordinator,
    ) -> Result<Option<RunnerEvent>> {
        if self.surface.is_inline() {
            return Self::recv_inline_event(input, timeout);
        }
        recv_channel(input.receiver(), timeout)
    }

    fn try_recv_event(&self, input: &PlatformInputCoordinator) -> Result<Option<RunnerEvent>> {
        if self.surface.is_inline() {
            return Self::recv_inline_event(input, Duration::ZERO);
        }
        try_recv_channel(input.receiver())
    }

    /// Run the reconcile half of a frame at `level` without drawing it, and return the level
    /// the eventual frame still owes: a paint when the tree was brought up to date here, else
    /// `level`.
    fn reconcile_for_queued_input(
        &mut self,
        terminal: &mut crate::backend::ratatui_backend::Terminal,
        level: DirtyLevel,
    ) -> Result<DirtyLevel> {
        type Reconcile<C> =
            fn(&mut AppRunner<C>, &mut crate::backend::ratatui_backend::Terminal) -> Result<()>;
        let reconcile: Option<Reconcile<C>> = match level {
            DirtyLevel::Full => Some(Self::render),
            DirtyLevel::LayoutOnly => Some(Self::render_layout_only),
            // Paint-only levels leave the tree as it is; the whole draw can wait.
            _ => None,
        };
        #[cfg_attr(
            not(any(feature = "terminal", feature = "devtools")),
            allow(unused_mut)
        )]
        let mut reconciled = false;
        if let Some(reconcile) = reconcile {
            self.skip_draw = true;
            let result = reconcile(self, terminal);
            self.skip_draw = false;
            result?;
            reconciled = true;
        }
        // The DevTools panel's own state changed outside the app's dirty scopes, typically its log
        // filter fed back by this key. The next key edits that value, so rebuild the panel too.
        #[cfg(feature = "devtools")]
        if self.devtools_panel_refresh_now {
            self.skip_draw = true;
            let result = self.render_devtools_panel_refresh(terminal);
            self.skip_draw = false;
            result?;
            reconciled = true;
        }
        // The draw is what normally reads live terminal screens and tells a terminal child it
        // gained or lost focus, or that it just asked for focus reports. The next queued key is
        // routed by the focus settled here, so the child must hear of that first. Reading a
        // live screen consumes its damage, so a frame that did owes an ordinary paint, which
        // repaints the retained tree without needing that damage.
        #[cfg(feature = "terminal")]
        {
            reconciled |= self.core.tree.refresh_live_terminals_detailed().changed;
            self.emit_terminal_focus_change();
        }
        Ok(if reconciled {
            DirtyLevel::PaintOnly
        } else {
            level
        })
    }
}

/// Keeps a command wake hook installed for the event loop's lifetime.
struct CommandWakeHook(crate::callback::CommandWake);

impl CommandWakeHook {
    /// Send one [`RunnerEvent::Command`] per wake until the loop clears `pending`.
    fn install(
        wake: &crate::callback::CommandWake,
        pending: &Arc<AtomicBool>,
        sender: mpsc::Sender<RunnerEvent>,
    ) -> Self {
        let pending = pending.clone();
        wake.set_hook(Some(Arc::new(move || {
            if !pending.swap(true, Ordering::AcqRel) && sender.send(RunnerEvent::Command).is_err() {
                pending.store(false, Ordering::Release);
            }
        })));
        Self(wake.clone())
    }
}

impl Drop for CommandWakeHook {
    fn drop(&mut self) {
        self.0.set_hook(None);
    }
}

fn recv_channel(
    rx: Option<&mpsc::Receiver<RunnerEvent>>,
    timeout: Duration,
) -> Result<Option<RunnerEvent>> {
    let Some(rx) = rx else {
        return Ok(None);
    };
    match rx.recv_timeout(timeout) {
        Ok(event) => Ok(Some(event)),
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "fullscreen input worker disconnected",
        )
        .into()),
    }
}

fn try_recv_channel(rx: Option<&mpsc::Receiver<RunnerEvent>>) -> Result<Option<RunnerEvent>> {
    let Some(rx) = rx else {
        return Ok(None);
    };
    match rx.try_recv() {
        Ok(event) => Ok(Some(event)),
        Err(mpsc::TryRecvError::Empty) => Ok(None),
        Err(mpsc::TryRecvError::Disconnected) => Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "fullscreen input worker disconnected",
        )
        .into()),
    }
}

#[cfg(feature = "image")]
pub(super) fn image_tick_floor_ms() -> u32 {
    static VALUE: OnceLock<u32> = OnceLock::new();
    *VALUE.get_or_init(|| {
        let fps = std::env::var("TUI_LIPAN_IMAGE_MAX_FPS")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(30)
            .max(1);
        (1_000 / fps).max(1)
    })
}

#[cfg(feature = "image")]
pub(super) fn image_tick_catchup_cap_ms() -> u32 {
    static VALUE: OnceLock<u32> = OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("TUI_LIPAN_IMAGE_MAX_CATCHUP_MS")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(100)
            .max(1)
    })
}

#[cfg(feature = "image")]
pub(super) fn image_resize_pause_ms() -> u32 {
    static VALUE: OnceLock<u32> = OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("TUI_LIPAN_IMAGE_RESIZE_PAUSE_MS")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0)
    })
}

#[cfg(feature = "image")]
pub(super) fn image_layout_stabilize_ms() -> u32 {
    static VALUE: OnceLock<u32> = OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("TUI_LIPAN_IMAGE_LAYOUT_STABILIZE_MS")
            .ok()
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(120)
            .max(1)
    })
}

#[cfg(test)]
mod run_tests;

/// Adapts [`AppRunner`] to the shared action executor.
///
/// The runner needs the viewport to re-render after each action, which the trait
/// does not carry, so it is bound here for the duration of one script.
struct HeadlessActionHost<'a, C: Component> {
    runner: &'a mut AppRunner<C>,
    bounds: crate::style::Rect,
    deadline: Option<std::time::Instant>,
    cancelled: Option<&'a std::sync::atomic::AtomicBool>,
    controlled_operations: bool,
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
