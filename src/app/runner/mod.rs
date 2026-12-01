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
use crate::backend::ratatui_backend::render::JoinIndex;
#[cfg(feature = "image")]
use crate::backend::ratatui_backend::renderers::image::image_protocol_ready_epoch;
use crate::callback::{Callback, ScopeId};
use crate::clipboard::{ClipboardConfig, ClipboardProvider, ClipboardService};
use crate::core::component::{Component, Context};
use crate::core::element::Element;
use crate::core::event::KeyMods;
use crate::core::event::{MouseEvent, MouseKind};
use crate::core::nested::ComponentEvent;
use crate::core::node::NodeId;
use crate::host::{HostEvent, HostModifiers, HostPointer};
use crate::runtime::{RuntimeCore, RuntimeCoreConfig};
use crate::style::{HostTerminalColors, Rect, Theme, query_host_colors};
use crate::widgets::SpinnerSpeed;
use input_queue::InputQueue;
use pass::{Redraw, Turn};
use pointer_burst::CoalescedPointer;

#[cfg(feature = "devtools")]
use crate::app::context::DevToolsConfig;
use crate::app::context::{App, ContrastPolicy, SurfaceMode, TextAreaNewlineBinding};
use crate::app::input::command_registry::CommandEntry;
use crate::app::input::convert::to_mouse_event;
use crate::app::input::focus;
use crate::app::input::keyboard;
use crate::app::input::keymap::{Action, Keymap, KeymapConfig, KeymapRuntime};
use crate::app::input::runtime_dispatch::{
    FrameworkSideEffect, RuntimeKeyDispatchConfig, RuntimeKeyDispatchState,
};

mod animation;
mod animation_ticker;
#[cfg(not(target_arch = "wasm32"))]
mod control;
#[cfg(not(target_arch = "wasm32"))]
mod control_commands;
mod drag;
pub(crate) mod events;
#[cfg(not(target_arch = "wasm32"))]
mod exit_view;
mod focus_events;
mod frame_clock;
mod frame_pacer;
#[cfg(feature = "terminal-images")]
mod graphics_plan;
#[cfg(not(target_arch = "wasm32"))]
mod headless;
#[cfg(not(target_arch = "wasm32"))]
mod headless_record;
#[cfg(not(target_arch = "wasm32"))]
mod headless_snapshot;
mod hosted;
mod input;
#[cfg(unix)]
pub(crate) mod input_coordinator;
mod input_queue;
mod key_dispatch;
mod late_paste;
mod messages;
mod mouse_clicks;
mod overlay;
mod pass;
mod pointer_burst;
mod render_service;
mod scroll_optimize;
mod surface_driver;
#[cfg(not(target_arch = "wasm32"))]
mod terminal;
#[cfg(not(target_arch = "wasm32"))]
mod terminal_loop;
#[cfg(not(target_arch = "wasm32"))]
mod terminal_modes;
mod terminal_service;
#[cfg(not(target_arch = "wasm32"))]
mod terminal_services;
#[cfg(not(target_arch = "wasm32"))]
mod wait;

pub(crate) use crate::app::interaction_state::{
    ActiveDrag, AnimationState, DirtyLevel, DirtyTracker, DragState, FocusState,
    MouseTrackingState, ViewportMetrics, WidgetState,
};
pub use hosted::HostedApp;
use render_service::Screen;
use surface_driver::SurfaceDriver;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use terminal::TerminalManager;

#[derive(Clone, Debug, PartialEq, Eq)]
enum RunnerEvent {
    Host(HostEvent),
    /// Wakeup for a queued live-control request.
    Control,
    /// A background command queued a message or finished.
    Command,
    #[cfg(feature = "terminal")]
    TerminalMutation,
    /// The input reader resumed after an external handoff, or the host asked for a re-probe.
    HostTerminalColorRefreshRequested,
    /// The host terminal has gone away. Input has stopped; see [`HOST_HANG_UP_GRACE`].
    #[cfg(unix)]
    HostHungUp,
    InputError(String),
}

/// How input pastes when handling its key again would not.
#[derive(Clone, Copy, Debug)]
enum LastPaste {
    /// The pointer, from this source.
    Source(crate::clipboard::PasteSource),
    /// The last key of a chord.
    Chord(Action),
}

type ExitViewFn<C> = dyn Fn(&C, &Context<C>) -> Element;

const HEADLESS_AUTOMATION_ENV: &str = "TUI_LIPAN_AUTOMATION_HEADLESS";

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
    #[cfg(not(target_arch = "wasm32"))]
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
    #[cfg(not(target_arch = "wasm32"))]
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
    frame_rendered: bool,
    /// Reconcile without drawing: more keyboard input is queued, and this pass's frame
    /// is presented together with that input's.
    skip_draw: bool,
    host_frame_presented: bool,
    /// The latest paint, and what of it the host has not shown.
    pub(crate) presentation: crate::app::presentation::Presentation,
    /// Where the latest draw left its images.
    pub(crate) images: crate::backend::ratatui_backend::image_target::ImageTarget,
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
    #[cfg(not(target_arch = "wasm32"))]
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
    /// What input handled just now pasted from or by, besides the key itself.
    last_paste: Option<LastPaste>,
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
        let clock_mode = if std::env::var_os("TUI_LIPAN_SNAPSHOT").is_some()
            || std::env::var_os("TUI_LIPAN_RECORD").is_some()
            || std::env::var_os(HEADLESS_AUTOMATION_ENV).is_some()
        {
            crate::automation::ClockMode::Controlled
        } else {
            crate::automation::ClockMode::Realtime
        };
        Self::with_clock(app, component, props, clock_mode)
    }

    pub(crate) fn with_clock(
        app: App,
        component: C,
        props: C::Properties,
        clock_mode: crate::automation::ClockMode,
    ) -> Self {
        #[cfg(feature = "devtools")]
        crate::debug::set_devtools_logs_enabled(app.devtools_config.logs);

        let surface = SurfaceDriver::new(app.surface_mode);
        let inline_mode = surface.is_inline();
        let mouse_enabled = app.mouse_enabled.unwrap_or(!inline_mode);
        let mouse_capture_requested = Rc::new(Cell::new(mouse_enabled));
        let host_terminal_color_refresh_enabled = app.live_host_terminal_colors || app.system_theme;
        let clipboard_config = app.clipboard_config;
        let system_provider: Box<dyn ClipboardProvider> = app
            .clipboard_provider
            .unwrap_or_else(crate::clipboard::platform_provider);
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
        core.ctx.env().host.set_pane_policy(app.pane_policy);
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
            #[cfg(not(target_arch = "wasm32"))]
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
            #[cfg(not(target_arch = "wasm32"))]
            control_queue: control::ControlQueue::default(),
            highlight: None,
            last_bounds: crate::style::Rect::default(),
            dnd_snapshot_cells: std::cell::RefCell::new(None),
            frame_rendered: false,
            skip_draw: false,
            host_frame_presented: false,
            presentation: Default::default(),
            images: Default::default(),
            #[cfg(feature = "terminal-images")]
            graphics_plan_epoch: None,
            #[cfg(feature = "terminal-images")]
            native_terminal_plans: Default::default(),
            scroll_diff_snapshot: None,
            host_patched_rows: Vec::new(),
            recorded_caret: None,
            #[cfg(not(target_arch = "wasm32"))]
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
            last_paste: None,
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
        self.last_paste = Some(LastPaste::Source(source));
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
        crate::debug::set_devtools_log_sink(devtools_log_sink(
            Arc::clone(&self.devtools_log_queue),
            self.core.command_wake.clone(),
        ));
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
    fn begin_devtools_event(&self, event: &HostEvent, dirty: &DirtyTracker) -> DevtoolsEvent {
        DevtoolsEvent {
            app_work_before: dirty.begin_devtools_input(),
            #[cfg(feature = "devtools")]
            to_focus: matches!(event, HostEvent::Key(_) | HostEvent::Paste(_))
                && self.focus_in_devtools(),
            #[cfg(feature = "devtools")]
            pointer: matches!(event, HostEvent::Pointer(_)),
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

    /// Whether the app is to hear of modifier keys now.
    fn wants_modifier_reporting(&mut self) -> bool {
        let wanted = self.core.ctx.modifier_key_reporting_enabled();
        if !wanted || self.core.ctx.modifier_key_reporting_keeps_shift() {
            self.shift_pause.reset();
        }
        wanted && !self.shift_pause.paused()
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
    fn observe_pointer_modifiers(&mut self, modifiers: HostModifiers) {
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

    /// The inspector highlight rect, if one is set.
    pub(crate) fn highlight(&self) -> Option<crate::style::Rect> {
        self.highlight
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

    /// Initialize the app in `bounds`, build its tree and resolve what has focus.
    fn mount(&mut self, bounds: Rect) {
        self.core.ctx.set_viewport(bounds);
        self.last_bounds = bounds;
        self.core.init();
        self.sync_runtime_config_after_init();

        if self.apply_pending_devtools_request() {
            self.core.ctx.request_full_repaint();
        }

        // Perform an initial render pass to build the tree and resolve focus.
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
        crate::app::focus_service::classify_focus_request(&self.core.tree, &mut self.focus.refs());
        self.ensure_overlay_focus();
        self.core.focus.update_from_tree(
            &self.core.tree,
            self.focus.focused,
            self.focus.focused_key.as_ref(),
        );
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
        self.core.set_inline_overlay_bounds(
            Some(self.surface.overlay_bounds(width, height)),
            self.surface.auto_popover_expand_bounds(width, height),
        );
    }

    fn classify_host_mouse(&self, event: HostPointer) -> CoalescedPointer {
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

    /// Run the reconcile half of a frame at `level` without drawing it, and return the level
    /// the eventual frame still owes: a paint when the tree was brought up to date here, else
    /// `level`.
    fn reconcile_for_queued_input<S: Screen>(
        &mut self,
        screen: &mut S,
        level: DirtyLevel,
    ) -> Result<DirtyLevel> {
        type Reconcile<C, S> = fn(&mut AppRunner<C>, &mut S) -> Result<()>;
        let reconcile: Option<Reconcile<C, S>> = match level {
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
            let result = reconcile(self, screen);
            self.skip_draw = false;
            result?;
            reconciled = true;
        }
        // The DevTools panel's own state changed outside the app's dirty scopes, typically its log
        // filter fed back by this key. The next key edits that value, so rebuild the panel too.
        #[cfg(feature = "devtools")]
        if self.devtools_panel_refresh_now {
            self.skip_draw = true;
            let result = self.render_devtools_panel_refresh(screen);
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

/// Queues log lines for the DevTools panel of the app on this thread, and wakes it for those of
/// others. What this thread logs, a pass logs, and the next one shows.
#[cfg(feature = "devtools")]
fn devtools_log_sink(
    queue: Arc<Mutex<VecDeque<crate::debug::DevLogEntry>>>,
    wake: crate::callback::CommandWake,
) -> impl Fn(crate::debug::DevLogEntry) + Send + 'static {
    let ui_thread = std::thread::current().id();
    move |entry| {
        if let Ok(mut pending) = queue.lock() {
            pending.push_back(entry);
        }
        if std::thread::current().id() != ui_thread {
            wake.notify();
        }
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
