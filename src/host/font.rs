//! Text settings an app can request from a window host.

/// The base font for one window. The host chooses installed fallback fonts.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowFont {
    /// Preferred family names, in order. An empty list selects the system monospace font.
    pub families: Vec<String>,
    /// Em size in points (1 point is 4/3 logical pixels).
    pub points: f32,
    /// Whether glyphs can combine across cells.
    pub ligatures: bool,
    /// OpenType tags and their values for the configured families.
    pub features: Vec<([u8; 4], u32)>,
    /// OpenType variation axis tags and their values for the configured families.
    pub variations: Vec<([u8; 4], f32)>,
    /// Whether to fit outlines vertically to the pixel grid.
    pub hinting: bool,
    /// Whether a Nerd Font icon may also cover the following blank cell.
    pub wide_icons: bool,
    /// Signed offset to the natural row height, in logical pixels.
    pub adjust_cell_height: f32,
}

impl Default for WindowFont {
    fn default() -> Self {
        Self {
            families: Vec::new(),
            points: 12.0,
            ligatures: false,
            features: Vec::new(),
            variations: Vec::new(),
            hinting: true,
            wide_icons: true,
            adjust_cell_height: 0.0,
        }
    }
}

impl WindowFont {
    /// Smallest supported size in points.
    pub const MIN_POINTS: f32 = 6.0;
    /// Largest supported size in points.
    pub const MAX_POINTS: f32 = 72.0;
}

/// A window-local change to the font size, relative to its configured base font.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowZoom {
    /// Enlarge the font by one step.
    In,
    /// Shrink the font by one step.
    Out,
    /// Restore the configured size.
    Reset,
}
