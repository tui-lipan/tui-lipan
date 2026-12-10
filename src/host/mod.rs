//! What a program that hosts tui-lipan outside a terminal works with.

mod event;
mod font;
mod frame;
mod gate;
mod image;
mod profile;
mod reply;
mod services;
mod wait;

#[cfg(not(target_arch = "wasm32"))]
pub use crate::app::runner::{BoxedHostedApp, HostedApp};
pub use event::{
    HostEvent, HostPointer, HostPointerKind, HostScroll, HostSemanticAction,
    HostSemanticActionKind, HostSize, Preedit, ScrollDelta, SemanticScrollDirection,
};
pub use font::{WindowFont, WindowZoom};
pub(crate) use frame::cell_width;
pub use frame::{
    BackdropChannels, BackdropTransform, CellGrid, CellRef, CellRow, Cursor, Damage, Hyperlink,
    PixelPoint, PixelRect, PixelSize, PresentOutcome, PresentationFrame, RowDamage, Surface,
    SurfaceId, SurfaceShadow,
};
pub(crate) use gate::HostGate;
pub use gate::{HostHandle, PanePolicy};
pub(crate) use image::SceneData;
pub use image::{
    ImagePixels, ImagePlacement, ImagePlane, ImageRecolor, ImageRevision, ImageScene, ImageSource,
    ImageSourceKey, RecolorArea, RecolorKey, RecolorTable, RecoloringId, RegionId,
};
#[cfg(feature = "image")]
pub(crate) use image::{RecolorTables, SourcePixels};
pub use profile::HostProfile;
pub use reply::Reply;
pub use services::{
    ActivationOutcome, ActivationToken, ClipboardFormat, ClipboardSelection, HostCall,
    HostServices, HostWindowId, Notification, RecordingHost, ServiceError, ServiceResult,
    WindowContent, WindowFullscreen, WindowRequest, WindowSizeHint,
};
pub use wait::Wait;
