//! What a program that hosts tui-lipan outside a terminal works with.

mod event;
mod frame;
mod gate;
mod image;
mod profile;
mod reply;
mod services;
mod wait;

#[cfg(not(target_arch = "wasm32"))]
pub use crate::app::runner::HostedApp;
pub use event::{
    HostEvent, HostKey, HostKeyCode, HostModifiers, HostPointer, HostPointerKind, HostScroll,
    HostSemanticAction, HostSemanticActionKind, HostSize, KeyEventKind, ModifierKey, ScrollDelta,
    SemanticScrollDirection,
};
pub(crate) use frame::cell_width;
pub use frame::{
    CellGrid, CellRef, CellRow, Cursor, Damage, Hyperlink, PixelPoint, PixelRect, PixelSize,
    PresentOutcome, PresentationFrame, RowDamage, Surface, SurfaceId,
};
pub(crate) use gate::HostGate;
pub use gate::{HostHandle, PanePolicy};
pub(crate) use image::SceneData;
#[cfg(feature = "image")]
pub(crate) use image::SourcePixels;
pub use image::{
    ImagePixels, ImagePlacement, ImagePlane, ImageRevision, ImageScene, ImageSourceKey, RegionId,
};
pub use profile::HostProfile;
pub use reply::Reply;
pub use services::{
    ClipboardFormat, ClipboardSelection, HostCall, HostServices, Notification, RecordingHost,
    ServiceError, ServiceResult,
};
pub use wait::Wait;
