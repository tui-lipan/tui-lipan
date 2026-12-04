/// Mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// Left mouse button.
    Left,
    /// Right mouse button.
    Right,
    /// Middle mouse button.
    Middle,
}

/// High-level mouse event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseKind {
    /// Button pressed.
    Down(MouseButton),
    /// Button released.
    Up(MouseButton),
    /// Mouse moved while a button is pressed.
    Drag(MouseButton),
    /// Mouse moved.
    Moved,
    /// Scroll up.
    ScrollUp,
    /// Scroll down.
    ScrollDown,
}

/// A mouse event in terminal content coordinates.
///
/// In inline mode, the runtime removes the viewport's terminal-row offset before delivering the
/// event to widgets and callbacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MouseEvent {
    /// X coordinate (column).
    pub x: u16,
    /// Y coordinate (row).
    pub y: u16,
    /// Event kind.
    pub kind: MouseKind,
    /// Modifiers.
    pub mods: KeyMods,
}

/// A mouse-move event with both global and local coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MouseMoveEvent {
    /// Global X coordinate (column) in content-space.
    pub x: u16,
    /// Global Y coordinate (row) in content-space.
    pub y: u16,
    /// X coordinate relative to the target widget rect.
    pub local_x: u16,
    /// Y coordinate relative to the target widget rect.
    pub local_y: u16,
    /// Target widget width in cells.
    pub target_w: u16,
    /// Target widget height in cells.
    pub target_h: u16,
    /// Modifiers for the move event.
    pub mods: KeyMods,
}

/// A button press, release, or click on a `MouseRegion`, with global and region-local
/// coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MouseRegionEvent {
    /// Global X coordinate (column) in content-space.
    pub x: u16,
    /// Global Y coordinate (row) in content-space.
    pub y: u16,
    /// X coordinate relative to the region rect.
    pub local_x: u16,
    /// Y coordinate relative to the region rect.
    pub local_y: u16,
    /// Region width in cells.
    pub target_w: u16,
    /// Region height in cells.
    pub target_h: u16,
    /// The underlying mouse event kind (button and press/release).
    pub kind: MouseKind,
    /// Modifiers held.
    pub mods: KeyMods,
}

impl MouseRegionEvent {
    /// `mouse` as seen by a region laid out at `rect`.
    pub(crate) fn at(mouse: MouseEvent, rect: crate::style::Rect) -> Self {
        Self {
            x: mouse.x,
            y: mouse.y,
            local_x: ((mouse.x as i32) - (rect.x as i32)).max(0) as u16,
            local_y: ((mouse.y as i32) - (rect.y as i32)).max(0) as u16,
            target_w: rect.w,
            target_h: rect.h,
            kind: mouse.kind,
            mods: mouse.mods,
        }
    }
}

/// A mouse drag event with global and region-local coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MouseDragEvent {
    /// Global X coordinate where the drag started.
    pub from_x: u16,
    /// Global Y coordinate where the drag started.
    pub from_y: u16,
    /// Starting X coordinate relative to the target widget rect.
    pub from_local_x: u16,
    /// Starting Y coordinate relative to the target widget rect.
    pub from_local_y: u16,
    /// Current global X coordinate.
    pub x: u16,
    /// Current global Y coordinate.
    pub y: u16,
    /// Current X coordinate relative to the target widget rect.
    pub local_x: u16,
    /// Current Y coordinate relative to the target widget rect.
    pub local_y: u16,
    /// X delta since the previous drag tick.
    pub delta_x: i16,
    /// Y delta since the previous drag tick.
    pub delta_y: i16,
    /// Target widget width in cells.
    pub target_w: u16,
    /// Target widget height in cells.
    pub target_h: u16,
    /// Modifiers for the drag event.
    pub mods: KeyMods,
}

pub use super::key::{
    KeyCode, KeyEvent, KeyEventKind, KeyLocks, KeyMods, KeyText, MediaKey, ModifierKey,
    ModifierSide, ModifierSides, PhysicalKey,
};
