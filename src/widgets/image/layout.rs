use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use rustc_hash::{FxHashMap, FxHashSet};
use unicode_width::UnicodeWidthStr;

use super::{Image, ImageFit, ImageSource};
use crate::host::PixelSize;
use crate::style::Length;

#[derive(Default)]
struct ImageMeasureCache {
    entries: Vec<(u64, (u32, u32))>,
    /// Source hashes whose pixel decode failed. Kept separate from the 128-entry `entries` cache
    /// and intentionally non-evicting: `Image::layout_hash` hashes failure status, so evicting an
    /// active failed source while it is still rendered causes header-vs-alt layout thrashing across
    /// passes. Tradeoff: unique failed `ImageSource::Bytes` hashes stay in this set for the
    /// process lifetime (8 bytes per hash) until failure state is moved to runtime/tree ownership.
    failed: FxHashSet<u64>,
}

impl ImageMeasureCache {
    fn get_dims(&self, key: u64) -> Option<(u32, u32)> {
        self.entries
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
    }

    fn is_failed(&self, key: u64) -> bool {
        self.failed.contains(&key)
    }

    fn insert_dims(&mut self, key: u64, value: (u32, u32)) -> bool {
        let was_failed = self.failed.remove(&key);
        let mut dims_changed = false;
        if let Some(idx) = self.entries.iter().position(|(k, _)| *k == key) {
            dims_changed = self.entries[idx].1 != value;
            self.entries.remove(idx);
        }
        self.entries.push((key, value));
        if self.entries.len() > 128 {
            self.entries.remove(0);
        }
        was_failed || dims_changed
    }

    fn insert_failed(&mut self, key: u64) -> bool {
        if let Some(idx) = self.entries.iter().position(|(k, _)| *k == key) {
            self.entries.remove(idx);
        }
        self.failed.insert(key)
    }
}

fn measure_cache() -> &'static Mutex<ImageMeasureCache> {
    static CACHE: OnceLock<Mutex<ImageMeasureCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(ImageMeasureCache::default()))
}

// A weak handle prevents address reuse until layout ends. Arc::make_mut
// dissociates weak handles before allowing a change to the bytes.
type SourceHashes = FxHashMap<*const [u8], (Weak<[u8]>, u64)>;

thread_local! {
    static SOURCE_HASHES: RefCell<Option<SourceHashes>> = const { RefCell::new(None) };
    static HOST_CELL: std::cell::Cell<Option<PixelSize>> = const { std::cell::Cell::new(None) };
}

/// Lay images out on a host's cells until the result is dropped. `None` leaves them to the terminal.
#[must_use]
pub(crate) fn layout_on_cells(cell: Option<PixelSize>) -> impl Drop {
    struct Restore {
        cell: Option<PixelSize>,
        hashes: Option<SourceHashes>,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            HOST_CELL.set(self.cell);
            SOURCE_HASHES.replace(self.hashes.take());
        }
    }
    Restore {
        cell: HOST_CELL.replace(cell),
        hashes: SOURCE_HASHES.replace(Some(SourceHashes::default())),
    }
}

/// Layout hashing, measurement and reconciliation all need the same content
/// hash. Read a shared byte buffer only once per layout pass. The address
/// is local to this lookup and never enters a layout or decoded image key.
pub(super) fn source_hash(source: &ImageSource) -> u64 {
    let compute = || {
        let mut hasher = DefaultHasher::new();
        source.hash(&mut hasher);
        hasher.finish()
    };
    let ImageSource::Bytes(bytes) = source else {
        return compute();
    };

    SOURCE_HASHES.with_borrow_mut(|cache| {
        let Some(hashes) = cache else {
            return compute();
        };
        hashes
            .entry(Arc::as_ptr(bytes))
            .or_insert_with(|| (Arc::downgrade(bytes), compute()))
            .1
    })
}

/// The cells of the host images are laid out for, unless that is a terminal.
pub(crate) fn host_cell() -> Option<PixelSize> {
    HOST_CELL.get()
}

/// The cell size in pixels images are drawn at, so layout reserves exactly the cells the renderer
/// draws.
fn cell_size_px() -> (u32, u32) {
    if let Some(cell) = HOST_CELL.get() {
        return (cell.width.max(1), cell.height.max(1));
    }
    let size = crate::backend::image_support::capabilities().font_size();
    (u32::from(size.width.max(1)), u32::from(size.height.max(1)))
}

/// How one axis of an image is sized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageAxis {
    /// Exactly this many cells.
    Fixed(u16),
    /// Follow the picture, within this many cells when bounded.
    Auto(Option<u16>),
}

/// Cells an image of `pixels` occupies. An auto axis follows the picture as the renderer fits it:
/// never past its natural size, and proportionally smaller when the other axis is fixed or either
/// bound is tighter, so a capped width does not leave empty rows below the picture. `Crop` keeps
/// its natural size clamped to the bounds, since it cuts rather than scales.
pub(crate) fn image_cells(
    pixels: (u32, u32),
    width: ImageAxis,
    height: ImageAxis,
    fit: ImageFit,
) -> (u16, u16) {
    let (cell_w, cell_h) = cell_size_px();
    let (pixel_w, pixel_h) = pixels;
    let to_cells =
        |pixels: f64, cell: u32| (pixels / f64::from(cell)).ceil().min(f64::from(u16::MAX)) as u16;
    let resolve = |axis: ImageAxis, natural: u16| match axis {
        ImageAxis::Fixed(cells) => cells,
        ImageAxis::Auto(bound) => bound.map_or(natural, |bound| natural.min(bound)),
    };
    if pixel_w == 0 || pixel_h == 0 {
        return (resolve(width, 0), resolve(height, 0));
    }
    let natural_w = to_cells(f64::from(pixel_w), cell_w);
    let natural_h = to_cells(f64::from(pixel_h), cell_h);
    if matches!(fit, ImageFit::Crop) {
        return (resolve(width, natural_w), resolve(height, natural_h));
    }

    let limit = |axis: ImageAxis, pixels: u32, cell: u32| match axis {
        ImageAxis::Fixed(cells) | ImageAxis::Auto(Some(cells)) => {
            Some(f64::from(cells) * f64::from(cell) / f64::from(pixels))
        }
        ImageAxis::Auto(None) => None,
    };
    let limit_w = limit(width, pixel_w, cell_w);
    let limit_h = limit(height, pixel_h, cell_h);
    let mut scale = match (limit_w, limit_h) {
        (Some(w), Some(h)) => w.min(h),
        (Some(limit), None) | (None, Some(limit)) => limit,
        (None, None) => 1.0,
    };
    // Only a fixed axis may enlarge the picture, and only a fit that scales up.
    let fixed = matches!(width, ImageAxis::Fixed(_)) || matches!(height, ImageAxis::Fixed(_));
    if !(fixed && matches!(fit, ImageFit::Scale | ImageFit::Cover)) {
        scale = scale.min(1.0);
    }
    let fitted_w = (f64::from(pixel_w) * scale).round().max(1.0);
    let fitted_h = (f64::from(pixel_h) * scale).round().max(1.0);
    let cells = |axis: ImageAxis, fitted: f64, cell: u32| match axis {
        ImageAxis::Fixed(cells) => cells,
        ImageAxis::Auto(bound) => {
            let cells = to_cells(fitted, cell).max(1);
            bound.map_or(cells, |bound| cells.min(bound))
        }
    };
    (
        cells(width, fitted_w, cell_w),
        cells(height, fitted_h, cell_h),
    )
}

thread_local! {
    static IMAGE_MEASURE_INVALIDATION_EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// What an image's measured size depends on besides the image: a size measured under another is
/// stale.
pub(crate) fn image_measure_invalidation_epoch() -> u64 {
    let cell = HOST_CELL.get().map_or(0, |cell| {
        (u64::from(cell.width) << 48) ^ (u64::from(cell.height) << 32)
    });
    IMAGE_MEASURE_INVALIDATION_EPOCH.get() ^ cell
}

/// Whether `key` is already known to have failed a full pixel decode.
pub(crate) fn is_source_decode_failed(key: u64) -> bool {
    measure_cache()
        .lock()
        .ok()
        .is_some_and(|cache| cache.is_failed(key))
}

/// Record whether a full decode succeeded for `key`, so layout stops trusting a header once the
/// pixel stream is known to be corrupt (and resumes using dimensions if a source later recovers).
pub(crate) fn record_source_decode_result(key: u64, pixels: Option<(u32, u32)>) {
    let invalidated = if let Ok(mut cache) = measure_cache().lock() {
        match pixels {
            Some(dims) => cache.insert_dims(key, dims),
            None => cache.insert_failed(key),
        }
    } else {
        false
    };
    if invalidated {
        IMAGE_MEASURE_INVALIDATION_EPOCH.with(|epoch| epoch.set(epoch.get().wrapping_add(1)));
    }
}

/// Pixel dimensions of an undecoded source, cached by `key`.
pub(crate) fn source_pixel_size(source: &ImageSource, key: u64) -> Option<(u32, u32)> {
    if let Ok(cache) = measure_cache().lock() {
        if cache.is_failed(key) {
            return None;
        }
        if let Some(dims) = cache.get_dims(key) {
            return Some(dims);
        }
    }

    let dims = match source {
        // The header holds the size; decoding every pixel here doubled the cost of showing an
        // image, on the UI thread, before reconcile decoded it again.
        ImageSource::Path(path) => image::ImageReader::open(Path::new(path.as_ref()))
            .ok()?
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok(),
        ImageSource::Bytes(bytes) => image::ImageReader::new(std::io::Cursor::new(bytes.as_ref()))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok(),
    }?;

    if let Ok(mut cache) = measure_cache().lock() {
        cache.insert_dims(key, dims);
    }

    Some(dims)
}

/// Measure an image within `max_w` x `max_h` cells.
pub(crate) fn measure_image_constrained(
    image: &Image,
    max_w: Option<u16>,
    max_h: Option<u16>,
) -> (u16, u16) {
    let pixels = source_pixel_size(&image.source, source_hash(&image.source));
    let axis = |length: Length, bound: Option<u16>| match length {
        Length::Px(px) => ImageAxis::Fixed(px),
        _ => ImageAxis::Auto(bound),
    };
    sized_with_alt(
        image,
        pixels,
        axis(image.width, max_w),
        axis(image.height, max_h),
    )
}

/// [`image_cells`] for a decoded picture, or room for the alt text when there is none.
pub(crate) fn sized_with_alt(
    image: &Image,
    pixels: Option<(u32, u32)>,
    width: ImageAxis,
    height: ImageAxis,
) -> (u16, u16) {
    if let Some(pixels) = pixels.filter(|(w, h)| *w > 0 && *h > 0) {
        return image_cells(pixels, width, height, image.fit);
    }
    let alt_w = image
        .alt
        .as_ref()
        .map(|alt| UnicodeWidthStr::width(alt.as_ref()).min(u16::MAX as usize) as u16)
        .unwrap_or(0);
    let auto = |axis: ImageAxis, natural: u16| match axis {
        ImageAxis::Fixed(cells) => cells,
        ImageAxis::Auto(bound) => bound.map_or(natural, |bound| natural.min(bound)),
    };
    (auto(width, alt_w), auto(height, u16::from(alt_w > 0)))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};

    use super::measure_image_constrained;
    use crate::style::Length;
    use crate::widgets::{Image, ImageFit};

    // The picker these tests see is the 10x20 pixel half-block default.
    fn measure_image(image: &Image) -> (u16, u16) {
        measure_image_constrained(image, None, None)
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let rgba = RgbaImage::from_pixel(width, height, Rgba([0x22, 0x44, 0x88, 0xFF]));
        let image = DynamicImage::ImageRgba8(rgba);
        let mut out = Cursor::new(Vec::new());
        image
            .write_to(&mut out, ImageFormat::Png)
            .expect("png encoding should succeed");
        out.into_inner()
    }

    #[test]
    fn replacing_shared_image_bytes_during_layout_updates_dimensions_and_releases_the_buffer() {
        use std::sync::Arc;

        let mut small = png_bytes(10, 20);
        let mut large = png_bytes(40, 60);
        let len = small.len().max(large.len());
        small.resize(len, 0);
        large.resize(len, 0);
        let mut bytes: Arc<[u8]> = small.into();

        {
            let _layout = super::layout_on_cells(None);
            assert_eq!(
                measure_image(&Image::from_bytes(Arc::clone(&bytes))),
                (1, 1)
            );
            Arc::make_mut(&mut bytes).copy_from_slice(&large);
            assert_eq!(
                measure_image(&Image::from_bytes(Arc::clone(&bytes))),
                (4, 3)
            );
        }
        assert!(Arc::get_mut(&mut bytes).is_some());
    }

    #[test]
    fn auto_size_uses_natural_dimensions() {
        let image = Image::from_bytes(png_bytes(19, 39));
        assert_eq!(measure_image(&image), (2, 2));
    }

    /// A width cap scales the whole picture down, so the height does not keep rows it cannot use.
    #[test]
    fn capped_width_shrinks_auto_height_with_the_picture() {
        let image = Image::from_bytes(png_bytes(400, 400));
        assert_eq!(measure_image(&image), (40, 20));
        assert_eq!(
            measure_image_constrained(&image, Some(20), Some(15)),
            (20, 10)
        );
        assert_eq!(
            measure_image_constrained(&image, Some(38), Some(13)),
            (26, 13)
        );
    }

    /// A fixed width sizes the auto height to the picture's aspect ratio; `Scale` may enlarge it,
    /// `Contain` never past its natural size, and `Crop` keeps its natural rows.
    #[test]
    fn fixed_width_derives_auto_height_per_fit() {
        let scale = Image::from_bytes(png_bytes(100, 100))
            .fit(ImageFit::Scale)
            .width(Length::Px(20));
        assert_eq!(measure_image(&scale), (20, 10));
        let contain = Image::from_bytes(png_bytes(100, 100)).width(Length::Px(20));
        assert_eq!(measure_image(&contain), (20, 5));
        let crop = Image::from_bytes(png_bytes(400, 400))
            .fit(ImageFit::Crop)
            .width(Length::Px(10));
        assert_eq!(measure_image(&crop), (10, 20));
    }

    #[test]
    fn alt_text_measures_when_decode_fails() {
        let image = Image::from_bytes(vec![1, 2, 3]).alt("broken");
        assert_eq!(measure_image(&image), (6, 1));
    }

    #[test]
    fn fixed_px_overrides_natural_measurement() {
        let image = Image::from_bytes(png_bytes(9, 17))
            .width(Length::Px(10))
            .height(Length::Px(4));
        assert_eq!(measure_image(&image), (10, 4));
    }

    #[test]
    fn source_size_comes_from_the_header_without_decoding_pixels() {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(37, 23, Rgba([1, 2, 3, 255])));
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).unwrap();
        // Cut a few bytes into the pixel data: the header survives, but a full decode fails.
        let png = png.into_inner();
        let idat = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let header: std::sync::Arc<[u8]> = png[..idat + 8].into();
        assert!(image::load_from_memory(&header).is_err());

        let size =
            super::source_pixel_size(&crate::widgets::ImageSource::Bytes(header), 0x5eed_0033);
        assert_eq!(size, Some((37, 23)));
    }
}
