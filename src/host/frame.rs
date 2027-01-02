//! A painted frame, as a host presents it.

use std::ops::Range;

use crate::render::buffer::{Buffer, Cell};
use crate::render::style::Modifier;

use crate::capture::{CellModifiers, CursorShape};
use crate::render::common::from_cell_color;
use crate::style::Color;

use super::ImageScene;

/// One painted frame: what a host shows until the next one.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct PresentationFrame<'a> {
    /// Counts the frames painted, and names this one when the host reports its outcome.
    pub generation: u64,
    /// The surfaces to draw, back to front.
    pub surfaces: Vec<Surface<'a>>,
    /// The text cursor, when one shows.
    pub cursor: Option<Cursor>,
    /// What shows where no surface does, such as a margin narrower than a cell. `None` leaves it
    /// to the host.
    pub background: Option<Color>,
    /// The cell size every pixel measure of this frame was computed with.
    pub cell_size: PixelSize,
}

/// A per-cell color transform a [`Surface`] applies to surfaces below it.
///
/// Matches a backdrop style's compositable `ColorTransform::Dim` or `ColorTransform::Tint`,
/// scaled by the overlay's visibility progress while animating. Which colors it reaches is
/// [`Surface::backdrop_channels`].
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub enum BackdropTransform {
    /// Scale each sRGB channel by `(1.0 - amount)` (`amount` in `0.0..=1.0`).
    Dim(f32),
    /// Blend each sRGB channel toward `color` by `amount` (`amount` in `0.0..=1.0`).
    Tint {
        /// Target tint color, resolved against the host palette when symbolic.
        color: Color,
        /// Blend weight in `0.0..=1.0`.
        amount: f32,
    },
}

/// Which colors of the surfaces below a [`BackdropTransform`] reaches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub enum BackdropChannels {
    /// Cell backgrounds, the window background and images; text and decorations keep their
    /// colors. Matches `Style::transform_bg`.
    #[default]
    Background,
    /// Everything below, text and decorations included, as `Style::dim_by` dims a cell.
    All,
}

/// A soft drop shadow a host draws beneath a [`Surface`].
///
/// All linear dimensions are in physical pixels, scaled from the frame's `cell_size`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub struct SurfaceShadow {
    /// Horizontal offset in physical pixels (positive right).
    pub offset_x: f32,
    /// Vertical offset in physical pixels (positive down).
    pub offset_y: f32,
    /// Gaussian blur radius in physical pixels (`>= 0.0`).
    pub blur: f32,
    /// Expansion (or contraction when negative) of the casting box in physical pixels.
    pub spread: f32,
    /// Shadow tint color, resolved against the host palette when symbolic.
    pub color: Color,
    /// Peak opacity in `0.0..=1.0`, further multiplied by the surface's `opacity`.
    pub opacity: f32,
}

/// The see-through panel of a [`Surface`]: the background an overlay mixes with what it covers.
///
/// Cells of the surface whose [`CellRef::bg`] equals [`Self::cells`] are glass. Below each, draw
/// the *backgrounds* of the surfaces underneath, without their text, images or shadows, then
/// [`Self::color`] at [`Self::alpha`] over them, then the cell's own text. A terminal mixes the two
/// in encoded sRGB. A host that does not draw glass can paint the cells in their own background,
/// which is already mixed with the frame's.
///
/// The surface is damaged in full when its glass changes.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub struct SurfaceGlass {
    /// The background that marks a cell as glass. [`Color::Reset`] for an overlay that sets no
    /// background of its own and takes the one below.
    pub cells: Color,
    /// The panel's own color, unmixed. Means nothing when [`Self::alpha`] is `0.0`.
    pub color: Color,
    /// How opaque the panel is, from `0.0`, showing the backgrounds below unchanged, to `1.0`.
    pub alpha: f32,
}

impl SurfaceGlass {
    /// Cells without a background of their own, which show the backgrounds below unchanged.
    pub(crate) const INHERITED: Self = Self {
        cells: Color::Reset,
        color: Color::Reset,
        alpha: 0.0,
    };
}

/// One layer of a frame.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Surface<'a> {
    /// Pixel operations above this surface's cells and below its foreground images.
    /// Hosts that request [`native_rendering`](super::HostProfile::native_rendering)
    /// receive [`Damage::Full`] when these operations change, including their removal.
    /// An embedded app can supply its own operations independently of the outer host.
    #[cfg(feature = "native-render")]
    pub primitives: &'a [super::NativePrimitive],
    /// Visible fragments of wrapped prose that can replace groups of text primitives.
    /// Empty unless the host requested [`native_paragraphs`](super::HostProfile::native_paragraphs).
    #[cfg(feature = "native-render")]
    pub paragraphs: &'a [super::NativeParagraph],
    #[cfg(feature = "native-render")]
    pub(crate) native_scroll: Option<crate::app::presentation::ScrollSurfaceMeta>,
    #[cfg(feature = "native-pane")]
    pub(crate) pane_input_origin: Option<PixelPoint>,
    #[cfg(feature = "native-render")]
    pub(crate) native_owner: Option<crate::app::presentation::OverlaySurfaceKey>,
    /// Stable while the surface lives, and never reused for another.
    pub id: SurfaceId,
    /// Where the surface's top-left cell goes. Aligned to cells unless the surface is moving.
    pub origin: PixelPoint,
    /// The part of the frame the surface may draw in.
    pub clip: PixelRect,
    /// From `0.0`, invisible, to `1.0`.
    pub opacity: f32,
    /// Per-cell color transform applied to surfaces below this one, if any.
    pub backdrop: Option<BackdropTransform>,
    /// Which colors of the surfaces below [`Self::backdrop`] reaches.
    pub backdrop_channels: BackdropChannels,
    /// Rounded-rectangle corner clip radius in physical pixels (`0.0` for square corners).
    pub corner_radius: f32,
    /// Soft drop shadow drawn beneath the surface, if opted in.
    pub shadow: Option<SurfaceShadow>,
    /// The part of the frame [`Self::shadow`] may draw in, or `None` for the whole frame. A pane
    /// clipped to its container casts no shadow past that container, onto chrome drawn beside it.
    pub shadow_clip: Option<PixelRect>,
    /// The box whose corners [`Self::corner_radius`] rounds and that casts [`Self::shadow`], or
    /// `None` for the surface's own cells at [`Self::origin`]. A widget split across several
    /// surfaces gives each the widget's whole box, so the pieces round and cast as one shape.
    pub chrome_box: Option<PixelRect>,
    /// Which cells are see-through, if any are.
    pub glass: Option<SurfaceGlass>,
    /// The surface's cells. Those an image covers hold what is under it.
    pub cells: CellGrid<'a>,
    /// The surface's images, over its cells.
    pub images: ImageScene<'a>,
    /// What changed since the last frame the host reported as presented.
    ///
    /// Does not count images: see [`Self::images_changed`].
    pub damage: Damage<'a>,
    /// Whether an image, where one shows, or its pixels changed since that frame.
    pub images_changed: bool,
}

impl<'a> Surface<'a> {
    /// Frame position of this surface's first cell for input dispatch.
    ///
    /// Locate a hit with the displayed [`Self::origin`], then add this
    /// origin to the resulting surface-local source position. A scrolling
    /// surface has extra cells beyond the logical viewport and can slide
    /// by a fraction of a cell without changing its input coordinates.
    /// Keep hits on extra cells within [`Self::clip`] to avoid dispatching
    /// them to a neighboring widget.
    #[cfg(feature = "native-render")]
    pub fn input_origin(&self, cell_size: PixelSize) -> PixelPoint {
        #[cfg(feature = "native-pane")]
        if let Some(origin) = self.pane_input_origin {
            return origin;
        }
        let Some(plan) = self.native_scroll else {
            return self.origin;
        };
        let offset = |extra: u16, size: u32| {
            i32::try_from(u32::from(extra).saturating_mul(size)).unwrap_or(i32::MAX)
        };
        PixelPoint {
            x: self
                .clip
                .x
                .saturating_sub(offset(plan.extra_left, cell_size.width)),
            y: self
                .clip
                .y
                .saturating_sub(offset(plan.extra_top, cell_size.height)),
        }
    }

    /// The one surface of a frame that is not split.
    pub(crate) fn whole(
        cells: CellGrid<'a>,
        damage: Damage<'a>,
        images: ImageScene<'a>,
        images_changed: bool,
        cell: PixelSize,
    ) -> Self {
        Self {
            #[cfg(feature = "native-render")]
            primitives: &[],
            #[cfg(feature = "native-render")]
            paragraphs: &[],
            #[cfg(feature = "native-render")]
            native_scroll: None,
            #[cfg(feature = "native-pane")]
            pane_input_origin: None,
            #[cfg(feature = "native-render")]
            native_owner: None,
            id: SurfaceId::FRAME,
            origin: PixelPoint::default(),
            clip: PixelRect {
                x: 0,
                y: 0,
                width: u32::from(cells.width()) * cell.width,
                height: u32::from(cells.height()) * cell.height,
            },
            opacity: 1.0,
            backdrop: None,
            backdrop_channels: BackdropChannels::Background,
            corner_radius: 0.0,
            shadow: None,
            shadow_clip: None,
            chrome_box: None,
            glass: None,
            cells,
            images,
            damage,
            images_changed,
        }
    }
}

/// Names a [`Surface`] across frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceId(u64);

impl SurfaceId {
    /// The surface holding the whole frame, for a host that takes one.
    pub(crate) const FRAME: Self = Self(0);

    pub(crate) const fn new(raw: u64) -> Self {
        Self(raw)
    }
}

/// A position in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub struct PixelPoint {
    /// Pixels from the left.
    pub x: i32,
    /// Pixels from the top.
    pub y: i32,
}

/// A size in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub struct PixelSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub struct PixelRect {
    /// Pixels from the left.
    pub x: i32,
    /// Pixels from the top.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// What changed in a surface.
///
/// Applying the damage to the frame last presented gives this one, cell for cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Damage<'a> {
    /// Anything may have: draw the whole surface.
    Full,
    /// Only these cells, each row at most once and from the top down. Empty when nothing did.
    Rows(&'a [RowDamage]),
}

/// The cells of one row that changed. Never splits a wide glyph, old or new.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RowDamage {
    /// Row in the surface.
    pub row: u16,
    /// Columns in the surface.
    pub columns: Range<u16>,
}

/// The text cursor of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Cursor {
    /// The surface it is in.
    pub surface: SurfaceId,
    /// Column in the surface.
    pub column: u16,
    /// Row in the surface.
    pub row: u16,
    /// Its shape, or `None` for the host's own.
    pub shape: Option<CursorShape>,
    /// Its color, or `None` for the host's own.
    pub color: Option<Color>,
    /// Whether it blinks. A blinking cursor's dark phase is a frame without one.
    pub blinking: bool,
}

impl Cursor {
    /// A cursor in the one surface of a frame that is not split.
    pub(crate) fn new(column: u16, row: u16) -> Self {
        Self {
            surface: SurfaceId::FRAME,
            column,
            row,
            shape: None,
            color: None,
            blinking: false,
        }
    }
}

/// What became of a frame a host was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PresentOutcome {
    /// It shows. What it changed is done with, and what waited for it is released.
    Presented,
    /// It does not show, and what the host showed before still does. Its changes stay pending and
    /// are part of the next frame.
    NotPresented,
    /// It does not show, and neither may anything the host had. The next frame is damaged in full.
    Lost,
}

/// The cells of a surface.
#[derive(Clone, Copy)]
pub struct CellGrid<'a> {
    cells: &'a Buffer,
}

impl std::fmt::Debug for CellGrid<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CellGrid")
            .field("width", &self.width())
            .field("height", &self.height())
            .finish_non_exhaustive()
    }
}

impl<'a> CellGrid<'a> {
    pub(crate) fn new(cells: &'a Buffer) -> Self {
        Self { cells }
    }

    #[cfg(feature = "native-pane")]
    pub(super) fn buffer(&self) -> &'a Buffer {
        self.cells
    }

    /// Columns.
    #[inline]
    pub fn width(&self) -> u16 {
        self.cells.area().width
    }

    /// Rows.
    #[inline]
    pub fn height(&self) -> u16 {
        self.cells.area().height
    }

    /// The cells of row `row`, left to right. Empty past the last row.
    #[inline]
    pub fn row(&self, row: u16) -> CellRow<'a> {
        let area = self.cells.area();
        let width = usize::from(area.width);
        let start = usize::from(row) * width;
        CellRow {
            cells: self
                .cells
                .as_slice()
                .get(start..start + width)
                .unwrap_or_default(),
        }
    }

    /// Every row, top to bottom.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = CellRow<'a>> + use<'a> {
        let grid = *self;
        (0..self.height()).map(move |row| grid.row(row))
    }

    /// The cell at `column` of `row`, if both are inside.
    pub fn cell(&self, column: u16, row: u16) -> Option<CellRef<'a>> {
        let area = self.cells.area();
        let cell = self
            .cells
            .cell((area.x.checked_add(column)?, area.y.checked_add(row)?))?;
        Some(CellRef { cell })
    }
}

/// The cells of one row, left to right, one for each column.
#[derive(Clone, Debug)]
pub struct CellRow<'a> {
    cells: &'a [Cell],
}

impl<'a> Iterator for CellRow<'a> {
    type Item = CellRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (cell, rest) = self.cells.split_first()?;
        self.cells = rest;
        Some(CellRef { cell })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.cells.len(), Some(self.cells.len()))
    }
}

impl ExactSizeIterator for CellRow<'_> {}

/// One cell of a [`CellGrid`].
#[derive(Clone, Copy)]
pub struct CellRef<'a> {
    cell: &'a Cell,
}

impl<'a> CellRef<'a> {
    #[cfg(feature = "native-render")]
    pub(crate) fn from_cell(cell: &'a Cell) -> Self {
        Self { cell }
    }

    /// The grapheme drawn in this cell, a space where there is none. Empty in a cell covered by a
    /// wide glyph to its left.
    #[inline]
    pub fn symbol(&self) -> &'a str {
        if self.is_continuation() {
            ""
        } else {
            self.cell.symbol()
        }
    }

    /// The columns the glyph covers, counting this one. `0` when a wide glyph to the left covers
    /// this cell.
    #[inline]
    pub fn width(&self) -> u16 {
        self.cell.width()
    }

    /// Whether a wide glyph to the left covers this cell.
    #[inline]
    pub fn is_continuation(&self) -> bool {
        self.cell.width() == 0
    }

    /// Whether this cell is unpainted and shows what is beneath the surface.
    ///
    /// Distinct from [`Color::Reset`]: a painted cell with `bg() == Color::Reset` (such as an
    /// opaque modal using the default frame background) reports `false`, so the host paints the
    /// frame background rather than letting surfaces below show through, unless
    /// [`Surface::glass`] names it. Always `false` on the
    /// base surface.
    #[inline]
    pub fn is_transparent(&self) -> bool {
        self.cell.transparent
    }

    /// Foreground color, as the app or program named it.
    #[inline]
    pub fn fg(&self) -> Color {
        from_cell_color(self.cell.fg)
    }

    /// Background color, as the app or program named it.
    #[inline]
    pub fn bg(&self) -> Color {
        from_cell_color(self.cell.bg)
    }

    /// Underline color. [`Color::Reset`] is the color of the text.
    #[inline]
    pub fn underline_color(&self) -> Color {
        self.cell.underline_color.into()
    }

    /// Bold, italic and so on, with the underline's shape.
    #[inline]
    pub fn modifiers(&self) -> CellModifiers {
        let modifier = self.cell.modifier;
        CellModifiers {
            bold: modifier.contains(Modifier::BOLD),
            dim: modifier.contains(Modifier::DIM),
            italic: modifier.contains(Modifier::ITALIC),
            underline: modifier
                .contains(Modifier::UNDERLINED)
                .then_some(self.cell.underline),
            reverse: modifier.contains(Modifier::REVERSED),
            strikethrough: modifier.contains(Modifier::CROSSED_OUT),
            hidden: modifier.contains(Modifier::HIDDEN),
        }
    }

    /// The link a program in a terminal pane made this cell part of.
    #[inline]
    pub fn hyperlink(&self) -> Option<&'a Hyperlink> {
        self.cell.link.as_deref()
    }
}

impl PartialEq for CellRef<'_> {
    /// Whether the two cells look the same and belong to the same link.
    fn eq(&self, other: &Self) -> bool {
        self.is_transparent() == other.is_transparent()
            && self.symbol() == other.symbol()
            && self.width() == other.width()
            && self.cell.fg == other.cell.fg
            && self.cell.bg == other.cell.bg
            && self.underline_color() == other.underline_color()
            && self.modifiers() == other.modifiers()
            && self.hyperlink() == other.hyperlink()
    }
}

impl Eq for CellRef<'_> {}

impl std::fmt::Debug for CellRef<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CellRef")
            .field("transparent", &self.is_transparent())
            .field("symbol", &self.symbol())
            .field("width", &self.width())
            .field("fg", &self.fg())
            .field("bg", &self.bg())
            .field("underline_color", &self.underline_color())
            .field("modifiers", &self.modifiers())
            .field("hyperlink", &self.hyperlink())
            .finish()
    }
}

pub use lipan_render::Hyperlink;
