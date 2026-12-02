//! What a host tells an app about.

use std::path::PathBuf;

use crate::automation::SemanticNodeId;
use crate::core::event::{KeyCode, KeyMods, MouseButton};
use crate::dnd::TaggedEvent;
use crate::host::PixelSize;
use crate::style::{ColorScheme, HostTerminalColors};

/// Something that happened to an app's host, such as input.
///
/// Every reader translates its platform's events to these before the app sees them.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostEvent {
    /// A key went down, repeats, or came up.
    Key(HostKey),
    /// Text was entered that is not a key's alone, such as what an input method commits. It is typed
    /// into what has the focus: no shortcut sees it, and a program in a pane gets it as it is. A host
    /// reports what was entered as this or as keys, not both.
    Text(String),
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
}

impl HostSemanticAction {
    /// Build a semantic action targeting `target`.
    pub const fn new(target: SemanticNodeId, kind: HostSemanticActionKind) -> Self {
        Self { target, kind }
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
    /// Set the numeric value of a slider or interactive progress indicator.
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

/// A key event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct HostKey {
    /// The key.
    pub code: HostKeyCode,
    /// Whether it went down, repeats, or came up.
    pub kind: KeyEventKind,
    /// The modifiers held, as the host saw them.
    pub modifiers: HostModifiers,
}

impl HostKey {
    /// A key event.
    pub const fn new(code: HostKeyCode, kind: KeyEventKind, modifiers: HostModifiers) -> Self {
        Self {
            code,
            kind,
            modifiers,
        }
    }
}

/// What a key does in a [`HostKey`] event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyEventKind {
    /// It went down.
    Press,
    /// It is held down.
    Repeat,
    /// It came up.
    Release,
}

/// A key a host reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostKeyCode {
    /// A key an app can be told about.
    Key(KeyCode),
    /// A modifier on its own.
    Modifier(ModifierKey),
    /// Any other key, such as a lock or a media key. Its event still tells the modifiers held.
    Other,
}

/// A modifier key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ModifierKey {
    /// Left Shift.
    LeftShift,
    /// Right Shift.
    RightShift,
    /// Left Control.
    LeftControl,
    /// Right Control.
    RightControl,
    /// Left Alt.
    LeftAlt,
    /// Right Alt, where it is not AltGr.
    RightAlt,
    /// Left Super: the Windows or Command key.
    LeftSuper,
    /// Right Super.
    RightSuper,
    /// AltGr.
    AltGraph,
    /// A modifier an app is not told about, such as Hyper.
    Other,
}

/// The modifiers held during an event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct HostModifiers {
    /// Control.
    pub ctrl: bool,
    /// Alt.
    pub alt: bool,
    /// Shift.
    pub shift: bool,
    /// Super: the Windows or Command key.
    pub super_key: bool,
    /// One an app is not told about, such as Hyper.
    pub other: bool,
}

impl HostModifiers {
    /// None held.
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
        super_key: false,
        other: false,
    };

    /// The modifiers an app is told about.
    pub(crate) fn key_mods(self) -> KeyMods {
        KeyMods {
            ctrl: self.ctrl,
            alt: self.alt,
            shift: self.shift,
            super_key: self.super_key,
            alt_side: crate::AltSide::Unknown,
        }
    }
}

impl From<KeyMods> for HostModifiers {
    fn from(mods: KeyMods) -> Self {
        Self {
            ctrl: mods.ctrl,
            alt: mods.alt,
            shift: mods.shift,
            super_key: mods.super_key,
            other: false,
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
    /// The modifiers held.
    pub modifiers: HostModifiers,
}

impl HostPointer {
    /// A pointer event at a cell, with no modifiers held.
    pub const fn new(kind: HostPointerKind, column: u16, row: u16) -> Self {
        Self {
            kind,
            column,
            row,
            sub_cell: None,
            modifiers: HostModifiers::NONE,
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
    pub modifiers: HostModifiers,
}

impl HostScroll {
    /// Scrolling at a cell, with no modifiers held.
    pub const fn new(delta: ScrollDelta, column: u16, row: u16) -> Self {
        Self {
            delta,
            column,
            row,
            sub_cell: None,
            modifiers: HostModifiers::NONE,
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
