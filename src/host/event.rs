//! What a host tells an app about.

use std::path::PathBuf;

use crate::automation::SemanticNodeId;
use crate::core::event::{KeyEvent, KeyMods, MouseButton};
use crate::dnd::TaggedEvent;
use crate::host::PixelSize;
use crate::style::{ColorScheme, HostTerminalColors};

/// Something that happened to an app's host, such as input.
///
/// Every reader translates its platform's events to these before the app sees them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostEvent {
    /// A key went down, repeats, or came up. A host fills in what it knows of it.
    Key(KeyEvent),
    /// Text was entered that is not a key's alone, such as what an input method commits. It is typed
    /// into what has the focus: no shortcut sees it, and a program in a pane gets it as it is. A host
    /// reports what was entered as this or as keys, not both.
    Text(String),
    /// An input method is composing `text`, which the focused text widget or terminal pane shows
    /// at its caret until it is committed as [`HostEvent::Text`] or cleared with empty text.
    /// A connected native pane can display its own composition. The PTY receives no preedit bytes.
    Preedit(Preedit),
    /// Text was pasted.
    Paste(String),
    /// The pointer moved, or a button or the wheel was used.
    Pointer(HostPointer),
    /// Something was scrolled by less or more than a notch of a wheel, as with a trackpad.
    Scroll(HostScroll),
    /// The pointer left.
    PointerLeft,
    /// The host has another size, or draws its cells at another.
    Resize(HostSize),
    /// The host gained or lost the keyboard focus.
    Focus(bool),
    /// The host turned light or dark.
    ColorScheme(ColorScheme),
    /// The host has other colors.
    Palette(HostTerminalColors),
    /// Something came of a drag or a drop.
    DragAndDrop(TaggedEvent),
    /// A positioned drop handled directly by the host. See
    /// [the root callback](crate::Component::on_direct_drop).
    DirectDrop(crate::dnd::DirectDrop),
    /// Files were dropped on the host, which does not say where. The app
    /// [decides](crate::Component::on_files_dropped).
    FilesDropped(Vec<PathBuf>),
    /// The host is asked to close, as by a window's close button. The app
    /// [decides](crate::Component::on_close_requested); one that quits says so with
    /// [`Wait::Exit`](super::Wait::Exit).
    CloseRequested,
    /// An accessibility or semantic action targeting a node from the latest
    /// [`SemanticTree`](crate::automation::SemanticTree), routed into the app as real input.
    SemanticAction(HostSemanticAction),
}

/// An accessibility or semantic action delivered by the host.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct HostSemanticAction {
    /// Target node from the app's [`SemanticTree`](crate::automation::SemanticTree).
    pub target: SemanticNodeId,
    /// Operation requested on `target`.
    pub kind: HostSemanticActionKind,
    #[cfg(feature = "native-pane")]
    pub(crate) pane_generation: Option<u64>,
}

impl HostSemanticAction {
    /// Build a semantic action targeting `target`.
    pub const fn new(target: SemanticNodeId, kind: HostSemanticActionKind) -> Self {
        Self {
            target,
            kind,
            #[cfg(feature = "native-pane")]
            pane_generation: None,
        }
    }
}

/// Operation requested by a [`HostSemanticAction`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostSemanticActionKind {
    /// Activate, click, or toggle the target control.
    Activate,
    /// Move keyboard focus to the target control.
    Focus,
    /// Replace the text value of an editable input or text area.
    SetTextValue(String),
    /// Replace the currently selected text in an editable input or text area.
    ReplaceSelectedText(String),
    /// Set the numeric value of a slider, number input or interactive progress indicator.
    SetNumericValue(f64),
    /// Increment a numeric control by one step.
    Increment,
    /// Decrement a numeric control by one step.
    Decrement,
    /// Expand a collapsible control.
    Expand,
    /// Collapse an expandable control.
    Collapse,
    /// Scroll the target control by one step in the given direction.
    Scroll(SemanticScrollDirection),
    /// Move the caret or select text between Unicode scalar indices (`anchor` and `focus`) in the
    /// target's [`SemanticText`](crate::automation::SemanticText).
    SetTextSelection {
        /// Starting character index (stationary end).
        anchor: usize,
        /// Active character index (caret end).
        focus: usize,
    },
}

/// Scroll direction for [`HostSemanticActionKind::Scroll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SemanticScrollDirection {
    /// Scroll up.
    Up,
    /// Scroll down.
    Down,
    /// Scroll left.
    Left,
    /// Scroll right.
    Right,
}

/// What an input method is composing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Preedit {
    /// The text, or empty when there is none.
    pub text: String,
    /// The byte range of `text` the input method's cursor covers, or `None` to hide the caret.
    pub cursor: Option<(usize, usize)>,
}

impl Preedit {
    /// `text` being composed, with the cursor over `cursor`.
    pub fn new(text: impl Into<String>, cursor: Option<(usize, usize)>) -> Self {
        Self {
            text: text.into(),
            cursor,
        }
    }

    /// The width in cells of the text before the cursor.
    pub(crate) fn cursor_columns(&self) -> Option<u16> {
        let (start, _) = self.cursor?;
        let before = self.text.get(..start)?;
        u16::try_from(crate::utils::spans::display_width(before)).ok()
    }
}

/// How large a host is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct HostSize {
    /// Columns.
    pub columns: u16,
    /// Rows.
    pub rows: u16,
    /// How many pixels a cell covers, where that may have changed.
    pub cell_size: Option<PixelSize>,
}

impl HostSize {
    /// A size in cells, which are as large as before.
    pub const fn new(columns: u16, rows: u16) -> Self {
        Self {
            columns,
            rows,
            cell_size: None,
        }
    }
}

/// Keep the physical row for edge scrolling and the logical half of the source cell for selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct TextHit {
    pub visual_row: u16,
    pub trailing: bool,
}

#[cfg(all(feature = "terminal", feature = "native-pane"))]
impl TextHit {
    pub(crate) fn in_pane(self, host_row: u16, pane_row: u16) -> Self {
        Self {
            visual_row: (i32::from(self.visual_row) + i32::from(pane_row) - i32::from(host_row))
                .clamp(0, i32::from(u16::MAX)) as u16,
            ..self
        }
    }
}

/// A pointer event, at a cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct HostPointer {
    /// What the pointer did.
    pub kind: HostPointerKind,
    /// Column.
    pub column: u16,
    /// Row.
    pub row: u16,
    /// Where in the cell it is, in pixels from the top-left, when the host knows.
    pub sub_cell: Option<(u16, u16)>,
    /// Whether the pointer lies outside the host window's content bounds during a drag or release.
    ///
    /// When `true`, `column`, `row`, and `sub_cell` are clamped to the nearest edge of the content
    /// area while the host still delivers the gesture under an active pointer grab.
    pub outside: bool,
    pub(crate) text_hit: Option<TextHit>,
    /// The modifiers held.
    pub modifiers: KeyMods,
}

impl HostPointer {
    /// Mark a shaped text hit before replacing the pointer coordinates with
    /// the source cell. Pass `hit.fraction >= 0.5` for `trailing`. Selection
    /// snaps to the nearer glyph edge while autoscroll uses the original row.
    #[cfg(feature = "native-render")]
    pub fn set_text_hit(&mut self, trailing: bool) {
        self.text_hit = Some(TextHit {
            visual_row: self.row,
            trailing,
        });
    }

    /// A pointer event at a cell, with no modifiers held.
    pub const fn new(kind: HostPointerKind, column: u16, row: u16) -> Self {
        Self {
            kind,
            column,
            row,
            sub_cell: None,
            outside: false,
            text_hit: None,
            modifiers: KeyMods::NONE,
        }
    }
}

/// Scrolling at a cell, by as much as the platform says.
///
/// The app adds it up for each axis until it comes to a step, and starts over when it turns back or
/// what is scrolled changes. A host passes on what it was told without rounding. Whole notches may
/// as well be [`HostPointerKind::ScrollUp`] and the like.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct HostScroll {
    /// How far.
    pub delta: ScrollDelta,
    /// Column.
    pub column: u16,
    /// Row.
    pub row: u16,
    /// Where in the cell the pointer is, in pixels from the top-left, when the host knows.
    pub sub_cell: Option<(u16, u16)>,
    /// The modifiers held.
    pub modifiers: KeyMods,
}

impl HostScroll {
    /// Scrolling at a cell, with no modifiers held.
    pub const fn new(delta: ScrollDelta, column: u16, row: u16) -> Self {
        Self {
            delta,
            column,
            row,
            sub_cell: None,
            modifiers: KeyMods::NONE,
        }
    }
}

/// How far something is scrolled. Positive `y` is up and positive `x` left, towards the start.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum ScrollDelta {
    /// In notches of a wheel, which many platforms call lines. One scrolls as far as
    /// [`HostPointerKind::ScrollUp`].
    Notches {
        /// Notches left.
        x: f64,
        /// Notches up.
        y: f64,
    },
    /// In physical pixels. As many as a cell is high scroll by one line, or report one notch to a
    /// program in a pane that asked for the mouse.
    Pixels {
        /// Pixels left.
        x: f64,
        /// Pixels up.
        y: f64,
    },
}

/// What a pointer did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HostPointerKind {
    /// A button went down.
    Down(MouseButton),
    /// A button came up.
    Up(MouseButton),
    /// It moved with a button held.
    Drag(MouseButton),
    /// It moved with no button held.
    Moved,
    /// The wheel turned one notch up.
    ScrollUp,
    /// The wheel turned one notch down.
    ScrollDown,
    /// The wheel turned one notch left.
    ScrollLeft,
    /// The wheel turned one notch right.
    ScrollRight,
}
