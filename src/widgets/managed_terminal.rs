//! Managed terminal widget with built-in PTY management.
//!
//! This composite widget wraps the low-level [`Terminal`] widget with automatic
//! PTY lifecycle management, providing a "batteries included" terminal that works
//! out of the box while still allowing low-level control when needed.
//!
//! # Example
//!
//! ```rust,ignore
//! use tui_lipan::prelude::*;
//!
//! // Simple usage - just works
//! ManagedTerminal::new()
//!     .config(TerminalPtyConfig::default().cwd("/home/user/projects"))
//!     .on_status(ctx.link().callback(|status| Msg::Status(status)))
//!
//! // With custom scrollback
//! ManagedTerminal::new()
//!     .scrollback(5000)
//!     .initial_size(120, 40)
//! ```
//!
//! For advanced use cases (custom PTY handling, multiple terminals, etc.),
//! use the low-level [`Terminal`] widget with [`TerminalPty`] directly.

mod output;

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use output::Taker;

use crate::callback::{Callback, CommandLink, Link};
use crate::core::component::{Component, Context, Update};
use crate::core::element::Element;
use crate::core::event::KeyMods;
use crate::style::{Length, Style, StyleSlot};
use crate::widgets::terminal::{
    Terminal, TerminalClipboardTarget, TerminalInputEvent, TerminalLinkEvent, TerminalLinkPattern,
    TerminalPathFilter, TerminalPty, TerminalPtyConfig, TerminalPtyEvent, TerminalScreen,
    TerminalScreenHandle, TerminalViewport,
};
use crate::widgets::{Text, VStack};

/// Managed terminal component with built-in PTY lifecycle management.
///
/// This component handles PTY spawning, resizing, scrollback management, and
/// all the internal wiring required for a functional terminal emulator.
#[derive(Clone)]
pub struct ManagedTerminal {
    props: ManagedTerminalProps,
}

/// UI-thread controls for one mounted [`ManagedTerminal`].
///
/// Obtained through [`ManagedTerminal::on_handle`]. Clones share the same mount and
/// become inert when it is removed. Keeping a handle never keeps a process alive.
#[derive(Clone)]
pub struct ManagedTerminalHandle(Weak<Link<ManagedTerminalMsg>>);

impl ManagedTerminalHandle {
    /// Launch if idle, exited or failed. Repeated requests while starting or ready do nothing.
    pub fn start(&self) {
        if let Some(link) = self.0.upgrade() {
            link.send(ManagedTerminalMsg::Start);
        }
    }

    /// Replace the running process and its screen, or start if stopped.
    /// Requests during an in-flight launch coalesce into that launch.
    pub fn restart(&self) {
        if let Some(link) = self.0.upgrade() {
            link.send(ManagedTerminalMsg::Restart);
        }
    }
}

const STARTING: &str = "Starting terminal...";

/// How long a failed write or resize waits for the reader to report an exit. A program that
/// has just exited fails writes before its exit arrives, and that exit is the real outcome.
const IO_FAILURE_GRACE: Duration =
    crate::widgets::terminal::EXIT_DRAIN_GRACE.saturating_add(Duration::from_secs(1));

/// Properties for configuring a managed terminal.
///
/// Build these with [`ManagedTerminal`]'s builder methods, or start from
/// [`ManagedTerminalProps::default()`] and assign fields. The struct is non-exhaustive so new
/// options can be added without breaking callers.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct ManagedTerminalProps {
    /// PTY configuration (shell, cwd, env vars, etc.)
    pub config: TerminalPtyConfig,
    /// Receive the control handle once at mount, before any automatic launch.
    pub on_handle: Option<Callback<ManagedTerminalHandle>>,
    /// Scrollback buffer size in lines.
    /// Default: `2000`.
    pub scrollback: usize,
    /// Initial terminal size in columns.
    /// Default: `120`.
    pub initial_cols: u16,
    /// Initial terminal size in rows.
    /// Default: `24`.
    pub initial_rows: u16,
    /// Callback for status changes (connecting, ready, error, exited)
    pub on_status: Option<Callback<ManagedTerminalStatus>>,
    /// Whether to auto-start the PTY on component init.
    /// Default: `true`.
    pub auto_start: bool,
    /// Text shown before the program starts and, with the error, when it fails to start.
    /// `None` always shows the terminal.
    pub placeholder: Option<Arc<str>>,
    /// Enable mouse forwarding to PTY.
    /// Default: `true`.
    pub forward_mouse: bool,
    /// Enable scroll wheel for scrollback.
    /// Default: `true`.
    pub scroll_wheel: bool,
    /// Scrollback lines per wheel tick, overriding the app-wide multiplier.
    /// Default: `None` (use the app-wide multiplier).
    pub scroll_wheel_multiplier: Option<u16>,
    /// Modifiers required to activate explicit OSC 8 links, detected plain-text URLs, and paths
    /// accepted by [`Self::link_paths`].
    /// Default: [`KeyMods::CTRL`]. Extra held modifiers are allowed.
    pub link_activation_mods: KeyMods,
    /// Style applied to a link under a pointer carrying the activation modifiers.
    /// Default: underline.
    pub link_hover_style: StyleSlot,
    /// Callback fired when a modified left click activates a link.
    pub on_link_activate: Option<Callback<TerminalLinkEvent>>,
    /// Callback fired when the modifier-hovered link changes (`None` on leave).
    pub on_link_hover: Option<Callback<Option<TerminalLinkEvent>>>,
    /// Decides which detected file paths are links. Default: `None` (paths are not links).
    pub link_paths: Option<TerminalPathFilter>,
    /// Custom plain-text link patterns recognized alongside URLs and accepted paths.
    pub link_patterns: Vec<TerminalLinkPattern>,
    /// Right-button routing inside terminal content.
    pub context_menu_policy: crate::widgets::TerminalContextMenuPolicy,
    /// Optional handler for a right-button press in the content viewport.
    pub on_context_menu: Option<Callback<crate::core::event::MouseEvent>>,
    /// Delay before applying a burst of terminal viewport resizes.
    /// Default: `16ms`. Use [`std::time::Duration::ZERO`] to apply every resize immediately.
    /// Interval used to coalesce bursts of PTY resize requests; zero applies each request.
    pub resize_debounce: Duration,
    /// Style for the terminal content
    pub style: crate::style::Style,
    /// Whether the terminal should be focusable
    pub focusable: bool,
    /// Whether the terminal participates in Tab / Shift+Tab traversal.
    pub tab_stop: bool,
    /// Callback fired when the terminal gains focus.
    pub on_focus: Option<Callback<()>>,
    /// Callback fired when the terminal loses focus.
    pub on_blur: Option<Callback<()>>,
    /// Custom width.
    /// Default: `Length::Flex(1)`.
    pub width: Length,
    /// Custom height.
    /// Default: `Length::Flex(1)`.
    pub height: Length,
}

impl Default for ManagedTerminalProps {
    fn default() -> Self {
        Self {
            config: TerminalPtyConfig::default(),
            on_handle: None,
            scrollback: 2000,
            initial_cols: 120,
            initial_rows: 24,
            on_status: None,
            auto_start: true,
            placeholder: Some(Arc::from(STARTING)),
            forward_mouse: true,
            scroll_wheel: true,
            scroll_wheel_multiplier: None,
            link_activation_mods: KeyMods::CTRL,
            link_hover_style: StyleSlot::Replace(Style::new().underline()),
            on_link_activate: None,
            on_link_hover: None,
            link_paths: None,
            link_patterns: Vec::new(),
            context_menu_policy: crate::widgets::TerminalContextMenuPolicy::default(),
            on_context_menu: None,
            resize_debounce: Duration::from_millis(16),
            style: crate::style::Style::default(),
            focusable: true,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            width: Length::Flex(1),
            height: Length::Flex(1),
        }
    }
}

/// Status events emitted by the managed terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManagedTerminalStatus {
    /// PTY is being initialized
    Starting,
    /// PTY is ready and accepting input
    Ready,
    /// Shell exited with status code, `128` plus the signal number when a signal ended it
    Exited(i32),
    /// The program could not start or its PTY failed while it was running.
    /// A failure after start keeps the program's output on screen.
    Error(Arc<str>),
}

impl ManagedTerminal {
    /// Create a new managed terminal with default settings.
    pub fn new() -> Self {
        Self {
            props: ManagedTerminalProps::default(),
        }
    }

    /// Set right-button routing inside terminal content. Defaults to menu-first routing.
    pub fn context_menu_policy(
        mut self,
        policy: crate::widgets::TerminalContextMenuPolicy,
    ) -> Self {
        self.props.context_menu_policy = policy;
        self
    }

    /// Set the PTY configuration.
    pub fn config(mut self, config: TerminalPtyConfig) -> Self {
        self.props.config = config;
        self
    }

    /// Receive controls for this mount once, before the first status event.
    /// Use with [`Self::auto_start`]`(false)` to wait for an explicit start.
    pub fn on_handle(mut self, callback: Callback<ManagedTerminalHandle>) -> Self {
        self.props.on_handle = Some(callback);
        self
    }

    /// Set the scrollback buffer size in lines.
    pub fn scrollback(mut self, lines: usize) -> Self {
        self.props.scrollback = lines;
        self
    }

    /// Set the initial terminal dimensions.
    pub fn initial_size(mut self, cols: u16, rows: u16) -> Self {
        self.props.initial_cols = cols.max(1);
        self.props.initial_rows = rows.max(1);
        self
    }

    /// Set callback for status changes.
    pub fn on_status(mut self, callback: Callback<ManagedTerminalStatus>) -> Self {
        self.props.on_status = Some(callback);
        self
    }

    /// Set whether to auto-start the PTY on init. Manual mounts emit no status until
    /// [`ManagedTerminalHandle::start`] or [`ManagedTerminalHandle::restart`] requests a launch.
    /// Default: `true`.
    pub fn auto_start(mut self, auto_start: bool) -> Self {
        self.props.auto_start = auto_start;
        self
    }

    /// Set the text shown before the program starts and, with the error, when it fails to start.
    pub fn placeholder(mut self, text: impl Into<Arc<str>>) -> Self {
        self.props.placeholder = Some(text.into());
        self
    }

    /// Set whether to forward mouse events to the PTY.
    pub fn forward_mouse(mut self, forward: bool) -> Self {
        self.props.forward_mouse = forward;
        self
    }

    /// Set whether scroll wheel controls scrollback.
    pub fn scroll_wheel(mut self, enabled: bool) -> Self {
        self.props.scroll_wheel = enabled;
        self
    }

    /// Override the app-wide mouse wheel step multiplier for scrollback.
    pub fn scroll_wheel_multiplier(mut self, multiplier: u16) -> Self {
        self.props.scroll_wheel_multiplier = Some(multiplier.max(1));
        self
    }

    /// Require these modifiers to activate a link with the left mouse button.
    ///
    /// The default is [`KeyMods::CTRL`]. Extra held modifiers are allowed.
    pub fn link_activation_mods(mut self, mods: KeyMods) -> Self {
        self.props.link_activation_mods = mods;
        self
    }

    /// Set the style applied to a link under a pointer carrying the activation modifiers.
    pub fn link_hover_style(mut self, style: Style) -> Self {
        self.props.link_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's hover style for an activatable link.
    pub fn extend_link_hover_style(mut self, style: Style) -> Self {
        self.props.link_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit an activatable link's hover style from the active theme.
    pub fn inherit_link_hover_style(mut self) -> Self {
        self.props.link_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set the link-hover style slot directly for composite forwarding.
    pub fn link_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.link_hover_style = slot;
        self
    }

    /// Handle a right-button press without changing selection or focus.
    /// The handler owns the full gesture. Mouse coordinates anchor an application-owned popup.
    pub fn on_context_menu(mut self, cb: Callback<crate::core::event::MouseEvent>) -> Self {
        self.props.on_context_menu = Some(cb);
        self
    }

    /// Set the callback for modified clicks on explicit OSC 8 links, plain-text URLs, paths
    /// accepted by [`Self::link_paths`], and matches from [`Self::link_pattern`] /
    /// [`Self::link_patterns`].
    pub fn on_link_activate(mut self, callback: Callback<TerminalLinkEvent>) -> Self {
        self.props.on_link_activate = Some(callback);
        self
    }

    /// Set the callback notified when the modifier-hovered link changes.
    /// See [`Terminal::on_link_hover`].
    pub fn on_link_hover(mut self, callback: Callback<Option<TerminalLinkEvent>>) -> Self {
        self.props.on_link_hover = Some(callback);
        self
    }

    /// Treat file paths in plain text as links when `filter` accepts them.
    /// See [`Terminal::link_paths`].
    pub fn link_paths(mut self, filter: TerminalPathFilter) -> Self {
        self.props.link_paths = Some(filter);
        self
    }

    /// Register a custom plain-text link matcher identified by `tag`.
    /// See [`Terminal::link_pattern`].
    pub fn link_pattern<S>(mut self, tag: u16, scanner: S) -> Self
    where
        S: crate::utils::hints::HintScanner + 'static,
    {
        self.props
            .link_patterns
            .push(TerminalLinkPattern::new(tag, scanner));
        self
    }

    /// Set the custom plain-text link matchers for this terminal.
    /// See [`Terminal::link_patterns`].
    pub fn link_patterns(
        mut self,
        patterns: impl IntoIterator<Item = TerminalLinkPattern>,
    ) -> Self {
        self.props.link_patterns = patterns.into_iter().collect();
        self
    }

    /// Set the window used to coalesce PTY and screen resizes.
    ///
    /// The first resize of a burst arms a single timer and the latest pending size
    /// is applied when it fires, so a continuous drag keeps reflowing at a steady
    /// cadence instead of stalling until the drag stops. A zero duration disables
    /// coalescing and applies each resize immediately.
    ///
    /// Coalescing matters beyond saving `ioctl` calls: a column change forces the
    /// screen to reflow, which drops every OSC 133 semantic mark, so an unthrottled
    /// width drag destroys shell-integration history.
    pub fn resize_debounce(mut self, delay: Duration) -> Self {
        self.props.resize_debounce = delay;
        self
    }

    /// Set the terminal content style.
    pub fn style(mut self, style: crate::style::Style) -> Self {
        self.props.style = style;
        self
    }

    /// Set whether the terminal is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.props.focusable = focusable;
        self
    }

    /// Set whether the terminal participates in Tab / Shift+Tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.props.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the terminal gains focus.
    pub fn on_focus(mut self, callback: Callback<()>) -> Self {
        self.props.on_focus = Some(callback);
        self
    }

    /// Set the callback fired when the terminal loses focus.
    pub fn on_blur(mut self, callback: Callback<()>) -> Self {
        self.props.on_blur = Some(callback);
        self
    }

    /// Set custom width.
    pub fn width(mut self, width: Length) -> Self {
        self.props.width = width;
        self
    }

    /// Set custom height.
    pub fn height(mut self, height: Length) -> Self {
        self.props.height = height;
        self
    }
}

impl Default for ManagedTerminal {
    fn default() -> Self {
        Self::new()
    }
}

impl From<ManagedTerminal> for Element {
    fn from(terminal: ManagedTerminal) -> Self {
        let props = terminal.props.clone();
        crate::child(move || terminal.clone(), props)
    }
}

// Internal messages for the component (exposed for Component trait implementation)
#[derive(Clone)]
pub enum ManagedTerminalMsg {
    /// PTY is ready and connected
    PtyReady(u64, TerminalPty, Arc<CommandLink<ManagedTerminalMsg>>),
    /// A deferred write failed after admission.
    WriteFailed(u64, &'static str, Arc<std::io::Error>),
    /// PTY event received (output, exited, error)
    PtyEvent(u64, TerminalPtyEvent),
    /// The program wrote something, which waits to be taken
    PtyOutput(u64),
    /// Terminal input event from user
    TerminalInput(u64, TerminalInputEvent),
    /// Mouse event bytes to forward to PTY
    TerminalMouse(u64, Vec<u8>),
    /// Scroll to specific scrollback offset
    TerminalScrollTo(u64, usize),
    /// Terminal resized
    Resize {
        cols: u16,
        rows: u16,
    },
    /// Apply the latest debounced terminal resize if this generation is current.
    FlushResize {
        generation: u64,
    },
    Start,
    Restart,
    /// A failed write or resize of this launch got no exit in time.
    IoFailed(u64),
}

/// Internal state for the managed terminal component.
pub struct ManagedTerminalState {
    screen: Rc<RefCell<TerminalScreen>>,
    output: Taker,
    /// Room for what is taken next.
    taken: Vec<u8>,
    pty: Option<(TerminalPty, Arc<CommandLink<ManagedTerminalMsg>>)>,
    cols: u16,
    rows: u16,
    pending_resize: Option<(u16, u16)>,
    resize_generation: u64,
    #[cfg(test)]
    resize_apply_count: usize,
    // None is idle. Keep the public status enum exhaustive for existing applications.
    status: Option<ManagedTerminalStatus>,
    launch: u64,
    /// The launch reached `Ready`, so its screen holds the program's output.
    ran: bool,
    /// A write or resize failed and waits for the reader to report an exit.
    io_error: Option<Arc<str>>,
    control: Option<Rc<Link<ManagedTerminalMsg>>>,
}

impl Component for ManagedTerminal {
    type Message = ManagedTerminalMsg;
    type Properties = ManagedTerminalProps;
    type State = ManagedTerminalState;

    fn create_state(&self, props: &Self::Properties) -> Self::State {
        let (cols, rows) = (props.initial_cols.max(1), props.initial_rows.max(1));
        ManagedTerminalState {
            screen: Self::screen(props, cols, rows),
            output: Taker::default(),
            taken: Vec::new(),
            pty: None,
            cols,
            rows,
            pending_resize: None,
            resize_generation: 0,
            #[cfg(test)]
            resize_apply_count: 0,
            status: None,
            launch: 0,
            ran: false,
            io_error: None,
            control: None,
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        // Size images against the host's real cell, and tell the child the same thing through the
        // PTY, so a picture the child sized for itself lands on the cells it reserved.
        #[cfg(feature = "terminal-images")]
        ctx.state.screen.borrow_mut().set_cell_size(cell_size(ctx));
        if let Some(callback) = &ctx.props.on_handle {
            let link = Rc::new(ctx.link().clone());
            callback.emit(ManagedTerminalHandle(Rc::downgrade(&link)));
            ctx.state.control = Some(link);
        }
        if ctx.props.auto_start {
            Self::launch(ctx)
        } else {
            Update::none()
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        use ManagedTerminalMsg::*;
        use ManagedTerminalStatus::*;
        let current = ctx.state.launch;
        match msg {
            Start | Restart => {
                if matches!(ctx.state.status, Some(Starting))
                    || (matches!(msg, Start) && ctx.state.pty.is_some())
                {
                    return Update::none();
                }
                // Drop the consumer first to wake a reader blocked on backpressure.
                ctx.state.output = Taker::default();
                ctx.state.pty = None;
                if let Some((cols, rows)) = ctx.state.pending_resize.take() {
                    ctx.state.cols = cols;
                    ctx.state.rows = rows;
                }
                ctx.state.screen = Self::screen(&ctx.props, ctx.state.cols, ctx.state.rows);
                #[cfg(feature = "terminal-images")]
                ctx.state.screen.borrow_mut().set_cell_size(cell_size(ctx));
                Self::launch(ctx)
            }
            PtyReady(id, pty, link)
                if id == current && matches!(ctx.state.status, Some(Starting)) =>
            {
                let resized = pty.resize(ctx.state.cols, ctx.state.rows);
                ctx.state.pty = Some((pty, link));
                ctx.state.ran = true;
                let update = Self::notify(ctx, Ready);
                match resized {
                    Ok(()) => update,
                    Err(err) => update.merge(Self::io_failed(ctx, "pty resize", &err)),
                }
            }
            PtyOutput(id) if id == current && matches!(ctx.state.status, Some(Ready)) => {
                Self::take_output(ctx)
            }
            PtyEvent(id, event)
                if id == current && matches!(ctx.state.status, Some(Starting | Ready)) =>
            {
                let status = match event {
                    TerminalPtyEvent::Output(bytes) => return Self::process_output(ctx, &bytes),
                    TerminalPtyEvent::Exited(code) => Exited(code),
                    TerminalPtyEvent::Error(message) => Error(message),
                };
                // Final output can contain queries. Never write back to a dead
                // process or turn its exit into a second, spurious I/O error.
                ctx.state.pty = None;
                let _ = Self::take_output(ctx);
                Self::finish(ctx, status)
            }
            TerminalInput(id, input) if id == current => {
                if ctx.state.pty.is_some() {
                    if let Err(err) = Self::write(ctx, &input.bytes, "stdin write") {
                        return Self::io_failed(ctx, "stdin write", &err);
                    }
                    // Snap to live view when user types
                    if ctx.state.screen.borrow().scrollback_offset() > 0 {
                        ctx.state.screen.borrow_mut().set_scrollback(0);
                        return Update::full();
                    }
                }
                Update::none()
            }
            TerminalMouse(id, bytes) if id == current => {
                if let Err(err) = Self::write(ctx, &bytes, "mouse write") {
                    return Self::io_failed(ctx, "mouse write", &err);
                }
                Update::none()
            }
            TerminalScrollTo(id, offset) if id == current => {
                ctx.state.screen.borrow_mut().set_scrollback(offset);
                Update::full()
            }
            ManagedTerminalMsg::Resize { cols, rows } => {
                let dimensions = (cols.max(1), rows.max(1));
                if ctx.props.resize_debounce.is_zero() {
                    ctx.state.pending_resize = None;
                    ctx.state.resize_generation =
                        ctx.state.resize_generation.wrapping_add(1).max(1);
                    return Self::apply_resize(ctx, dimensions.0, dimensions.1);
                }

                let armed = ctx.state.pending_resize.is_some();
                if !armed && dimensions == (ctx.state.cols, ctx.state.rows) {
                    return Update::none();
                }

                ctx.state.pending_resize = Some(dimensions);
                // Only the first resize of a burst arms a timer. Re-arming on every
                // event would restart the window each frame of a drag, so the flush
                // would never fire until the drag paused.
                if armed {
                    return Update::none();
                }

                ctx.state.resize_generation = ctx.state.resize_generation.wrapping_add(1).max(1);
                let generation = ctx.state.resize_generation;
                Update::command_only(ctx.link().command_after(
                    ctx.props.resize_debounce,
                    move |link| {
                        link.send(ManagedTerminalMsg::FlushResize { generation });
                    },
                ))
            }
            ManagedTerminalMsg::FlushResize { generation } => {
                if generation != ctx.state.resize_generation {
                    return Update::none();
                }
                let Some((cols, rows)) = ctx.state.pending_resize.take() else {
                    return Update::none();
                };
                Self::apply_resize(ctx, cols, rows)
            }
            WriteFailed(id, what, err)
                if id == current && matches!(ctx.state.status, Some(Ready)) =>
            {
                Self::io_failed(ctx, what, &err)
            }
            IoFailed(id) if id == current && matches!(ctx.state.status, Some(Ready)) => {
                match ctx.state.io_error.take() {
                    Some(message) => Self::finish(ctx, Error(message)),
                    None => Update::none(),
                }
            }
            // A replaced process may still report ready, output, failure or exit.
            _ => Update::none(),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let placeholder = match &ctx.state.status {
            None if ctx.props.placeholder.as_deref() == Some(STARTING) => {
                Some(Arc::from("Terminal idle"))
            }
            None | Some(ManagedTerminalStatus::Starting) => ctx.props.placeholder.clone(),
            Some(ManagedTerminalStatus::Error(message)) if !ctx.state.ran => ctx
                .props
                .placeholder
                .as_ref()
                .map(|_| Arc::from(format!("Terminal error: {message}"))),
            _ => None,
        };
        if let Some(text) = placeholder {
            return VStack::new()
                .width(ctx.props.width)
                .height(ctx.props.height)
                .child(Text::new(text))
                .into();
        }

        let id = ctx.state.launch;
        let mut terminal = Terminal::new()
            .screen(TerminalScreenHandle::from(Rc::clone(&ctx.state.screen)))
            .style(ctx.props.style)
            .focusable(ctx.props.focusable)
            .tab_stop(ctx.props.tab_stop)
            .width(ctx.props.width)
            .height(ctx.props.height)
            .scroll_wheel(ctx.props.scroll_wheel)
            .link_activation_mods(ctx.props.link_activation_mods)
            .link_hover_style_slot(ctx.props.link_hover_style)
            .show_cursor(ctx.state.pty.is_some())
            .on_resize(ctx.link().callback(|viewport: TerminalViewport| {
                ManagedTerminalMsg::Resize {
                    cols: viewport.cols,
                    rows: viewport.rows,
                }
            }))
            .on_scroll_to(
                ctx.link()
                    .callback(move |offset| ManagedTerminalMsg::TerminalScrollTo(id, offset)),
            )
            .context_menu_policy(ctx.props.context_menu_policy);

        if let Some(multiplier) = ctx.props.scroll_wheel_multiplier {
            terminal = terminal.scroll_wheel_multiplier(multiplier);
        }
        if let Some(on_focus) = ctx.props.on_focus.clone() {
            terminal = terminal.on_focus(on_focus);
        }
        if let Some(on_blur) = ctx.props.on_blur.clone() {
            terminal = terminal.on_blur(on_blur);
        }
        if let Some(callback) = ctx.props.on_context_menu.clone() {
            terminal = terminal.on_context_menu(callback);
        }
        if let Some(on_link_activate) = ctx.props.on_link_activate.clone() {
            terminal = terminal.on_link_activate(on_link_activate);
        }
        if let Some(on_link_hover) = ctx.props.on_link_hover.clone() {
            terminal = terminal.on_link_hover(on_link_hover);
        }
        if let Some(filter) = ctx.props.link_paths.clone() {
            terminal = terminal.link_paths(filter);
        }
        if !ctx.props.link_patterns.is_empty() {
            terminal = terminal.link_patterns(ctx.props.link_patterns.clone());
        }

        if ctx.state.pty.is_some() {
            terminal = terminal.on_input(
                ctx.link()
                    .callback(move |input| ManagedTerminalMsg::TerminalInput(id, input)),
            );
            if ctx.props.forward_mouse {
                terminal = terminal.on_mouse_forward(
                    ctx.link()
                        .callback(move |bytes| ManagedTerminalMsg::TerminalMouse(id, bytes)),
                );
            }
        }

        let terminal = Element::from(terminal);
        match ctx.state.status.as_ref().and_then(Self::spoken_status) {
            Some(status) => terminal.semantic_description(status),
            None => terminal,
        }
    }
}

impl ManagedTerminal {
    /// What the screen alone does not say about the process behind it.
    fn spoken_status(status: &ManagedTerminalStatus) -> Option<String> {
        match status {
            ManagedTerminalStatus::Ready => None,
            ManagedTerminalStatus::Starting => Some("Starting".to_owned()),
            ManagedTerminalStatus::Exited(code) => Some(format!("Exited with code {code}")),
            // The message may quote a path or the command line, so only `on_status` gets it.
            ManagedTerminalStatus::Error(_) => Some("Stopped by an error".to_owned()),
        }
    }

    fn screen(props: &ManagedTerminalProps, cols: u16, rows: u16) -> Rc<RefCell<TerminalScreen>> {
        let mut screen = TerminalScreen::new(rows, cols, props.scrollback);
        screen.set_prompt_redraw_on_resize(cfg!(unix));
        Rc::new(RefCell::new(screen))
    }

    fn launch(ctx: &mut Context<Self>) -> Update {
        ctx.state.launch = ctx.state.launch.wrapping_add(1);
        ctx.state.ran = false;
        ctx.state.io_error = None;
        let id = ctx.state.launch;
        let config = spawn_config(ctx).size(ctx.state.cols, ctx.state.rows);
        let output = ctx.state.output.output();
        Self::notify(ctx, ManagedTerminalStatus::Starting);
        Update::full_with_command(ctx.link().command(move |link| {
            Self::spawn_pty(link, id, config, output);
        }))
    }

    fn notify(ctx: &mut Context<Self>, status: ManagedTerminalStatus) -> Update {
        ctx.state.status = Some(status.clone());
        if let Some(callback) = &ctx.props.on_status {
            callback.emit(status);
        }
        Update::full()
    }

    fn finish(ctx: &mut Context<Self>, status: ManagedTerminalStatus) -> Update {
        ctx.state.output = Taker::default();
        ctx.state.pty = None;
        ctx.state
            .screen
            .borrow_mut()
            .program_status_process_exited();
        Self::notify(ctx, status)
    }

    fn write(ctx: &Context<Self>, bytes: &[u8], what: &'static str) -> std::io::Result<()> {
        let Some((pty, link)) = &ctx.state.pty else {
            return Ok(());
        };
        let link = Arc::clone(link);
        let id = ctx.state.launch;
        pty.queue_write_with(bytes, move |result| {
            if let Err(err) = result {
                link.send(ManagedTerminalMsg::WriteFailed(id, what, Arc::new(err)));
            }
        })
        .map(|_| ())
    }

    /// Record a failed write or resize without ending the session yet. A program that has
    /// just exited fails writes before the reader reports its exit, so the exit gets a grace
    /// period to arrive first. Only a program still running after it has a broken PTY.
    fn io_failed(ctx: &mut Context<Self>, what: &str, err: &std::io::Error) -> Update {
        if ctx.state.io_error.is_some() {
            return Update::none();
        }
        ctx.state.io_error = Some(format!("{what} failed: {err}").into());
        let id = ctx.state.launch;
        Update::command_only(ctx.link().command_after(IO_FAILURE_GRACE, move |link| {
            link.send(ManagedTerminalMsg::IoFailed(id));
        }))
    }

    fn take_output(ctx: &mut Context<Self>) -> Update {
        let mut taken = std::mem::take(&mut ctx.state.taken);
        ctx.state.output.take(&mut taken);
        let update = if taken.is_empty() {
            Update::none()
        } else {
            Self::process_output(ctx, &taken)
        };
        ctx.state.taken = taken;
        update
    }

    fn process_output(ctx: &mut Context<Self>, bytes: &[u8]) -> Update {
        let screen = Rc::clone(&ctx.state.screen);
        let mut screen = screen.borrow_mut();
        let mutation = screen.process_bytes(bytes);
        let responses = screen.drain_responses();
        for event in screen.drain_clipboard_events() {
            if matches!(event.target, TerminalClipboardTarget::Clipboard) {
                let _ = ctx.host().for_pane().copy(&event.text);
            }
        }
        drop(screen);
        let update = Self::mutation_update(&mutation);
        for response in responses {
            if let Err(err) = Self::write(ctx, &response, "pty response write") {
                return update.merge(Self::io_failed(ctx, "pty response write", &err));
            }
        }
        update
    }

    fn mutation_update(mutation: &super::terminal::TerminalMutation) -> Update {
        if mutation.cells != super::terminal::TerminalDamage::None || mutation.cursor_changed {
            Update::terminal_paint()
        } else if mutation.graphics != super::terminal::GraphicsDamage::None {
            Update::terminal_graphics()
        } else {
            Update::none()
        }
    }

    fn apply_resize(ctx: &mut Context<Self>, cols: u16, rows: u16) -> Update {
        if cols == ctx.state.cols && rows == ctx.state.rows {
            return Update::none();
        }

        ctx.state.cols = cols;
        ctx.state.rows = rows;
        #[cfg(test)]
        {
            ctx.state.resize_apply_count += 1;
        }

        // Resize PTY first so the child process learns the new dimensions.
        let resized = match &ctx.state.pty {
            Some((pty, _)) => pty.resize(cols, rows),
            None => Ok(()),
        };
        ctx.state.screen.borrow_mut().resize(rows, cols);
        match resized {
            Ok(()) => Update::full(),
            Err(err) => Update::full().merge(Self::io_failed(ctx, "pty resize", &err)),
        }
    }
}

/// The cell a picture is measured in: the host's, however it tells.
#[cfg(feature = "terminal-images")]
fn cell_size(ctx: &Context<ManagedTerminal>) -> crate::widgets::TerminalCellSize {
    match ctx.cell_size() {
        Some(cell) => crate::widgets::TerminalCellSize::new(
            u16::try_from(cell.width).unwrap_or(u16::MAX),
            u16::try_from(cell.height).unwrap_or(u16::MAX),
        ),
        None => crate::host_cell_size(),
    }
}

fn spawn_config(ctx: &Context<ManagedTerminal>) -> TerminalPtyConfig {
    let config = ctx.props.config.clone();
    #[cfg(feature = "terminal-images")]
    let config = config.cell_size(cell_size(ctx));
    config
}

impl ManagedTerminal {
    /// Spawn the PTY and set up event handling.
    fn spawn_pty(
        link: CommandLink<ManagedTerminalMsg>,
        id: u64,
        config: TerminalPtyConfig,
        output: Arc<output::Output>,
    ) {
        // A queued command can outlive its mount.
        if output.is_closed() {
            return;
        }
        // spawn starts the reader before returning. Publish the handle first, even
        // for an immediate exit or a query in the very first bytes of output.
        let ready = Arc::new(OnceLock::new());
        let published = ready.clone();
        let event_link = link.clone();
        let consumer = output.clone();
        let result = TerminalPty::spawn(config, move |event| {
            published.wait();
            match event {
                TerminalPtyEvent::Output(bytes) => {
                    if output.push(&bytes) {
                        event_link.send(ManagedTerminalMsg::PtyOutput(id));
                    }
                }
                event if !output.is_closed() => {
                    event_link.send(ManagedTerminalMsg::PtyEvent(id, event))
                }
                _ => {}
            }
        });
        if !consumer.is_closed() {
            link.send(match result {
                Ok(pty) => ManagedTerminalMsg::PtyReady(id, pty, Arc::new(link.clone())),
                Err(err) => ManagedTerminalMsg::PtyEvent(
                    id,
                    TerminalPtyEvent::Error(err.to_string().into()),
                ),
            });
        }
        let _ = ready.set(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_mount_is_idle_until_requested() {
        let statuses = Rc::new(RefCell::new(Vec::new()));
        let seen = statuses.clone();
        let terminal = ManagedTerminal::new()
            .auto_start(false)
            .on_status(Callback::new(move |status| seen.borrow_mut().push(status)));
        let props = terminal.props.clone();
        let mut backend = crate::TestBackend::new_with_props(terminal, props);
        backend.render();
        backend.pump().unwrap();
        assert!(statuses.borrow().is_empty(), "{:?}", statuses.borrow());
        assert!(
            !backend
                .capture_frame()
                .to_fixed_grid_lines()
                .join("\n")
                .contains("Starting")
        );
    }

    #[test]
    fn scroll_wheel_multiplier_overrides_the_app_default_and_never_drops_below_one() {
        let terminal = ManagedTerminal::new().scroll_wheel_multiplier(3);
        assert_eq!(terminal.props.scroll_wheel_multiplier, Some(3));
        let terminal = ManagedTerminal::new().scroll_wheel_multiplier(0);
        assert_eq!(terminal.props.scroll_wheel_multiplier, Some(1));
    }

    #[test]
    fn an_exit_takes_what_was_read_before_it() {
        let props = ManagedTerminalProps {
            auto_start: false,
            ..Default::default()
        };
        let mut backend = crate::TestBackend::new_with_props(ManagedTerminal::new(), props);
        backend.state_mut().status = Some(ManagedTerminalStatus::Ready);
        backend.state().output.output().push(b"last words");
        let exited = ManagedTerminalMsg::PtyEvent(0, TerminalPtyEvent::Exited(0));
        backend.dispatch(exited).unwrap();
        let screen = backend.state().screen.borrow_mut().render_snapshot();
        assert!(screen.text.contains("last words"), "{}", screen.text);
    }

    #[cfg(unix)]
    fn wait_until<C: Component>(
        backend: &mut crate::TestBackend<C>,
        done: impl Fn(&C::State) -> bool,
    ) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            backend.pump().unwrap();
            if done(backend.state()) {
                return;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for PTY event");
            if backend.runner.core.queue.borrow().is_empty() {
                backend.runner.core.wait_for_command(remaining);
            }
        }
    }

    /// What the terminal node says about its process, besides the screen.
    #[cfg(unix)]
    fn spoken(backend: &crate::TestBackend<ManagedTerminal>) -> Option<String> {
        let tree = backend.runner.core.semantic_tree(None);
        let terminal = tree
            .nodes()
            .find(|node| node.role == crate::automation::SemanticRole::Terminal);
        terminal.unwrap().description.clone()
    }

    #[cfg(unix)]
    #[test]
    fn all_a_program_wrote_is_shown_when_it_has_exited() {
        use ManagedTerminalStatus::*;
        let statuses = Rc::new(RefCell::new(Vec::new()));
        let seen = statuses.clone();
        let config = TerminalPtyConfig::new("/bin/sh")
            .arg("-c")
            .arg("seq 1 40000");
        let terminal = ManagedTerminal::new()
            .config(config)
            .on_status(Callback::new(move |status| seen.borrow_mut().push(status)));
        let props = terminal.props.clone();
        let mut backend = crate::TestBackend::new_with_props(terminal, props);
        wait_until(&mut backend, |state| {
            matches!(state.status, Some(Exited(_) | Error(_)))
        });
        assert_eq!(*statuses.borrow(), [Starting, Ready, Exited(0)]);
        let screen = backend.state().screen.borrow_mut().render_snapshot();
        let rows: Vec<_> = screen.text.lines().map(str::trim).collect();
        assert!(rows.ends_with(&["39999", "40000", ""]), "{rows:?}");
        assert!(
            backend
                .capture_frame()
                .to_fixed_grid_lines()
                .join("\n")
                .contains("40000")
        );
    }

    #[cfg(unix)]
    #[test]
    fn manual_start_retries_a_failed_launch_and_restarts_after_a_fast_exit() {
        use ManagedTerminalStatus::*;
        let statuses = Rc::new(RefCell::new(Vec::new()));
        let seen = statuses.clone();
        let handle = Rc::new(std::cell::OnceCell::new());
        let target = handle.clone();
        let terminal = ManagedTerminal::new()
            .config(TerminalPtyConfig::new("/dev/null/not-an-executable"))
            .auto_start(false)
            .on_handle(Callback::new(move |handle| {
                assert!(target.set(handle).is_ok())
            }))
            .on_status(Callback::new(move |status| seen.borrow_mut().push(status)));
        let props = terminal.props.clone();
        let mut backend = crate::TestBackend::new_with_props(terminal, props);
        let control = handle.get().unwrap();
        control.start();
        control.start();
        control.restart();
        wait_until(&mut backend, |state| matches!(state.status, Some(Error(_))));
        assert!(
            matches!(statuses.borrow().as_slice(), [Starting, Error(message)] if !message.is_empty())
        );
        assert!(
            backend
                .capture_frame()
                .to_fixed_grid_lines()
                .join("\n")
                .contains("Terminal error")
        );

        backend.runner.core.ctx.props.config = TerminalPtyConfig::new("/bin/sh")
            .arg("-c")
            .arg("printf 'first run'; exit 7");
        control.start();
        wait_until(&mut backend, |state| state.status == Some(Exited(7)));
        assert_eq!(spoken(&backend).as_deref(), Some("Exited with code 7"));
        assert!(
            backend
                .capture_frame()
                .to_fixed_grid_lines()
                .join("\n")
                .contains("first run")
        );
        backend.runner.core.ctx.props.config = TerminalPtyConfig::new("/bin/sh")
            .arg("-c")
            .arg("printf 'second run'");
        control.restart();
        wait_until(&mut backend, |state| state.status == Some(Exited(0)));
        assert_eq!(
            statuses.borrow()[2..],
            [Starting, Ready, Exited(7), Starting, Ready, Exited(0)]
        );
        let frame = backend.capture_frame().to_fixed_grid_lines().join("\n");
        assert!(
            frame.contains("second run") && !frame.contains("first run"),
            "{frame}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_live_child_isolates_output_and_late_events_under_load() {
        use ManagedTerminalMsg::*;
        use ManagedTerminalStatus::*;
        let statuses = Rc::new(RefCell::new(Vec::new()));
        let seen = statuses.clone();
        let terminal = ManagedTerminal::new()
            .config(
                TerminalPtyConfig::new("/bin/sh")
                    .arg("-c")
                    .arg("printf old; read line"),
            )
            .resize_debounce(Duration::ZERO)
            .on_status(Callback::new(move |status| seen.borrow_mut().push(status)));
        let props = terminal.props.clone();
        let mut backend = crate::TestBackend::new_with_props(terminal, props);
        wait_until(&mut backend, |state| {
            state.screen.borrow_mut().snapshot().contains("old")
        });
        let old_id = backend.state().launch;
        let (old_pty, old_link) = backend.state().pty.clone().unwrap();
        backend.dispatch(Start).unwrap();
        assert_eq!(*statuses.borrow(), [Starting, Ready]);

        // Hold one delivery at the real queue limit while resizing and replacing the PTY.
        let old_output = backend.state().output.output();
        old_output.push(&[b'x'; output::LIMIT]);
        let blocked = std::thread::spawn(move || old_output.push(b"stale"));
        backend.set_viewport(crate::Rect {
            w: 60,
            h: 12,
            ..Default::default()
        });
        backend.render();
        backend.pump().unwrap();
        backend.runner.core.ctx.props.config = TerminalPtyConfig::new("/bin/sh")
            .arg("-c")
            .arg(r#"stty size; read line; printf 'got %s' "$line""#);
        backend.enqueue(Restart);
        backend.enqueue(Restart);
        backend.enqueue(PtyReady(old_id, old_pty, old_link));
        backend.enqueue(PtyEvent(old_id, TerminalPtyEvent::Error("late".into())));
        backend.enqueue(PtyEvent(old_id, TerminalPtyEvent::Exited(3)));
        wait_until(&mut backend, |state| {
            state.screen.borrow_mut().snapshot().contains("12 60")
        });
        assert!(!blocked.join().unwrap());
        backend
            .dispatch(PtyEvent(
                old_id,
                TerminalPtyEvent::Output(Arc::from(&b"stale"[..])),
            ))
            .unwrap();
        backend
            .dispatch(PtyEvent(old_id, TerminalPtyEvent::Exited(4)))
            .unwrap();
        backend.focus_next();
        backend.send_text("check").unwrap();
        backend
            .send_key(crate::KeyEvent::new(
                crate::KeyCode::Enter,
                KeyMods::default(),
            ))
            .unwrap();
        wait_until(&mut backend, |state| {
            matches!(state.status, Some(Exited(_)))
        });
        let frame = backend.capture_frame().to_fixed_grid_lines().join("\n");
        assert!(
            frame.contains("got check") && !frame.contains("stale") && !frame.contains("old"),
            "{frame}"
        );
        assert_eq!(
            *statuses.borrow(),
            [Starting, Ready, Starting, Ready, Exited(0)]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_waits_for_the_exit_and_a_live_failure_keeps_the_output() {
        use ManagedTerminalMsg::*;
        use ManagedTerminalStatus::*;
        let statuses = Rc::new(RefCell::new(Vec::new()));
        let seen = statuses.clone();
        let terminal = ManagedTerminal::new()
            .config(
                TerminalPtyConfig::new("/bin/sh")
                    .arg("-c")
                    .arg("printf kept; read line"),
            )
            .on_status(Callback::new(move |status| seen.borrow_mut().push(status)));
        let props = terminal.props.clone();
        let mut backend = crate::TestBackend::new_with_props(terminal, props);
        let input = || TerminalInputEvent {
            kind: crate::widgets::terminal::TerminalInputKind::Text,
            key: None,
            bytes: Arc::from(&b"x"[..]),
        };
        // A handed-off PTY refuses writes while its child runs, as one does while a child exits.
        let fail_writes = |backend: &mut crate::TestBackend<ManagedTerminal>| {
            wait_until(backend, |state| {
                state.screen.borrow_mut().snapshot().contains("kept")
            });
            let id = backend.state().launch;
            let handoff = backend.state().pty.as_ref().unwrap().0.handoff().unwrap();
            backend.dispatch(TerminalInput(id, input())).unwrap();
            (id, handoff)
        };

        let (id, _handoff) = fail_writes(&mut backend);
        backend
            .dispatch(PtyEvent(id, TerminalPtyEvent::Exited(0)))
            .unwrap();
        backend.advance(IO_FAILURE_GRACE);
        backend.pump().unwrap();
        assert_eq!(*statuses.borrow(), [Starting, Ready, Exited(0)]);

        backend.dispatch(Restart).unwrap();
        let _handoff = fail_writes(&mut backend);
        assert_eq!(statuses.borrow().last(), Some(&Ready));
        assert_eq!(spoken(&backend), None);
        backend.advance(IO_FAILURE_GRACE);
        backend.pump().unwrap();
        assert!(
            matches!(statuses.borrow().as_slice(), [.., Starting, Ready, Error(message)] if message.starts_with("stdin write failed")),
            "{:?}",
            statuses.borrow()
        );
        let frame = backend.capture_frame().to_fixed_grid_lines().join("\n");
        assert!(
            frame.contains("kept") && !frame.contains("Terminal error"),
            "{frame}"
        );
        assert_eq!(spoken(&backend).as_deref(), Some("Stopped by an error"));
    }

    #[cfg(unix)]
    #[test]
    fn old_controls_and_callbacks_do_not_follow_a_remounted_pane() {
        use ManagedTerminalStatus::*;

        struct Parent {
            handle: Rc<RefCell<Option<ManagedTerminalHandle>>>,
            statuses: Rc<RefCell<Vec<ManagedTerminalStatus>>>,
        }

        impl Component for Parent {
            type Properties = ();
            type State = bool;
            type Message = bool;

            fn create_state(&self, _: &()) -> bool {
                true
            }

            fn update(&mut self, visible: bool, ctx: &mut Context<Self>) -> Update {
                ctx.state = visible;
                Update::render()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                if !ctx.state {
                    return Text::new("closed").into();
                }
                let handle = self.handle.clone();
                let statuses = self.statuses.clone();
                ManagedTerminal::new()
                    .config(TerminalPtyConfig::new("/bin/sh").arg("-c").arg("read line"))
                    .auto_start(false)
                    .on_handle(Callback::new(move |h| *handle.borrow_mut() = Some(h)))
                    .on_status(Callback::new(move |status| {
                        statuses.borrow_mut().push(status)
                    }))
                    .into()
            }
        }

        let handle = Rc::new(RefCell::new(None));
        let statuses = Rc::new(RefCell::new(Vec::new()));
        let mut backend = crate::TestBackend::new(Parent {
            handle: handle.clone(),
            statuses: statuses.clone(),
        });
        backend.render();
        let old = handle.borrow_mut().take().unwrap();
        old.start();
        wait_until(&mut backend, |_| statuses.borrow().last() == Some(&Ready));
        backend.dispatch(false).unwrap();
        backend.dispatch(true).unwrap();
        old.restart();
        backend.pump().unwrap();
        assert_eq!(*statuses.borrow(), [Starting, Ready]);

        handle.borrow().as_ref().unwrap().start();
        wait_until(&mut backend, |_| statuses.borrow().len() >= 4);
        assert_eq!(*statuses.borrow(), [Starting, Ready, Starting, Ready]);
    }

    #[test]
    fn managed_terminal_props_default() {
        let props = ManagedTerminalProps::default();
        assert_eq!(props.scrollback, 2000);
        assert_eq!(props.initial_cols, 120);
        assert_eq!(props.initial_rows, 24);
        assert!(props.auto_start);
        assert!(props.forward_mouse);
        assert!(props.scroll_wheel);
        assert_eq!(props.scroll_wheel_multiplier, None);
        assert_eq!(props.link_activation_mods, KeyMods::CTRL);
        assert_eq!(
            props.link_hover_style,
            StyleSlot::Replace(Style::new().underline())
        );
        assert!(props.on_link_activate.is_none());
        assert_eq!(props.resize_debounce, Duration::from_millis(16));
        assert!(props.focusable);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn managed_output_uses_live_screens_and_semantic_update_levels() {
        use crate::UpdateLevel;
        let mut backend = crate::TestBackend::new_with_props(
            ManagedTerminal::new(),
            ManagedTerminalProps {
                auto_start: false,
                placeholder: None,
                ..Default::default()
            },
        );
        backend.state_mut().status = Some(ManagedTerminalStatus::Ready);
        let output = |bytes: &[u8]| {
            ManagedTerminalMsg::PtyEvent(0, TerminalPtyEvent::Output(bytes.to_vec().into()))
        };
        assert_eq!(
            backend.update_level(output(b"text")).unwrap(),
            UpdateLevel::TerminalPaint
        );
        assert_eq!(
            backend.update_level(output(b"\x1b[c")).unwrap(),
            UpdateLevel::None
        );
        assert_eq!(
            backend
                .update_level(output(b"\x1b_Ga=T,i=7,f=24,s=1,v=1,C=1,q=2;YWJj\x1b\\"))
                .unwrap(),
            UpdateLevel::TerminalGraphics
        );
        assert_eq!(
            backend
                .update_level(output(b"\x1b_Ga=d,d=I,i=7,q=2;\x1b\\"))
                .unwrap(),
            UpdateLevel::TerminalGraphics
        );
        backend.render();
        assert!(backend.runner.core.tree.iter().any(|node| matches!(&node.kind, crate::core::node::NodeKind::Terminal(terminal) if terminal.screen.is_some())));
    }

    #[test]
    fn managed_terminal_builder() {
        let terminal = ManagedTerminal::new()
            .scrollback(5000)
            .initial_size(80, 30)
            .auto_start(false)
            .forward_mouse(false)
            .link_activation_mods(KeyMods::ALT)
            .resize_debounce(Duration::ZERO);

        assert_eq!(terminal.props.scrollback, 5000);
        assert_eq!(terminal.props.initial_cols, 80);
        assert_eq!(terminal.props.initial_rows, 30);
        assert!(!terminal.props.auto_start);
        assert!(!terminal.props.forward_mouse);
        assert_eq!(terminal.props.link_activation_mods, KeyMods::ALT);
        assert_eq!(terminal.props.resize_debounce, Duration::ZERO);
    }

    #[test]
    fn rapid_resize_burst_avoids_intermediate_mark_wipes_and_applies_once() {
        let props = ManagedTerminalProps {
            auto_start: false,
            resize_debounce: Duration::from_millis(32),
            ..ManagedTerminalProps::default()
        };
        let mut backend =
            crate::test_backend::TestBackend::new_with_props(ManagedTerminal::new(), props);
        backend
            .state_mut()
            .screen
            .borrow_mut()
            .process_bytes(b"\x1b]133;C\x1b\\output\r\n");
        let marks = backend.state().screen.borrow().semantic_marks();
        assert!(!marks.is_empty());

        backend
            .dispatch(ManagedTerminalMsg::Resize { cols: 10, rows: 24 })
            .unwrap();
        backend
            .dispatch(ManagedTerminalMsg::Resize {
                cols: 110,
                rows: 24,
            })
            .unwrap();

        // The burst arms exactly one timer: re-arming per event would restart the
        // window every frame of a drag, so the flush would never fire until it ended.
        let latest_generation = backend.state().resize_generation;
        assert_eq!(latest_generation, 1);
        backend
            .dispatch(ManagedTerminalMsg::FlushResize {
                generation: latest_generation.saturating_add(1),
            })
            .unwrap();

        // Neither intermediate width was applied, so the semantic marks remain anchored.
        assert_eq!(backend.state().cols, 120);
        assert_eq!(backend.state().resize_apply_count, 0);
        assert_eq!(backend.state().screen.borrow().semantic_marks(), marks);

        backend.advance(Duration::from_millis(64));
        backend.pump().unwrap();

        // Only the final, different width reaches the resize path.
        assert_eq!(backend.state().cols, 110);
        assert_eq!(backend.state().resize_apply_count, 1);
        // A settled width reflow still invalidates absolute semantic indices;
        // debounce prevents every transient width from doing this repeatedly.
        assert!(backend.state().screen.borrow().semantic_marks().is_empty());
    }

    #[test]
    fn a_resize_after_a_flush_arms_a_fresh_window() {
        let props = ManagedTerminalProps {
            auto_start: false,
            resize_debounce: Duration::from_millis(16),
            ..ManagedTerminalProps::default()
        };
        let mut backend =
            crate::test_backend::TestBackend::new_with_props(ManagedTerminal::new(), props);

        backend
            .dispatch(ManagedTerminalMsg::Resize { cols: 90, rows: 24 })
            .unwrap();
        backend.advance(Duration::from_millis(48));
        backend.pump().unwrap();
        assert_eq!(backend.state().cols, 90);
        assert_eq!(backend.state().resize_apply_count, 1);

        // A continuous drag keeps reflowing: the next burst is not swallowed by the
        // generation guard left behind by the previous one.
        backend
            .dispatch(ManagedTerminalMsg::Resize { cols: 70, rows: 24 })
            .unwrap();
        backend.advance(Duration::from_millis(48));
        backend.pump().unwrap();
        assert_eq!(backend.state().cols, 70);
        assert_eq!(backend.state().resize_apply_count, 2);
    }
}
