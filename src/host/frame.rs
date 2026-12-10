//! A painted frame, as a host presents it.

use std::ops::Range;
use std::sync::Arc;

use ratatui::buffer::{Buffer, Cell, CellDiffOption};
use ratatui::style::Modifier;
use unicode_width::UnicodeWidthStr;

use crate::backend::ratatui_backend::cell_extras::{CellExtra, CellExtras};
use crate::backend::ratatui_backend::common::from_ratatui_color;
use crate::capture::{CellModifiers, CursorShape, UnderlineStyle};
use crate::core::node::NodeId;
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

/// One layer of a frame.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Surface<'a> {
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
    /// The one surface of a frame that is not split.
    pub(crate) fn whole(
        cells: CellGrid<'a>,
        damage: Damage<'a>,
        images: ImageScene<'a>,
        images_changed: bool,
        cell: PixelSize,
    ) -> Self {
        Self {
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
pub struct PixelPoint {
    /// Pixels from the left.
    pub x: i32,
    /// Pixels from the top.
    pub y: i32,
}

/// A size in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PixelSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// A rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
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
    extras: &'a CellExtras,
    transparent: Option<&'a [bool]>,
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
    pub(crate) fn new(cells: &'a Buffer, extras: &'a CellExtras) -> Self {
        Self {
            cells,
            extras,
            transparent: None,
        }
    }

    pub(crate) fn with_transparency(
        cells: &'a Buffer,
        extras: &'a CellExtras,
        transparent: Option<&'a [bool]>,
    ) -> Self {
        Self {
            cells,
            extras,
            transparent,
        }
    }

    /// Columns.
    #[inline]
    pub fn width(&self) -> u16 {
        self.cells.area.width
    }

    /// Rows.
    #[inline]
    pub fn height(&self) -> u16 {
        self.cells.area.height
    }

    /// The cells of row `row`, left to right. Empty past the last row.
    #[inline]
    pub fn row(&self, row: u16) -> CellRow<'a> {
        let area = self.cells.area;
        let width = usize::from(area.width);
        let start = usize::from(row) * width;
        CellRow {
            cells: self
                .cells
                .content
                .get(start..start + width)
                .unwrap_or_default(),
            transparent: self
                .transparent
                .and_then(|flags| flags.get(start..start + width)),
            extras: self.extras.row(area.y.saturating_add(row)),
            left: area.x,
            column: 0,
            covered: 0,
        }
    }

    /// Every row, top to bottom.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = CellRow<'a>> + use<'a> {
        let grid = *self;
        (0..self.height()).map(move |row| grid.row(row))
    }

    /// The cell at `column` of `row`, if both are inside.
    ///
    /// Reads the row up to the cell, since a wide glyph to its left may cover it. Read whole rows
    /// with [`Self::row`].
    pub fn cell(&self, column: u16, row: u16) -> Option<CellRef<'a>> {
        self.row(row).nth(usize::from(column))
    }
}

/// The cells of one row, left to right, one for each column.
#[derive(Clone, Debug)]
pub struct CellRow<'a> {
    cells: &'a [Cell],
    transparent: Option<&'a [bool]>,
    /// The row's extras from `column` on.
    extras: &'a [(u16, CellExtra)],
    left: u16,
    column: u16,
    /// Columns still covered by a wide glyph to the left.
    covered: u16,
}

impl<'a> Iterator for CellRow<'a> {
    type Item = CellRef<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        let (cell, rest) = self.cells.split_first()?;
        self.cells = rest;
        let transparent = match self.transparent {
            Some(flags) => match flags.split_first() {
                Some((&flag, rest)) => {
                    self.transparent = Some(rest);
                    flag
                }
                None => false,
            },
            None => false,
        };
        let x = self.left.saturating_add(self.column);
        self.column += 1;
        let extra = match self.extras.split_first() {
            Some(((at, extra), rest)) if *at == x => {
                self.extras = rest;
                Some(extra)
            }
            _ => None,
        };
        let width = if self.covered > 0 {
            self.covered -= 1;
            0
        } else if transparent {
            1
        } else {
            match cell_width(cell) {
                0 | 1 => 1,
                wide => {
                    let rest = u16::try_from(rest.len()).unwrap_or(u16::MAX);
                    self.covered = (wide - 1).min(rest);
                    self.covered + 1
                }
            }
        };
        Some(CellRef {
            cell,
            extra,
            width,
            transparent,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.cells.len(), Some(self.cells.len()))
    }
}

impl ExactSizeIterator for CellRow<'_> {}

/// Columns the glyph in `cell` covers, as Ratatui lays it out.
#[inline]
pub(crate) fn cell_width(cell: &Cell) -> u16 {
    if let CellDiffOption::ForcedWidth(width) = cell.diff_option {
        return width.get();
    }
    let symbol = cell.symbol();
    if symbol.len() == 1 {
        return 1;
    }
    // The two halfwidth sound marks combine in Unicode and stand alone in a cell grid.
    let marks = symbol.chars().filter(|c| matches!(c, 'ﾞ' | 'ﾟ')).count();
    u16::try_from(symbol.width() + marks).unwrap_or(u16::MAX)
}

/// One cell of a [`CellGrid`].
#[derive(Clone, Copy)]
pub struct CellRef<'a> {
    cell: &'a Cell,
    extra: Option<&'a CellExtra>,
    width: u16,
    transparent: bool,
}

impl<'a> CellRef<'a> {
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
        self.width
    }

    /// Whether a wide glyph to the left covers this cell.
    #[inline]
    pub fn is_continuation(&self) -> bool {
        self.width == 0
    }

    /// Whether this cell is unpainted and shows what is beneath the surface.
    ///
    /// Distinct from [`Color::Reset`]: a painted cell with `bg() == Color::Reset` (such as an
    /// opaque modal using the default frame background) reports `false`, so the host paints the
    /// frame background rather than letting surfaces below show through. Always `false` on the
    /// base surface.
    #[inline]
    pub fn is_transparent(&self) -> bool {
        self.transparent
    }

    /// Foreground color, as the app or program named it.
    #[inline]
    pub fn fg(&self) -> Color {
        from_ratatui_color(self.cell.fg)
    }

    /// Background color, as the app or program named it.
    #[inline]
    pub fn bg(&self) -> Color {
        from_ratatui_color(self.cell.bg)
    }

    /// Underline color. [`Color::Reset`] is the color of the text.
    #[inline]
    pub fn underline_color(&self) -> Color {
        from_ratatui_color(
            self.extra
                .and_then(|extra| extra.underline_color)
                .unwrap_or(self.cell.underline_color),
        )
    }

    /// Bold, italic and so on, with the underline's shape.
    #[inline]
    pub fn modifiers(&self) -> CellModifiers {
        let modifier = self.cell.modifier;
        CellModifiers {
            bold: modifier.contains(Modifier::BOLD),
            dim: modifier.contains(Modifier::DIM),
            italic: modifier.contains(Modifier::ITALIC),
            underline: modifier.contains(Modifier::UNDERLINED).then(|| {
                self.extra
                    .and_then(|extra| extra.underline)
                    .unwrap_or(UnderlineStyle::Single)
            }),
            reverse: modifier.contains(Modifier::REVERSED),
            strikethrough: modifier.contains(Modifier::CROSSED_OUT),
            hidden: modifier.contains(Modifier::HIDDEN),
        }
    }

    /// The link a program in a terminal pane made this cell part of.
    #[inline]
    pub fn hyperlink(&self) -> Option<&'a Hyperlink> {
        self.extra?.link.as_ref()
    }
}

impl PartialEq for CellRef<'_> {
    /// Whether the two cells look the same and belong to the same link.
    fn eq(&self, other: &Self) -> bool {
        self.transparent == other.transparent
            && self.symbol() == other.symbol()
            && self.width == other.width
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
            .field("transparent", &self.transparent)
            .field("symbol", &self.symbol())
            .field("width", &self.width)
            .field("fg", &self.fg())
            .field("bg", &self.bg())
            .field("underline_color", &self.underline_color())
            .field("modifiers", &self.modifiers())
            .field("hyperlink", &self.hyperlink())
            .finish()
    }
}

/// The hyperlink (`OSC 8`) a cell belongs to.
///
/// Two cells belong to the same link when their hyperlinks are equal, which takes the same pane
/// and the same destination. The destination is what a program wrote: show it, and leave opening
/// it to the app, which applies its own policy when the link is activated.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Hyperlink {
    pane: NodeId,
    uri: Arc<str>,
}

impl Hyperlink {
    #[cfg(feature = "terminal")]
    pub(crate) fn new(pane: NodeId, uri: Arc<str>) -> Self {
        Self { pane, uri }
    }

    /// The destination.
    pub fn uri(&self) -> &str {
        &self.uri
    }
}
