//! What a program that hosts tui-lipan outside a terminal works with.

mod frame;
mod image;

pub(crate) use frame::cell_width;
pub use frame::{
    CellGrid, CellRef, CellRow, Cursor, Damage, Hyperlink, PixelPoint, PixelRect, PixelSize,
    PresentOutcome, PresentationFrame, RowDamage, Surface, SurfaceId,
};
pub(crate) use image::SceneData;
#[cfg(feature = "image")]
pub(crate) use image::SourcePixels;
pub use image::{
    ImagePixels, ImagePlacement, ImagePlane, ImageRevision, ImageScene, ImageSourceKey, RegionId,
};
