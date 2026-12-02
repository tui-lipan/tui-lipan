//! The images of a frame, independent of how a host draws them.

use std::borrow::Cow;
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

/// Decoded pixels: 8-bit RGBA, not premultiplied, rows from the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImagePixels<'a> {
    width: u32,
    height: u32,
    stride: usize,
    data: Cow<'a, [u8]>,
}

impl<'a> ImagePixels<'a> {
    /// `None` unless `data` holds `height` rows of `stride` bytes, each at least `width` pixels.
    #[cfg(feature = "image")]
    pub(crate) fn new(
        width: u32,
        height: u32,
        stride: usize,
        data: impl Into<Cow<'a, [u8]>>,
    ) -> Option<Self> {
        let data = data.into();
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
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// Pixels a scene can be asked for.
pub(crate) trait SourcePixels {
    fn pixels(&self) -> Option<ImagePixels<'_>>;
}

/// What an [`ImageScene`] reads.
#[derive(Clone, Default)]
pub(crate) struct SceneData {
    pub(crate) placements: Vec<ImagePlacement>,
    pub(crate) regions: Vec<Vec<PixelRect>>,
    /// By key.
    pub(crate) sources: Vec<(ImageSourceKey, Rc<dyn SourcePixels>)>,
}

impl SceneData {
    /// Whether a host that drew `other` has drawn this.
    #[cfg(feature = "image")]
    pub(crate) fn draws_like(&self, other: &Self) -> bool {
        self.placements == other.placements && self.regions == other.regions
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
