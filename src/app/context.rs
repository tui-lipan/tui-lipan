use crate::app::input::key_dispatch::{
    ChordMismatchPolicy, CommandConflictPolicy, KeyDispatchPolicy, TerminalKeyPolicy,
};
use crate::app::input::keymap::{FrameworkAction, FrameworkKeymap, UserKeymapPolicy};
#[cfg(not(target_arch = "wasm32"))]
use crate::app::runner::AppRunner;
use crate::clipboard::{ClipboardConfig, ClipboardError, ClipboardProvider, ClipboardReporter};
use crate::core::component::Component;
use crate::input::KeyBindings;
use crate::layout::tag::Tag;
use crate::overlay::ToastPlacement;
use crate::style::Padding;
use crate::style::{Color, Paint, Style, Theme};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Frames per second the loop wakes at for self-driven content. See [`App::frame_rate`].
pub const DEFAULT_FRAME_RATE: u16 = 120;

/// Frames per second used for late-bound style-only color transitions.
///
/// Repainting a terminal-sized tree is substantially more expensive than interpolating one color,
/// and a short terminal-cell fade does not benefit from running at the geometry/video ceiling. See
/// [`App::color_animation_frame_rate`].
pub const DEFAULT_COLOR_ANIMATION_FRAME_RATE: u16 = 30;

/// The interval between wakes at `fps`, never shorter than a millisecond.
pub(crate) fn frame_interval(fps: u16) -> Duration {
    Duration::from_micros(1_000_000 / u64::from(fps.max(1))).max(Duration::from_millis(1))
}

/// How the app occupies terminal space.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum ViewportMode {
    /// Take over the full terminal using the alternate screen.
    #[default]
    Fullscreen,
    /// Render inline at the current cursor position.
    Inline { height: InlineHeight },
}

/// Height policy for inline viewports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineHeight {
    /// A fixed number of rows, clamped to at least one row.
    Fixed(u16),
    /// Follow the content's measured height, re-sizing the viewport as the
    /// view changes.
    Auto {
        /// Optional row cap. Regardless of the cap, the viewport never grows
        /// past the host terminal height.
        max: Option<u16>,
    },
}

impl InlineHeight {
    /// Content-sized height, capped only by the host terminal height.
    pub const fn auto() -> Self {
        Self::Auto { max: None }
    }

    /// Content-sized height, capped at `max` rows.
    pub const fn auto_capped(max: u16) -> Self {
        Self::Auto { max: Some(max) }
    }

    pub(crate) fn normalized(self) -> Self {
        match self {
            Self::Fixed(rows) => Self::Fixed(rows.max(1)),
            Self::Auto { max } => Self::Auto {
                max: max.map(|rows| rows.max(1)),
            },
        }
    }

    /// Rows to reserve for the viewport before the first frame is measured.
    pub(crate) fn initial_rows(self) -> u16 {
        match self {
            Self::Fixed(rows) => rows.max(1),
            // Auto starts minimal: the first render measures the content and
            // grows the viewport before anything is painted.
            Self::Auto { .. } => 1,
        }
    }
}

impl From<u16> for InlineHeight {
    fn from(rows: u16) -> Self {
        Self::Fixed(rows)
    }
}

/// Startup behavior for transcript inline mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InlineStartupPolicy {
    /// Preserve host terminal content above the inline viewport.
    #[default]
    PreserveHost,
    /// Clear the host terminal before the first inline render.
    ClearHost,
}

/// Public surface mode taxonomy for app rendering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceMode {
    /// Take over the full terminal using the alternate screen.
    #[default]
    Fullscreen,
    /// Inline viewport intended for ephemeral UI sessions.
    InlineEphemeral {
        /// Requested inline viewport height.
        height: InlineHeight,
    },
    /// Inline viewport intended for transcript-friendly sessions.
    InlineTranscript {
        /// Requested inline viewport height.
        height: InlineHeight,
        /// Startup behavior for the host terminal.
        startup: InlineStartupPolicy,
    },
}

impl SurfaceMode {
    pub(crate) fn is_inline(&self) -> bool {
        !matches!(self, Self::Fullscreen)
    }

    pub(crate) fn normalized(self) -> Self {
        match self {
            Self::Fullscreen => Self::Fullscreen,
            Self::InlineEphemeral { height } => Self::InlineEphemeral {
                height: height.normalized(),
            },
            Self::InlineTranscript { height, startup } => Self::InlineTranscript {
                height: height.normalized(),
                startup,
            },
        }
    }

    pub(crate) fn viewport_mode(self) -> ViewportMode {
        match self.normalized() {
            Self::Fullscreen => ViewportMode::Fullscreen,
            Self::InlineEphemeral { height } | Self::InlineTranscript { height, .. } => {
                ViewportMode::Inline { height }
            }
        }
    }

    pub(crate) fn clear_on_start(self) -> bool {
        matches!(
            self,
            Self::InlineTranscript {
                startup: InlineStartupPolicy::ClearHost,
                ..
            }
        )
    }
}

/// Controls which Enter key combinations insert new lines in `TextArea`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAreaNewlineBinding {
    /// Use plain Enter.
    #[default]
    Enter,
    /// Use Shift+Enter only.
    ShiftEnter,
    /// Accept both Enter and Shift+Enter.
    EnterOrShiftEnter,
}

/// When press controls show keyboard focus. This never changes key routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FocusVisibility {
    /// Hide the indicator on a pointer-pressed control until keyboard input or a focus change.
    #[default]
    Auto,
    /// Show focus regardless of how the control received it.
    Always,
}

/// Controls framework-initiated focus movement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FocusPolicy {
    /// Focus the first focusable widget at startup and whenever focus cannot be restored.
    Auto,
    /// Start unfocused, then allow Tab and pointer interaction to establish focus.
    #[default]
    OnDemand,
    /// Never move focus through global traversal or pointer interaction.
    ///
    /// Explicit focus requests and focus traversal helpers remain available. Capturing overlays
    /// also continue to establish and trap focus.
    Manual,
}

/// Public identity of a focused widget at a focus transition boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusEntry {
    /// Optional stable widget key.
    pub key: Option<crate::core::element::Key>,
    /// Widget kind.
    pub tag: Tag,
    /// Keyed path from the focused leaf toward the root.
    keys: Arc<[crate::core::element::Key]>,
}

impl FocusEntry {
    /// Construct a standalone focus entry.
    ///
    /// Runtime-produced entries additionally include keyed ancestors in [`Self::keys`].
    pub fn new(key: Option<crate::core::element::Key>, tag: Tag) -> Self {
        let keys = key.iter().cloned().collect::<Vec<_>>().into();
        Self { key, tag, keys }
    }

    pub(crate) fn with_keys(
        key: Option<crate::core::element::Key>,
        tag: Tag,
        keys: Arc<[crate::core::element::Key]>,
    ) -> Self {
        Self { key, tag, keys }
    }

    /// Return whether this widget is inside the element identified by `key`.
    pub fn is_within_key(&self, key: impl AsRef<str>) -> bool {
        let key = key.as_ref();
        self.keys.iter().any(|candidate| candidate.as_ref() == key)
    }

    /// Iterate keyed ancestry from the focused leaf toward the root.
    ///
    /// The focused widget's own key is first when it has one.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &crate::core::element::Key> {
        self.keys.iter()
    }

    pub(crate) fn key_path(&self) -> &[crate::core::element::Key] {
        &self.keys
    }

    pub(crate) fn key_path_arc(&self) -> Arc<[crate::core::element::Key]> {
        Arc::clone(&self.keys)
    }
}

/// App-level focus transition payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusChanged {
    /// Previously focused widget, if any.
    pub old: Option<FocusEntry>,
    /// Newly focused widget, if any.
    pub new: Option<FocusEntry>,
}

/// One host-application metric displayed by the built-in DevTools panel.
///
/// Rows are intentionally just a terse label/value pair. The application
/// supplies their display order when calling
/// [`Context::set_devtools_metrics`](crate::Context::set_devtools_metrics).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevToolsMetric {
    /// Short metric label, such as `"Panes"` or `"Queue"`.
    pub label: Arc<str>,
    /// Already-formatted metric value, such as `"12"` or `"3.2 MiB"`.
    pub value: Arc<str>,
}

impl DevToolsMetric {
    /// Create a metric row from a label and its formatted value.
    pub fn new(label: impl Into<Arc<str>>, value: impl Into<Arc<str>>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

/// Controls automatic foreground contrast adjustments for widget text.
#[cfg_attr(
    feature = "terminal-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContrastPolicy {
    /// Keep user-provided foreground colors unchanged.
    Off,
    /// Auto-adjust foreground on colored backgrounds when contrast is too low
    /// using WCAG 2.1 contrast ratio (AA normal text: >= 4.5:1).
    #[default]
    Wcag,
    /// Keep the current foreground when it is readable under WCAG 2.1;
    /// otherwise snap to black or white, whichever has higher contrast.
    BlackOrWhite,
    /// Auto-adjust using APCA perceptual contrast (WCAG 3.0 draft).
    ///
    /// Better for dark themes and polarity-aware readability. Uses `|Lc|` >= 60
    /// as the minimum body-text threshold.
    Apca,
}

#[cfg(all(test, feature = "terminal-serde"))]
mod terminal_serde_tests {
    use super::*;

    #[test]
    fn contrast_policy_round_trips() {
        let policy = ContrastPolicy::BlackOrWhite;
        let json = serde_json::to_string(&policy).unwrap();
        assert_eq!(
            serde_json::from_str::<ContrastPolicy>(&json).unwrap(),
            policy
        );
    }
}

/// Runtime devtools subsystem configuration.
#[cfg(feature = "devtools")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DevToolsConfig {
    /// Enable devtools log ingestion and sink wiring.
    pub logs: bool,
    /// Enable runtime frame metrics collection.
    pub metrics: bool,
    /// Show tui-lipan's own framework-internal logs in the log view.
    ///
    /// Set to `false` so the devtools log view starts with framework noise
    /// (key events, dirty tracking, etc.) hidden, showing only the host
    /// application's own `debug_log!` lines. Can still be toggled at runtime
    /// from the "tui-lipan" button in the Logs tab.
    pub show_framework_logs: bool,
}

#[cfg(feature = "devtools")]
impl Default for DevToolsConfig {
    fn default() -> Self {
        Self {
            logs: true,
            metrics: true,
            show_framework_logs: true,
        }
    }
}

/// How the root viewport background is painted before the UI tree renders.
///
/// By default the framework paints nothing behind the tree, so the host
/// terminal background shows through ([`Transparent`](Self::Transparent)). Opt
/// into a filled background when you want a fully "designed" surface rather than
/// text floating on the terminal color — useful for kiosk-style apps, themes
/// with a strong identity, or matching a brand backdrop.
///
/// ```no_run
/// use tui_lipan::prelude::*;
///
/// // Fill with the active theme's backdrop surface:
/// let app = App::new().theme(Theme::lipan()).background(ScreenBackground::Theme);
///
/// // Or an explicit color:
/// let app = App::new().background(Color::hex_u24(0x04090D));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum ScreenBackground {
    /// Leave the host terminal background untouched. (default)
    #[default]
    Transparent,
    /// Fill the viewport with the active root theme's backdrop surface
    /// ([`Theme::surface`]`.backdrop`).
    ///
    /// This tracks the theme of the realized root node, so apps that swap themes
    /// at runtime via a root `ThemeProvider` (rather than rebuilding the `App`)
    /// keep the backdrop in sync without any extra wiring.
    Theme,
    /// Fill the viewport with an explicit style (typically just a background color).
    Custom(Style),
}

impl ScreenBackground {
    /// Resolve to the concrete fill style for `theme`, or `None` when nothing
    /// should be painted.
    pub(crate) fn resolve(self, theme: &Theme) -> Option<Style> {
        match self {
            Self::Transparent => None,
            Self::Theme => Some(Style::new().bg(theme.surface.backdrop)),
            Self::Custom(style) => (!style.is_empty()).then_some(style),
        }
    }
}

impl From<Style> for ScreenBackground {
    fn from(style: Style) -> Self {
        Self::Custom(style)
    }
}

impl From<Color> for ScreenBackground {
    fn from(color: Color) -> Self {
        Self::Custom(Style::new().bg(color))
    }
}

impl From<Paint> for ScreenBackground {
    fn from(paint: Paint) -> Self {
        Self::Custom(Style::new().bg(paint))
    }
}

/// Clipboard failure handler installed with [`App::on_clipboard_error`].
pub(crate) type ClipboardErrorHandler =
    std::rc::Rc<dyn Fn(ClipboardError, &crate::overlay::ToastHandle) + 'static>;

/// The reporter a runtime installs for an app: its reporter, then its error handler with the
/// toast API. Every runtime (native runner, `TestBackend`, automation) builds it here so an
/// `App` behaves the same in each.
pub(crate) fn clipboard_reporter_with_handler(
    reporter: ClipboardReporter,
    handler: Option<ClipboardErrorHandler>,
    overlays: std::rc::Rc<std::cell::RefCell<crate::overlay::OverlayManager>>,
) -> ClipboardReporter {
    let Some(handler) = handler else {
        return reporter;
    };
    let toasts = crate::overlay::ToastHandle::new(overlays);
    std::rc::Rc::new(move |error: ClipboardError| {
        reporter(error.clone());
        handler(error, &toasts);
    })
}

/// App-wide scaling for discrete mouse wheels and precision (trackpad) scrolling.
///
/// Both fields are positive finite scale factors (`1.0` leaves input unscaled; values below
/// `1.0` slow scrolling down, accumulating fractional remainders across consecutive events).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollMultiplier {
    /// Lines scrolled per discrete wheel notch (`ScrollDelta::Notches` and pointer wheel
    /// events). Defaults to `1.0`.
    pub discrete: f32,
    /// Scale factor applied to precision pixel deltas (`ScrollDelta::Pixels`) before converting
    /// to cells and sub-cell pixel scroll offsets. Defaults to `1.0`.
    pub precision: f32,
}

impl Default for ScrollMultiplier {
    fn default() -> Self {
        Self {
            discrete: 1.0,
            precision: 1.0,
        }
    }
}

impl ScrollMultiplier {
    /// Smallest accepted scale factor (prevents zero or negative values from stalling scroll).
    pub const MIN: f32 = 0.01;
    /// Largest accepted scale factor.
    pub const MAX: f32 = u16::MAX as f32;

    /// Create a multiplier with explicit discrete and precision scale factors.
    ///
    /// Non-finite values default to `1.0`; finite values are clamped to `MIN..=MAX`.
    pub fn new(discrete: f32, precision: f32) -> Self {
        Self {
            discrete: sanitize_scroll_factor(discrete),
            precision: sanitize_scroll_factor(precision),
        }
    }

    /// Use the same scale factor for both discrete wheels and precision scrolling.
    pub fn uniform(scale: f32) -> Self {
        let scale = sanitize_scroll_factor(scale);
        Self {
            discrete: scale,
            precision: scale,
        }
    }

    /// Set the discrete wheel scale factor (lines per notch).
    #[must_use]
    pub fn with_discrete(mut self, discrete: f32) -> Self {
        self.discrete = sanitize_scroll_factor(discrete);
        self
    }

    /// Set the precision (pixel/trackpad) scale factor.
    #[must_use]
    pub fn with_precision(mut self, precision: f32) -> Self {
        self.precision = sanitize_scroll_factor(precision);
        self
    }

    pub(crate) fn sanitized(self) -> Self {
        Self::new(self.discrete, self.precision)
    }
}

fn sanitize_scroll_factor(value: f32) -> f32 {
    if !value.is_finite() {
        1.0
    } else {
        value.clamp(ScrollMultiplier::MIN, ScrollMultiplier::MAX)
    }
}

/// Application builder.
pub struct App {
    #[cfg(all(unix, feature = "mcp"))]
    pub(crate) mcp: Option<crate::McpPolicy>,
    pub(crate) title: Option<String>,
    pub(crate) surface_mode: SurfaceMode,
    pub(crate) mouse_enabled: Option<bool>,
    pub(crate) dismiss_hover_on_key: bool,
    pub(crate) require_utf8: bool,
    pub(crate) scroll_multiplier: ScrollMultiplier,
    pub(crate) theme: Theme,
    pub(crate) theme_explicit: bool,
    pub(crate) toast_placement: ToastPlacement,
    pub(crate) toast_gap: u16,
    pub(crate) toast_margin: Padding,
    pub(crate) clipboard_config: Option<ClipboardConfig>,
    pub(crate) keymap_path: Option<PathBuf>,
    pub(crate) framework_keymap: FrameworkKeymap,
    pub(crate) user_keymap_policy: UserKeymapPolicy,
    pub(crate) key_dispatch_policy: KeyDispatchPolicy,
    pub(crate) focus_policy: FocusPolicy,
    pub(crate) focus_visibility: FocusVisibility,
    pub(crate) terminal_key_policy: TerminalKeyPolicy,
    pub(crate) command_conflict_policy: CommandConflictPolicy,
    pub(crate) chord_mismatch_policy: ChordMismatchPolicy,
    pub(crate) command_chord_reveal_delay: Duration,
    pub(crate) motion: crate::MotionPreference,
    pub(crate) cursor_trail: Option<crate::app::CursorTrail>,
    pub(crate) text_area_newline_binding: TextAreaNewlineBinding,
    pub(crate) contrast_policy: ContrastPolicy,
    pub(crate) clipboard_provider: Option<Box<dyn ClipboardProvider>>,
    pub(crate) pane_policy: crate::host::PanePolicy,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) terminal_host_services: Option<Box<dyn crate::host::HostServices>>,
    pub(crate) clipboard_reporter: ClipboardReporter,
    pub(crate) clipboard_error_handler: Option<ClipboardErrorHandler>,
    pub(crate) terminal_bg: Option<Color>,
    pub(crate) live_host_terminal_colors: bool,
    pub(crate) frame_rate: u16,
    pub(crate) color_animation_frame_rate: u16,
    pub(crate) system_theme: bool,
    pub(crate) screen_background: ScreenBackground,
    #[cfg(feature = "devtools")]
    pub(crate) devtools_config: DevToolsConfig,
}

impl Default for App {
    fn default() -> Self {
        let theme = Theme::default();
        Self {
            #[cfg(all(unix, feature = "mcp"))]
            mcp: None,
            title: None,
            surface_mode: SurfaceMode::default(),
            mouse_enabled: None,
            dismiss_hover_on_key: true,
            require_utf8: false,
            scroll_multiplier: ScrollMultiplier::default(),
            theme,
            theme_explicit: false,
            toast_placement: ToastPlacement::default(),
            toast_gap: 1,
            toast_margin: Padding::BORDER,
            clipboard_config: None,
            keymap_path: None,
            framework_keymap: FrameworkKeymap::default(),
            user_keymap_policy: UserKeymapPolicy::default(),
            key_dispatch_policy: KeyDispatchPolicy::WidgetFirst,
            focus_policy: FocusPolicy::default(),
            focus_visibility: FocusVisibility::default(),
            terminal_key_policy: TerminalKeyPolicy::FrameworkFirst,
            command_conflict_policy: CommandConflictPolicy::default(),
            chord_mismatch_policy: ChordMismatchPolicy::default(),
            command_chord_reveal_delay: Duration::ZERO,
            motion: Default::default(),
            cursor_trail: None,
            text_area_newline_binding: TextAreaNewlineBinding::default(),
            contrast_policy: ContrastPolicy::default(),
            clipboard_provider: None,
            pane_policy: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            terminal_host_services: None,
            clipboard_reporter: crate::clipboard::default_clipboard_reporter(),
            clipboard_error_handler: None,
            terminal_bg: None,
            live_host_terminal_colors: false,
            frame_rate: DEFAULT_FRAME_RATE,
            color_animation_frame_rate: DEFAULT_COLOR_ANIMATION_FRAME_RATE,
            system_theme: false,
            screen_background: ScreenBackground::default(),
            #[cfg(feature = "devtools")]
            devtools_config: DevToolsConfig::default(),
        }
    }
}

impl App {
    /// Set motion for the lifetime of this app. Defaults to [`Full`](crate::MotionPreference::Full).
    /// Read it in components with [`Context::motion`](crate::Context::motion).
    pub fn motion(mut self, motion: crate::MotionPreference) -> Self {
        self.motion = motion;
        self
    }

    /// Create a new app.
    pub fn new() -> Self {
        Self::default()
    }

    /// Restrict the entire live control socket to the supplied MCP policy.
    ///
    /// The native runner only opens a socket when TUI_LIPAN_CONTROL is set.
    /// Use a fresh path inside a private directory. This replaces unrestricted
    /// developer commands, including scripts, captures and quit.
    #[cfg(all(unix, feature = "mcp"))]
    pub fn mcp(mut self, policy: crate::McpPolicy) -> Self {
        self.mcp = Some(policy);
        self
    }

    /// Set the terminal window title (via OSC 2 escape sequence).
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set the app surface mode explicitly.
    pub fn surface(mut self, mode: SurfaceMode) -> Self {
        self.surface_mode = mode.normalized();
        self
    }

    /// Use fullscreen alternate-screen rendering.
    pub fn fullscreen(self) -> Self {
        self.surface(SurfaceMode::Fullscreen)
    }

    /// Render the app inline for ephemeral (non-transcript) sessions.
    ///
    /// Accepts a fixed row count (clamped to at least one row) or an
    /// [`InlineHeight`] policy such as [`InlineHeight::auto()`], which sizes
    /// the viewport to the content every frame.
    pub fn inline_ephemeral(self, height: impl Into<InlineHeight>) -> Self {
        self.surface(SurfaceMode::InlineEphemeral {
            height: height.into(),
        })
    }

    /// Render the app inline for transcript sessions.
    ///
    /// Accepts a fixed row count or an [`InlineHeight`] policy such as
    /// [`InlineHeight::auto()`]. Defaults to preserving host terminal content
    /// on startup.
    pub fn inline_transcript(self, height: impl Into<InlineHeight>) -> Self {
        self.surface(SurfaceMode::InlineTranscript {
            height: height.into(),
            startup: InlineStartupPolicy::PreserveHost,
        })
    }

    /// Render the app inline for transcript sessions with explicit startup behavior.
    ///
    /// Accepts a fixed row count (clamped to at least one row) or an
    /// [`InlineHeight`] policy such as [`InlineHeight::auto()`].
    pub fn inline_transcript_with_startup(
        self,
        height: impl Into<InlineHeight>,
        startup: InlineStartupPolicy,
    ) -> Self {
        self.surface(SurfaceMode::InlineTranscript {
            height: height.into(),
            startup,
        })
    }

    /// Configure mouse capture behavior.
    ///
    /// This sets the initial runtime state. Components can later change it with
    /// `Context::set_mouse_capture(...)` or `Context::toggle_mouse_capture()`.
    ///
    /// Defaults:
    /// - fullscreen mode: enabled
    /// - inline mode: disabled
    pub fn mouse(mut self, enabled: bool) -> Self {
        self.mouse_enabled = Some(enabled);
        self
    }

    /// Dismiss pointer hover on a key press, text input or paste. Enabled by default.
    ///
    /// The pointer must move, click or scroll before it can hover again. This leaves
    /// the last pointer coordinates available to [`Context::last_mouse`](crate::Context::last_mouse)
    /// and keeps active pointer gestures intact. Key releases and standalone modifiers
    /// do not dismiss hover.
    pub fn dismiss_hover_on_key(mut self, enabled: bool) -> Self {
        self.dismiss_hover_on_key = enabled;
        self
    }

    /// Refuse to start on a terminal that does not display UTF-8 text.
    ///
    /// The startup probe then also prints one two-byte UTF-8 character between two cursor reports
    /// and erases it again. A terminal that moves the cursor two or more cells has drawn the bytes
    /// as separate characters, and [`AppRunner::run`](crate::AppRunner::run) returns an
    /// [`io::ErrorKind::Unsupported`](std::io::ErrorKind::Unsupported) error before raw mode or
    /// the alternate screen is entered. A terminal that does not answer, or whose answer is
    /// ambiguous, is let through. [`host_renders_utf8`](crate::style::host_renders_utf8) reports
    /// what the probe found.
    ///
    /// Off by default: nothing is printed to probe a host the app does not need UTF-8 from.
    pub fn require_utf8(mut self, required: bool) -> Self {
        self.require_utf8 = required;
        self
    }

    /// Set the app-wide mouse wheel step multiplier.
    ///
    /// Each wheel tick scrolls `multiplier` lines instead of the default single
    /// line. Coalesced wheel bursts multiply by this value too, so two ticks with
    /// `multiplier = 3` scroll six lines total. Components can later change it at
    /// runtime with [`Context::set_scroll_wheel_multiplier`](crate::Context::set_scroll_wheel_multiplier).
    ///
    /// Use [`Self::scroll_multiplier`] for fractional discrete scaling or to scale
    /// precision (pixel/trackpad) scrolling as well.
    pub fn scroll_wheel_multiplier(mut self, multiplier: u16) -> Self {
        self.scroll_multiplier.discrete = f32::from(multiplier.max(1));
        self
    }

    /// Set app-wide scaling for discrete mouse wheels and precision (trackpad) scrolling.
    ///
    /// Fractional values accumulate remainders across consecutive scroll events. Components
    /// can update this at runtime with
    /// [`Context::set_scroll_multiplier`](crate::Context::set_scroll_multiplier).
    pub fn scroll_multiplier(mut self, multiplier: ScrollMultiplier) -> Self {
        self.scroll_multiplier = multiplier.sanitized();
        self
    }

    /// Set the app-wide default theme.
    ///
    /// This theme is applied to the root tree every render.
    /// Use `ThemeProvider` to override a specific subtree.
    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self.theme_explicit = true;
        self
    }

    /// Paint the root viewport background before rendering the UI tree.
    ///
    /// By default the framework paints nothing behind the tree
    /// ([`ScreenBackground::Transparent`]), so the host terminal background
    /// shows through. Opt into a filled background when the UI should read as a
    /// designed surface. Accepts a [`ScreenBackground`], [`Color`], [`Paint`],
    /// or [`Style`]:
    ///
    /// ```no_run
    /// use tui_lipan::prelude::*;
    ///
    /// // Track the active theme's backdrop surface automatically:
    /// let themed = App::new().theme(Theme::lipan()).background(ScreenBackground::Theme);
    ///
    /// // Or paint an explicit color:
    /// let custom = App::new().background(Color::hex_u24(0x04090D));
    /// ```
    pub fn background(mut self, background: impl Into<ScreenBackground>) -> Self {
        self.screen_background = background.into();
        self
    }

    /// Set where toasts appear on screen.
    pub fn toast_placement(mut self, placement: ToastPlacement) -> Self {
        self.toast_placement = placement;
        self
    }

    /// Set vertical gap between stacked toasts.
    pub fn toast_gap(mut self, gap: u16) -> Self {
        self.toast_gap = gap;
        self
    }

    /// Set outside margin between toasts and the viewport edge.
    pub fn toast_margin(mut self, margin: impl Into<Padding>) -> Self {
        self.toast_margin = margin.into();
        self
    }

    /// Configure clipboard behavior.
    pub fn clipboard_config(mut self, config: ClipboardConfig) -> Self {
        self.clipboard_config = Some(config);
        self
    }

    /// Use a specific keymap file path for this app instance.
    ///
    /// This path has higher priority than `TUI_LIPAN_KEYMAP` and the default
    /// `$XDG_CONFIG_HOME/tui-lipan/keymap.conf` fallback.
    pub fn keymap_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.keymap_path = Some(path.into());
        self
    }

    /// Override framework key bindings from Rust after file and built-in keymaps are loaded.
    pub fn framework_keymap(mut self, keymap: FrameworkKeymap) -> Self {
        self.framework_keymap = keymap;
        self
    }

    /// Configure the global quit shortcut. `None` disables both default quit bindings
    /// (`Ctrl+Q` and fallback `Ctrl+C`). Single-step plain `ctrl-c` bound to quit always runs in
    /// lowest-priority fallback mode (after copy, focused widgets/terminals, `on_key`, and app
    /// commands, and suppressed while an `Input`, `TextArea`, or `HexArea` has focus).
    pub fn global_quit(mut self, bindings: Option<KeyBindings>) -> Self {
        self.framework_keymap = match bindings {
            Some(bindings) => self.framework_keymap.bind(FrameworkAction::Quit, bindings),
            None => self.framework_keymap.unbind(FrameworkAction::Quit),
        };
        self
    }

    /// Enable or disable loading user keymap files.
    pub fn user_keymap_policy(mut self, policy: UserKeymapPolicy) -> Self {
        self.user_keymap_policy = policy;
        self
    }

    /// Configure app command versus widget key dispatch ordering.
    pub fn key_dispatch_policy(mut self, policy: KeyDispatchPolicy) -> Self {
        self.key_dispatch_policy = policy;
        self
    }

    /// Delay before a pending command chord is reported as *revealed*.
    ///
    /// [`Context::command_chord_pending`](crate::Context::command_chord_pending) stays immediate;
    /// this governs [`Context::command_chord_revealed`](crate::Context::command_chord_revealed)
    /// only, which is the signal a which-key panel or similar chord affordance should read. The
    /// runtime schedules a frame at the moment the delay elapses, so such a view needs no timer of
    /// its own. The default is [`Duration::ZERO`] - revealed as soon as it is pending.
    pub fn command_chord_reveal_delay(mut self, delay: Duration) -> Self {
        self.command_chord_reveal_delay = delay;
        self
    }

    /// Draw a [`CursorTrail`](crate::CursorTrail) behind the host caret when it jumps.
    ///
    /// Off by default. Change it while running with
    /// [`Context::set_cursor_trail`](crate::Context::set_cursor_trail).
    pub fn cursor_trail(mut self, trail: crate::app::CursorTrail) -> Self {
        self.cursor_trail = Some(trail);
        self
    }

    /// Choose when press controls show keyboard focus. Defaults to [`FocusVisibility::Auto`].
    pub fn focus_visibility(mut self, visibility: FocusVisibility) -> Self {
        self.focus_visibility = visibility;
        self
    }

    /// Configure framework-initiated focus movement.
    pub fn focus_policy(mut self, policy: FocusPolicy) -> Self {
        self.focus_policy = policy;
        self
    }

    /// Configure key dispatch behavior while terminal widgets are focused.
    pub fn terminal_key_policy(mut self, policy: TerminalKeyPolicy) -> Self {
        self.terminal_key_policy = policy;
        self
    }

    /// Configure how app command shortcut conflicts are resolved.
    pub fn command_conflict_policy(mut self, policy: CommandConflictPolicy) -> Self {
        self.command_conflict_policy = policy;
        self
    }

    /// Configure how mismatched keys are handled during pending command chords.
    pub fn chord_mismatch_policy(mut self, policy: ChordMismatchPolicy) -> Self {
        self.chord_mismatch_policy = policy;
        self
    }

    /// Configure which Enter key combination inserts new lines in `TextArea`.
    ///
    /// This policy is scoped to `TextArea` and does not change single-line
    /// `Input` behavior.
    pub fn text_area_newline_binding(mut self, binding: TextAreaNewlineBinding) -> Self {
        self.text_area_newline_binding = binding;
        self
    }

    /// Configure app-wide text contrast behavior for interactive widget states.
    ///
    /// Individual styles can override this per-state by setting
    /// `Style::contrast_policy(...)` on the relevant style (base, hover,
    /// selection, focus, theme role, etc.).
    pub fn contrast_policy(mut self, policy: ContrastPolicy) -> Self {
        self.contrast_policy = policy;
        self
    }

    /// Provide a custom clipboard provider implementation.
    pub fn clipboard_provider(mut self, provider: impl ClipboardProvider + 'static) -> Self {
        self.clipboard_provider = Some(Box::new(provider));
        self
    }

    /// Say what programs in terminal panes may ask of the host.
    pub fn pane_policy(mut self, policy: crate::host::PanePolicy) -> Self {
        self.pane_policy = policy;
        self
    }

    /// Supply the URL, notification and bell services for a terminal run. Hosted runs
    /// use their own services. The pane policy applies in both cases.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn terminal_host_services(
        mut self,
        services: impl crate::host::HostServices + 'static,
    ) -> Self {
        self.terminal_host_services = Some(Box::new(services));
        self
    }

    /// Provide a custom clipboard error reporter.
    pub fn clipboard_reporter(mut self, reporter: impl Fn(ClipboardError) + 'static) -> Self {
        self.clipboard_reporter = std::rc::Rc::new(reporter);
        self
    }

    /// Show clipboard failures to the user, for example as an error toast.
    ///
    /// The handler runs after the [reporter](Self::clipboard_reporter) for every failed
    /// copy or paste the framework performs, including keymap paste and copy-on-select,
    /// with the toast API the reporter cannot reach. It applies in the native runner,
    /// `TestBackend::new_with_app` and automation sessions alike. [`ClipboardError::user_message`]
    /// supplies a sentence to show:
    ///
    /// ```no_run
    /// # use tui_lipan::prelude::*;
    /// App::new().on_clipboard_error(|error, toasts| {
    ///     toasts.push(Toast::new(error.user_message()));
    /// });
    /// ```
    pub fn on_clipboard_error(
        mut self,
        handler: impl Fn(ClipboardError, &crate::overlay::ToastHandle) + 'static,
    ) -> Self {
        self.clipboard_error_handler = Some(std::rc::Rc::new(handler));
        self
    }

    /// Hint the host terminal's real default background color for opacity and contrast blending.
    ///
    /// Unlike [`background`](Self::background), this does **not** paint behind
    /// the UI tree. It gives [`crate::style::ColorTransform::Opacity`], alpha
    /// paints, and contrast resolution a concrete RGB target whenever a cell's
    /// background is [`Color::Reset`]. Obtain the value once before startup
    /// from [`crate::style::query_host_colors()`] (or opt into
    /// [`live_host_terminal_colors`](Self::live_host_terminal_colors) /
    /// [`system_theme`](Self::system_theme) to keep it updated automatically):
    ///
    /// ```no_run
    /// use tui_lipan::prelude::*;
    /// # struct MyComponent;
    /// # impl Component for MyComponent {
    /// #     type Message = ();
    /// #     type Properties = ();
    /// #     type State = ();
    /// #     fn create_state(&self, _: &()) {}
    /// #     fn view(&self, _: &Context<Self>) -> Element { Text::new("").into() }
    /// #     fn update(&mut self, _: (), _: &mut Context<Self>) -> Update { Update::none() }
    /// # }
    ///
    /// fn main() -> tui_lipan::Result<()> {
    ///     let bg = query_host_colors().map(|c| c.bg);
    ///     App::new().host_background_hint(bg).mount(MyComponent).run()
    /// }
    /// ```
    pub fn host_background_hint(mut self, color: Option<Color>) -> Self {
        self.terminal_bg = color;
        self
    }

    /// Enable runner-managed host terminal color refreshes.
    ///
    /// When enabled, the runner queries the host terminal palette before component
    /// init, refreshes on terminal focus gained, and services
    /// `Context::request_host_terminal_color_refresh()` on the UI thread while
    /// coordinating with tui-lipan's input reader. Refreshed colors are exposed
    /// through `Context::host_terminal_colors()` and the resolved terminal
    /// background is kept in sync for opacity blending. Blending effects
    /// (`dim_by`, `tint_by`, color transforms, fades) also resolve the 16 ANSI
    /// colors against the reported palette, so themed named colors dim and tint
    /// with the hue the terminal shows.
    ///
    /// On Unix fullscreen surfaces, compatible terminals that implement DEC
    /// private mode 2031 also trigger an immediate refresh when their palette
    /// changes. Inline, non-Unix, and unsupported terminals retain startup,
    /// focus-gained, and manual refresh behavior.
    ///
    /// Disabled by default so static apps do not poll the terminal.
    pub fn live_host_terminal_colors(mut self, enabled: bool) -> Self {
        self.live_host_terminal_colors = enabled;
        self
    }

    /// How often the loop is willing to wake for content that changes on its own.
    ///
    /// A key press or a click draws immediately; this is the ceiling for everything the app did not
    /// ask for, which in practice means a focused terminal's child program writing output and
    /// geometry/layout animations advancing. It is a ceiling and a floor at once: the loop wakes
    /// this often while such content is live, and no oftener, so the number is both the
    /// smoothness a video rate producer can reach and the CPU it is allowed to cost.
    ///
    /// It also caps continuous pointer input. Pointer motion, a drag, and the wheel can report
    /// hundreds of times a second; when one only needs a repaint, it draws in the next frame-rate
    /// slot after the previous paint - at once if that paint is a full interval old, and never
    /// later than one interval after it. Reports in between draw together in that slot.
    ///
    /// Style-only colors produced by [`Context::animated_color`](crate::Context::animated_color),
    /// and effect strengths from [`Context::animated_amount`](crate::Context::animated_amount),
    /// use [`color_animation_frame_rate`](Self::color_animation_frame_rate) when no geometry or
    /// concrete-value transition is active. That avoids repainting a terminal-sized tree at video
    /// rate for a border or text-color fade.
    ///
    /// [`DEFAULT_FRAME_RATE`] keeps up with a 120 Hz display. Halve it to spend less on a 60 Hz one;
    /// raising it past what the host can present buys nothing.
    pub fn frame_rate(mut self, fps: u16) -> Self {
        self.frame_rate = fps.clamp(15, 480);
        self
    }

    /// Set the cadence for style-only colors from
    /// [`Context::animated_color`](crate::Context::animated_color) and effect strengths from
    /// [`Context::animated_amount`](crate::Context::animated_amount).
    ///
    /// These transitions need a repaint but no `view()` or layout pass. They are paced separately
    /// because repainting a large tree at the video/geometry rate is wasteful for a short color
    /// fade. The effective rate never exceeds [`frame_rate`](Self::frame_rate); if a geometry or
    /// concrete-value transition is active at the same time, all transitions advance on that
    /// higher-rate frame.
    ///
    /// The default is [`DEFAULT_COLOR_ANIMATION_FRAME_RATE`] (30 fps), which gives a 160 ms focus
    /// fade five intermediate paints while cutting its repaint load to one quarter of the default
    /// 120 fps frame rate.
    pub fn color_animation_frame_rate(mut self, fps: u16) -> Self {
        self.color_animation_frame_rate = fps.clamp(15, 480);
        self
    }

    /// Use the host terminal palette as the app theme once colors are probed.
    ///
    /// The current app theme remains the fallback until the runner successfully
    /// receives host colors. Later failed refreshes keep the last applied theme.
    /// Unix fullscreen surfaces also subscribe to compatible terminals' DEC mode
    /// 2031 palette-change notifications while the app is running.
    pub fn system_theme(mut self) -> Self {
        self.system_theme = true;
        self
    }

    /// Mount a persistent headless automation session with default properties.
    pub fn automation<C>(
        self,
        component: C,
        options: crate::automation::AutomationOptions,
    ) -> Result<crate::automation::AutomationSession<C>, crate::automation::AutomationError>
    where
        C: Component,
        C::Properties: Default,
    {
        self.automation_with_props(component, C::Properties::default(), options)
    }

    /// Mount a persistent headless automation session with explicit properties.
    pub fn automation_with_props<C>(
        self,
        component: C,
        props: C::Properties,
        options: crate::automation::AutomationOptions,
    ) -> Result<crate::automation::AutomationSession<C>, crate::automation::AutomationError>
    where
        C: Component,
    {
        crate::automation::AutomationSession::with_app(self, component, props, options)
    }

    /// Configure runtime devtools subsystem behavior.
    #[cfg(feature = "devtools")]
    pub fn devtools_config(mut self, config: DevToolsConfig) -> Self {
        self.devtools_config = config;
        self
    }

    /// Mount the root component with default properties.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn mount<C>(self, component: C) -> AppRunner<C>
    where
        C: Component,
        C::Properties: Default,
    {
        self.mount_with_props(component, C::Properties::default())
    }

    /// Mount the root component with explicit properties.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn mount_with_props<C>(self, component: C, props: C::Properties) -> AppRunner<C>
    where
        C: Component,
    {
        AppRunner::new(self, component, props)
    }
}
