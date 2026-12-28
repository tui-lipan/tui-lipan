/// Mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MouseButton {
    /// Left mouse button.
    Left,
    /// Right mouse button.
    Right,
    /// Middle mouse button, usually a press on the wheel.
    Middle,
    /// The side button that goes back, which terminals report as button 8.
    Back,
    /// The side button that goes forward, which terminals report as button 9.
    Forward,
    /// The extra button terminals report as button 10.
    Button10,
    /// The extra button terminals report as button 11.
    Button11,
}

/// High-level mouse event kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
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

/// A button press, release, or click on a `MouseRegion` or `CustomWidget`, with global
/// and target-local coordinates.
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
    /// Sub-cell physical pixel offset where the drag started, when the host reports pixels.
    pub from_sub_cell: Option<(u16, u16)>,
    /// Sub-cell physical pixel offset at the current pointer position, when the host reports pixels.
    pub sub_cell: Option<(u16, u16)>,
    /// Sub-cell physical pixel offset at the previous drag tick, when the host reports pixels.
    pub prev_sub_cell: Option<(u16, u16)>,
    /// Host cell size in physical pixels, when known.
    pub cell_size: Option<crate::host::PixelSize>,
    /// Whether the pointer is outside the host window bounds during this drag or release.
    pub outside: bool,
    /// Modifiers for the drag event.
    pub mods: KeyMods,
}

impl MouseDragEvent {
    fn sub_cell_fraction(
        sub_cell: Option<(u16, u16)>,
        cell_size: Option<crate::host::PixelSize>,
    ) -> (f32, f32) {
        match (sub_cell, cell_size) {
            (Some((sx, sy)), Some(cell)) if cell.width > 0 && cell.height > 0 => (
                f32::from(sx) / cell.width as f32,
                f32::from(sy) / cell.height as f32,
            ),
            _ => (0.0, 0.0),
        }
    }

    /// Current global X coordinate in fractional cells when the host reports sub-cell pixels.
    pub fn exact_x(&self) -> f32 {
        let (fx, _) = Self::sub_cell_fraction(self.sub_cell, self.cell_size);
        f32::from(self.x) + fx
    }

    /// Current global Y coordinate in fractional cells when the host reports sub-cell pixels.
    pub fn exact_y(&self) -> f32 {
        let (_, fy) = Self::sub_cell_fraction(self.sub_cell, self.cell_size);
        f32::from(self.y) + fy
    }

    /// Starting global X coordinate in fractional cells when the host reports sub-cell pixels.
    pub fn exact_from_x(&self) -> f32 {
        let (fx, _) = Self::sub_cell_fraction(self.from_sub_cell, self.cell_size);
        f32::from(self.from_x) + fx
    }

    /// Starting global Y coordinate in fractional cells when the host reports sub-cell pixels.
    pub fn exact_from_y(&self) -> f32 {
        let (_, fy) = Self::sub_cell_fraction(self.from_sub_cell, self.cell_size);
        f32::from(self.from_y) + fy
    }

    /// X delta since the previous drag tick in fractional cells.
    pub fn exact_delta_x(&self) -> f32 {
        let (cur_fx, _) = Self::sub_cell_fraction(self.sub_cell, self.cell_size);
        let (prev_fx, _) = Self::sub_cell_fraction(self.prev_sub_cell, self.cell_size);
        f32::from(self.delta_x) + (cur_fx - prev_fx)
    }

    /// Y delta since the previous drag tick in fractional cells.
    pub fn exact_delta_y(&self) -> f32 {
        let (_, cur_fy) = Self::sub_cell_fraction(self.sub_cell, self.cell_size);
        let (_, prev_fy) = Self::sub_cell_fraction(self.prev_sub_cell, self.cell_size);
        f32::from(self.delta_y) + (cur_fy - prev_fy)
    }

    /// Total X travel since drag start in fractional cells.
    pub fn total_delta_x(&self) -> f32 {
        self.exact_x() - self.exact_from_x()
    }

    /// Total Y travel since drag start in fractional cells.
    pub fn total_delta_y(&self) -> f32 {
        self.exact_y() - self.exact_from_y()
    }
}

/// A scroll event whose axis was not consumed by any scrollable widget under the pointer.
///
/// Delivered to [`Component::on_unhandled_scroll`](crate::Component::on_unhandled_scroll) on the
/// root component so apps can handle custom pan gestures such as horizontal trackpad swipes across
/// a scrollable workspace strip.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct UnhandledScrollEvent {
    /// Content-space X coordinate (column) under the pointer.
    pub x: u16,
    /// Content-space Y coordinate (row) under the pointer.
    pub y: u16,
    /// Unhandled horizontal scroll delta in fractional cells (positive towards the left / start).
    pub delta_x: f32,
    /// Unhandled vertical scroll delta in fractional cells (positive towards the top / start).
    pub delta_y: f32,
    /// `true` when the scroll originated from a precision pixel source (such as a trackpad).
    pub by_pixels: bool,
    /// Modifiers held during the scroll event.
    pub mods: KeyMods,
}

pub use super::key::{
    KeyCode, KeyEvent, KeyEventKind, KeyLocks, KeyMods, KeyText, MediaKey, ModifierKey,
    ModifierNames, ModifierSide, ModifierSides, PhysicalKey, set_modifier_names,
};
