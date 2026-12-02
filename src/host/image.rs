//! The images of a frame, independent of how a host draws them.

use std::fmt;
use std::rc::Rc;

use super::PixelRect;

/// Names an image across frames, and never another one.
///
/// Its pixels may change, which the [`ImageRevision`] tells. Unrelated to the key of the same name
/// at the crate's root, which is a terminal program's.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImageSourceKey(u64);

#[cfg(feature = "image")]
impl ImageSourceKey {
    pub(crate) fn new(id: u64) -> Self {
        Self(id)
    }
}

/// Which pixels an image has. Pixels differ only when this does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageRevision(u64);

#[cfg(feature = "image")]
impl ImageRevision {
    pub(crate) fn new(revision: u64) -> Self {
        Self(revision)
    }
}

/// Whether an image is drawn below or above its surface's text. Both are above cell backgrounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ImagePlane {
    /// Below text.
    BelowText,
    /// Above text.
    AboveText,
}

/// Names the part of a placement that shows, in one [`ImageScene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RegionId(pub(crate) u32);

/// Names the parts of a placement that what is drawn over it recolors, in one [`ImageScene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RecoloringId(pub(crate) u32);

/// Names one recolor across frames, and never another one: the same key is the same
/// [`RecolorTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RecolorKey(pub(crate) u64);

/// Part of a placement that a recolor applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RecolorArea {
    /// Where, in the surface's pixels, inside the placement's destination. Areas of one placement
    /// do not overlap.
    pub rect: PixelRect,
    /// What its pixels become.
    pub recolor: RecolorKey,
}

/// One image drawn in a surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ImagePlacement {
    /// The image.
    pub source: ImageSourceKey,
    /// Its pixels at the time of the frame.
    pub revision: ImageRevision,
    /// The part of the image to draw, in its own pixels.
    pub source_rect: PixelRect,
    /// Where that part goes, scaled to fit, in the surface's pixels.
    pub dest: PixelRect,
    /// The part of [`Self::dest`] that shows. What the image is under is already taken out.
    pub visible: RegionId,
    /// Below or above text.
    pub plane: ImagePlane,
    /// Stacking order within the plane, lowest first.
    pub z: i32,
    /// The parts of [`Self::dest`] that what is drawn over the image recolors, such as a modal's
    /// dimming backdrop. `None` when nothing does.
    pub recolored: Option<RecoloringId>,
}

/// The images of a surface.
#[derive(Clone, Copy)]
pub struct ImageScene<'a>(&'a SceneData);

impl<'a> ImageScene<'a> {
    pub(crate) fn new(data: &'a SceneData) -> Self {
        Self(data)
    }

    /// The images to draw, in order: those below text first, each plane back to front.
    pub fn placements(&self) -> &'a [ImagePlacement] {
        &self.0.placements
    }

    /// Where a placement of this scene shows: rectangles that do not overlap, in the surface's
    /// pixels.
    pub fn region(&self, region: RegionId) -> &'a [PixelRect] {
        let index = usize::try_from(region.0).unwrap_or(usize::MAX);
        self.0.regions.get(index).map_or(&[], Vec::as_slice)
    }

    /// Where a placement of this scene is recolored. See [`ImagePlacement::recolored`].
    pub fn recoloring(&self, recoloring: RecoloringId) -> &'a [RecolorArea] {
        let index = usize::try_from(recoloring.0).unwrap_or(usize::MAX);
        self.0.recolorings.get(index).map_or(&[], Vec::as_slice)
    }

    /// A recolor an area of this scene names. A host that already has it needs nothing from it.
    pub fn recolor(&self, recolor: RecolorKey) -> Option<ImageRecolor> {
        let recolors = &self.0.recolors;
        let index = recolors
            .binary_search_by_key(&recolor, |(key, _)| *key)
            .ok()?;
        Some(ImageRecolor(Rc::clone(&recolors[index].1)))
    }

    /// An image placed in this scene, at its placement's revision. A host that already has the
    /// image at that revision needs nothing from it.
    pub fn source(&self, source: ImageSourceKey) -> Option<ImageSource> {
        let sources = &self.0.sources;
        let index = sources
            .binary_search_by_key(&source, |(key, _)| *key)
            .ok()?;
        Some(ImageSource(Rc::clone(&sources[index].1)))
    }
}

/// The pixels of one image at one revision, which a host may keep beyond the frame, as long as it
/// draws the image, to read them again when it lost what it made of them. Keeping it holds the
/// image in memory.
#[derive(Clone)]
pub struct ImageSource(Rc<dyn SourcePixels>);

impl ImageSource {
    /// The pixels. `None` when they cannot be decoded, which leaves nothing to draw.
    ///
    /// Decoding or recoloring happens at most once per source, on the first call.
    pub fn pixels(&self) -> Option<ImagePixels<'_>> {
        self.0.pixels()
    }
}

impl fmt::Debug for ImageSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageSource").finish_non_exhaustive()
    }
}

impl fmt::Debug for ImageScene<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.placements()).finish()
    }
}

/// One recolor, which a host may keep as long as it draws with it.
#[derive(Clone)]
pub struct ImageRecolor(Rc<dyn RecolorTables>);

impl ImageRecolor {
    /// What each color becomes. Worked out at most once per recolor, on the first call.
    pub fn table(&self) -> RecolorTable<'_> {
        self.0.table()
    }
}

impl fmt::Debug for ImageRecolor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageRecolor").finish_non_exhaustive()
    }
}

/// What a recolor makes of a pixel's color: 8-bit sRGB, not premultiplied, as [`ImagePixels`]
/// holds it. Alpha stays as it is. The table recolors a pixel exactly as the cells over it recolor
/// a background of its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecolorTable<'a> {
    /// Each channel on its own: value `v` of red, green or blue becomes `channels[0][v]`,
    /// `channels[1][v]` or `channels[2][v]`.
    Channels(&'a [[u8; 256]; 3]),
    /// The channels together, at [`RecolorTable::CUBE_LEVELS`] levels each: a color whose channels
    /// fall in levels `r`, `g` and `b` (`value * CUBE_LEVELS / 256`) becomes entry
    /// `(r * CUBE_LEVELS + g) * CUBE_LEVELS + b`, which is what the middle of those levels
    /// becomes. A color is at most two values from that middle.
    Cube(&'a [[u8; 3]]),
}

impl RecolorTable<'_> {
    /// Levels per channel of a [`RecolorTable::Cube`].
    pub const CUBE_LEVELS: usize = 64;
}

/// Decoded pixels: 8-bit RGBA, not premultiplied, rows from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImagePixels<'a> {
    width: u32,
    height: u32,
    stride: usize,
    data: &'a [u8],
}

impl<'a> ImagePixels<'a> {
    /// `None` unless `data` holds `height` rows of `stride` bytes, each at least `width` pixels.
    #[cfg(feature = "image")]
    pub(crate) fn new(width: u32, height: u32, stride: usize, data: &'a [u8]) -> Option<Self> {
        let row = usize::try_from(width).ok()?.checked_mul(4)?;
        let size = usize::try_from(height).ok()?.checked_mul(stride)?;
        (stride >= row && data.len() >= size).then_some(Self {
            width,
            height,
            stride,
            data,
        })
    }

    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Bytes from one row to the next.
    pub fn stride(&self) -> usize {
        self.stride
    }

    /// The rows: at least [`Self::height`] times [`Self::stride`] bytes.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }
}

/// Pixels a scene can be asked for.
pub(crate) trait SourcePixels {
    fn pixels(&self) -> Option<ImagePixels<'_>>;
}

/// A recolor a scene can be asked for.
pub(crate) trait RecolorTables {
    fn table(&self) -> RecolorTable<'_>;
}

/// What an [`ImageScene`] reads.
#[derive(Clone, Default)]
pub(crate) struct SceneData {
    pub(crate) placements: Vec<ImagePlacement>,
    pub(crate) regions: Vec<Vec<PixelRect>>,
    pub(crate) recolorings: Vec<Vec<RecolorArea>>,
    /// By key.
    pub(crate) sources: Vec<(ImageSourceKey, Rc<dyn SourcePixels>)>,
    /// By key.
    pub(crate) recolors: Vec<(RecolorKey, Rc<dyn RecolorTables>)>,
}

impl SceneData {
    /// Whether a host that drew `other` has drawn this.
    #[cfg(feature = "image")]
    pub(crate) fn draws_like(&self, other: &Self) -> bool {
        self.placements == other.placements
            && self.regions == other.regions
            && self.recolorings == other.recolorings
    }
}

#[cfg(feature = "image")]
impl SceneData {
    pub(crate) fn source(&self, source: ImageSourceKey) -> Option<&Rc<dyn SourcePixels>> {
        let sources = &self.sources;
        let index = sources
            .binary_search_by_key(&source, |(key, _)| *key)
            .ok()?;
        Some(&sources[index].1)
    }
}

impl fmt::Debug for SceneData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        ImageScene(self).fmt(f)
    }
}
