//! What a program that hosts tui-lipan outside a terminal works with.

mod event;
mod frame;
mod image;
mod profile;
mod wait;

#[cfg(not(target_arch = "wasm32"))]
pub use crate::app::runner::HostedApp;
pub use event::{
    HostEvent, HostKey, HostKeyCode, HostModifiers, HostPointer, HostPointerKind, HostSize,
    KeyEventKind, ModifierKey,
};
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
pub use profile::HostProfile;
pub use wait::Wait;
