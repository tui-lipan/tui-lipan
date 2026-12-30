//! What a program that hosts tui-lipan outside a terminal works with.

mod event;
mod font;
mod frame;
mod gate;
mod image;
#[cfg(feature = "native-pane")]
mod pane;
#[cfg(feature = "native-pane")]
pub use pane::PaneFrame;
#[cfg(all(feature = "native-pane", feature = "terminal"))]
pub use pane::PaneFrameHandle;
#[cfg(all(feature = "native-pane", feature = "terminal"))]
pub(crate) use pane::PreparedPane;
#[cfg(all(feature = "native-pane", any(unix, feature = "terminal")))]
mod pane_input;
#[cfg(all(feature = "native-pane", any(unix, feature = "terminal")))]
pub use pane_input::PaneInput;
#[cfg(feature = "native-render")]
mod paragraph;
#[cfg(feature = "native-render")]
pub use paragraph::{NativeCluster, NativeHitMap, NativeLine, NativeParagraph, NativeTextHit};
#[cfg(feature = "native-render")]
mod primitive;
#[cfg(feature = "native-render")]
pub use primitive::{NativeAlign, NativeFont, NativePrimitive, NativeRect, NativeSpan};
mod profile;
mod reply;
mod services;
mod wait;

#[cfg(not(target_arch = "wasm32"))]
pub use crate::app::runner::{BoxedHostedApp, HostedApp};
pub(crate) use event::TextHit;
pub use event::{
    HostEvent, HostPointer, HostPointerKind, HostScroll, HostSemanticAction,
    HostSemanticActionKind, HostSize, Preedit, ScrollDelta, SemanticScrollDirection,
};
pub use font::{WindowFont, WindowZoom};
pub use frame::{
    BackdropChannels, BackdropTransform, CellGrid, CellRef, CellRow, Cursor, Damage, Hyperlink,
    PixelPoint, PixelRect, PixelSize, PresentOutcome, PresentationFrame, RowDamage, Surface,
    SurfaceGlass, SurfaceId, SurfaceShadow,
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
