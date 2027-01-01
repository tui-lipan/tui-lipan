use crate::automation::ClockMode;
use crate::style::{ColorScheme, HostTerminalColors};

use super::PixelSize;

/// What an app needs to know of a host before it starts.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct HostProfile {
    /// Columns.
    pub columns: u16,
    /// Rows.
    pub rows: u16,
    /// How many pixels a cell covers.
    pub cell_size: PixelSize,
    /// Whether time passes by itself, or only by
    /// [`HostedApp::advance_clock`](super::HostedApp::advance_clock).
    pub clock: ClockMode,
    /// Whether the host is light or dark, when it knows.
    pub color_scheme: Option<ColorScheme>,
    /// The colors the host draws symbolic ones with, when it can tell.
    pub palette: Option<HostTerminalColors>,
    /// Maximum number of surfaces a frame may contain, including the base surface. Values below
    /// `1` are treated as `1`.
    pub max_surfaces: usize,
    /// Request pixel geometry for controls and frames alongside the complete cell grid.
    /// Off by default. Enable when the host draws [surface primitives](super::Surface::primitives).
    #[cfg(feature = "native-render")]
    pub native_rendering: bool,
    /// Shape eligible labels, button text and individual document lines.
    /// Off by default. Requires [native rendering](Self::native_rendering) and a host
    /// that maps pointer positions through shaped text.
    #[cfg(feature = "native-render")]
    pub native_text: bool,
    /// Shape eligible document lines and collect [paragraphs](super::Surface::paragraphs)
    /// for proportional reflow. Leave [native text](Self::native_text) off to keep other
    /// widgets on the grid. Requires [native rendering](Self::native_rendering) and a
    /// host that maps pointer positions through shaped text.
    #[cfg(feature = "native-render")]
    pub native_paragraphs: bool,
    /// Include document links in [paragraphs](Self::native_paragraphs). Enable only
    /// when the host draws [underlines](super::NativeLine::underlines) and maps
    /// clicks and hover to the original cells. Off by default.
    #[cfg(feature = "native-render")]
    pub native_links: bool,
}

impl HostProfile {
    /// A host of `columns` by `rows` cells, each `cell_size` pixels large.
    pub const fn new(columns: u16, rows: u16, cell_size: PixelSize) -> Self {
        Self {
            columns,
            rows,
            cell_size,
            clock: ClockMode::Realtime,
            color_scheme: None,
            palette: None,
            max_surfaces: 1,
            #[cfg(feature = "native-render")]
            native_rendering: false,
            #[cfg(feature = "native-render")]
            native_text: false,
            #[cfg(feature = "native-render")]
            native_paragraphs: false,
            #[cfg(feature = "native-render")]
            native_links: false,
        }
    }
}
