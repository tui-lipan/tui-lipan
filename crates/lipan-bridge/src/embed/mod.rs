//! Embed extension views inside a host `tui-lipan` application.

mod process;
mod protocol;
mod surface;

pub use process::ExtensionProcess;
pub use protocol::{EmbedError, HostMessage, Init, ProcessEvent, SurfaceEvent, SurfaceView};
pub use surface::{RemoteSurface, RemoteSurfaceProps};
