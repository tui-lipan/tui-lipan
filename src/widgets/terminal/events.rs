use std::rc::Rc;
use std::sync::Arc;

use super::keys::TerminalKeyModes;
use crate::callback::Callback;
use crate::core::event::{KeyEvent, KeyMods, MouseButton, MouseEvent, MouseKind};
use crate::style::Span;
use crate::utils::spans::{line_text, line_width, slice_columns};
use crate::utils::{GridSelection, SelectionEnd};

/// Paste content and its entry path, before terminal input encoding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalPasteEvent {
    /// Local clipboard content, or text emitted by the outer terminal.
    pub content: crate::ClipboardContent,
    /// Distinguishes framework clipboard gestures from terminal-emitted text.
    pub origin: crate::PasteOrigin,
}

/// Terminal input event source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalInputKind {
    /// Keyboard input encoded for the PTY.
    Key,
    /// Text that was entered without being a key's, as from an input method, for the PTY as it is.
    Text,
    /// Clipboard paste input encoded for the PTY.
    Paste,
    /// Focus-in notification.
    FocusIn,
    /// Focus-out notification.
    FocusOut,
}

/// Terminal input event emitted by the framework.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerminalInputEvent {
    /// Event source.
    pub kind: TerminalInputKind,
    /// Original key event (if applicable).
    pub key: Option<KeyEvent>,
    /// Encoded bytes suitable for PTY stdin.
    pub bytes: Arc<[u8]>,
}

/// What a terminal link was recognized as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TerminalLinkKind {
    /// An explicit OSC 8 hyperlink; [`TerminalLinkEvent::uri`] is its destination.
    Hyperlink,
    /// A URL detected in plain text.
    Url,
    /// A file path detected in plain text and accepted by the terminal's
    /// [`TerminalPathFilter`].
    Path,
    /// A match from a custom link matcher registered with
    /// [`Terminal::link_pattern`](crate::widgets::Terminal::link_pattern) or
    /// [`Terminal::link_patterns`](crate::widgets::Terminal::link_patterns), identified by its
    /// caller-provided tag.
    Custom(u16),
}

/// A custom plain-text link matcher for [`Terminal`](crate::widgets::Terminal).
///
/// Mirrors [`HintScan::custom`](crate::utils::hints::HintScan::custom): a caller-chosen tag and a
/// [`HintScanner`](crate::utils::hints::HintScanner) (such as `Fn(&str, &mut Vec<Range<usize>>)`)
/// that appends half-open UTF-8 byte ranges for matches on one rejoined logical line. Matches
/// behave like detected URLs and arrive as [`TerminalLinkKind::Custom`]`(tag)` with the matched
/// text in [`TerminalLinkEvent::uri`].
///
/// Patterns compare by tag and scanner identity, like [`TerminalPathFilter`].
#[derive(Clone)]
pub struct TerminalLinkPattern {
    tag: u16,
    scanner: Rc<dyn crate::utils::hints::HintScanner>,
}

impl TerminalLinkPattern {
    /// Create a custom link pattern identified by `tag`.
    pub fn new<S>(tag: u16, scanner: S) -> Self
    where
        S: crate::utils::hints::HintScanner + 'static,
    {
        Self {
            tag,
            scanner: Rc::new(scanner),
        }
    }

    /// Caller-provided tag reported in [`TerminalLinkKind::Custom`].
    pub fn tag(&self) -> u16 {
        self.tag
    }

    /// Append half-open UTF-8 byte ranges found in one logical line of text.
    pub fn scan_line(&self, line: &str, out: &mut Vec<std::ops::Range<usize>>) {
        self.scanner.scan_line(line, out);
    }
}

impl crate::utils::hints::HintScanner for TerminalLinkPattern {
    fn scan_line(&self, line: &str, out: &mut Vec<std::ops::Range<usize>>) {
        self.scanner.scan_line(line, out);
    }
}

impl PartialEq for TerminalLinkPattern {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag && Rc::ptr_eq(&self.scanner, &other.scanner)
    }
}

impl Eq for TerminalLinkPattern {}

impl std::fmt::Debug for TerminalLinkPattern {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalLinkPattern")
            .field("tag", &self.tag)
            .finish_non_exhaustive()
    }
}

/// Decides which file paths detected in terminal text are links.
///
/// The terminal calls it with the path exactly as shown, including any `:line` or
/// `:line:column` suffix, for the path under a pointer carrying the link-activation modifiers.
/// Only the application knows what a relative path is relative to and whether it exists, so it
/// alone can tell a real path from text shaped like one. The filter runs on the UI thread on
/// pointer movement, so it should answer quickly and cache anything expensive.
///
/// Filters compare by identity, like [`Callback`](crate::callback::Callback).
#[derive(Clone)]
pub struct TerminalPathFilter(Rc<dyn Fn(&str) -> bool>);

impl TerminalPathFilter {
    /// Accept the paths for which `accept` returns `true`.
    pub fn new(accept: impl Fn(&str) -> bool + 'static) -> Self {
        Self(Rc::new(accept))
    }

    /// Whether `path` is a link.
    pub fn accepts(&self, path: &str) -> bool {
        (self.0)(path)
    }
}

impl PartialEq for TerminalPathFilter {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for TerminalPathFilter {}

impl std::fmt::Debug for TerminalPathFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TerminalPathFilter(..)")
    }
}

/// Event emitted when a terminal link is activated or hovered under the link modifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerminalLinkEvent {
    /// The link target: an OSC 8 destination, a detected URL, a detected path exactly as shown
    /// (including any `:line` or `:line:column` suffix), or the text matched by a
    /// [`TerminalLinkPattern`]. [`Self::kind`] says which.
    pub uri: Arc<str>,
    /// What the link was recognized as.
    pub kind: TerminalLinkKind,
    /// Zero-based visible viewport row under the pointer.
    pub row: usize,
    /// Zero-based display column under the pointer.
    pub col: usize,
}

/// Extract a terminal selection from styled rendered lines.
///
/// Terminal selection columns are **display columns**, not character indices. Wide characters and
/// zero-width combining characters therefore use the same column accounting as the renderer.
/// The selection endpoint is exclusive, matching mouse drag coordinates.
pub fn terminal_selection_text(lines: &[Vec<Span>], selection: &GridSelection) -> String {
    terminal_selection_text_with(lines, selection, SelectionEnd::Exclusive, false)
}

/// Extract a terminal selection with an explicit endpoint and row-trimming policy.
pub(crate) fn terminal_selection_text_with(
    lines: &[Vec<Span>],
    selection: &GridSelection,
    endpoint: SelectionEnd,
    trim_row_end: bool,
) -> String {
    if selection.is_empty() && matches!(endpoint, SelectionEnd::Exclusive) {
        return String::new();
    }

    let (start, end) = selection.normalized();
    let mut result = String::new();
    for row in start.row..=end.row {
        let Some(line) = lines.get(row) else { continue };
        let width = line_width(line);
        let col_start = if row == start.row { start.col } else { 0 };
        let col_end = if row == end.row {
            end.col
                .saturating_add(matches!(endpoint, SelectionEnd::Inclusive) as usize)
        } else {
            width
        };
        let mut text = line_text(&slice_columns(line, col_start, col_end));
        if trim_row_end {
            text.truncate(text.trim_end().len());
        }
        result.push_str(&text);
        if row < end.row {
            result.push('\n');
        }
    }
    result
}

/// How a focused terminal handles a direct `Ctrl+V` shortcut before app commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalPasteShortcutBehavior {
    /// Forward `Ctrl+V` to the child unchanged.
    #[default]
    Forward,
    /// Paste plain text locally, but forward `Ctrl+V` when the clipboard contains files, an image,
    /// or another non-text format so the child can inspect the system clipboard itself.
    Performable,
}

/// Routing policy for a right-button press inside a terminal's content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalContextMenuPolicy {
    /// Give context-menu handlers priority over the PTY.
    #[default]
    MenuFirst,
    /// Give the PTY priority while it requests mouse reporting and forwarding is enabled.
    ApplicationFirst {
        /// Allow the terminal menu while these modifiers are held on press.
        /// Extra modifiers are allowed. Use `None` to disable the mouse override.
        override_mods: Option<KeyMods>,
        /// Open the terminal menu when there is no forwarding child.
        /// Set to `false` to keep ordinary unhandled right-click behavior in that case.
        open_when_untracked: bool,
    },
}

/// Mouse tracking mode requested by PTY application: which events it wants reported.
///
/// Independent of [`MouseEncoding`], which only says how a report is framed on the wire.
#[cfg_attr(
    feature = "terminal-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseMode {
    /// No mouse reporting.
    #[default]
    None,
    /// X10 compatibility tracking (`DECSET 9`): button presses only, without modifiers.
    X10,
    /// Normal tracking (`DECSET 1000`): presses, releases and the wheel.
    Normal,
    /// Button-event tracking (`DECSET 1002`): also motion while a button is held.
    ButtonEvent,
    /// Any-event tracking (`DECSET 1003`): also motion with no button held.
    AnyEvent,
}

impl MouseMode {
    /// Whether a terminal in this mode reports `kind` to the application.
    #[must_use]
    pub fn allows(self, kind: MouseKind) -> bool {
        match self {
            Self::None => false,
            Self::X10 => matches!(kind, MouseKind::Down(_)),
            Self::Normal => !matches!(kind, MouseKind::Drag(_) | MouseKind::Moved),
            Self::ButtonEvent => !matches!(kind, MouseKind::Moved),
            Self::AnyEvent => true,
        }
    }
}

/// Mouse protocol encoding.
#[cfg_attr(
    feature = "terminal-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    /// Default X10 encoding (coordinates limited to 223).
    #[default]
    X10,
    /// SGR extended encoding (1006) - no coordinate limits.
    Sgr,
    /// UTF-8 extended encoding (1005) - coordinates limited to 2015.
    Utf8,
    /// SGR-pixels encoding (1016) - SGR's shape, reporting pixels instead of cells.
    ///
    /// A program that asks for this is drawing something a cell is too coarse for: dragging a
    /// scrollbar, a canvas, a map. It only means anything when the host reports the pointer in
    /// pixels too, so [`TerminalScreen`](crate::widgets::TerminalScreen) answers the mode's
    /// `DECRQM` probe with what is actually available rather than with what was asked for.
    SgrPixels,
    /// urxvt extended encoding (1015) - X10's button codes with decimal coordinates, no limits.
    // Last, so serializers that store a variant's index keep reading the variants before it.
    Urxvt,
}

/// Combined mouse mode state.
#[cfg_attr(
    feature = "terminal-serde",
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseModeState {
    /// Mouse reporting mode to enable in the PTY.
    pub mode: MouseMode,
    /// Wire encoding used for mouse reports.
    pub encoding: MouseEncoding,
    /// Whether focus reporting is enabled (CSI ? 1004 h).
    pub focus_events_enabled: bool,
}

/// Where a pane sits, and how finely the host can say where the pointer is inside it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseReportGeometry {
    /// Cell position of the pane's content area on screen, subtracted to make the report relative.
    pub content_origin: (u16, u16),
    /// Where in its cell the pointer is, in pixels, when the host reports that finely.
    ///
    /// `None` leaves [`MouseEncoding::SgrPixels`] reporting cell corners, which is the honest
    /// answer when all the host said was which cell.
    pub sub_cell: Option<(u16, u16)>,
    /// Host cell size in pixels, used to turn a cell position into a pixel one.
    pub cell: super::TerminalCellSize,
}

impl MouseReportGeometry {
    /// Geometry for a pane at `content_origin` with no sub-cell information.
    pub fn at(content_origin: (u16, u16)) -> Self {
        Self {
            content_origin,
            sub_cell: None,
            cell: super::TerminalCellSize::default(),
        }
    }
}

/// A mouse report forwarded to a child terminal, with semantics retained before wire encoding.
/// Coordinates are zero-based and relative to the terminal's content area.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardedMouseEvent {
    /// Press, release, drag, motion, or wheel direction, including the button when applicable.
    pub kind: MouseKind,
    /// Modifiers received from the host. Shift normally selects locally instead of forwarding.
    pub mods: crate::core::event::KeyMods,
    /// Cell position inside the terminal content area.
    pub cell: (u16, u16),
    /// Pixel position when the host supplied sub-cell precision, clamped to the reported cell.
    pub pixel: Option<(u16, u16)>,
    /// Tracking mode and encoding requested by the child at the time of forwarding.
    pub mouse_mode: MouseModeState,
    /// Number of reports represented by this callback. Coalesced wheel ticks retain their count.
    pub repeat_count: u16,
    /// Authoritative encoded reports, including repetitions. Forward these bytes unchanged.
    pub bytes: Vec<u8>,
}

/// Retain the registered callback so its identity survives reconstruction of a terminal widget.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum TerminalMouseCallback {
    Bytes(Callback<Vec<u8>>),
    Structured(Callback<ForwardedMouseEvent>),
}

impl TerminalMouseCallback {
    pub(crate) fn emit(&self, event: ForwardedMouseEvent) {
        match self {
            Self::Bytes(callback) => callback.emit(event.bytes),
            Self::Structured(callback) => callback.emit(event),
        }
    }
}

impl ForwardedMouseEvent {
    pub(crate) fn from_mouse(
        mut event: MouseEvent,
        mouse_mode: MouseModeState,
        geometry: MouseReportGeometry,
    ) -> Option<Self> {
        if mouse_mode.mode == MouseMode::X10 {
            // X10 tracking predates modifier bits; its reports carry none.
            event.mods = KeyMods::default();
        }
        let cell = (
            event.x.saturating_sub(geometry.content_origin.0),
            event.y.saturating_sub(geometry.content_origin.1),
        );
        let pixel = match geometry.sub_cell {
            Some(_) => {
                let (x, y) = mouse_pixel_position(cell, geometry);
                Some((u16::try_from(x - 1).ok()?, u16::try_from(y - 1).ok()?))
            }
            None => None,
        };
        let mut forwarded = Self {
            kind: event.kind,
            mods: event.mods,
            cell,
            pixel,
            mouse_mode,
            repeat_count: 1,
            bytes: Vec::new(),
        };
        forwarded.bytes = mouse_event_to_bytes(event, mouse_mode.encoding, geometry)?;
        Some(forwarded)
    }
}

/// Why [`encode_mouse_event`] made no report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MouseReportError {
    /// The child has mouse reporting off.
    ReportingDisabled,
    /// The child's tracking mode does not report this kind of event, such as a drag under
    /// [`MouseMode::Normal`].
    NotReported,
    /// The event is above or left of the geometry's content origin.
    OutsideContent,
    /// The position does not fit the child's encoding: legacy X10 stops at cell 223 and UTF-8
    /// at cell 2015.
    CoordinateOutOfRange,
    /// The child wants pixel reports and the geometry has a zero cell size.
    InvalidGeometry,
}

impl std::fmt::Display for MouseReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ReportingDisabled => "the application has mouse reporting off",
            Self::NotReported => "the application's mouse tracking mode does not report this event",
            Self::OutsideContent => "the position is outside the terminal content",
            Self::CoordinateOutOfRange => {
                "the position does not fit the application's mouse encoding"
            }
            Self::InvalidGeometry => "pixel mouse reports need a nonzero cell size",
        })
    }
}

impl std::error::Error for MouseReportError {}

/// Encode `event` as the child asked for in `mode`, or say why it gets no report.
///
/// This is the report a terminal would send: it applies the child's tracking mode (see
/// [`MouseMode::allows`]) and its encoding, with the modifiers in `event` (none under X10
/// tracking). Use it to send a child synthetic mouse input. `event` is in the same coordinates
/// as `geometry.content_origin`; the caller checks the upper bounds against the terminal's size.
///
/// # Errors
///
/// [`MouseReportError`] when the child would get no report for `event`.
pub fn encode_mouse_event(
    event: MouseEvent,
    mode: MouseModeState,
    geometry: MouseReportGeometry,
) -> Result<ForwardedMouseEvent, MouseReportError> {
    if mode.mode == MouseMode::None {
        return Err(MouseReportError::ReportingDisabled);
    }
    if !mode.mode.allows(event.kind) {
        return Err(MouseReportError::NotReported);
    }
    if event.x < geometry.content_origin.0 || event.y < geometry.content_origin.1 {
        return Err(MouseReportError::OutsideContent);
    }
    if mode.encoding == MouseEncoding::SgrPixels
        && (geometry.cell.width == 0 || geometry.cell.height == 0)
    {
        return Err(MouseReportError::InvalidGeometry);
    }
    ForwardedMouseEvent::from_mouse(event, mode, geometry)
        .ok_or(MouseReportError::CoordinateOutOfRange)
}

/// One-based pixel coordinates used by SGR-pixels, with the sub-cell offset clamped to the cell.
fn mouse_pixel_position(cell: (u16, u16), geometry: MouseReportGeometry) -> (u32, u32) {
    let (sub_x, sub_y) = geometry.sub_cell.unwrap_or((0, 0));
    let coordinate = |cell: u16, size: u16, sub: u16| {
        u32::from(cell) * u32::from(size) + u32::from(sub.min(size.saturating_sub(1))) + 1
    };
    (
        coordinate(cell.0, geometry.cell.width, sub_x),
        coordinate(cell.1, geometry.cell.height, sub_y),
    )
}

fn mouse_kind_code(kind: MouseKind) -> (u8, bool) {
    match kind {
        MouseKind::Down(btn) => (button_to_code(btn), false),
        MouseKind::Up(btn) => (button_to_code(btn), true),
        MouseKind::Drag(btn) => (button_to_code(btn).saturating_add(32), false),
        MouseKind::ScrollUp => (64, false),
        MouseKind::ScrollDown => (65, false),
        // Motion without a pressed button: code 3 ("no button") + 32 (motion
        // flag). Callers gate this on any-event tracking (1003) being active.
        MouseKind::Moved => (35, false),
    }
}

fn mouse_report_code(event: MouseEvent, encoding: MouseEncoding) -> (u8, bool) {
    let (button_code, is_release) = mouse_kind_code(event.kind);
    let legacy = matches!(
        encoding,
        MouseEncoding::X10 | MouseEncoding::Utf8 | MouseEncoding::Urxvt
    );
    let mut cb = if is_release && legacy {
        3 // Legacy releases identify no button, unlike SGR which retains the released button.
    } else {
        button_code
    };
    if event.mods.shift {
        cb = cb.saturating_add(4);
    }
    if event.mods.alt {
        cb = cb.saturating_add(8);
    }
    if event.mods.ctrl {
        cb = cb.saturating_add(16);
    }

    (cb, is_release)
}

/// Encode a mouse event using the child terminal's selected wire protocol.
pub fn mouse_event_to_bytes(
    event: MouseEvent,
    encoding: MouseEncoding,
    geometry: MouseReportGeometry,
) -> Option<Vec<u8>> {
    let viewport_offset = geometry.content_origin;
    let (cb, is_release) = mouse_report_code(event, encoding);

    let cell = (
        event.x.saturating_sub(viewport_offset.0),
        event.y.saturating_sub(viewport_offset.1),
    );
    let cx = u32::from(cell.0) + 1;
    let cy = u32::from(cell.1) + 1;

    match encoding {
        MouseEncoding::Sgr => {
            let suffix = if is_release { 'm' } else { 'M' };
            Some(format!("\x1b[<{};{};{}{}", cb, cx, cy, suffix).into_bytes())
        }
        MouseEncoding::SgrPixels => {
            let (px, py) = mouse_pixel_position(cell, geometry);
            let suffix = if is_release { 'm' } else { 'M' };
            Some(format!("\x1b[<{};{};{}{}", cb, px, py, suffix).into_bytes())
        }
        MouseEncoding::X10 => {
            if cx > 223 || cy > 223 {
                return None;
            }
            let cb = cb.saturating_add(32);
            let cx = (cx + 32) as u8;
            let cy = (cy + 32) as u8;
            Some(vec![0x1b, b'[', b'M', cb, cx, cy])
        }
        MouseEncoding::Utf8 => {
            // The side buttons take the code past ASCII, so it is a character too. Each coordinate
            // is one of at most two bytes: 2047 - 32.
            if cx > 2015 || cy > 2015 {
                return None;
            }
            let mut out = Vec::with_capacity(6);
            out.extend_from_slice(b"\x1b[M");
            push_utf8_coord(&mut out, u32::from(cb) + 32)?;
            push_utf8_coord(&mut out, cx + 32)?;
            push_utf8_coord(&mut out, cy + 32)?;
            Some(out)
        }
        MouseEncoding::Urxvt => {
            let cb = u32::from(cb) + 32;
            Some(format!("\x1b[{cb};{cx};{cy}M").into_bytes())
        }
    }
}

#[cfg(all(test, feature = "terminal-serde"))]
mod terminal_serde_tests {
    use super::*;

    #[test]
    fn mouse_mode_state_round_trips() {
        let state = MouseModeState {
            mode: MouseMode::AnyEvent,
            encoding: MouseEncoding::Sgr,
            focus_events_enabled: true,
        };
        let json = serde_json::to_string(&state).unwrap();
        assert_eq!(
            serde_json::from_str::<MouseModeState>(&json).unwrap(),
            state
        );
    }
}

fn push_utf8_coord(out: &mut Vec<u8>, value: u32) -> Option<()> {
    let mut buffer = [0u8; 4];
    let ch = char::from_u32(value)?;
    let encoded = ch.encode_utf8(&mut buffer);
    out.extend_from_slice(encoded.as_bytes());
    Some(())
}

fn button_to_code(btn: MouseButton) -> u8 {
    match btn {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::Back => 128,
        MouseButton::Forward => 129,
        MouseButton::Button10 => 130,
        MouseButton::Button11 => 131,
    }
}

/// Focus-in escape sequence.
pub fn focus_in_sequence() -> &'static [u8] {
    b"\x1b[I"
}

/// Focus-out escape sequence.
pub fn focus_out_sequence() -> &'static [u8] {
    b"\x1b[O"
}

/// Focus-related sequences (focus-in, focus-out).
pub fn focus_sequences() -> (&'static [u8], &'static [u8]) {
    (focus_in_sequence(), focus_out_sequence())
}

/// Encode pasted text for the child's stdin.
///
/// Wraps the text in the bracketed-paste sequences only when the child has enabled the mode
/// (`CSI ? 2004 h`). A child that has not asked for bracketed paste does not strip the wrapper, so
/// sending it unconditionally would insert the literal bytes `ESC [ 200 ~` into its input.
///
/// A bracketed paste never contains the end sequence: text carrying `ESC [ 201 ~` would close the
/// paste early and have the child read the rest as typed keys, so it is removed.
pub fn encode_paste(text: &str, modes: TerminalKeyModes) -> Vec<u8> {
    if !modes.bracketed_paste {
        return text.as_bytes().to_vec();
    }

    const END: &str = "\x1b[201~";
    let mut body = std::borrow::Cow::Borrowed(text);
    // Removing one occurrence can join the text around it into another.
    while body.contains(END) {
        body = std::borrow::Cow::Owned(body.replace(END, ""));
    }

    let (start, end) = paste_sequences();
    let mut out = Vec::with_capacity(body.len() + start.len() + end.len());
    out.extend_from_slice(start);
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(end);
    out
}

/// All paste-related sequences.
pub fn paste_sequences() -> (&'static [u8], &'static [u8]) {
    (b"\x1b[200~", b"\x1b[201~")
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn terminal_selection_text_uses_display_columns_for_wide_characters() {
        use crate::utils::GridPos;

        let lines = vec![vec![Span::new("a界🙂b")]];
        let mut cjk = GridSelection::new(GridPos { row: 0, col: 1 });
        cjk.extend_to(GridPos { row: 0, col: 3 });
        assert_eq!(terminal_selection_text(&lines, &cjk), "界");

        let mut emoji = GridSelection::new(GridPos { row: 0, col: 3 });
        emoji.extend_to(GridPos { row: 0, col: 5 });
        assert_eq!(terminal_selection_text(&lines, &emoji), "🙂");
    }
}

#[cfg(test)]
mod forwarded_mouse_tests {
    use super::*;
    use crate::core::event::KeyMods;

    /// The checked encoder sends what a terminal would, Shift included, which interactive
    /// forwarding keeps for selection, and refuses what the child would never be sent.
    #[test]
    fn checked_encoder_reports_what_the_child_asked_for_and_refuses_the_rest() {
        let state = |mode, encoding| MouseModeState {
            mode,
            encoding,
            focus_events_enabled: false,
        };
        let at = |x, y, kind, mods| MouseEvent { x, y, kind, mods };
        let left = MouseButton::Left;
        let origin = MouseReportGeometry::at((2, 1));

        let click = encode_mouse_event(
            at(12, 6, MouseKind::Down(left), KeyMods::SHIFT),
            state(MouseMode::Normal, MouseEncoding::Sgr),
            origin,
        )
        .unwrap();
        assert_eq!(click.bytes, b"\x1b[<4;11;6M");
        assert_eq!(click.mods, KeyMods::SHIFT);

        for (event, mode, geometry, error) in [
            (
                at(5, 5, MouseKind::Down(left), KeyMods::NONE),
                state(MouseMode::None, MouseEncoding::Sgr),
                origin,
                MouseReportError::ReportingDisabled,
            ),
            (
                at(5, 5, MouseKind::Drag(left), KeyMods::NONE),
                state(MouseMode::Normal, MouseEncoding::Sgr),
                origin,
                MouseReportError::NotReported,
            ),
            (
                at(1, 5, MouseKind::Down(left), KeyMods::NONE),
                state(MouseMode::Normal, MouseEncoding::Sgr),
                origin,
                MouseReportError::OutsideContent,
            ),
            (
                at(300, 5, MouseKind::Down(left), KeyMods::NONE),
                state(MouseMode::Normal, MouseEncoding::X10),
                origin,
                MouseReportError::CoordinateOutOfRange,
            ),
            (
                at(5, 5, MouseKind::Down(left), KeyMods::NONE),
                state(MouseMode::Normal, MouseEncoding::SgrPixels),
                MouseReportGeometry {
                    cell: crate::widgets::TerminalCellSize {
                        width: 0,
                        height: 20,
                    },
                    ..origin
                },
                MouseReportError::InvalidGeometry,
            ),
        ] {
            assert_eq!(encode_mouse_event(event, mode, geometry), Err(error));
        }
    }

    #[test]
    fn structured_reports_retain_semantics_and_exact_protocol_bytes() {
        let cases = [
            (MouseKind::Down(MouseButton::Left), 0, false),
            (MouseKind::Down(MouseButton::Middle), 1, false),
            (MouseKind::Down(MouseButton::Right), 2, false),
            (MouseKind::Up(MouseButton::Left), 0, true),
            (MouseKind::Up(MouseButton::Middle), 1, true),
            (MouseKind::Up(MouseButton::Right), 2, true),
            (MouseKind::Drag(MouseButton::Left), 32, false),
            (MouseKind::Drag(MouseButton::Middle), 33, false),
            (MouseKind::Drag(MouseButton::Right), 34, false),
            (MouseKind::Down(MouseButton::Back), 128, false),
            (MouseKind::Up(MouseButton::Forward), 129, true),
            (MouseKind::Drag(MouseButton::Button10), 162, false),
            (MouseKind::Down(MouseButton::Button11), 131, false),
            (MouseKind::Moved, 35, false),
            (MouseKind::ScrollUp, 64, false),
            (MouseKind::ScrollDown, 65, false),
        ];
        for encoding in [
            MouseEncoding::Sgr,
            MouseEncoding::SgrPixels,
            MouseEncoding::X10,
            MouseEncoding::Utf8,
            MouseEncoding::Urxvt,
        ] {
            for (kind, base, release) in cases {
                for bits in 0..16 {
                    let mods = KeyMods {
                        shift: bits & 1 != 0,
                        alt: bits & 2 != 0,
                        ctrl: bits & 4 != 0,
                        super_key: bits & 8 != 0,
                        ..KeyMods::default()
                    };
                    let geometry = MouseReportGeometry {
                        content_origin: (10, 20),
                        sub_cell: Some((3, 5)),
                        cell: super::super::TerminalCellSize {
                            width: 8,
                            height: 16,
                        },
                    };
                    let mode = MouseModeState {
                        mode: MouseMode::AnyEvent,
                        encoding,
                        focus_events_enabled: true,
                    };
                    let event = MouseEvent {
                        kind,
                        x: 12,
                        y: 24,
                        mods,
                    };
                    let forwarded = ForwardedMouseEvent::from_mouse(event, mode, geometry).unwrap();
                    assert_eq!(forwarded.kind, kind);
                    assert_eq!(forwarded.mods, mods);
                    assert_eq!(forwarded.cell, (2, 4));
                    assert_eq!(forwarded.pixel, Some((19, 69)));
                    assert_eq!(forwarded.mouse_mode, mode);
                    assert_eq!(forwarded.repeat_count, 1);
                    let modifier_code =
                        (bits & 1) * 4 + ((bits >> 1) & 1) * 8 + ((bits >> 2) & 1) * 16;
                    let legacy = matches!(
                        encoding,
                        MouseEncoding::X10 | MouseEncoding::Utf8 | MouseEncoding::Urxvt
                    );
                    let code = if release && legacy { 3 } else { base } + modifier_code;
                    let suffix = if release { 'm' } else { 'M' };
                    let expected = match encoding {
                        MouseEncoding::Sgr => format!("\x1b[<{code};3;5{suffix}").into_bytes(),
                        MouseEncoding::SgrPixels => {
                            format!("\x1b[<{code};20;70{suffix}").into_bytes()
                        }
                        MouseEncoding::X10 => vec![27, b'[', b'M', code + 32, 35, 37],
                        MouseEncoding::Utf8 => {
                            format!("\x1b[M{}#%", char::from(code + 32)).into_bytes()
                        }
                        MouseEncoding::Urxvt => format!("\x1b[{};3;5M", code + 32).into_bytes(),
                    };
                    assert_eq!(forwarded.bytes, expected, "{kind:?} {encoding:?} {mods:?}");
                }
            }
        }
    }

    #[test]
    fn pixel_precision_is_optional_and_clamped_before_encoding() {
        let event = MouseEvent {
            kind: MouseKind::Moved,
            x: 12,
            y: 24,
            mods: KeyMods::default(),
        };
        let mode = MouseModeState {
            mode: MouseMode::AnyEvent,
            encoding: MouseEncoding::SgrPixels,
            ..MouseModeState::default()
        };
        let geometry = MouseReportGeometry {
            content_origin: (10, 20),
            sub_cell: None,
            cell: super::super::TerminalCellSize {
                width: 8,
                height: 16,
            },
        };
        let coarse = ForwardedMouseEvent::from_mouse(event, mode, geometry).unwrap();
        assert_eq!(coarse.pixel, None);
        assert_eq!(coarse.bytes, b"\x1b[<35;17;65M");
        let precise = ForwardedMouseEvent::from_mouse(
            event,
            mode,
            MouseReportGeometry {
                sub_cell: Some((500, 500)),
                ..geometry
            },
        )
        .unwrap();
        assert_eq!(precise.pixel, Some((23, 79)));
        assert_eq!(precise.bytes, b"\x1b[<35;24;80M");
    }

    #[test]
    fn protocol_coordinate_limits_do_not_invent_forwarded_events() {
        let event = MouseEvent {
            kind: MouseKind::Down(MouseButton::Left),
            x: 300,
            y: 2,
            mods: KeyMods::default(),
        };
        let mode = MouseModeState {
            mode: MouseMode::Normal,
            encoding: MouseEncoding::X10,
            ..MouseModeState::default()
        };
        let geometry = MouseReportGeometry::at((0, 0));
        assert!(ForwardedMouseEvent::from_mouse(event, mode, geometry).is_none());
        let utf8 = ForwardedMouseEvent::from_mouse(
            event,
            MouseModeState {
                encoding: MouseEncoding::Utf8,
                ..mode
            },
            geometry,
        )
        .unwrap();
        assert_eq!(utf8.cell, (300, 2));
        assert_eq!(utf8.bytes, "\x1b[M ō#".as_bytes());
        let urxvt = ForwardedMouseEvent::from_mouse(
            event,
            MouseModeState {
                encoding: MouseEncoding::Urxvt,
                ..mode
            },
            geometry,
        )
        .unwrap();
        assert_eq!(urxvt.bytes, b"\x1b[32;301;3M");

        // UTF-8 coordinates are at most two-byte characters: one-based 2015 is the last cell.
        let utf8_mode = MouseModeState {
            encoding: MouseEncoding::Utf8,
            ..mode
        };
        let last = encode_mouse_event(MouseEvent { x: 2014, ..event }, utf8_mode, geometry)
            .expect("cell 2015 fits UTF-8");
        assert_eq!(last.bytes, "\x1b[M \u{7ff}#".as_bytes());
        assert_eq!(
            encode_mouse_event(MouseEvent { x: 2015, ..event }, utf8_mode, geometry),
            Err(MouseReportError::CoordinateOutOfRange)
        );
    }

    #[test]
    fn pixel_reports_past_u16_are_exact_or_refused() {
        let event = MouseEvent {
            kind: MouseKind::Down(MouseButton::Left),
            x: 3000,
            y: 2,
            mods: KeyMods::default(),
        };
        let mode = MouseModeState {
            mode: MouseMode::Normal,
            encoding: MouseEncoding::SgrPixels,
            ..MouseModeState::default()
        };
        let geometry = MouseReportGeometry {
            content_origin: (0, 0),
            sub_cell: None,
            cell: super::super::TerminalCellSize {
                width: 22,
                height: 40,
            },
        };
        // SGR text has no ceiling: 3000 * 22 + 1 is sent as is, not saturated to 65535.
        let coarse = encode_mouse_event(event, mode, geometry).unwrap();
        assert_eq!(coarse.bytes, b"\x1b[<0;66001;81M");
        // A pixel position that does not fit the reported field is refused, never clamped.
        assert_eq!(
            encode_mouse_event(
                event,
                mode,
                MouseReportGeometry {
                    sub_cell: Some((0, 0)),
                    ..geometry
                },
            ),
            Err(MouseReportError::CoordinateOutOfRange)
        );
    }
}
