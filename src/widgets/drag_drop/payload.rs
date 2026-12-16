use std::any::Any;
use std::fmt::Debug;
use std::sync::Arc;

use crate::style::Length;

/// Type-erased payload for generic drag-and-drop.
pub trait DragPayload: Any + Debug + 'static {
    /// Downcast helper for payload inspection.
    fn as_any(&self) -> &dyn Any;

    /// Convert boxed payload into shared payload storage without double boxing.
    fn into_arc(self: Box<Self>) -> Arc<dyn DragPayload>;
}

impl<T> DragPayload for T
where
    T: Any + Debug + 'static,
{
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn into_arc(self: Box<Self>) -> Arc<dyn DragPayload> {
        let payload: Arc<Self> = Arc::from(self);
        payload
    }
}

impl dyn DragPayload {
    /// Downcast payload to a concrete type.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.as_any().downcast_ref::<T>().or_else(|| {
            self.as_any()
                .downcast_ref::<Box<dyn DragPayload>>()
                .and_then(|boxed| boxed.as_ref().as_any().downcast_ref::<T>())
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// Drag activation. Keyboard pickup uses the center cell for both positions.
#[non_exhaustive]
pub struct DragStartEvent {
    /// Pointer x coordinate when the drag activated (threshold exceeded).
    pub x: u16,
    /// Pointer y coordinate when the drag activated (threshold exceeded).
    pub y: u16,
    /// Pointer x coordinate of the button press that began the drag.
    pub from_x: u16,
    /// Pointer y coordinate of the button press that began the drag.
    pub from_y: u16,
    /// Press x relative to the drag source's left edge, captured when the button went down.
    ///
    /// Stays correct if the source moves (scroll, reflow) before the drag activates.
    pub from_local_x: u16,
    /// Press y relative to the drag source's top edge, captured when the button went down.
    pub from_local_y: u16,
}

/// Side of an item at which to insert the dragged value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DropInsertion {
    /// Insert ahead of the target.
    #[default]
    Before,
    /// Insert behind the target.
    After,
}

impl DropInsertion {
    /// Split a target at its midpoint. The middle cell of an odd extent goes before.
    pub fn from_cell(offset: u16, extent: u16) -> Self {
        if offset < extent.div_ceil(2) {
            Self::Before
        } else {
            Self::After
        }
    }

    /// Insertion slot in the original sequence.
    pub fn index(self, target: usize) -> usize {
        target.saturating_add(usize::from(self == Self::After))
    }

    /// Insertion slot after removing `source` from the same sequence.
    pub fn move_index(self, source: usize, target: usize) -> usize {
        let slot = self.index(target);
        slot - usize::from(source < slot)
    }
}

#[derive(Clone)]
/// Event emitted while a compatible payload hovers a drop target.
#[non_exhaustive]
pub struct DragOverEvent {
    /// Current pointer x coordinate.
    pub x: u16,
    /// Current pointer y coordinate.
    pub y: u16,
    /// Pointer `x` minus the hovered drop target's left edge (content coordinates).
    pub local_x: u16,
    /// Pointer `y` minus the hovered drop target's top edge (content coordinates).
    pub local_y: u16,
    /// Width of the hovered drop target in cells.
    pub local_width: u16,
    /// Height of the hovered drop target in cells.
    pub local_height: u16,
    /// Active drag payload.
    pub payload: Arc<dyn DragPayload>,
    /// Explicit keyboard choice, including for one-cell targets. None for pointer input.
    pub keyboard_insertion: Option<DropInsertion>,
}

impl DragOverEvent {
    /// Use the keyboard choice or split the target along the list's main axis.
    pub fn insertion(&self, axis: DragSlotAxis) -> DropInsertion {
        self.keyboard_insertion.unwrap_or_else(|| match axis {
            DragSlotAxis::Vertical => DropInsertion::from_cell(self.local_y, self.local_height),
            DragSlotAxis::Horizontal => DropInsertion::from_cell(self.local_x, self.local_width),
        })
    }
}

#[derive(Clone)]
/// Event emitted when payload leaves a drop target.
#[non_exhaustive]
pub struct DragLeaveEvent {
    /// Active drag payload.
    pub payload: Arc<dyn DragPayload>,
}

#[derive(Clone)]
/// Event emitted when payload is dropped on a compatible target.
#[non_exhaustive]
pub struct DropEvent {
    /// Pointer x coordinate at drop time.
    pub x: u16,
    /// Pointer y coordinate at drop time.
    pub y: u16,
    /// Pointer `x` minus the drop target's left edge (content coordinates).
    pub local_x: u16,
    /// Pointer `y` minus the drop target's top edge (content coordinates).
    pub local_y: u16,
    /// Width of the drop target in cells.
    pub local_width: u16,
    /// Height of the drop target in cells.
    pub local_height: u16,
    /// Active drag payload.
    pub payload: Arc<dyn DragPayload>,
    /// Explicit keyboard choice, including for one-cell targets. None for pointer input.
    pub keyboard_insertion: Option<DropInsertion>,
}

impl DropEvent {
    /// Use the keyboard choice or split the target along the list's main axis.
    pub fn insertion(&self, axis: DragSlotAxis) -> DropInsertion {
        self.keyboard_insertion.unwrap_or_else(|| match axis {
            DragSlotAxis::Vertical => DropInsertion::from_cell(self.local_y, self.local_height),
            DragSlotAxis::Horizontal => DropInsertion::from_cell(self.local_x, self.local_width),
        })
    }
}

#[derive(Clone)]
/// Fired once when a generic drag becomes active (after the movement threshold).
#[non_exhaustive]
pub struct DragStartedEvent {
    /// Pointer x coordinate when the drag activated.
    pub x: u16,
    /// Pointer y coordinate when the drag activated.
    pub y: u16,
    /// Active drag payload.
    pub payload: Arc<dyn DragPayload>,
}

#[derive(Clone)]
/// Event emitted when active drag is canceled.
#[non_exhaustive]
pub struct DragCancelEvent {
    /// Active drag payload.
    pub payload: Arc<dyn DragPayload>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
/// Visual preview style rendered near pointer during drag.
pub enum DragPreview {
    /// Show this label near the pointer while dragging.
    Label(Arc<str>),
    /// Render a snapshot of the drag source's cells near the pointer while dragging.
    SourceSnapshot,
    /// Render a live floating element supplied via [`crate::widgets::DragSource::preview_element`].
    Element,
    /// Do not render a drag preview.
    #[default]
    None,
}

impl DragPreview {
    /// Whether this preview floats the source representation and supports source-slot hiding/collapse.
    pub(crate) const fn uses_source_slot(&self) -> bool {
        matches!(self, Self::SourceSnapshot | Self::Element)
    }
}

/// Positioning mode for a floating [`DragPreview::Element`] while dragging.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DragPreviewAnchor {
    /// Follow both X and Y of the pointer using the initial grab offset (default).
    #[default]
    Free,
    /// Lock X to the drag source's column and follow pointer Y with the initial grab offset.
    VerticalRail,
    /// Lock Y to the drag source's row and follow pointer X with the initial grab offset.
    HorizontalRail,
    /// Position relative to the pointer cursor `(mouse_x + dx, mouse_y + dy)`.
    CursorOffset(i16, i16),
}

/// Suggested maximum width (cells) when capping a [`DragPreview::SourceSnapshot`] float preview.
///
/// Not applied automatically — pass `Some(DEFAULT_PREVIEW_MAX_WIDTH)` to
/// [`crate::widgets::DragSource::preview_max_width`] if you want this limit.
pub const DEFAULT_PREVIEW_MAX_WIDTH: u16 = 60;
/// Suggested maximum height (cells) when capping a [`DragPreview::SourceSnapshot`] float preview.
///
/// Not applied automatically — pass `Some(DEFAULT_PREVIEW_MAX_HEIGHT)` to
/// [`crate::widgets::DragSource::preview_max_height`] if you want this limit.
pub const DEFAULT_PREVIEW_MAX_HEIGHT: u16 = 20;

/// Which axis [`DragSlot`] main-axis sizes apply to when measuring a drag source outside a stack
/// (e.g. inside `Frame`). In `VStack` / `HStack`, the stack's axis always wins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DragSlotAxis {
    /// Vertical main axis (height) when measuring outside a stack.
    #[default]
    Vertical,
    /// Horizontal main axis (width) when measuring outside a stack.
    Horizontal,
}

/// Main-axis space reserved at the [`crate::widgets::DragSource`] while dragging with
/// [`DragPreview::SourceSnapshot`] or [`DragPreview::Element`], and only while
/// [`crate::widgets::DragSource::hide_source_while_dragging`] is `true`.
///
/// A source that stays visible keeps its normal size. In `VStack` / `HStack`,
/// [`DragSlot::Specified`] uses the same main-axis rules as stack children.
/// [`DragSlot::Collapse`] is **0 cells** on the stack main axis.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DragSlot {
    /// Zero cells on the stack main axis while dragging.
    #[default]
    Collapse,
    /// Fixed main-axis length using the same rules as stack children.
    Specified(Length),
}

/// What the [`crate::widgets::DropTarget`] renders in place of its child while a compatible
/// [`DragPreview::SourceSnapshot`] drag is hovering over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DropSlot {
    /// Render the child normally (default). [`crate::widgets::DropHighlight`] still applies on top.
    #[default]
    Child,
    /// Replace the child with the dragged source's snapshot cells and suppress the floating
    /// cursor preview. The snapshot is rendered top-left aligned and clipped to the target rect.
    /// [`crate::widgets::DropHighlight`] is still composited on top when set.
    SourcePreview,
}
