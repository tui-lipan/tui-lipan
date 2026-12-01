//! What a program that hosts tui-lipan outside a terminal works with.

mod frame;

pub(crate) use frame::cell_width;
pub use frame::{
    CellGrid, CellRef, CellRow, Cursor, Damage, Hyperlink, PixelPoint, PixelRect, PixelSize,
    PresentOutcome, PresentationFrame, RowDamage, Surface, SurfaceId,
};
