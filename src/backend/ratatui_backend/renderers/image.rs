#[cfg(feature = "terminal-images")]
mod composed_scene;
#[cfg(feature = "terminal-images")]
pub(crate) use composed_scene::HostComposedScene;
#[cfg(feature = "terminal-images")]
mod native_patches;
#[cfg(feature = "terminal-images")]
mod native_scene;
#[cfg(feature = "terminal-images")]
pub(crate) use native_patches::{
    NativeImageLease, native_layer_scope, render_native_terminal_images, take_retired_native_ids,
    uncertain_layer_scope,
};
#[cfg(feature = "terminal-images")]
pub(crate) use native_scene::{
    DesiredScene, HostGraphicsScene, NativePlanScope, SceneTransition, native_owners_scope,
    native_source_unavailable, owner_scope as native_scene_owner_scope, take_deferred_presentation,
    take_desired,
};

#[cfg(feature = "terminal-images")]
use std::cell::Cell;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
#[cfg(feature = "terminal-images")]
use std::fmt::Write as _;
#[cfg(feature = "terminal-images")]
use std::io::Write as _;
#[cfg(feature = "terminal-images")]
use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(feature = "terminal-images")]
use base64::Engine as _;
#[cfg(feature = "terminal-images")]
use base64::engine::general_purpose::STANDARD as BASE64;
#[cfg(feature = "terminal-images")]
use flate2::Compression;
#[cfg(feature = "terminal-images")]
use flate2::write::ZlibEncoder;
#[cfg(feature = "terminal-images")]
use ratatui::buffer::CellDiffOption;
use ratatui::layout::Alignment;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use ratatui_image::Image as RatatuiImageWidget;
use ratatui_image::Resize;
use ratatui_image::picker::ProtocolType;
use ratatui_image::protocol::Protocol;

use crate::backend::ratatui_backend::common::{
    BackdropBackgroundEffect, to_ratatui_rect, to_ratatui_style,
};
use crate::backend::ratatui_backend::image_support;
use crate::backend::ratatui_backend::renderers::image_effects::{
    ReplayedEffect, for_each_pending_image_effect,
};
#[cfg(feature = "terminal-images")]
use crate::backend::ratatui_backend::shared_frame::{self, SharedFrame};
use crate::style::resolve::resolve_base_style;
use crate::style::{Rect, Theme};
use crate::widgets::internal::ImageNode;
use crate::widgets::{ImageFit, ImageProtocol};

#[cfg(feature = "terminal-images")]
thread_local! {
    static IMAGE_OCCLUSIONS: RefCell<Vec<ratatui::layout::Rect>> = const { RefCell::new(Vec::new()) };
    static PAINTED_IMAGE_OCCLUSIONS: RefCell<Vec<ratatui::layout::Rect>> = const { RefCell::new(Vec::new()) };
    static IMAGE_PLACEHOLDERS_PAINTED: Cell<bool> = const { Cell::new(false) };
    /// Images a frame capture drew, in draw order. `Some` only inside [`record_capture_images`].
    static CAPTURE_IMAGES: RefCell<Option<Vec<CaptureImageDraw>>> = const { RefCell::new(None) };
}

thread_local! {
    /// Backdrops that recolor the cells of images drawn from here on this frame, in the order they
    /// apply. See [`set_image_backdrops`].
    static IMAGE_BACKDROPS: RefCell<Vec<ImageBackdrop>> = const { RefCell::new(Vec::new()) };
}

/// A recolor the renderer will apply over `rect` after the images under it have drawn.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ImageBackdrop {
    pub(crate) rect: ratatui::layout::Rect,
    pub(crate) effect: PixelEffect,
}

/// How a layer over an image recolors the cells, and so the pixels, it covers.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PixelEffect {
    /// A root overlay's backdrop.
    Backdrop(BackdropBackgroundEffect),
    /// A pass inside the layer the image draws in. See [`super::image_effects`].
    Replayed(ReplayedEffect),
}

impl From<BackdropBackgroundEffect> for PixelEffect {
    fn from(effect: BackdropBackgroundEffect) -> Self {
        Self::Backdrop(effect)
    }
}

impl PixelEffect {
    fn is_per_channel(&self) -> bool {
        match self {
            Self::Backdrop(effect) => effect.is_per_channel(),
            Self::Replayed(effect) => effect.is_per_channel(),
        }
    }

    fn apply_rgb(&self, rgb: (u8, u8, u8)) -> (u8, u8, u8) {
        match self {
            Self::Backdrop(effect) => effect.apply_rgb(rgb),
            Self::Replayed(effect) => effect.apply_rgb(rgb),
        }
    }
}

/// Tell image draws which backdrops will recolor the cells they cover.
///
/// A backdrop recolors cells after they are drawn, and an image is not cells, so its pixels have
/// to be put through the same transform before they are encoded. The renderer knows every overlay
/// before any pane draws, which is when this is set; it narrows the list before each overlay
/// draws, since a backdrop only reaches what is beneath it.
pub(crate) fn set_image_backdrops(backdrops: Vec<ImageBackdrop>) {
    IMAGE_BACKDROPS.with(|slot| *slot.borrow_mut() = backdrops);
}

/// Drop the frame's backdrop list. [`set_image_backdrops`] installs the next one.
pub(crate) fn clear_image_backdrops() {
    IMAGE_BACKDROPS.with(|slot| slot.borrow_mut().clear());
}

/// The backdrops over an image laid out on a `columns` x `rows` cell box, as cell rects relative to
/// its top-left cell. Only the pixels in covered cells change.
#[derive(Debug, PartialEq, Eq, Hash)]
struct BackdropMask {
    columns: u16,
    rows: u16,
    layers: Vec<(ratatui::layout::Rect, PixelEffect)>,
}

/// Backdrops beyond this many over one image are ignored; each one is a bit in a per-cell mask.
const MAX_BACKDROP_LAYERS: usize = 64;

/// The layers that will cover part of an image laid out over `area`, if any: passes still to come
/// in the layer the image draws in, then the backdrops of overlays above it.
fn backdrop_mask_for(area: Rect) -> Option<Arc<BackdropMask>> {
    if area.is_empty() {
        return None;
    }
    let (x0, y0) = (i32::from(area.x), i32::from(area.y));
    let (x1, y1) = (x0 + i32::from(area.w), y0 + i32::from(area.h));
    let mut layers = Vec::new();
    let mut add = |backdrop: &ImageBackdrop| {
        if layers.len() == MAX_BACKDROP_LAYERS {
            return;
        }
        let left = x0.max(i32::from(backdrop.rect.x));
        let top = y0.max(i32::from(backdrop.rect.y));
        let right = x1.min(i32::from(backdrop.rect.right()));
        let bottom = y1.min(i32::from(backdrop.rect.bottom()));
        if left < right && top < bottom {
            let covered = ratatui::layout::Rect::new(
                (left - x0) as u16,
                (top - y0) as u16,
                (right - left) as u16,
                (bottom - top) as u16,
            );
            layers.push((covered, backdrop.effect.clone()));
        }
    };
    for_each_pending_image_effect(&mut add);
    IMAGE_BACKDROPS.with(|slot| slot.borrow().iter().for_each(&mut add));
    (!layers.is_empty()).then(|| {
        Arc::new(BackdropMask {
            columns: area.w,
            rows: area.h,
            layers,
        })
    })
}

impl BackdropMask {
    /// A non-zero identity for cache and stream keys.
    fn key(&self) -> u64 {
        use std::hash::{Hash as _, Hasher as _};

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish().max(1)
    }

    /// `image` with the pixels under each covered cell recolored as the backdrop recolors that
    /// cell's background. Alpha is kept, unless `flatten` names the background a protocol without
    /// alpha composites onto: that composite is what the cell shows, so it is what has to dim.
    ///
    /// Pixels map to cells the way a terminal lays the image out: scaled to fit the box without
    /// changing shape, from the top-left corner, at `cell` pixels per cell.
    fn apply(
        &self,
        image: &image::DynamicImage,
        cell: (u32, u32),
        flatten: Option<(u8, u8, u8)>,
    ) -> image::DynamicImage {
        let (width, height) = (image.width(), image.height());
        let (columns, rows) = (u32::from(self.columns), u32::from(self.rows));
        if width == 0 || height == 0 || columns == 0 || rows == 0 {
            return image.clone();
        }
        let (cell_w, cell_h) = (cell.0.max(1), cell.1.max(1));
        let (fitted_w, fitted_h) =
            crate::capture::fitted_pixel_size((width, height), (columns * cell_w, rows * cell_h));
        let cell_of = |pixel: u32, source: u32, fitted: u32, cell: u32, cells: u32| {
            ((u64::from(pixel) * u64::from(fitted) / u64::from(source) / u64::from(cell)) as u32)
                .min(cells - 1)
        };
        let column_of: Vec<u32> = (0..width)
            .map(|x| cell_of(x, width, fitted_w.max(1), cell_w, columns))
            .collect();
        let row_of: Vec<u32> = (0..height)
            .map(|y| cell_of(y, height, fitted_h.max(1), cell_h, rows))
            .collect();

        let mut cell_layers = vec![0u64; (columns * rows) as usize];
        for (bit, (rect, _)) in self.layers.iter().enumerate() {
            for y in rect.top()..rect.bottom().min(self.rows) {
                for x in rect.left()..rect.right().min(self.columns) {
                    cell_layers[usize::from(y) * usize::from(self.columns) + usize::from(x)] |=
                        1 << bit;
                }
            }
        }

        let mut recolorer = Recolorer::new(self);
        // Pixels under the same layers come in runs at least a cell wide, so the layers are looked up
        // once per run and not per pixel.
        let runs_at = |y: u32| {
            let row = &cell_layers[(row_of[y as usize] * columns) as usize..][..columns as usize];
            column_of
                .chunk_by(|&left, &right| row[left as usize] == row[right as usize])
                .map(|run| (row[run[0] as usize], run.len()))
        };

        if let (image::DynamicImage::ImageRgb8(rgb), None) = (image, flatten) {
            let mut out = rgb.clone();
            for (y, mut row) in out.chunks_exact_mut(width as usize * 3).enumerate() {
                for (layers, len) in runs_at(y as u32) {
                    let (run, rest) = row.split_at_mut(len * 3);
                    row = rest;
                    recolorer.recolor_run::<3>(layers, run);
                }
            }
            return image::DynamicImage::ImageRgb8(out);
        }

        let mut out = image.to_rgba8();
        for (y, mut row) in out.chunks_exact_mut(width as usize * 4).enumerate() {
            for (layers, len) in runs_at(y as u32) {
                let (run, rest) = row.split_at_mut(len * 4);
                row = rest;
                if layers == 0 {
                    continue;
                }
                if let Some(background) = flatten {
                    flatten_run(run, background);
                }
                recolorer.recolor_run::<4>(layers, run);
            }
        }
        image::DynamicImage::ImageRgba8(out)
    }
}

/// Composite the RGBA pixels of `run` onto an opaque `background`.
fn flatten_run(run: &mut [u8], background: (u8, u8, u8)) {
    let (pixels, _) = run.as_chunks_mut::<4>();
    for pixel in pixels.iter_mut().filter(|pixel| pixel[3] < 255) {
        let alpha = u16::from(pixel[3]);
        let over = |channel: u8, under: u8| {
            ((u16::from(channel) * alpha + u16::from(under) * (255 - alpha) + 127) / 255) as u8
        };
        pixel[0] = over(pixel[0], background.0);
        pixel[1] = over(pixel[1], background.1);
        pixel[2] = over(pixel[2], background.2);
        pixel[3] = 255;
    }
}

/// Recolors pixels through the backdrop layers a cell is under, a combination at a time.
///
/// A full-screen frame is millions of pixels and [`BackdropBackgroundEffect::apply_rgb`] is color
/// arithmetic, so it runs a bounded number of times per combination. When every layer works channel
/// by channel, 256 runs fill exact per-channel tables. Otherwise the first [`Self::EXACT_BUDGET`]
/// distinct colors are computed exactly and kept, which covers screens, pages, and plots, whose
/// pictures must match the cells beside them. Past that, which only photographic pixels reach, a
/// new color is computed as its nearest one at [`Self::LEVELS`] levels per channel, at most two
/// levels away. `Elevate` jumps from lightening to dimming at a luminance threshold, so nothing that
/// interpolates between exact colors would do.
struct Recolorer<'a> {
    mask: &'a BackdropMask,
    mappings: Vec<(u64, Mapping)>,
    /// The index in `mappings` of the combination the previous pixel used.
    current: usize,
    /// Distinct colors computed exactly so far, across every combination.
    exact_len: usize,
}

enum Mapping {
    Tables(Box<[[u8; 256]; 3]>),
    Mixed {
        /// Open-addressed table of exactly computed colors, each `1 << 48 | rgb << 24 | out` and
        /// `0` when empty. It is never more than half full, so a color it holds stays for the frame.
        exact: Box<[u64]>,
        /// Once the exact budget is spent: exact colors of inputs rounded to
        /// [`Recolorer::LEVELS`] per channel, each `1 << 24 | out` and `0` until met.
        quantized: Option<Box<[u32]>>,
    },
}

fn pack_rgb(rgb: [u8; 3]) -> u64 {
    u64::from(rgb[0]) << 16 | u64::from(rgb[1]) << 8 | u64::from(rgb[2])
}

fn unpack_rgb(packed: u64) -> [u8; 3] {
    [(packed >> 16) as u8, (packed >> 8) as u8, packed as u8]
}

impl<'a> Recolorer<'a> {
    const EXACT_BUDGET: usize = 1 << 14;
    const EXACT_SLOTS: usize = Self::EXACT_BUDGET * 2;
    const LEVELS: usize = 64;

    fn new(mask: &'a BackdropMask) -> Self {
        Self {
            mask,
            mappings: Vec::new(),
            current: 0,
            exact_len: 0,
        }
    }

    fn apply_layers(&self, layers: u64, rgb: [u8; 3]) -> [u8; 3] {
        let mut color = (rgb[0], rgb[1], rgb[2]);
        for (bit, (_, effect)) in self.mask.layers.iter().enumerate() {
            if layers & (1 << bit) != 0 {
                color = effect.apply_rgb(color);
            }
        }
        [color.0, color.1, color.2]
    }

    fn mapping_index(&mut self, layers: u64) -> usize {
        if self
            .mappings
            .get(self.current)
            .is_some_and(|(seen, _)| *seen == layers)
        {
            return self.current;
        }
        self.current = match self.mappings.iter().position(|(seen, _)| *seen == layers) {
            Some(index) => index,
            None => {
                let per_channel = self
                    .mask
                    .layers
                    .iter()
                    .enumerate()
                    .all(|(bit, (_, effect))| layers & (1 << bit) == 0 || effect.is_per_channel());
                let mapping = if per_channel {
                    let mut tables = Box::new([[0u8; 256]; 3]);
                    for value in 0..=255u8 {
                        let out = self.apply_layers(layers, [value; 3]);
                        for (channel, table) in tables.iter_mut().enumerate() {
                            table[usize::from(value)] = out[channel];
                        }
                    }
                    Mapping::Tables(tables)
                } else {
                    Mapping::Mixed {
                        exact: vec![0; Self::EXACT_SLOTS].into_boxed_slice(),
                        quantized: None,
                    }
                };
                self.mappings.push((layers, mapping));
                self.mappings.len() - 1
            }
        };
        self.current
    }

    /// Recolor consecutive pixels of `CHANNELS` bytes that are all under `layers`, keeping alpha.
    fn recolor_run<const CHANNELS: usize>(&mut self, layers: u64, run: &mut [u8]) {
        if layers == 0 {
            return;
        }
        let index = self.mapping_index(layers);
        if let Mapping::Tables(tables) = &self.mappings[index].1 {
            let [red, green, blue] = &**tables;
            for pixel in run.as_chunks_mut::<CHANNELS>().0 {
                pixel[0] = red[usize::from(pixel[0])];
                pixel[1] = green[usize::from(pixel[1])];
                pixel[2] = blue[usize::from(pixel[2])];
            }
            return;
        }
        let mut last = None;
        for pixel in run.as_chunks_mut::<CHANNELS>().0 {
            let rgb = [pixel[0], pixel[1], pixel[2]];
            let out = match last {
                Some((seen, out)) if seen == rgb => out,
                _ => self.recolor(layers, rgb),
            };
            last = Some((rgb, out));
            pixel[..3].copy_from_slice(&out);
        }
    }

    fn recolor(&mut self, layers: u64, rgb: [u8; 3]) -> [u8; 3] {
        let index = self.mapping_index(layers);
        if let Mapping::Tables(tables) = &self.mappings[index].1 {
            return [
                tables[0][usize::from(rgb[0])],
                tables[1][usize::from(rgb[1])],
                tables[2][usize::from(rgb[2])],
            ];
        }

        let packed = pack_rgb(rgb);
        let Mapping::Mixed { exact, .. } = &self.mappings[index].1 else {
            unreachable!("handled above");
        };
        let mut slot =
            (packed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 49) as usize & (Self::EXACT_SLOTS - 1);
        while exact[slot] != 0 {
            if (exact[slot] >> 24) & 0xFF_FFFF == packed {
                return unpack_rgb(exact[slot]);
            }
            slot = (slot + 1) & (Self::EXACT_SLOTS - 1);
        }

        let exact_slot = (self.exact_len < Self::EXACT_BUDGET).then_some(slot);
        let step = 256 / Self::LEVELS;
        let center = |value: u8| (usize::from(value) / step * step + step / 2) as u8;
        let level = |value: u8| usize::from(value) / step;
        let cell = (level(rgb[0]) * Self::LEVELS + level(rgb[1])) * Self::LEVELS + level(rgb[2]);
        if exact_slot.is_none()
            && let Mapping::Mixed {
                quantized: Some(quantized),
                ..
            } = &self.mappings[index].1
            && quantized[cell] != 0
        {
            return unpack_rgb(u64::from(quantized[cell]));
        }

        let input = match exact_slot {
            Some(_) => rgb,
            None => [center(rgb[0]), center(rgb[1]), center(rgb[2])],
        };
        let out = self.apply_layers(layers, input);
        let Mapping::Mixed { exact, quantized } = &mut self.mappings[index].1 else {
            unreachable!("handled above");
        };
        match exact_slot {
            Some(slot) => {
                exact[slot] = 1 << 48 | packed << 24 | pack_rgb(out);
                self.exact_len += 1;
            }
            None => {
                quantized.get_or_insert_with(|| vec![0; Self::LEVELS.pow(3)].into_boxed_slice())
                    [cell] = 1 << 24 | pack_rgb(out) as u32;
            }
        }
        out
    }
}

/// The mark stamped over the cells a captured image covers: `U+FFFF`, then the image's index as two
/// zero-width variation selectors.
///
/// A frame capture cannot hand pixels to a host terminal, so [`draw_encoded_image`] records them and
/// marks their cells instead. Whatever is drawn later replaces the mark - an overlay, a border, a
/// pane above - which is how the capture learns which cells still show the image, exactly as the
/// host's placeholder cells would.
///
/// A mark must never be something a widget can draw, or text drawn over an image would read as the
/// image still showing. Private-use code points are icons (Nerd Font keeps its Material Design set in
/// plane 15, and Kitty's placeholder is U+10EEEE), so the mark leads with a Unicode noncharacter,
/// which no text may contain. The variation selectors after it are zero width, so the whole mark is
/// one grapheme one cell wide, and a buffer diff treats it like any narrow symbol.
#[cfg(feature = "terminal-images")]
const CAPTURE_MARK_LEAD: char = '\u{FFFF}';

/// The first of the 240 variation selectors (U+E0100-U+E01EF) a mark's index is written in.
#[cfg(feature = "terminal-images")]
const CAPTURE_MARK_DIGIT: u32 = 0xE0100;

/// How many values one index digit holds.
#[cfg(feature = "terminal-images")]
const CAPTURE_MARK_BASE: usize = 240;

/// How many images one capture can mark.
#[cfg(feature = "terminal-images")]
pub(crate) const CAPTURE_IMAGE_LIMIT: usize = CAPTURE_MARK_BASE * CAPTURE_MARK_BASE;

/// The mark for the image at `index`, which must be below [`CAPTURE_IMAGE_LIMIT`].
#[cfg(feature = "terminal-images")]
pub(crate) fn capture_image_mark(index: usize) -> String {
    debug_assert!(index < CAPTURE_IMAGE_LIMIT);
    let digit = |value: usize| {
        char::from_u32(CAPTURE_MARK_DIGIT + value as u32).expect("a variation selector")
    };
    [
        CAPTURE_MARK_LEAD,
        digit(index / CAPTURE_MARK_BASE),
        digit(index % CAPTURE_MARK_BASE),
    ]
    .into_iter()
    .collect()
}

/// The image index `symbol` marks, if it is a mark.
#[cfg(feature = "terminal-images")]
pub(crate) fn capture_image_mark_index(symbol: &str) -> Option<usize> {
    let mut chars = symbol.chars();
    let digit = |ch: char| {
        u32::from(ch)
            .checked_sub(CAPTURE_MARK_DIGIT)
            .map(|value| value as usize)
            .filter(|&value| value < CAPTURE_MARK_BASE)
    };
    if chars.next()? != CAPTURE_MARK_LEAD {
        return None;
    }
    let high = digit(chars.next()?)?;
    let low = digit(chars.next()?)?;
    chars
        .next()
        .is_none()
        .then_some(high * CAPTURE_MARK_BASE + low)
}

/// One image [`draw_encoded_image`] drew during a frame capture: the cells it covers, and the
/// pixels scaled into them.
#[cfg(feature = "terminal-images")]
pub(crate) struct CaptureImageDraw {
    pub(crate) area: ratatui::layout::Rect,
    pub(crate) pixels: Arc<image::DynamicImage>,
    pub(crate) z_index: i32,
    pub(crate) symbols: Vec<String>,
    /// Earlier image markers retained beneath partially transparent cells, indexed in `area`.
    pub(crate) underlays: Vec<Option<usize>>,
}

/// Run `render` with image draws recorded for a frame capture instead of encoded for the host.
#[cfg(feature = "terminal-images")]
pub(crate) fn record_capture_images<R>(render: impl FnOnce() -> R) -> (R, Vec<CaptureImageDraw>) {
    struct Restore(Option<Option<Vec<CaptureImageDraw>>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(previous) = self.0.take() {
                CAPTURE_IMAGES.with(|slot| *slot.borrow_mut() = previous);
            }
        }
    }

    let mut restore = Restore(Some(
        CAPTURE_IMAGES.with(|slot| slot.replace(Some(Vec::new()))),
    ));
    let result = render();
    let previous = restore.0.take().unwrap_or_default();
    let drawn = CAPTURE_IMAGES
        .with(|slot| slot.replace(previous))
        .unwrap_or_default();
    (result, drawn)
}

/// Whether a frame capture is recording image draws on this thread.
#[cfg(feature = "terminal-images")]
fn capturing_images() -> bool {
    CAPTURE_IMAGES.with(|slot| slot.borrow().is_some())
}

/// Record an image for the frame capture in progress and mark the cells it covers.
#[cfg(feature = "terminal-images")]
fn record_capture_image(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    pixels: Arc<image::DynamicImage>,
    z_index: i32,
) {
    let index = CAPTURE_IMAGES.with(|slot| {
        let mut slot = slot.borrow_mut();
        let drawn = slot.as_mut().expect("checked above");
        (drawn.len() < CAPTURE_IMAGE_LIMIT).then(|| {
            drawn.push(CaptureImageDraw {
                area,
                pixels: Arc::clone(&pixels),
                underlays: Vec::new(),
                z_index,
                symbols: Vec::new(),
            });
            drawn.len() - 1
        })
    });
    let Some(index) = index else {
        return;
    };
    let marker = capture_image_mark(index);
    let mut underlays = vec![None; usize::from(area.width) * usize::from(area.height)];
    let mut symbols = vec![String::new(); underlays.len()];
    let buffer = f.buffer_mut();
    let visible = area.intersection(buffer.area);
    let mut holes = IMAGE_OCCLUSIONS.with(|slot| slot.borrow().clone());
    holes.extend(super::image_effects::pending_image_occlusions());
    for y in visible.top()..visible.bottom() {
        for x in uncovered_x_spans(visible.left(), visible.right(), y, &holes)
            .into_iter()
            .flat_map(|(left, right)| left..right)
        {
            if capture_cell_shows_image(buffer, (x, y), area, &pixels, z_index) {
                let offset =
                    usize::from(y - area.y) * usize::from(area.width) + usize::from(x - area.x);
                symbols[offset] = capture_underlying_symbol(&buffer[(x, y)], x, y);
                if !crate::widgets::image_cell_is_opaque(
                    &pixels,
                    (area.width, area.height),
                    (x - area.x, y - area.y),
                ) {
                    underlays[offset] = capture_image_mark_index(buffer[(x, y)].symbol())
                        .filter(|previous| *previous < index);
                }
                buffer[(x, y)].set_symbol(&marker);
            }
        }
    }
    CAPTURE_IMAGES.with(|slot| {
        let mut slot = slot.borrow_mut();
        let draw = &mut slot.as_mut().expect("capture active")[index];
        draw.underlays = underlays;
        draw.symbols = symbols;
    });
}

#[cfg(feature = "terminal-images")]
fn capture_underlying_symbol(cell: &ratatui::buffer::Cell, x: u16, y: u16) -> String {
    CAPTURE_IMAGES.with(|slot| {
        let slot = slot.borrow();
        let previous =
            capture_image_mark_index(cell.symbol()).and_then(|index| slot.as_ref()?.get(index));
        previous
            .and_then(|draw| {
                let col = x.checked_sub(draw.area.x)?;
                let row = y.checked_sub(draw.area.y)?;
                if col >= draw.area.width || row >= draw.area.height {
                    return None;
                }
                draw.symbols
                    .get(usize::from(row) * usize::from(draw.area.width) + usize::from(col))
            })
            .cloned()
            .unwrap_or_else(|| cell.symbol().to_owned())
    })
}

#[cfg(feature = "terminal-images")]
fn capture_cell_shows_image(
    buffer: &ratatui::buffer::Buffer,
    (x, y): (u16, u16),
    area: ratatui::layout::Rect,
    pixels: &image::DynamicImage,
    z_index: i32,
) -> bool {
    let cell = &buffer[(x, y)];
    let has_background = cell.bg != ratatui::style::Color::Reset
        || cell.modifier.contains(ratatui::style::Modifier::REVERSED);
    crate::widgets::image_covers_cell(z_index, has_background)
        && crate::widgets::image_cell_has_pixels(
            pixels,
            (area.width, area.height),
            (x - area.x, y - area.y),
        )
}

/// Remember which cells a Kitty placeholder row must not cover this frame.
///
/// A placeholder row is written from its first cell as one escape sequence that walks the cursor
/// across the whole width. A later overlay or Canvas layer is painted into the buffer afterwards,
/// but unchanged cells are not re-emitted, so a new native frame can show through it on the host.
/// Subtracting the rects from the walk is what stops that; [`CellDiffOption::AlwaysUpdate`] on the
/// same cells is the belt in case a walk still races them.
#[cfg(feature = "terminal-images")]
pub(crate) fn set_image_occlusions(rects: Vec<ratatui::layout::Rect>) {
    IMAGE_OCCLUSIONS.with(|slot| *slot.borrow_mut() = rects);
    PAINTED_IMAGE_OCCLUSIONS.with(|slot| slot.borrow_mut().clear());
    IMAGE_PLACEHOLDERS_PAINTED.set(false);
}

/// Swap the active holes mid-frame, keeping what earlier layers already painted.
///
/// Each overlay walks around only the overlays above it, never its own rectangle, so the list
/// changes per layer while the painted bookkeeping covers the whole frame.
#[cfg(feature = "terminal-images")]
pub(crate) fn replace_image_occlusions(rects: Vec<ratatui::layout::Rect>) {
    IMAGE_OCCLUSIONS.with(|slot| *slot.borrow_mut() = rects);
}

/// Add holes for one image-owning subtree, restoring the frame-wide list on drop.
///
/// Floating terminal panes are ordinary Canvas layers rather than root-portal overlays. A lower
/// pane must walk around the panes above it, while the upper pane must still draw inside its own
/// rectangle, so those holes only apply while the lower terminal node is rendered.
#[cfg(feature = "terminal-images")]
pub(crate) fn push_image_occlusions(
    rects: impl IntoIterator<Item = ratatui::layout::Rect>,
) -> ImageOcclusionScope {
    let original_len = IMAGE_OCCLUSIONS.with(|slot| {
        let mut active = slot.borrow_mut();
        let original_len = active.len();
        active.extend(rects);
        original_len
    });
    ImageOcclusionScope(original_len)
}

/// Restores the active occlusion list even if a widget renderer panics.
#[cfg(feature = "terminal-images")]
pub(crate) struct ImageOcclusionScope(usize);

#[cfg(feature = "terminal-images")]
impl Drop for ImageOcclusionScope {
    fn drop(&mut self) {
        IMAGE_OCCLUSIONS.with(|slot| slot.borrow_mut().truncate(self.0));
    }
}

/// Drop the frame's occlusion list. [`set_image_occlusions`] installs the next one.
#[cfg(feature = "terminal-images")]
pub(crate) fn clear_image_occlusions() {
    IMAGE_OCCLUSIONS.with(|slot| slot.borrow_mut().clear());
    PAINTED_IMAGE_OCCLUSIONS.with(|slot| slot.borrow_mut().clear());
    IMAGE_PLACEHOLDERS_PAINTED.set(false);
}

/// Whether this frame wrote Kitty placeholders, so overlay cells must be forced through the diff.
#[cfg(feature = "terminal-images")]
pub(crate) fn image_placeholders_painted() -> bool {
    IMAGE_PLACEHOLDERS_PAINTED.get()
}

/// Holes used by a placeholder walk that actually painted this frame.
#[cfg(feature = "terminal-images")]
pub(crate) fn painted_image_occlusions() -> Vec<ratatui::layout::Rect> {
    PAINTED_IMAGE_OCCLUSIONS.with(|slot| slot.borrow().clone())
}

/// Whether every cell of `area` is covered by this frame's occlusions.
///
/// Worth asking before a placement is decoded rather than after: the walk that discovers it has no
/// visible span to write is the *last* step, by which point the frame has already been read out of
/// the child's file, decoded, encoded and copied into shared memory - a full pipeline for a picture
/// that goes nowhere. A pane entirely under DevTools, an overlay, or a later terminal layer costs
/// nothing now.
#[cfg(feature = "terminal-images")]
pub(crate) fn image_area_fully_occluded(area: ratatui::layout::Rect) -> bool {
    if area.width == 0 || area.height == 0 {
        return false;
    }
    IMAGE_OCCLUSIONS.with(|slot| {
        let mut holes = slot.borrow().clone();
        holes.extend(super::image_effects::pending_image_occlusions());
        if holes.is_empty() {
            return false;
        }
        let right = area.x.saturating_add(area.width);
        (area.y..area.y.saturating_add(area.height))
            .all(|y| uncovered_x_spans(area.x, right, y, &holes).is_empty())
    })
}

/// Columns of `y` in `[x0, x1)` that no occlusion covers, as half-open spans.
#[cfg(feature = "terminal-images")]
fn uncovered_x_spans(x0: u16, x1: u16, y: u16, holes: &[ratatui::layout::Rect]) -> Vec<(u16, u16)> {
    if x0 >= x1 {
        return Vec::new();
    }
    let mut cuts: Vec<(u16, u16)> = holes
        .iter()
        .filter_map(|hole| {
            if y < hole.y || y >= hole.y.saturating_add(hole.height) {
                return None;
            }
            let left = hole.x.max(x0);
            let right = hole.x.saturating_add(hole.width).min(x1);
            (left < right).then_some((left, right))
        })
        .collect();
    if cuts.is_empty() {
        return vec![(x0, x1)];
    }
    cuts.sort_unstable();
    let mut spans = Vec::new();
    let mut cursor = x0;
    for (left, right) in cuts {
        if cursor < left {
            spans.push((cursor, left));
        }
        cursor = cursor.max(right);
    }
    if cursor < x1 {
        spans.push((cursor, x1));
    }
    spans
}

enum EncodedProtocol {
    Ratatui {
        protocol: Protocol,
        transmission_pending: AtomicBool,
    },
    #[cfg(feature = "terminal-images")]
    CompressedKitty(CompressedKitty),
}

impl EncodedProtocol {
    fn ratatui(protocol: Protocol, resolved_protocol: ImageProtocol) -> Self {
        Self::Ratatui {
            protocol,
            transmission_pending: AtomicBool::new(matches!(
                resolved_protocol,
                ImageProtocol::Kitty
            )),
        }
    }

    fn render(&self, f: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect) {
        match self {
            Self::Ratatui {
                protocol,
                transmission_pending,
            } => {
                f.render_widget(RatatuiImageWidget::new(protocol), area);
                transmission_pending.store(false, Ordering::Release);
            }
            #[cfg(feature = "terminal-images")]
            Self::CompressedKitty(protocol) => protocol.render(f, area),
        }
    }

    /// Draw the part of a full-size encode inside `clip`, when the protocol can do that without
    /// re-encoding. Returns `false` when it cannot, and nothing was drawn.
    fn render_clipped(&self, f: &mut ratatui::Frame<'_>, image_rect: Rect, clip: Rect) -> bool {
        match self {
            Self::Ratatui { .. } => {
                let _ = (f, image_rect, clip);
                false
            }
            #[cfg(feature = "terminal-images")]
            Self::CompressedKitty(protocol) => {
                protocol.render_clipped(
                    f,
                    (i32::from(image_rect.x), i32::from(image_rect.y)),
                    to_ratatui_rect(clip),
                );
                true
            }
        }
    }

    fn transmission_pending(&self) -> bool {
        match self {
            Self::Ratatui {
                transmission_pending,
                ..
            } => transmission_pending.load(Ordering::Acquire),
            #[cfg(feature = "terminal-images")]
            Self::CompressedKitty(protocol) => protocol.transmission_pending(),
        }
    }

    fn retained_estimated_bytes(&self, encoded_estimate: usize) -> usize {
        #[cfg(feature = "terminal-images")]
        if let Self::CompressedKitty(protocol) = self
            && !protocol.transmission_pending()
        {
            return encoded_estimate.min(4 * 1024);
        }

        encoded_estimate
    }
}

/// A later ordinary widget can overwrite individual anchors. Batched rows would leave Skip
/// cells, or an ordinary placement anchored outside the widget, covering its middle instead.
///
/// Everywhere else a row stays one span: a placement per cell of a large pane is a megabyte of
/// commands per frame, and more placements than the host can draw at the frame's rate.
#[cfg(feature = "terminal-images")]
fn terminal_image_cell_spans(spans: Vec<(u16, u16)>, y: u16) -> Vec<(u16, u16)> {
    let mut split = Vec::with_capacity(spans.len());
    for (left, right) in spans {
        let mut start = left;
        for (from, to) in native_patches::uncertain_x_spans((left, right), y) {
            if start < from {
                split.push((start, from));
            }
            split.extend((from..to).map(|x| (x, x + 1)));
            start = to;
        }
        if start < right {
            split.push((start, right));
        }
    }
    split
}

#[cfg(feature = "terminal-images")]
fn record_painted_image_holes(area: ratatui::layout::Rect, holes: Vec<ratatui::layout::Rect>) {
    PAINTED_IMAGE_OCCLUSIONS.with(|slot| {
        let mut painted = slot.borrow_mut();
        for hole in holes {
            let intersection = area.intersection(hole);
            if intersection.width > 0 && intersection.height > 0 && !painted.contains(&intersection)
            {
                painted.push(intersection);
            }
        }
    });
}

#[cfg(feature = "terminal-images")]
struct PlaceholderSpan {
    anchor: (u16, u16),
    source: (u16, u16),
    width: u16,
}

#[cfg(feature = "terminal-images")]
struct CompressedKitty {
    id: u32,
    z_index: i32,
    pixels: (u32, u32),
    upload: Arc<KittyUpload>,
    id_color: String,
    id_extra: u16,
    size: ratatui::layout::Size,
}

#[cfg(feature = "terminal-images")]
impl CompressedKitty {
    fn new(
        image: &image::DynamicImage,
        size: ratatui::layout::Size,
        id: u32,
        z_index: i32,
    ) -> Option<Self> {
        Self::encode_pixels(image, size, id, z_index, usize::MAX)
    }

    fn new_native(
        image: &image::DynamicImage,
        size: ratatui::layout::Size,
        id: u32,
    ) -> Option<Self> {
        // Native sources are prepared on the UI thread. Large inline uploads stay on the
        // existing asynchronous path when named transports are unavailable or full.
        Self::encode_pixels(image, size, id, 0, 128 * 1024)
    }

    fn encode_pixels(
        image: &image::DynamicImage,
        size: ratatui::layout::Size,
        id: u32,
        z_index: i32,
        inline_limit: usize,
    ) -> Option<Self> {
        let width = image.width();
        let height = image.height();
        let converted;
        let (pixels, format) = match image {
            image::DynamicImage::ImageRgb8(rgb) => (rgb.as_raw().as_slice(), 24),
            image::DynamicImage::ImageRgba8(rgba) => (rgba.as_raw().as_slice(), 32),
            _ => {
                converted = image.to_rgba8();
                (converted.as_raw().as_slice(), 32)
            }
        };
        let (transmit, shared) = match shared_frame(pixels) {
            // Naming the pixels: no deflate, no base64 of megabytes, no chunked write, and the
            // terminal reads them straight out of memory.
            Some(frame) => (
                kitty_transmit_shared_memory_at_z(
                    frame.name(),
                    frame.medium(),
                    width,
                    height,
                    format,
                    id,
                    size,
                    z_index,
                ),
                Some(frame),
            ),
            None => {
                let compressed = compressed_kitty_payload(pixels, inline_limit)?;
                (
                    kitty_transmit_compressed_format(
                        &compressed,
                        width,
                        height,
                        format,
                        id,
                        size,
                        z_index,
                    ),
                    None,
                )
            }
        };
        let [id_extra, id_r, id_g, id_b] = id.to_be_bytes();

        Some(Self {
            id,
            z_index,
            pixels: (width, height),
            upload: Arc::new(KittyUpload {
                cache_key: OnceLock::new(),
                native_lease: OnceLock::new(),
                transmit: Mutex::new(Some(transmit)),
                attempted: AtomicBool::new(false),
                reused: AtomicBool::new(false),
                shared: Mutex::new(shared),
                file: Mutex::new(None),
                placeholder_prefix: format!("\x1b[s\x1b[38;2;{id_r};{id_g};{id_b}m\u{10EEEE}"),
                id_extra: crate::widgets::kitty_diacritic(u16::from(id_extra)),
            }),
            id_color: format!("\x1b[38;2;{id_r};{id_g};{id_b}m"),
            id_extra: u16::from(id_extra),
            size,
        })
    }

    fn from_file(
        input: &crate::backend::ratatui_backend::file_frame::FilePixels,
        dimensions: (u32, u32),
        size: ratatui::layout::Size,
        id: u32,
        z_index: i32,
    ) -> Option<Self> {
        let file = input.host_link().ok()?;
        let name = file.path().to_str()?;
        let mut transmit = format!(
            "\x1b_Gq=2,i={id},a=T,U=1,f={},t=t,s={},v={},c={},r={},z={z_index};",
            input.format, dimensions.0, dimensions.1, size.width, size.height,
        );
        BASE64.encode_string(name, &mut transmit);
        transmit.push_str("\x1b\\");
        let [id_extra, id_r, id_g, id_b] = id.to_be_bytes();
        Some(Self {
            id,
            z_index,
            pixels: dimensions,
            upload: Arc::new(KittyUpload {
                cache_key: OnceLock::new(),
                native_lease: OnceLock::new(),
                transmit: Mutex::new(Some(transmit)),
                attempted: AtomicBool::new(false),
                reused: AtomicBool::new(false),
                shared: Mutex::new(None),
                file: Mutex::new(Some(file)),
                placeholder_prefix: format!("\x1b[s\x1b[38;2;{id_r};{id_g};{id_b}m\u{10EEEE}"),
                id_extra: crate::widgets::kitty_diacritic(u16::from(id_extra)),
            }),
            id_color: format!("\x1b[38;2;{id_r};{id_g};{id_b}m"),
            id_extra: u16::from(id_extra),
            size,
        })
    }

    fn render(&self, f: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect) {
        self.render_clipped(f, (i32::from(area.x), i32::from(area.y)), area);
    }

    /// Draw the placeholder cells of the image placed at `origin` that fall inside `clip`. Every
    /// placeholder names its own image row and column, so the host shows exactly the visible part
    /// of the one transmitted image, with nothing to re-encode as it scrolls. `origin` may lie
    /// above or left of the screen.
    fn render_clipped(
        &self,
        f: &mut ratatui::Frame<'_>,
        origin: (i32, i32),
        clip: ratatui::layout::Rect,
    ) {
        let (origin_x, origin_y) = origin;
        let row_start = origin_x.max(i32::from(clip.x));
        let row_end = (origin_x + i32::from(self.size.width)).min(i32::from(clip.right()));
        if row_start >= row_end {
            return;
        }
        let (row_start, row_end) = (row_start as u16, row_end as u16);
        let height = self.size.height.min(297);
        let mut transmit = self.pending_transmission();
        let mut symbol = String::new();
        let mut holes = IMAGE_OCCLUSIONS.with(|slot| slot.borrow().clone());
        holes.extend(super::image_effects::pending_image_occlusions());
        let mut painted_placeholders = false;
        let area = ratatui::layout::Rect::new(
            row_start,
            origin_y.max(i32::from(clip.y)) as u16,
            row_end - row_start,
            (origin_y + i32::from(height))
                .min(i32::from(clip.bottom()))
                .saturating_sub(origin_y.max(i32::from(clip.y)))
                .max(0) as u16,
        );

        for y in 0..height {
            let row_y = origin_y + i32::from(y);
            if row_y < i32::from(clip.y) || row_y >= i32::from(clip.bottom()) {
                continue;
            }
            let row_y = row_y as u16;
            let spans = terminal_image_cell_spans(
                uncovered_x_spans(row_start, row_end, row_y, &holes),
                row_y,
            );
            for &(start, end) in &spans {
                let span = PlaceholderSpan {
                    anchor: (start, row_y),
                    source: ((i32::from(start) - origin_x) as u16, y),
                    width: end.saturating_sub(start),
                };
                painted_placeholders |=
                    self.paint_placeholder_span(f, span, &mut transmit, &mut symbol);
            }
        }
        if painted_placeholders {
            record_painted_image_holes(area, holes);
        }
    }

    fn paint_placeholder_span(
        &self,
        f: &mut ratatui::Frame<'_>,
        span: PlaceholderSpan,
        transmit: &mut Option<String>,
        symbol: &mut String,
    ) -> bool {
        const UNIT_WIDTH: CellDiffOption =
            CellDiffOption::ForcedWidth(NonZeroU16::new(1).expect("one is non-zero"));
        if span.width == 0 {
            return false;
        }
        // One walk per span, from that span's first cell. A gap in the *same* cell's
        // sequence is invisible to the host: placeholders are a consecutive run, and
        // jumping the cursor mid-walk never starts a second one, which left everything
        // to the right of a modal black.
        symbol.clear();
        if let Some(sequence) = transmit.take() {
            symbol.push_str(&sequence);
        }
        let right = span.width.saturating_sub(1);
        let _ = write!(
            symbol,
            "\x1b[s{}\u{10EEEE}{}{}{}",
            self.id_color,
            crate::widgets::kitty_diacritic(span.source.1),
            crate::widgets::kitty_diacritic(span.source.0),
            crate::widgets::kitty_diacritic(self.id_extra),
        );
        for _ in 1..span.width {
            symbol.push(crate::widgets::KITTY_PLACEHOLDER);
        }
        let _ = write!(symbol, "\x1b[u\x1b[{right}C");

        for x in span.anchor.0.saturating_add(1)..span.anchor.0.saturating_add(span.width) {
            if let Some(cell) = f.buffer_mut().cell_mut((x, span.anchor.1)) {
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
        if let Some(cell) = f.buffer_mut().cell_mut(span.anchor) {
            cell.set_symbol(symbol).set_diff_option(UNIT_WIDTH);
        }
        IMAGE_PLACEHOLDERS_PAINTED.set(true);
        true
    }

    // Ordinary placements leave text cells intact and allow several exact z planes per cell.
    fn render_placed(
        &self,
        f: &mut ratatui::Frame<'_>,
        origin: (i32, i32),
        clip: ratatui::layout::Rect,
    ) {
        let whole = PlacedRegion {
            crop: crate::widgets::TerminalImageCrop {
                x: 0,
                y: 0,
                width: self.pixels.0,
                height: self.pixels.1,
            },
            cells: (self.size.width, self.size.height),
        };
        self.render_placed_region(f, origin, clip, whole);
    }

    /// Place one crop of these pixels over `region.cells`, whose top-left cell is `origin`. The host
    /// stretches each row's crop to its cells, so several crops share this one upload.
    fn render_placed_region(
        &self,
        f: &mut ratatui::Frame<'_>,
        origin: (i32, i32),
        clip: ratatui::layout::Rect,
        region: PlacedRegion,
    ) {
        if region.cells.0 == 0 || region.cells.1 == 0 {
            return;
        }
        let mut holes = IMAGE_OCCLUSIONS.with(|slot| slot.borrow().clone());
        holes.extend(super::image_effects::pending_image_occlusions());
        let mut transmit = self.pending_transmission();
        for y in clip.y..clip.bottom() {
            for (left, right) in
                terminal_image_cell_spans(uncovered_x_spans(clip.x, clip.right(), y, &holes), y)
            {
                self.place_row(f, origin, (left, right, y), region, &mut transmit);
            }
        }
    }

    fn place_row(
        &self,
        f: &mut ratatui::Frame<'_>,
        origin: (i32, i32),
        span: (u16, u16, u16),
        region: PlacedRegion,
        transmit: &mut Option<String>,
    ) {
        let (left, _, y) = span;
        if f.buffer_mut().cell_mut((left, y)).is_none() {
            return;
        }
        let placement = composed_scene::RowGeometry {
            image: self.id,
            origin,
            crop: region.crop,
            cells: region.cells,
            z: self.z_index,
            span,
        }
        .placement(Arc::clone(&self.upload));
        self.stage_placement(f, placement, transmit);
    }

    fn stage_placement(
        &self,
        f: &mut ratatui::Frame<'_>,
        placement: KittyPlacement,
        transmit: &mut Option<String>,
    ) {
        let anchor = placement.anchor;
        let command = placement.command.clone();
        PENDING_KITTY_PLACEMENTS.with(|pending| {
            pending
                .borrow_mut()
                .entry(anchor)
                .or_default()
                .push(placement);
        });
        let Some(cell) = f.buffer_mut().cell_mut(anchor) else {
            return;
        };
        let symbol = format!(
            "{}\x1b[s{command}\x1b[u{}",
            transmit.take().unwrap_or_default(),
            cell.symbol()
        );
        let width = match cell.diff_option {
            CellDiffOption::ForcedWidth(width) => width,
            _ => {
                NonZeroU16::new(unicode_width::UnicodeWidthStr::width(cell.symbol()).max(1) as u16)
                    .expect("positive cell width")
            }
        };
        cell.set_symbol(&symbol)
            .set_diff_option(CellDiffOption::ForcedWidth(width));
    }

    fn transmission_pending(&self) -> bool {
        self.upload
            .transmit
            .lock()
            .is_ok_and(|sequence| sequence.is_some())
    }

    fn pending_transmission(&self) -> Option<String> {
        let sequence = self.upload.transmit.lock().ok()?.clone()?;
        PENDING_KITTY_UPLOADS.with(|pending| {
            let mut pending = pending.borrow_mut();
            if !pending.iter().any(|entry| Arc::ptr_eq(entry, &self.upload)) {
                pending.push(Arc::clone(&self.upload));
            }
        });
        Some(sequence)
    }
}

#[cfg(feature = "terminal-images")]
fn compressed_kitty_payload(pixels: &[u8], limit: usize) -> Option<Vec<u8>> {
    if pixels.len() > limit {
        return None;
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(pixels).ok()?;
    encoder.finish().ok()
}

/// An encode stays pending until its escape survives clipping/effects and the native backend
/// confirms a flush without failed or discarded output. Offscreen paints cannot consume it.
#[cfg(feature = "terminal-images")]
pub(crate) struct KittyUpload {
    cache_key: OnceLock<(u32, RenderCacheKey)>,
    native_lease: OnceLock<native_patches::NativeImageOwnership>,
    transmit: Mutex<Option<String>>,
    attempted: AtomicBool,
    reused: AtomicBool,
    placeholder_prefix: String,
    id_extra: char,
    shared: Mutex<Option<SharedFrame>>,
    file: Mutex<Option<crate::backend::ratatui_backend::file_frame::HostFile>>,
}

/// The part of an encoded image a placement shows, and the cells it is stretched over.
#[cfg(feature = "terminal-images")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedRegion {
    pub(crate) crop: crate::widgets::TerminalImageCrop,
    pub(crate) cells: (u16, u16),
}

#[cfg(feature = "terminal-images")]
#[derive(Clone)]
struct KittyPlacement {
    geometry: Option<composed_scene::RowGeometry>,
    anchor: (u16, u16),
    command: String,
    delete: String,
    upload: Arc<KittyUpload>,
}

#[cfg(feature = "terminal-images")]
thread_local! {
    static PENDING_KITTY_UPLOADS: RefCell<Vec<Arc<KittyUpload>>> = const { RefCell::new(Vec::new()) };
    // Match only commands staged at the outgoing cell, rather than scanning every placement
    // for every image cell. Real browser scenes can have hundreds of retained patch rows.
    static PENDING_KITTY_PLACEMENTS: RefCell<HashMap<(u16, u16), Vec<KittyPlacement>>> = RefCell::default();
    static NEXT_KITTY_PLACEMENT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "terminal-images")]
impl KittyUpload {
    fn attempt_native_sequence(&self) -> std::io::Result<Option<String>> {
        // Native scenes own ordinary placements. Upload only source data; the scene
        // reconciler refreshes its persistent placements after a source replacement.
        Ok(self
            .attempt_sequence()?
            .map(|sequence| sequence.replacen(",a=T,U=1,", ",a=t,", 1)))
    }

    fn attempt_sequence(&self) -> std::io::Result<Option<String>> {
        let sequence = self
            .transmit
            .lock()
            .map_err(|_| std::io::Error::other("upload lock poisoned"))?;
        let Some(template) = sequence.as_ref() else {
            return Ok(None);
        };
        if !self.attempted.swap(true, Ordering::Relaxed) {
            return Ok(Some(template.clone()));
        }
        let mut shared = self
            .shared
            .lock()
            .map_err(|_| std::io::Error::other("upload lock poisoned"))?;
        let mut file = self
            .file
            .lock()
            .map_err(|_| std::io::Error::other("upload lock poisoned"))?;
        let name = if let Some(frame) = shared.as_mut() {
            frame.renew()?;
            Some(frame.name().to_owned())
        } else if let Some(file) = file.as_mut() {
            file.renew()?;
            Some(
                file.path()
                    .to_str()
                    .ok_or_else(|| std::io::Error::other("invalid upload path"))?
                    .to_owned(),
            )
        } else {
            None
        };
        let Some(name) = name else {
            return Ok(Some(template.clone()));
        };
        let header = template
            .split_once(';')
            .ok_or_else(|| std::io::Error::other("invalid upload escape"))?
            .0;
        Ok(Some(format!("{header};{}\x1b\\", BASE64.encode(name))))
    }

    pub(crate) fn handed_over(&self) {
        let consumed = self
            .transmit
            .lock()
            .is_ok_and(|mut sequence| sequence.take().is_some());
        if !consumed {
            return;
        }
        let reused = self.reused.load(Ordering::Relaxed);
        finish_upload_resource(&self.shared, reused, SharedFrame::handed_over);
        finish_upload_resource(
            &self.file,
            reused,
            crate::backend::ratatui_backend::file_frame::HostFile::handed_over,
        );
        PENDING_KITTY_UPLOADS.with(|pending| {
            pending
                .borrow_mut()
                .retain(|upload| !std::ptr::eq(Arc::as_ptr(upload), self));
        });
    }

    fn starts_symbol(&self, symbol: &str) -> bool {
        self.transmit.lock().is_ok_and(|sequence| {
            sequence
                .as_ref()
                .is_some_and(|sequence| symbol.starts_with(sequence))
        })
    }
}

#[cfg(feature = "terminal-images")]
fn finish_upload_resource<T>(
    slot: &Mutex<Option<T>>,
    reused: bool,
    hand_over: impl FnOnce(&mut T),
) {
    let Ok(mut resource) = slot.lock() else {
        return;
    };
    if reused {
        // The host already has these pixels. No reader knows this new resource's name.
        resource.take();
    } else if let Some(resource) = resource.as_mut() {
        hand_over(resource);
    }
}

#[cfg(feature = "terminal-images")]
impl Drop for KittyUpload {
    fn drop(&mut self) {
        let pending = self
            .transmit
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.attempted.load(Ordering::Relaxed)
            && pending.is_some()
            && let Some(frame) = self
                .shared
                .get_mut()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_mut()
        {
            frame.abandon_attempt();
        }
    }
}

#[cfg(feature = "terminal-images")]
pub(crate) fn begin_partial_image_scene(regions: &[Rect]) {
    if !capturing_images() {
        native_scene::begin(false);
        composed_scene::begin_partial_frame(regions);
    }
}

/// Keep this frame's uploads alive through cache eviction, but release discarded paints on the
/// next frame. Captures must not clear uploads staged by an outer live paint.
#[cfg(feature = "terminal-images")]
pub(crate) fn begin_kitty_frame() {
    if !capturing_images() {
        native_scene::begin(true);
        composed_scene::begin_frame();
        PENDING_KITTY_UPLOADS.with(|pending| pending.borrow_mut().clear());
        PENDING_KITTY_PLACEMENTS.with(|pending| pending.borrow_mut().clear());
        if let Some(encoder) = ENCODER.get()
            && let Ok(mut inner) = encoder.inner.lock()
        {
            inner.cache.remove_unowned_native_images();
        }
    }
}

/// Match exact payloads first because stream frames reuse IDs. A row whose original upload was
/// clipped uses the latest upload staged for that image in this paint.
#[cfg(feature = "terminal-images")]
fn kitty_upload_in_symbol(symbol: &str) -> Option<Arc<KittyUpload>> {
    if !symbol.starts_with("\x1b_G") && !symbol.starts_with("\x1b[s") {
        return None;
    }
    PENDING_KITTY_UPLOADS.with(|pending| {
        let pending = pending.borrow();
        pending
            .iter()
            .find(|upload| upload.starts_symbol(symbol))
            .or_else(|| {
                pending.iter().rev().find(|upload| {
                    symbol
                        .strip_prefix(&upload.placeholder_prefix)
                        .is_some_and(|rest| rest.chars().nth(2) == Some(upload.id_extra))
                })
            })
            .cloned()
    })
}

#[cfg(feature = "terminal-images")]
fn kitty_cell_with_upload<'a>(
    cell: &'a ratatui::buffer::Cell,
    upload: &KittyUpload,
    already_sent: bool,
) -> std::borrow::Cow<'a, ratatui::buffer::Cell> {
    let Ok(sequence) = upload.transmit.lock() else {
        return std::borrow::Cow::Borrowed(cell);
    };
    let Some(sequence) = sequence.as_ref() else {
        return std::borrow::Cow::Borrowed(cell);
    };
    let symbol = match (already_sent, cell.symbol().strip_prefix(sequence)) {
        (true, Some(rest)) => rest.to_owned(),
        (false, None) => format!("{sequence}{}", cell.symbol()),
        _ => return std::borrow::Cow::Borrowed(cell),
    };
    let mut cell = cell.clone();
    cell.set_symbol(&symbol);
    std::borrow::Cow::Owned(cell)
}

#[cfg(feature = "terminal-images")]
fn prepare_placed_cell<'a>(
    anchor: (u16, u16),
    cell: &'a ratatui::buffer::Cell,
    uploads: &mut Vec<Arc<KittyUpload>>,
    placements_out: &mut Vec<KittyPlacement>,
) -> std::borrow::Cow<'a, ratatui::buffer::Cell> {
    let mut symbol = cell.symbol().to_owned();
    let commands: HashSet<_> = cell
        .symbol()
        .match_indices("\x1b_Ga=p,")
        .filter_map(|(start, _)| {
            let command = &cell.symbol()[start..];
            command.find("\x1b\\").map(|end| &command[..end + 2])
        })
        .collect();
    let mut transmissions = String::new();
    PENDING_KITTY_PLACEMENTS.with(|pending| {
        let pending = pending.borrow();
        let Some(placements) = pending.get(&anchor) else {
            return;
        };
        for placement in placements
            .iter()
            .filter(|p| commands.contains(p.command.as_str()))
        {
            placements_out.push(placement.clone());
            let Ok(sequence) = placement.upload.transmit.lock() else {
                continue;
            };
            let Some(sequence) = sequence.as_ref() else {
                continue;
            };
            // Strip every staged copy before adding one canonical upload for this anchor.
            // Inserting inside the loop lets a later duplicate strip the sole surviving copy.
            symbol = symbol.replace(sequence, "");
            if !uploads
                .iter()
                .any(|upload| Arc::ptr_eq(upload, &placement.upload))
            {
                transmissions.push_str(sequence);
                uploads.push(Arc::clone(&placement.upload));
            }
        }
    });
    symbol.insert_str(0, &transmissions);
    let mut cell = cell.clone();
    cell.set_symbol(&symbol);
    std::borrow::Cow::Owned(cell)
}

#[cfg(feature = "terminal-images")]
fn renew_kitty_uploads(
    cells: &mut [(u16, u16, std::borrow::Cow<'_, ratatui::buffer::Cell>)],
    uploads: &[Arc<KittyUpload>],
    known: &HostKittyUploads,
) -> std::io::Result<()> {
    // Cells still carry the encode's original escape. Regenerate one-shot names for every retry,
    // including after draw itself failed, and replace the escape only in this outgoing diff.
    for upload in uploads {
        if known.contains(upload) {
            remove_upload_sequence(cells, upload);
            continue;
        }
        upload.reused.store(false, Ordering::Relaxed);
        let Some(sequence) = upload.attempt_sequence()? else {
            continue;
        };
        let original = upload
            .transmit
            .lock()
            .map_err(|_| std::io::Error::other("upload lock poisoned"))?;
        let Some(original) = original.as_ref() else {
            continue;
        };
        if *original != sequence {
            for (_, _, cell) in cells.iter_mut() {
                if cell.symbol().contains(original) {
                    let symbol = cell.symbol().replace(original, &sequence);
                    cell.to_mut().set_symbol(&symbol);
                }
            }
        }
    }
    Ok(())
}

#[cfg(feature = "terminal-images")]
fn remove_upload_sequence(
    cells: &mut [(u16, u16, std::borrow::Cow<'_, ratatui::buffer::Cell>)],
    upload: &KittyUpload,
) {
    upload.reused.store(true, Ordering::Relaxed);
    let sequence = upload
        .transmit
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(sequence) = sequence.as_ref() else {
        return;
    };
    for (_, _, cell) in cells {
        if cell.symbol().contains(sequence) {
            let symbol = cell.symbol().replace(sequence, "");
            cell.to_mut().set_symbol(&symbol);
        }
    }
}

/// Host acknowledgements survive eviction of an encode from the bounded CPU-side cache.
#[cfg(feature = "terminal-images")]
#[derive(Default)]
pub(crate) struct HostKittyUploads {
    images: HashMap<u32, RenderCacheKey>,
}

#[cfg(feature = "terminal-images")]
impl HostKittyUploads {
    fn contains(&self, upload: &KittyUpload) -> bool {
        upload
            .cache_key
            .get()
            .is_some_and(|(id, key)| self.images.get(id) == Some(key))
    }

    pub(crate) fn acknowledge(&mut self, upload: &KittyUpload) {
        if let Some(&(id, key)) = upload.cache_key.get() {
            // Bound acknowledgement metadata independently of encoded-pixel memory.
            if self.images.len() >= 8192
                && !self.images.contains_key(&id)
                && let Some(retired) = self.images.keys().next().copied()
            {
                self.images.remove(&retired);
            }
            self.images.insert(id, key);
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.images.clear();
    }

    /// Treat these images as absent from the host. A cached encode has already handed its pixels
    /// over, so it is dropped too: the next placement encodes again and carries a transmission.
    pub(crate) fn forget(&mut self, ids: Vec<u32>) {
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.images.remove(id);
        }
        if let Some(encoder) = ENCODER.get()
            && let Ok(mut inner) = encoder.inner.lock()
        {
            inner.cache.remove_kitty_images(&ids);
        }
    }

    pub(crate) fn prepare<'a>(
        &mut self,
        content: impl Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    ) -> std::io::Result<PreparedKittyDraw<'a>> {
        let draw = prepare_kitty_cells(content, self)?;
        for upload in &draw.uploads {
            if !self.contains(upload)
                && let Some((id, _)) = upload.cache_key.get()
            {
                // An attempted replacement can destroy the previously acknowledged pixels even
                // if the rest of the output fails or is discarded before its flush.
                self.images.remove(id);
            }
        }
        Ok(draw)
    }
}

/// Place each upload before its first surviving row in the actual host diff. Effects can remove
/// the cell where rendering originally put it while leaving other rows visible.
#[cfg(feature = "terminal-images")]
fn prepare_kitty_cells<'a>(
    content: impl Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
    known: &HostKittyUploads,
) -> std::io::Result<PreparedKittyDraw<'a>> {
    let mut uploads = Vec::new();
    let mut placements = Vec::new();
    let mut cells: Vec<_> = content
        .map(|(x, y, cell)| {
            if cell.symbol().contains("\x1b_Ga=p,") {
                return (
                    x,
                    y,
                    prepare_placed_cell((x, y), cell, &mut uploads, &mut placements),
                );
            }
            let Some(upload) = kitty_upload_in_symbol(cell.symbol()) else {
                return (x, y, std::borrow::Cow::Borrowed(cell));
            };
            let already_sent = uploads.iter().any(|entry| Arc::ptr_eq(entry, &upload));
            let cell = kitty_cell_with_upload(cell, &upload, already_sent);
            if !already_sent {
                uploads.push(upload);
            }
            (x, y, cell)
        })
        .collect();
    renew_kitty_uploads(&mut cells, &uploads, known)?;
    Ok(PreparedKittyDraw {
        cells,
        uploads,
        placements,
        restored_placements: Vec::new(),
    })
}

#[cfg(feature = "terminal-images")]
pub(crate) struct PreparedKittyDraw<'a> {
    pub(crate) restored_placements: Vec<String>,
    placements: Vec<KittyPlacement>,
    pub(crate) cells: Vec<(u16, u16, std::borrow::Cow<'a, ratatui::buffer::Cell>)>,
    pub(crate) uploads: Vec<Arc<KittyUpload>>,
}

#[cfg(feature = "terminal-images")]
fn shared_frame(pixels: &[u8]) -> Option<SharedFrame> {
    let medium = shared_frame::host_medium()?;
    // A name only means something to a terminal reading this machine's own shared memory or
    // files. Under tmux the reader is tmux, which passes the sequence through to a terminal that
    // may be anywhere.
    if std::env::var_os("TMUX").is_some() {
        return None;
    }
    SharedFrame::write_in(medium, pixels)
}

/// A `t=s` or `t=t` transmission: the pixels are in `name`, and this only says where.
#[cfg(all(feature = "terminal-images", test))]
pub(crate) fn kitty_transmit_shared_memory(
    name: &str,
    medium: shared_frame::Medium,
    width: u32,
    height: u32,
    format: u8,
    id: u32,
    cells: ratatui::layout::Size,
) -> String {
    kitty_transmit_shared_memory_at_z(name, medium, width, height, format, id, cells, 0)
}

#[cfg(feature = "terminal-images")]
#[allow(clippy::too_many_arguments)]
fn kitty_transmit_shared_memory_at_z(
    name: &str,
    medium: shared_frame::Medium,
    width: u32,
    height: u32,
    format: u8,
    id: u32,
    cells: ratatui::layout::Size,
    z_index: i32,
) -> String {
    let (columns, rows) = (cells.width, cells.height);
    let z_index = if z_index != 0 {
        format!(",z={z_index}")
    } else {
        String::new()
    };
    let mut data = format!(
        "\x1b_Gq=2,i={id},a=T,U=1,f={format},t={},s={width},v={height},c={columns},r={rows}{z_index};",
        medium.key()
    );
    BASE64.encode_string(name, &mut data);
    data.push_str("\x1b\\");
    data
}

#[cfg(feature = "terminal-images")]
fn kitty_transmit_compressed_format(
    payload: &[u8],
    width: u32,
    height: u32,
    format: u8,
    id: u32,
    cells: ratatui::layout::Size,
    z_index: i32,
) -> String {
    kitty_transmit_compressed_format_for(
        payload,
        (width, height),
        format,
        id,
        cells,
        z_index,
        std::env::var_os("TMUX").is_some(),
    )
}

#[cfg(all(feature = "terminal-images", test))]
pub(crate) fn kitty_transmit_compressed_for(
    payload: &[u8],
    width: u32,
    height: u32,
    id: u32,
    cells: ratatui::layout::Size,
    is_tmux: bool,
) -> String {
    kitty_transmit_compressed_format_for(payload, (width, height), 32, id, cells, 0, is_tmux)
}

#[cfg(feature = "terminal-images")]
fn kitty_transmit_compressed_format_for(
    payload: &[u8],
    dimensions: (u32, u32),
    format: u8,
    id: u32,
    cells: ratatui::layout::Size,
    z_index: i32,
    is_tmux: bool,
) -> String {
    const CHUNK_BYTES: usize = 3072;

    let (width, height) = dimensions;
    let (start, escape, end) = if is_tmux {
        ("\x1bPtmux;", "\x1b\x1b", "\x1b\\")
    } else {
        ("", "\x1b", "")
    };
    let chunk_count = payload.len().div_ceil(CHUNK_BYTES);
    let mut data = String::with_capacity(payload.len().saturating_mul(3) / 2);

    for (index, chunk) in payload.chunks(CHUNK_BYTES).enumerate() {
        data.push_str(start);
        write!(data, "{escape}_Gq=2,").expect("writing to a String cannot fail");
        if index == 0 {
            let (columns, rows) = (cells.width, cells.height);
            write!(
                data,
                "i={id},a=T,U=1,f={format},o=z,t=d,s={width},v={height},c={columns},r={rows},"
            )
            .expect("writing to a String cannot fail");
            if z_index != 0 {
                write!(data, "z={z_index},").expect("writing to a String cannot fail");
            }
        }
        let more = u8::from(index + 1 < chunk_count);
        write!(data, "m={more};").expect("writing to a String cannot fail");
        BASE64.encode_string(chunk, &mut data);
        write!(data, "{escape}\\").expect("writing to a String cannot fail");
        data.push_str(end);
    }
    data
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct RenderCacheKey {
    source_hash: u64,
    frame_index: usize,
    /// Encoded size in cells: the visible part when `crop` is set.
    width: u16,
    height: u16,
    /// The visible cells of an image partly scrolled out of view.
    crop: Option<CellCrop>,
    background_rgb: Option<(u8, u8, u8)>,
    fit: ImageFit,
    protocol: ImageProtocol,
    resolved_protocol: ImageProtocol,
    /// Kitty placement depth. It is part of the encoding because the host owns compositing.
    z_index: i32,
    /// [`BackdropMask::key`] of the backdrops dimming the pixels, or `0` for the pixels as they are.
    backdrop: u64,
}

/// Which cells of an image laid out at `full_width` x `full_height` are visible: `width` x
/// `height` cells of the key, starting at `x`, `y`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct CellCrop {
    x: u16,
    y: u16,
    full_width: u16,
    full_height: u16,
}

struct CacheEntry {
    stream_key: u64,
    key: RenderCacheKey,
    protocol: Arc<EncodedProtocol>,
    estimated_bytes: usize,
    last_used: Instant,
    terminal_alive: Option<Arc<AtomicBool>>,
    /// Insertion order, unaffected by use, so a stream's newer frame can be told from an older one.
    inserted: u64,
    /// The host holds this frame under the stream's one image ID, which every newer frame of the
    /// stream and backdrop overwrites. See [`kitty_image_id`].
    shares_host_image: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "terminal-images"), allow(dead_code))]
enum CacheRetention {
    Variants,
    LatestOnly,
}

#[derive(Clone)]
struct EncodeRequest {
    /// Stable identity of the thing being drawn, independent of its current pixels.
    ///
    /// Animated images and terminal applications replace their pixels repeatedly. Queueing by this
    /// key lets a newer frame supersede an older one that has not started encoding yet.
    stream_key: u64,
    key: RenderCacheKey,
    image: Arc<image::DynamicImage>,
    estimated_bytes: usize,
    retention: CacheRetention,
    /// Backdrops to recolor `image` under before it is encoded. Applied by the encoder, so a
    /// cache hit never pays for it.
    backdrop: Option<Arc<BackdropMask>>,
    /// Whether the key's cell box is the placement itself rather than room to fit the image into.
    /// See [`EncodeRequest::filling_its_box`].
    fills_box: bool,
    terminal_alive: Option<Arc<AtomicBool>>,
}

impl EncodeRequest {
    fn new(
        stream_key: u64,
        key: RenderCacheKey,
        image: Arc<image::DynamicImage>,
        retention: CacheRetention,
    ) -> Self {
        let estimated_bytes = estimate_protocol_bytes_for_request(key, image.as_ref());
        Self {
            stream_key,
            key,
            image,
            estimated_bytes,
            retention,
            backdrop: None,
            fills_box: false,
            terminal_alive: None,
        }
    }

    fn owner_alive(&self) -> bool {
        self.terminal_alive
            .as_ref()
            .is_none_or(|alive| alive.load(Ordering::Acquire))
    }

    /// Encode onto exactly the key's cell box, not the box the image's pixels would round to.
    ///
    /// A terminal placement's cells are what the child program laid out, at its own cell size.
    /// Recomputing them from the pixels at the host's cell size gives a different answer whenever
    /// the two cell shapes differ, and one row more or fewer moves the picture on the host, which
    /// fits it into whatever box it is given. Keeping the box also keeps it the same for every
    /// variant of the stream, dimmed or not.
    fn filling_its_box(mut self) -> Self {
        self.fills_box = true;
        self
    }

    /// The cells to encode onto: the key's box when it is the placement, else what `resize` makes
    /// of the image in it.
    fn encoded_size(
        &self,
        resize: &Resize,
        source: &image::DynamicImage,
        font_size: ratatui_image::FontSize,
        size: ratatui::layout::Size,
    ) -> ratatui::layout::Size {
        if self.fills_box {
            size
        } else {
            resize.size_for(source, font_size, size)
        }
    }

    /// Dim the pixels under `backdrop`, as a separate cache entry from the undimmed ones.
    fn with_backdrop(mut self, backdrop: Option<Arc<BackdropMask>>) -> Self {
        self.key.backdrop = backdrop.as_ref().map_or(0, |mask| mask.key());
        self.backdrop = backdrop;
        self
    }

    /// The queue slot a newer request replaces this one in.
    ///
    /// A terminal stream draws one placement, so its newest request always wins. Image widgets
    /// share a stream per source, and two widgets showing it at once - one under a backdrop and one
    /// above it, or at different sizes - must not keep replacing each other's queued work. Their
    /// frames still collapse within one variant.
    fn queue_slot(&self) -> u64 {
        use std::hash::{Hash as _, Hasher as _};

        match self.retention {
            CacheRetention::LatestOnly => self.stream_key,
            CacheRetention::Variants => {
                let key = &self.key;
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                self.stream_key.hash(&mut hasher);
                (
                    key.width,
                    key.height,
                    key.crop,
                    key.background_rgb,
                    key.fit,
                    key.protocol,
                    key.resolved_protocol,
                    key.z_index,
                    key.backdrop,
                )
                    .hash(&mut hasher);
                hasher.finish()
            }
        }
    }
}

/// An earlier encode of the same placement, drawn while the requested one encodes.
struct StandIn {
    protocol: Arc<EncodedProtocol>,
    /// Whether it is dimmed like the request. When it is not, drawing it would leave the picture
    /// dimmed after its backdrop has gone, or undimmed under one.
    same_backdrop: bool,
}

#[derive(Default)]
struct ImageRenderCache {
    entries: Vec<CacheEntry>,
    total_estimated_bytes: usize,
    insertions: u64,
}

impl ImageRenderCache {
    #[cfg(all(test, feature = "terminal-images"))]
    fn remove_unattempted_native_images(&mut self) {
        for index in (0..self.entries.len()).rev() {
            let EncodedProtocol::CompressedKitty(image) = &*self.entries[index].protocol else {
                continue;
            };
            if image.upload.native_lease.get().is_some()
                && !image.upload.attempted.load(Ordering::Relaxed)
            {
                let source = image
                    .upload
                    .native_lease
                    .get()
                    .and_then(|owner| owner.source.upgrade());
                self.remove_at(index);
                if let Some(source) = source {
                    source.discard_unattempted();
                }
            }
        }
    }

    #[cfg(feature = "terminal-images")]
    fn remove_kitty_images(&mut self, ids: &[u32]) {
        for index in (0..self.entries.len()).rev() {
            if matches!(&*self.entries[index].protocol,
                EncodedProtocol::CompressedKitty(image) if ids.contains(&image.id))
            {
                self.remove_at(index);
            }
        }
    }

    #[cfg(feature = "terminal-images")]
    fn remove_unowned_native_images(&mut self) {
        for index in (0..self.entries.len()).rev() {
            let EncodedProtocol::CompressedKitty(image) = &*self.entries[index].protocol else {
                continue;
            };
            if image
                .upload
                .native_lease
                .get()
                .is_some_and(|lease| lease.source.upgrade().is_none())
            {
                self.remove_at(index);
            }
        }
    }

    fn get(&mut self, key: &RenderCacheKey) -> Option<Arc<EncodedProtocol>> {
        let idx = self.entries.iter().position(|entry| &entry.key == key)?;
        if self.overwritten_on_host(&self.entries[idx]) {
            // A producer returning to earlier pixels must send them again: the host image now
            // holds a newer frame, and this encode's payload was released once it was sent.
            self.remove_at(idx);
            return None;
        }
        let mut entry = self.entries.remove(idx);
        let retained_bytes = entry
            .protocol
            .retained_estimated_bytes(entry.estimated_bytes);
        self.total_estimated_bytes = self
            .total_estimated_bytes
            .saturating_sub(entry.estimated_bytes)
            .saturating_add(retained_bytes);
        entry.estimated_bytes = retained_bytes;
        entry.last_used = Instant::now();
        let protocol = Arc::clone(&entry.protocol);
        self.entries.push(entry);
        Some(protocol)
    }

    /// The newest entry that can stand in for `key` while it encodes, preferring one dimmed the same
    /// way.
    fn get_latest_compatible(&mut self, stream_key: u64, key: &RenderCacheKey) -> Option<StandIn> {
        let compatible = |entry: &CacheEntry| {
            entry.key != *key
                && stream_encoding_compatible(entry.stream_key, &entry.key, stream_key, key)
        };
        let idx = self
            .entries
            .iter()
            .rposition(|entry| compatible(entry) && entry.key.backdrop == key.backdrop)
            .or_else(|| self.entries.iter().rposition(compatible))?;

        let mut entry = self.entries.remove(idx);
        let same_backdrop = entry.key.backdrop == key.backdrop;
        let retained_bytes = entry
            .protocol
            .retained_estimated_bytes(entry.estimated_bytes);
        self.total_estimated_bytes = self
            .total_estimated_bytes
            .saturating_sub(entry.estimated_bytes)
            .saturating_add(retained_bytes);
        entry.estimated_bytes = retained_bytes;
        entry.last_used = Instant::now();
        let protocol = Arc::clone(&entry.protocol);
        self.entries.push(entry);
        Some(StandIn {
            protocol,
            same_backdrop,
        })
    }

    fn overwritten_on_host(&self, entry: &CacheEntry) -> bool {
        entry.shares_host_image
            && !entry.protocol.transmission_pending()
            && self.entries.iter().any(|newer| {
                newer.shares_host_image
                    && newer.stream_key == entry.stream_key
                    && newer.key.backdrop == entry.key.backdrop
                    && newer.inserted > entry.inserted
                    && !newer.protocol.transmission_pending()
            })
    }

    fn remove_at(&mut self, idx: usize) {
        if idx >= self.entries.len() {
            return;
        }
        let removed = self.entries.remove(idx);
        self.total_estimated_bytes = self
            .total_estimated_bytes
            .saturating_sub(removed.estimated_bytes);
    }

    fn insert(
        &mut self,
        stream_key: u64,
        key: RenderCacheKey,
        protocol: Arc<EncodedProtocol>,
        estimated_bytes: usize,
        retention: CacheRetention,
    ) {
        // Per-cell senders can have hundreds of tiny encodes in one visible scene. The byte
        // budget below still bounds large images; this cap only bounds cache metadata.
        const MAX_ENTRIES: usize = 4096;
        #[cfg(feature = "terminal-images")]
        if let EncodedProtocol::CompressedKitty(image) = &*protocol {
            let _ = image.upload.cache_key.set((image.id, key));
        }
        // Keep one already-presented frame behind the newest encode so native protocols can load
        // the replacement without blanking the placement. Its compressed payload is released
        // after transmission and discounted from the live cache budget.
        const MAX_ENTRIES_PER_STREAM: usize = 2;
        const MAX_VARIANTS_PER_STREAM: usize = 24;
        const MAX_TOTAL_ESTIMATED_BYTES: usize = 24 * 1024 * 1024;

        if let Some(idx) = self.entries.iter().position(|entry| entry.key == key) {
            self.remove_at(idx);
        }

        let max_entries_for_stream = match retention {
            CacheRetention::LatestOnly => MAX_ENTRIES_PER_STREAM,
            CacheRetention::Variants => MAX_VARIANTS_PER_STREAM,
        };
        if matches!(retention, CacheRetention::LatestOnly)
            && let Some(idx) = self.entries.iter().position(|entry| {
                entry.stream_key == stream_key && entry.protocol.transmission_pending()
            })
        {
            // A newer completed encode supersedes an unpresented predecessor. Preserve the last
            // host-ready frame instead; it is the bridge that prevents a blank during preload.
            self.remove_at(idx);
        }
        while self
            .entries
            .iter()
            .filter(|entry| entry.stream_key == stream_key)
            .count()
            >= max_entries_for_stream
        {
            let oldest_same_stream = self
                .entries
                .iter()
                .position(|entry| entry.stream_key == stream_key);
            if let Some(idx) = oldest_same_stream {
                self.remove_at(idx);
            } else {
                break;
            }
        }

        self.insertions += 1;
        #[cfg(feature = "terminal-images")]
        let shares_host_image = matches!(retention, CacheRetention::LatestOnly)
            && matches!(*protocol, EncodedProtocol::CompressedKitty(_));
        #[cfg(not(feature = "terminal-images"))]
        let shares_host_image = false;
        self.entries.push(CacheEntry {
            stream_key,
            key,
            protocol,
            estimated_bytes,
            last_used: Instant::now(),
            terminal_alive: None,
            inserted: self.insertions,
            shares_host_image,
        });
        self.total_estimated_bytes = self.total_estimated_bytes.saturating_add(estimated_bytes);

        while self.entries.len() > 1
            && (self.entries.len() > MAX_ENTRIES
                || self.total_estimated_bytes > MAX_TOTAL_ESTIMATED_BYTES)
        {
            self.remove_at(0);
        }
    }

    fn mark_terminal_owner(&mut self, key: &RenderCacheKey, alive: Option<Arc<AtomicBool>>) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.key == *key) {
            entry.terminal_alive = alive;
        }
    }

    fn remove_closed_terminals(&mut self) {
        while let Some(index) = self.entries.iter().position(|entry| {
            entry
                .terminal_alive
                .as_ref()
                .is_some_and(|alive| !alive.load(Ordering::Acquire))
        }) {
            self.remove_at(index);
        }
    }

    fn evict_expired(&mut self, now: Instant) {
        self.remove_closed_terminals();
        const IDLE_TTL: Duration = Duration::from_secs(30);

        while let Some(idx) = self
            .entries
            .iter()
            .position(|entry| now.saturating_duration_since(entry.last_used) >= IDLE_TTL)
        {
            self.remove_at(idx);
        }
    }
}

fn stream_encoding_compatible(
    cached_stream: u64,
    cached: &RenderCacheKey,
    requested_stream: u64,
    requested: &RenderCacheKey,
) -> bool {
    // `backdrop` is left out on purpose: [`AsyncEncoder::resolve_miss`] decides whether a stand-in
    // dimmed the other way may be drawn.
    cached_stream == requested_stream
        && cached.width == requested.width
        && cached.height == requested.height
        && cached.crop == requested.crop
        && cached.background_rgb == requested.background_rgb
        && cached.fit == requested.fit
        && cached.protocol == requested.protocol
        && cached.resolved_protocol == requested.resolved_protocol
        && cached.z_index == requested.z_index
}

#[derive(Default)]
struct AsyncEncoderInner {
    cache: ImageRenderCache,
    /// [`EncodeRequest::queue_slot`]s waiting for a worker, oldest first.
    queue: VecDeque<u64>,
    queued: HashMap<u64, EncodeRequest>,
    in_flight: HashSet<u64>,
    in_flight_keys: HashMap<u64, RenderCacheKey>,
}

impl AsyncEncoderInner {
    /// Drop older frames of the stream `request` was just encoded for within a paint.
    ///
    /// Finishing later, one would take the newer frame's place in the cache and, dimmed the same way,
    /// be drawn after it.
    fn supersede(&mut self, request: &EncodeRequest) {
        if !matches!(request.retention, CacheRetention::LatestOnly) {
            return;
        }
        let slot = request.queue_slot();
        let stream = request.stream_key;
        let older =
            |key: &RenderCacheKey| stream_encoding_compatible(stream, key, stream, &request.key);
        if self
            .queued
            .get(&slot)
            .is_some_and(|queued| older(&queued.key))
        {
            self.queued.remove(&slot);
            self.queue.retain(|queued| *queued != slot);
        }
        // The worker cannot be stopped, but without its key here the result is discarded.
        if self.in_flight_keys.get(&slot).is_some_and(older) {
            self.in_flight_keys.remove(&slot);
        }
    }
}

struct AsyncEncoder {
    inner: Mutex<AsyncEncoderInner>,
    wake: Condvar,
}

impl Default for AsyncEncoder {
    fn default() -> Self {
        Self {
            inner: Mutex::new(AsyncEncoderInner::default()),
            wake: Condvar::new(),
        }
    }
}

impl AsyncEncoder {
    fn cache_get(&self, key: &RenderCacheKey) -> Option<Arc<EncodedProtocol>> {
        let Ok(mut inner) = self.inner.lock() else {
            return None;
        };
        inner.cache.get(key)
    }

    fn encode_synchronously(&self, request: EncodeRequest) -> Option<Arc<EncodedProtocol>> {
        let protocol = Arc::new(encode_request(&request)?);
        let Ok(mut inner) = self.inner.lock() else {
            return Some(protocol);
        };
        if !request.owner_alive() {
            return None;
        }
        inner.supersede(&request);
        inner.cache.insert(
            request.stream_key,
            request.key,
            Arc::clone(&protocol),
            request.estimated_bytes,
            request.retention,
        );
        inner
            .cache
            .mark_terminal_owner(&request.key, request.terminal_alive.clone());
        Some(protocol)
    }

    fn cache_get_latest_compatible(
        &self,
        stream_key: u64,
        key: &RenderCacheKey,
    ) -> Option<StandIn> {
        let Ok(mut inner) = self.inner.lock() else {
            return None;
        };
        inner.cache.get_latest_compatible(stream_key, key)
    }

    /// Resolve a request the cache missed: encode it now or queue it and return a stand-in, as
    /// `wait` allows.
    ///
    /// A stand-in dimmed the other way is not drawn. An overlay that opens or closes would otherwise
    /// leave the picture wrongly dimmed until the worker finishes, so the request encodes now; this
    /// happens once per backdrop change, not per frame.
    fn resolve_miss(&self, request: EncodeRequest, wait: EncodeWait) -> ProtocolResolve {
        let stand_in = self.cache_get_latest_compatible(request.stream_key, &request.key);
        let encode_now = match &stand_in {
            _ if wait == EncodeWait::Never => true,
            Some(stand_in) => !stand_in.same_backdrop,
            None => wait == EncodeWait::ForStandIn,
        };
        if encode_now {
            return synchronous_resolve(self.encode_synchronously(request), stand_in);
        }

        self.enqueue(request);
        stand_in.map_or(ProtocolResolve::Pending, |stand_in| {
            ProtocolResolve::Stale(stand_in.protocol)
        })
    }

    fn enqueue(&self, request: EncodeRequest) {
        const MAX_QUEUED_SOURCES: usize = 48;

        let Ok(mut inner) = self.inner.lock() else {
            return;
        };

        let slot = request.queue_slot();

        if inner
            .in_flight_keys
            .get(&slot)
            .is_some_and(|key| *key == request.key)
        {
            return;
        }

        if inner
            .queued
            .get(&slot)
            .is_some_and(|existing| existing.key == request.key)
        {
            return;
        }

        let inserted_new = inner.queued.insert(slot, request).is_none();
        if !inserted_new {
            // The queue already contains this slot. Its map entry now holds the newest frame,
            // while its one position in `queue` is intentionally retained.
            return;
        }

        while inner.queue.len() >= MAX_QUEUED_SOURCES {
            let Some(evicted_slot) = inner.queue.pop_front() else {
                break;
            };
            inner.queued.remove(&evicted_slot);
        }

        inner.queue.push_back(slot);
        self.wake.notify_one();
    }

    fn next_request_blocking(&self) -> EncodeRequest {
        const CACHE_SWEEP_INTERVAL: Duration = Duration::from_secs(5);

        let mut inner = self
            .inner
            .lock()
            .expect("image async encoder lock poisoned");

        loop {
            inner.cache.evict_expired(Instant::now());
            #[cfg(feature = "terminal-images")]
            shared_frame::trim_idle_pool();
            #[cfg(feature = "terminal-images")]
            crate::backend::ratatui_backend::file_frame::reap_host_links();
            let queued_count = inner.queue.len();
            for _ in 0..queued_count {
                let Some(slot) = inner.queue.pop_front() else {
                    break;
                };
                if inner.in_flight.contains(&slot) {
                    inner.queue.push_back(slot);
                    continue;
                }
                let Some(request) = inner.queued.remove(&slot) else {
                    continue;
                };

                inner.in_flight.insert(slot);
                inner.in_flight_keys.insert(slot, request.key);
                return request;
            }

            let (next_inner, _) = self
                .wake
                .wait_timeout(inner, CACHE_SWEEP_INTERVAL)
                .expect("image async encoder lock poisoned");
            inner = next_inner;
            inner.cache.evict_expired(Instant::now());
        }
    }

    fn complete_request(&self, request: &EncodeRequest, protocol: Option<EncodedProtocol>) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };

        let slot = request.queue_slot();
        inner.in_flight.remove(&slot);
        let superseded = inner.in_flight_keys.remove(&slot).is_none();
        self.wake.notify_all();

        if superseded || !request.owner_alive() {
            return;
        }
        let Some(protocol) = protocol else {
            return;
        };

        inner.cache.insert(
            request.stream_key,
            request.key,
            Arc::new(protocol),
            request.estimated_bytes,
            request.retention,
        );
        inner
            .cache
            .mark_terminal_owner(&request.key, request.terminal_alive.clone());
        protocol_ready_epoch_counter().fetch_add(1, Ordering::Relaxed);
        drop(inner);
        wake_for_ready_protocol();
    }

    #[cfg(feature = "terminal-images")]
    fn release_closed_terminals(&self) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner.cache.remove_closed_terminals();
        inner.queued.retain(|_, request| request.owner_alive());
        let AsyncEncoderInner { queue, queued, .. } = &mut *inner;
        queue.retain(|slot| queued.contains_key(slot));
        self.wake.notify_all();
    }
}

/// What to draw after a synchronous encode. A failed one falls back to the stand-in only when it is
/// dimmed like the request; the wrong dimming is never drawn, even as a fallback.
fn synchronous_resolve(
    encoded: Option<Arc<EncodedProtocol>>,
    stand_in: Option<StandIn>,
) -> ProtocolResolve {
    match (encoded, stand_in) {
        (Some(protocol), _) => ProtocolResolve::Ready(protocol),
        (None, Some(stand_in)) if stand_in.same_backdrop => {
            ProtocolResolve::Stale(stand_in.protocol)
        }
        (None, _) => ProtocolResolve::Unavailable,
    }
}

fn protocol_ready_epoch_counter() -> &'static AtomicU64 {
    static EPOCH: OnceLock<AtomicU64> = OnceLock::new();
    EPOCH.get_or_init(|| AtomicU64::new(0))
}

pub(crate) fn image_protocol_ready_epoch() -> u64 {
    protocol_ready_epoch_counter().load(Ordering::Relaxed)
}

/// The running event loop's wake, so a finished encode is drawn at once.
///
/// The loop reads [`image_protocol_ready_epoch`] when it wakes. Without a wake that is the next
/// unrelated event or idle tick - up to 100 ms with a modal open - so a picture that was ready
/// sat behind its pending frame.
static PROTOCOL_READY_WAKE: Mutex<Option<crate::callback::CommandWake>> = Mutex::new(None);

/// Wake `wake` whenever an encode finishes, until the guard drops.
pub(crate) fn wake_on_protocol_ready(
    wake: &crate::callback::CommandWake,
) -> ProtocolReadyWakeGuard {
    if let Ok(mut slot) = PROTOCOL_READY_WAKE.lock() {
        *slot = Some(wake.clone());
    }
    ProtocolReadyWakeGuard
}

/// Stops [`wake_on_protocol_ready`] when the event loop exits.
pub(crate) struct ProtocolReadyWakeGuard;

impl Drop for ProtocolReadyWakeGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = PROTOCOL_READY_WAKE.lock() {
            *slot = None;
        }
    }
}

fn wake_for_ready_protocol() {
    let wake = PROTOCOL_READY_WAKE
        .lock()
        .ok()
        .and_then(|slot| slot.clone());
    if let Some(wake) = wake {
        wake.notify();
    }
}

static ENCODER: OnceLock<Arc<AsyncEncoder>> = OnceLock::new();

#[cfg(feature = "terminal-images")]
pub(crate) fn release_closed_terminal_images() {
    if let Some(encoder) = ENCODER.get() {
        encoder.release_closed_terminals();
    }
    shared_frame::trim_idle_pool();
    crate::backend::ratatui_backend::file_frame::reap_host_links();
}

fn async_encoder() -> &'static Arc<AsyncEncoder> {
    ENCODER.get_or_init(|| {
        let encoder = Arc::new(AsyncEncoder::default());
        let worker_count = image_encode_worker_count();

        for idx in 0..worker_count {
            let worker_encoder = Arc::clone(&encoder);
            let worker_name = format!("image-protocol-encoder-{idx}");
            let _ = thread::Builder::new().name(worker_name).spawn(move || {
                loop {
                    let request = worker_encoder.next_request_blocking();
                    let protocol = encode_request(&request);
                    worker_encoder.complete_request(&request, protocol);
                }
            });
        }

        encoder
    })
}

/// How much bigger than its box a picture may be before scaling it here beats leaving it to the host.
///
/// A Kitty transmission names the cell box it is to fill, and the terminal scales into it on the
/// GPU for nothing. Doing the same work here means resampling every pixel of every frame, which for
/// a child redrawing its whole window is the entire frame budget - nine milliseconds against two
/// tenths. What the trade turns on is how much bigger the source is: a window drawn at twice the
/// cell resolution is worth passing on whole, while a twelve-megapixel photograph shown in a corner
/// would mean transmitting all of it for the host to discard almost all of it.
#[cfg(feature = "terminal-images")]
const HOST_SCALE_MAX_OVERSAMPLE: u32 = 2;

/// Whether the host can be left to scale this image into its cell box.
///
/// Only for the fits that mean "the whole picture, shrunk to taste": a crop has to choose which
/// pixels to keep, and choosing is not something the box dimensions can express.
#[cfg(feature = "terminal-images")]
fn host_scales_into_cells(
    fit: ImageFit,
    image: &image::DynamicImage,
    pixel_width: u32,
    pixel_height: u32,
) -> bool {
    if !matches!(fit, ImageFit::Contain | ImageFit::Scale) {
        return false;
    }
    if pixel_width == 0 || pixel_height == 0 {
        return false;
    }
    image.width() <= pixel_width.saturating_mul(HOST_SCALE_MAX_OVERSAMPLE)
        && image.height() <= pixel_height.saturating_mul(HOST_SCALE_MAX_OVERSAMPLE)
}

fn fit_to_resize(fit: ImageFit) -> Resize {
    match fit {
        ImageFit::Contain => Resize::Fit(None),
        ImageFit::Crop => Resize::Crop(None),
        ImageFit::Scale => Resize::Scale(None),
        // `encode_request` scales and crops a cover to its box's exact pixel size first, so what
        // reaches ratatui-image already fits.
        ImageFit::Cover => Resize::Fit(None),
    }
}

/// Scale `image` to cover `pixel_width` x `pixel_height`, keeping aspect ratio, and crop the
/// overflow evenly from both sides.
fn cover_image(
    image: &image::DynamicImage,
    pixel_width: u32,
    pixel_height: u32,
) -> image::DynamicImage {
    image.resize_to_fill(
        pixel_width.max(1),
        pixel_height.max(1),
        image::imageops::FilterType::Triangle,
    )
}

fn protocol_type_to_public(protocol: ProtocolType) -> ImageProtocol {
    match protocol {
        ProtocolType::Halfblocks => ImageProtocol::Halfblocks,
        ProtocolType::Sixel => ImageProtocol::Sixel,
        ProtocolType::Kitty => ImageProtocol::Kitty,
        ProtocolType::Iterm2 => ImageProtocol::Iterm2,
    }
}

fn requested_protocol_type(protocol: ImageProtocol) -> Option<ProtocolType> {
    match protocol {
        ImageProtocol::Auto => None,
        ImageProtocol::Kitty => Some(ProtocolType::Kitty),
        ImageProtocol::Iterm2 => Some(ProtocolType::Iterm2),
        ImageProtocol::Sixel => Some(ProtocolType::Sixel),
        ImageProtocol::Halfblocks => Some(ProtocolType::Halfblocks),
    }
}

fn resolved_protocol_type(protocol: ImageProtocol) -> Option<ProtocolType> {
    match protocol {
        ImageProtocol::Kitty => Some(ProtocolType::Kitty),
        ImageProtocol::Iterm2 => Some(ProtocolType::Iterm2),
        ImageProtocol::Sixel => Some(ProtocolType::Sixel),
        ImageProtocol::Halfblocks => Some(ProtocolType::Halfblocks),
        ImageProtocol::Auto => None,
    }
}

fn image_encode_worker_count() -> usize {
    static VALUE: OnceLock<usize> = OnceLock::new();
    *VALUE.get_or_init(|| {
        std::env::var("TUI_LIPAN_IMAGE_ENCODE_WORKERS")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, 2)
    })
}

fn estimate_protocol_bytes_for_request(key: RenderCacheKey, image: &image::DynamicImage) -> usize {
    estimate_protocol_bytes_at_font(key, image, image_support::picker_snapshot().font_size())
}

fn estimate_protocol_bytes_at_font(
    key: RenderCacheKey,
    image: &image::DynamicImage,
    font_size: ratatui_image::FontSize,
) -> usize {
    let available = ratatui::layout::Size::new(key.width, key.height);
    let encoded_size = fit_to_resize(key.fit).size_for(image, font_size, available);
    let cells = usize::from(encoded_size.width).saturating_mul(usize::from(encoded_size.height));
    let pixels = cells
        .saturating_mul(usize::from(font_size.width))
        .saturating_mul(usize::from(font_size.height));
    let rgba_bytes = pixels.saturating_mul(4);

    match key.resolved_protocol {
        // Halfblocks retain one pair of colors plus a character for each cell.
        ImageProtocol::Halfblocks => cells.saturating_mul(32),
        // Kitty and iTerm2 retain a base64-encoded pixel payload. The extra margin covers protocol
        // framing and rounding without pretending that a multi-megabyte image costs a few bytes
        // per terminal cell.
        ImageProtocol::Kitty | ImageProtocol::Iterm2 => rgba_bytes.saturating_mul(3) / 2,
        // Sixel size varies with image complexity and can exceed the raw pixel count.
        ImageProtocol::Sixel | ImageProtocol::Auto => rgba_bytes.saturating_mul(2),
    }
}

fn protocol_requires_background_flatten(protocol: ImageProtocol) -> bool {
    matches!(protocol, ImageProtocol::Halfblocks | ImageProtocol::Sixel)
}

fn indexed_to_rgb(index: u8) -> (u8, u8, u8) {
    const ANSI16: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];

    if index < 16 {
        return ANSI16[index as usize];
    }
    if index >= 232 {
        let gray = 8u8.saturating_add((index - 232).saturating_mul(10));
        return (gray, gray, gray);
    }

    let idx = index - 16;
    let r = idx / 36;
    let g = (idx % 36) / 6;
    let b = idx % 6;
    let to_level = |v: u8| match v {
        0 => 0,
        1 => 95,
        2 => 135,
        3 => 175,
        4 => 215,
        _ => 255,
    };
    (to_level(r), to_level(g), to_level(b))
}

fn ratatui_color_to_rgb(color: ratatui::style::Color) -> Option<(u8, u8, u8)> {
    use ratatui::style::Color;

    match color {
        Color::Reset => None,
        Color::Black => Some((0, 0, 0)),
        Color::Red => Some((205, 0, 0)),
        Color::Green => Some((0, 205, 0)),
        Color::Yellow => Some((205, 205, 0)),
        Color::Blue => Some((0, 0, 238)),
        Color::Magenta => Some((205, 0, 205)),
        Color::Cyan => Some((0, 205, 205)),
        Color::Gray => Some((229, 229, 229)),
        Color::DarkGray => Some((127, 127, 127)),
        Color::LightRed => Some((255, 0, 0)),
        Color::LightGreen => Some((0, 255, 0)),
        Color::LightYellow => Some((255, 255, 0)),
        Color::LightBlue => Some((92, 92, 255)),
        Color::LightMagenta => Some((255, 0, 255)),
        Color::LightCyan => Some((0, 255, 255)),
        Color::White => Some((255, 255, 255)),
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Indexed(idx) => Some(indexed_to_rgb(idx)),
    }
}

fn sample_background_rgb(f: &mut ratatui::Frame<'_>, draw_rect: Rect) -> Option<(u8, u8, u8)> {
    if draw_rect.is_empty() {
        return None;
    }

    let x = draw_rect.x.max(0) as u16;
    let y = draw_rect.y.max(0) as u16;
    let color = {
        let buf = f.buffer_mut();
        buf.cell((x, y)).map(|cell| cell.bg)
    }?;

    ratatui_color_to_rgb(color)
}

fn fit_pixels_proportionally(
    width: u32,
    height: u32,
    max_width: u32,
    max_height: u32,
) -> (u32, u32) {
    if width == 0 || height == 0 || max_width == 0 || max_height == 0 {
        return (0, 0);
    }

    let wratio = max_width as f64 / width as f64;
    let hratio = max_height as f64 / height as f64;
    let ratio = wratio.min(hratio);

    let new_w = ((width as f64) * ratio).round().max(1.0) as u32;
    let new_h = ((height as f64) * ratio).round().max(1.0) as u32;
    (new_w, new_h)
}

fn resolve_image_render_rect(node: &ImageNode, bounds: Rect) -> Rect {
    let Some(image) = node.current_image() else {
        return bounds;
    };
    if bounds.is_empty() {
        return bounds;
    }

    let picker = image_support::picker_snapshot();
    let font_size = picker.font_size();
    let cell_w = u32::from(font_size.width.max(1));
    let cell_h = u32::from(font_size.height.max(1));

    let image_w = image.width();
    let image_h = image.height();
    if image_w == 0 || image_h == 0 {
        return bounds;
    }

    let max_w_px = u32::from(bounds.w).saturating_mul(cell_w);
    let max_h_px = u32::from(bounds.h).saturating_mul(cell_h);

    let (target_w_px, target_h_px) = match node.fit {
        ImageFit::Contain => {
            let cap_w = max_w_px.min(image_w);
            let cap_h = max_h_px.min(image_h);
            fit_pixels_proportionally(image_w, image_h, cap_w, cap_h)
        }
        ImageFit::Scale => fit_pixels_proportionally(image_w, image_h, max_w_px, max_h_px),
        ImageFit::Crop => (image_w.min(max_w_px), image_h.min(max_h_px)),
        ImageFit::Cover => (max_w_px, max_h_px),
    };

    let target_w_cells = target_w_px.div_ceil(cell_w).max(1).min(u32::from(bounds.w)) as u16;
    let target_h_cells = target_h_px.div_ceil(cell_h).max(1).min(u32::from(bounds.h)) as u16;

    // A picture scaled to fit sits in the middle of the room it does not fill, like CSS
    // `object-fit: contain`. A crop keeps the top-left pixels it cut, so it stays at the origin.
    let (x, y) = match node.fit {
        ImageFit::Contain | ImageFit::Scale => (
            bounds.x + ((bounds.w - target_w_cells) / 2) as i16,
            bounds.y + ((bounds.h - target_h_cells) / 2) as i16,
        ),
        ImageFit::Crop | ImageFit::Cover => (bounds.x, bounds.y),
    };
    Rect {
        x,
        y,
        w: target_w_cells,
        h: target_h_cells,
    }
}

fn clear_image_region(f: &mut ratatui::Frame<'_>, draw_rect: Rect, style: ratatui::style::Style) {
    let area = to_ratatui_rect(draw_rect);
    f.render_widget(Clear, area);
    if style.bg.is_some_and(|c| c != ratatui::style::Color::Reset) {
        f.render_widget(Block::default().style(style), area);
    }
}

use super::super::common::{render_placeholder_frame, render_placeholder_frame_clipped};

fn build_encode_request(
    node: &ImageNode,
    draw_rect: Rect,
    background_rgb: Option<(u8, u8, u8)>,
) -> Option<EncodeRequest> {
    let decoded = node.current_image()?;
    if draw_rect.w == 0 || draw_rect.h == 0 {
        return None;
    }

    let mut picker = image_support::picker_snapshot();
    let requested_protocol = requested_protocol_type(node.protocol);

    if let Some(protocol_type) = requested_protocol {
        picker.set_protocol_type(protocol_type);
    }
    let resolved = protocol_type_to_public(picker.protocol_type());
    let effective_background_rgb = if protocol_requires_background_flatten(resolved) {
        background_rgb
    } else {
        None
    };
    if let Some((r, g, b)) = effective_background_rgb {
        picker.set_background_color(Some(image::Rgba([r, g, b, 255])));
    }
    let key = RenderCacheKey {
        source_hash: node.source_hash,
        frame_index: node.current_frame_index(),
        width: draw_rect.w,
        height: draw_rect.h,
        crop: None,
        background_rgb: effective_background_rgb,
        fit: node.fit,
        protocol: node.protocol,
        resolved_protocol: resolved,
        z_index: 0,
        backdrop: 0,
    };

    Some(
        EncodeRequest::new(node.source_hash, key, decoded, CacheRetention::Variants)
            .with_backdrop(live_backdrop_mask(draw_rect, resolved)),
    )
}

/// The backdrops to dim an image's pixels under before encoding it for `protocol`.
///
/// Half blocks are cells, which the backdrop dims itself; dimming their pixels too would dim them
/// twice.
fn live_backdrop_mask(area: Rect, protocol: ImageProtocol) -> Option<Arc<BackdropMask>> {
    if matches!(protocol, ImageProtocol::Halfblocks) {
        return None;
    }
    backdrop_mask_for(area)
}

#[cfg(feature = "terminal-images")]
fn kitty_image_id(request: &EncodeRequest) -> u32 {
    use std::hash::{Hash as _, Hasher as _};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    match request.retention {
        CacheRetention::LatestOnly => {
            // Terminal placements replace their pixels continuously. Keep their host image id
            // stable so native terminals replace one image instead of allocating a new image and
            // repainting differently-colored Unicode placeholders for every producer frame.
            return terminal_image_id(request.stream_key, request.key.backdrop);
        }
        CacheRetention::Variants => {
            // Image widgets may render the same source independently at the same size. Preserve
            // the frame-specific identity until those widgets have their own stream namespace.
            request.key.hash(&mut hasher);
        }
    }
    (hasher.finish() as u32 & 0x7fff_ffff).max(1)
}

#[cfg(feature = "terminal-images")]
fn terminal_image_id(stream_key: u64, backdrop: u64) -> u32 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    b"tui-lipan-terminal-image-stream".hash(&mut hasher);
    stream_key.hash(&mut hasher);
    if backdrop != 0 {
        backdrop.hash(&mut hasher);
    }
    (hasher.finish() as u32 & 0x7fff_ffff).max(1)
}

fn encode_request(request: &EncodeRequest) -> Option<EncodedProtocol> {
    let mut picker = image_support::picker_snapshot();
    if let Some(protocol_type) = resolved_protocol_type(request.key.resolved_protocol) {
        picker.set_protocol_type(protocol_type);
    }
    if let Some((r, g, b)) = request.key.background_rgb {
        picker.set_background_color(Some(image::Rgba([r, g, b, 255])));
    }

    let size = ratatui::layout::Size::new(request.key.width, request.key.height);
    let resize = fit_to_resize(request.key.fit);
    let cell = (
        u32::from(picker.font_size().width),
        u32::from(picker.font_size().height),
    );
    // A crop or a cover is dimmed after it is cut to its box, where pixels land exactly on cells.
    let dim = |image: image::DynamicImage| match &request.backdrop {
        Some(mask) => mask.apply(&image, cell, request.key.background_rgb),
        None => image,
    };
    if let Some(crop) = request.key.crop {
        let cropped = dim(crop_to_visible_cells(request, picker.font_size(), crop));
        #[cfg(feature = "terminal-images")]
        if matches!(request.key.resolved_protocol, ImageProtocol::Kitty) {
            let id = kitty_image_id(request);
            return CompressedKitty::new(&cropped, size, id, request.key.z_index)
                .map(EncodedProtocol::CompressedKitty);
        }
        return picker
            .new_protocol(cropped, size, Resize::Fit(None))
            .map(|protocol| EncodedProtocol::ratatui(protocol, request.key.resolved_protocol))
            .ok();
    }
    if matches!(request.key.fit, ImageFit::Cover) {
        let font_size = picker.font_size();
        let covered = dim(cover_image(
            request.image.as_ref(),
            u32::from(size.width) * u32::from(font_size.width.max(1)),
            u32::from(size.height) * u32::from(font_size.height.max(1)),
        ));
        #[cfg(feature = "terminal-images")]
        if matches!(request.key.resolved_protocol, ImageProtocol::Kitty) {
            let id = kitty_image_id(request);
            return CompressedKitty::new(&covered, size, id, request.key.z_index)
                .map(EncodedProtocol::CompressedKitty);
        }
        return picker
            .new_protocol(covered, size, resize)
            .map(|protocol| EncodedProtocol::ratatui(protocol, request.key.resolved_protocol))
            .ok();
    }
    let dimmed = request
        .backdrop
        .as_ref()
        .map(|mask| mask.apply(&request.image, cell, request.key.background_rgb));
    let source = dimmed.as_ref().unwrap_or(request.image.as_ref());
    #[cfg(feature = "terminal-images")]
    if matches!(request.key.resolved_protocol, ImageProtocol::Kitty) {
        let encoded_size = request.encoded_size(&resize, source, picker.font_size(), size);
        let pixel_width = u32::from(encoded_size.width) * u32::from(picker.font_size().width);
        let pixel_height = u32::from(encoded_size.height) * u32::from(picker.font_size().height);
        let background = request
            .key
            .background_rgb
            .map(|(r, g, b)| image::Rgba([r, g, b, 255]));
        let resized = (!host_scales_into_cells(request.key.fit, source, pixel_width, pixel_height)
            && (source.width() != pixel_width || source.height() != pixel_height))
            .then(|| resize.resize(source, picker.font_size(), encoded_size, background));
        let image = resized.as_ref().unwrap_or(source);
        let id = kitty_image_id(request);
        return CompressedKitty::new(image, encoded_size, id, request.key.z_index)
            .map(EncodedProtocol::CompressedKitty);
    }

    if matches!(request.key.fit, ImageFit::Scale) {
        let encoded_size = request.encoded_size(&resize, source, picker.font_size(), size);
        let background = request
            .key
            .background_rgb
            .map(|(r, g, b)| image::Rgba([r, g, b, 255]));
        let resized = resize.resize(source, picker.font_size(), encoded_size, background);
        picker
            .new_protocol(resized, encoded_size, Resize::Fit(None))
            .map(|protocol| EncodedProtocol::ratatui(protocol, request.key.resolved_protocol))
            .ok()
    } else {
        picker
            .new_protocol(source.clone(), size, resize)
            .map(|protocol| EncodedProtocol::ratatui(protocol, request.key.resolved_protocol))
            .ok()
    }
}

/// The pixels of the cells `crop` leaves visible, from the image drawn the way an unclipped encode
/// would lay it out over `crop.full_width` x `crop.full_height` cells. Cells the fitted image does
/// not reach stay transparent, or the flattening background for protocols without alpha.
fn crop_to_visible_cells(
    request: &EncodeRequest,
    font_size: ratatui_image::FontSize,
    crop: CellCrop,
) -> image::DynamicImage {
    let cell_w = u32::from(font_size.width.max(1));
    let cell_h = u32::from(font_size.height.max(1));
    let full = ratatui::layout::Size::new(crop.full_width, crop.full_height);
    let background = request
        .key
        .background_rgb
        .map_or(image::Rgba([0, 0, 0, 0]), |(r, g, b)| {
            image::Rgba([r, g, b, 255])
        });

    let fitted = match request.key.fit {
        ImageFit::Cover => cover_image(
            request.image.as_ref(),
            u32::from(full.width) * cell_w,
            u32::from(full.height) * cell_h,
        ),
        fit => {
            let resize = fit_to_resize(fit);
            let encoded = resize.size_for(request.image.as_ref(), font_size, full);
            resize.resize(request.image.as_ref(), font_size, encoded, Some(background))
        }
    };

    let mut canvas = image::RgbaImage::from_pixel(
        u32::from(full.width) * cell_w,
        u32::from(full.height) * cell_h,
        background,
    );
    image::imageops::overlay(&mut canvas, &fitted.to_rgba8(), 0, 0);
    image::DynamicImage::ImageRgba8(canvas).crop_imm(
        u32::from(crop.x) * cell_w,
        u32::from(crop.y) * cell_h,
        u32::from(request.key.width) * cell_w,
        u32::from(request.key.height) * cell_h,
    )
}

/// When a request the cache missed may wait for a worker.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EncodeWait {
    /// Encode within this paint.
    Never,
    /// Encode within this paint unless an earlier frame dimmed the same way can be drawn instead.
    ForStandIn,
    /// Queue it, drawing a stand-in or nothing until it is ready.
    Always,
}

enum ProtocolResolve {
    Ready(Arc<EncodedProtocol>),
    Stale(Arc<EncodedProtocol>),
    Pending,
    Unavailable,
}

fn resolve_protocol_async(
    node: &ImageNode,
    draw_rect: Rect,
    background_rgb: Option<(u8, u8, u8)>,
) -> ProtocolResolve {
    let Some(request) = build_encode_request(node, draw_rect, background_rgb) else {
        return ProtocolResolve::Unavailable;
    };

    let encoder = async_encoder();
    if let Some(protocol) = encoder.cache_get(&request.key) {
        return ProtocolResolve::Ready(protocol);
    }
    encoder.resolve_miss(request, EncodeWait::Always)
}

#[cfg(feature = "terminal-images")]
#[derive(Clone)]
pub(crate) struct TerminalImageRender {
    pub(crate) alive: Option<Arc<AtomicBool>>,
    pub(crate) use_placements: bool,
}

/// Upload a cell-aligned immutable file without decoding or allocating host shared memory.
#[cfg(feature = "terminal-images")]
pub(crate) fn draw_file_terminal_image(
    f: &mut ratatui::Frame<'_>,
    placement: &crate::widgets::TerminalImagePlacement,
    origin: (i32, i32),
    area: ratatui::layout::Rect,
    stream_key: u64,
    source_hash: u64,
    render: TerminalImageRender,
) -> bool {
    if capturing_images()
        || image_support::image_rendering_suspended()
        || !shared_frame::host_reads_named_frames()
        || placement.source_crop.is_some()
    {
        return false;
    }
    let Some(input) = placement.image.file_pixels() else {
        return false;
    };
    let cells = Rect {
        x: area.x as i16,
        y: area.y as i16,
        w: area.width,
        h: area.height,
    };
    let resolved_protocol =
        protocol_type_to_public(image_support::picker_snapshot().protocol_type());
    if resolved_protocol != ImageProtocol::Kitty
        || live_backdrop_mask(cells, resolved_protocol).is_some()
    {
        return false;
    }
    let key = RenderCacheKey {
        source_hash,
        frame_index: 0,
        width: placement.cols,
        height: placement.rows,
        crop: None,
        background_rgb: None,
        fit: ImageFit::Scale,
        protocol: ImageProtocol::Auto,
        resolved_protocol,
        z_index: placement.z,
        backdrop: 0,
    };
    let encoder = async_encoder();
    let protocol = if let Some(protocol) = encoder.cache_get(&key) {
        protocol
    } else {
        let Some(protocol) = CompressedKitty::from_file(
            input,
            (placement.image.width(), placement.image.height()),
            ratatui::layout::Size::new(placement.cols, placement.rows),
            terminal_image_id(stream_key, 0),
            placement.z,
        ) else {
            return false;
        };
        let protocol = Arc::new(EncodedProtocol::CompressedKitty(protocol));
        let Ok(mut inner) = encoder.inner.lock() else {
            return false;
        };
        inner.cache.insert(
            stream_key,
            key,
            Arc::clone(&protocol),
            1024,
            CacheRetention::LatestOnly,
        );
        inner.cache.mark_terminal_owner(&key, render.alive);
        protocol
    };
    if let EncodedProtocol::CompressedKitty(protocol) = &*protocol {
        if render.use_placements {
            protocol.render_placed(f, origin, area);
        } else {
            protocol.render_clipped(f, origin, area);
        }
        true
    } else {
        false
    }
}

#[cfg(feature = "terminal-images")]
fn render_terminal_protocol(
    protocol: &EncodedProtocol,
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    use_placements: bool,
) {
    if use_placements && let EncodedProtocol::CompressedKitty(protocol) = protocol {
        protocol.render_placed(f, (i32::from(area.x), i32::from(area.y)), area);
    } else {
        protocol.render(f, area);
    }
}

/// Resolve an encoded protocol for pixels the caller already holds.
///
/// Terminal panes come through here rather than through an [`ImageNode`]: their pixels arrive as
/// the child program's own graphics escapes, but the encode queue, worker pool, and cache are the
/// ones the [`Image`](crate::widgets::Image) widget already uses, so a pane full of plots competes
/// for that budget instead of standing up a second one beside it.
///
/// `stream_key` identifies the placement across changing frames. `source_hash` must cover
/// everything about the current pixels, cropping included. `pixels` is called only on a miss,
/// which is what keeps a cropped placement from re-cropping on every frame once its encode has
/// landed.
///
/// Nothing is drawn while the stream's first encode is still running. After that, the last encoded
/// frame remains visible until its replacement is ready, so a graphics-heavy terminal cannot blink
/// between every producer frame. Returns whether the frame was given something to draw.
#[cfg(feature = "terminal-images")]
pub(crate) fn draw_encoded_image(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    stream_key: u64,
    source_hash: u64,
    z_index: i32,
    render: TerminalImageRender,
    pixels: impl FnOnce() -> Arc<image::DynamicImage>,
) -> bool {
    if area.width == 0 || area.height == 0 {
        return false;
    }
    let cells = Rect {
        x: area.x as i16,
        y: area.y as i16,
        w: area.width,
        h: area.height,
    };
    #[cfg(feature = "terminal-images")]
    if capturing_images() {
        // The capture paints its half-block stand-ins from these pixels after the backdrop has
        // run, so they are dimmed here whatever the host protocol would be.
        let pixels = match backdrop_mask_for(cells) {
            Some(mask) => {
                let font = image_support::picker_snapshot().font_size();
                Arc::new(mask.apply(
                    &pixels(),
                    (u32::from(font.width), u32::from(font.height)),
                    None,
                ))
            }
            None => pixels(),
        };
        record_capture_image(f, area, pixels, z_index);
        return true;
    }
    if image_support::image_rendering_suspended() {
        return false;
    }

    let resolved_protocol =
        protocol_type_to_public(image_support::picker_snapshot().protocol_type());
    let backdrop = live_backdrop_mask(cells, resolved_protocol);
    let key = RenderCacheKey {
        source_hash,
        frame_index: 0,
        width: area.width,
        height: area.height,
        crop: None,
        background_rgb: None,
        fit: ImageFit::Scale,
        protocol: ImageProtocol::Auto,
        resolved_protocol,
        z_index,
        backdrop: backdrop.as_ref().map_or(0, |mask| mask.key()),
    };

    let encoder = async_encoder();
    if let Some(protocol) = encoder.cache_get(&key) {
        render_terminal_protocol(&protocol, f, area, render.use_placements);
        return true;
    }

    let mut request = EncodeRequest::new(stream_key, key, pixels(), CacheRetention::LatestOnly)
        .with_backdrop(backdrop)
        .filling_its_box();
    request.terminal_alive = render.alive;

    // A terminal application has already paced and decoded this frame. Native Kitty encoding is
    // fast enough to finish inside that paint, which avoids coupling visible frame cadence to the
    // worker-completion poll. Other protocols stay asynchronous because their encoders can be much
    // more expensive and do not have Kitty's one-transmission-per-frame replacement semantics.
    // Neither does a dimmed frame: recoloring every pixel of a large pane takes longer than a frame,
    // and the interface behind a modal must stay responsive while a video plays under it.
    let wait = match key.resolved_protocol {
        ImageProtocol::Kitty if key.backdrop == 0 => EncodeWait::Never,
        ImageProtocol::Kitty => EncodeWait::ForStandIn,
        _ => EncodeWait::Always,
    };
    match encoder.resolve_miss(request, wait) {
        ProtocolResolve::Ready(protocol) | ProtocolResolve::Stale(protocol) => {
            render_terminal_protocol(&protocol, f, area, render.use_placements);
            true
        }
        ProtocolResolve::Pending | ProtocolResolve::Unavailable => false,
    }
}

/// Draw one crop of a source through ordinary placements that share the source's single upload.
///
/// Per-cell senders such as Yazi place every cell of one image as its own cropped placement.
/// Encoding each crop separately would upload hundreds of tiny images and could fill the encode
/// cache. Here the whole source is encoded once, at its natural size, and every crop places the
/// part it shows with `x`/`y`/`w`/`h`, which the host stretches to the crop's cells. Kitty's and
/// Ghostty's renderers both stretch an ordinary placement with explicit `c` and `r`; the
/// aspect-preserving fit in Kitty's protocol text applies to Unicode placeholders, which this path
/// never uses.
///
/// `None` means this path does not apply - a capture, a non-Kitty host, placeholder rendering or a
/// dimmed backdrop - and the caller draws the crop on its own instead.
#[cfg(feature = "terminal-images")]
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_encoded_region(
    f: &mut ratatui::Frame<'_>,
    area: ratatui::layout::Rect,
    origin: (i32, i32),
    stream_key: u64,
    source_hash: u64,
    z_index: i32,
    render: TerminalImageRender,
    region: PlacedRegion,
    pixels: &Arc<image::DynamicImage>,
) -> Option<bool> {
    if !render.use_placements
        || area.width == 0
        || area.height == 0
        || capturing_images()
        || image_support::image_rendering_suspended()
    {
        return None;
    }
    let resolved_protocol =
        protocol_type_to_public(image_support::picker_snapshot().protocol_type());
    if !matches!(resolved_protocol, ImageProtocol::Kitty) {
        return None;
    }
    let cells = Rect {
        x: area.x as i16,
        y: area.y as i16,
        w: area.width,
        h: area.height,
    };
    // A backdrop dims the pixels under one area; a shared encode would carry it to every crop.
    if live_backdrop_mask(cells, resolved_protocol).is_some() {
        return None;
    }
    // The encode keeps the source's own pixels: a box at least that large stops any resampling.
    let font = image_support::picker_snapshot().font_size();
    let natural = |pixels: u32, cell: u16| {
        pixels
            .div_ceil(u32::from(cell.max(1)))
            .clamp(1, u32::from(u16::MAX)) as u16
    };
    let key = RenderCacheKey {
        source_hash,
        frame_index: 0,
        width: natural(pixels.width(), font.width),
        height: natural(pixels.height(), font.height),
        crop: None,
        background_rgb: None,
        fit: ImageFit::Scale,
        protocol: ImageProtocol::Auto,
        resolved_protocol,
        z_index,
        backdrop: 0,
    };
    let encoder = async_encoder();
    let protocol = match encoder.cache_get(&key) {
        Some(protocol) => protocol,
        None => {
            let mut request = EncodeRequest::new(
                stream_key,
                key,
                Arc::clone(pixels),
                CacheRetention::LatestOnly,
            )
            .filling_its_box();
            request.terminal_alive = render.alive;
            match encoder.resolve_miss(request, EncodeWait::Never) {
                ProtocolResolve::Ready(protocol) | ProtocolResolve::Stale(protocol) => protocol,
                ProtocolResolve::Pending | ProtocolResolve::Unavailable => return Some(false),
            }
        }
    };
    let EncodedProtocol::CompressedKitty(image) = &*protocol else {
        return None;
    };
    image.render_placed_region(f, origin, area, region);
    Some(true)
}

pub(crate) fn render_image(
    f: &mut ratatui::Frame<'_>,
    node: &ImageNode,
    theme: &Theme,
    rect: Rect,
    clip_rect: Option<Rect>,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }

    let draw_rect = clip_rect
        .map(|clip| rect.intersection(&clip))
        .unwrap_or(rect);
    if draw_rect.is_empty() {
        return;
    }

    // Always compute the image render rect from the full (unclipped) rect so
    // that the image keeps its natural size.  Using the clipped draw_rect
    // would shrink the image when it is partially scrolled out of a
    // ScrollView.
    let image_rect = resolve_image_render_rect(node, rect);

    // The clip rect cuts into the image when it is partly scrolled out of a ScrollView. Only the
    // visible cells are drawn, cut from the image laid out at its full size.
    let visible_rect = clip_rect.map(|clip| image_rect.intersection(&clip));
    let image_clipped =
        visible_rect.is_some_and(|visible| visible.w < image_rect.w || visible.h < image_rect.h);

    let lipan_style = resolve_base_style(theme, node.style);
    let mut style = to_ratatui_style(lipan_style);
    let background_rgb = lipan_style
        .bg
        .and_then(|paint| paint.color().to_rgb())
        .or_else(|| sample_background_rgb(f, draw_rect));
    if style.bg.is_none()
        && let Some((r, g, b)) = background_rgb
    {
        style.bg = Some(ratatui::style::Color::Rgb(r, g, b));
    }

    if image_support::image_rendering_suspended() {
        clear_image_region(f, draw_rect, style);
        render_placeholder_frame_clipped(f, image_rect, draw_rect, style, None);
        return;
    }

    if node.decode_error.is_some() {
        clear_image_region(f, draw_rect, style);
        render_placeholder_frame_clipped(
            f,
            image_rect,
            draw_rect,
            style,
            Some("image decode error"),
        );
        return;
    }

    if image_clipped {
        let visible = visible_rect.unwrap_or(image_rect);
        if visible.is_empty() {
            return;
        }
        render_clipped_image(
            f,
            node,
            image_rect,
            visible,
            draw_rect,
            style,
            background_rgb,
        );
        return;
    }

    match resolve_protocol_async(node, image_rect, background_rgb) {
        ProtocolResolve::Ready(protocol) | ProtocolResolve::Stale(protocol) => {
            protocol.render(f, to_ratatui_rect(image_rect));
        }
        ProtocolResolve::Pending => {
            clear_image_region(f, draw_rect, style);
            render_placeholder_frame(f, image_rect, style, None);
        }
        ProtocolResolve::Unavailable => {
            clear_image_region(f, draw_rect, style);

            let fallback = node
                .alt
                .as_deref()
                .or(node.decode_error.as_deref())
                .unwrap_or("[image]");
            let line = Line::from(vec![Span::styled(fallback.to_string(), style)]);
            f.render_widget(Paragraph::new(line), to_ratatui_rect(image_rect));
        }
    }
}

/// Draw the `visible` cells of an image laid out over `image_rect`.
///
/// Kitty placeholders clip a full-size encode in place. Every other protocol draws one picture per
/// escape, so the visible cells are cut from the pixels and encoded on their own - synchronously
/// while that stays cheap, so scrolling a thumbnail does not blank it for a frame at every step.
fn render_clipped_image(
    f: &mut ratatui::Frame<'_>,
    node: &ImageNode,
    image_rect: Rect,
    visible: Rect,
    draw_rect: Rect,
    style: ratatui::style::Style,
    background_rgb: Option<(u8, u8, u8)>,
) {
    /// Visible pixels up to which a crop is encoded inside the paint.
    const SYNC_CROP_MAX_PIXELS: u32 = 512 * 512;

    let encoder = async_encoder();
    if let Some(full) = build_encode_request(node, image_rect, background_rgb)
        && let Some(protocol) = encoder.cache_get(&full.key)
        && protocol.render_clipped(f, image_rect, visible)
    {
        return;
    }

    let Some(mut request) = build_encode_request(node, visible, background_rgb) else {
        clear_image_region(f, draw_rect, style);
        return;
    };
    request.key.crop = Some(CellCrop {
        x: (visible.x - image_rect.x) as u16,
        y: (visible.y - image_rect.y) as u16,
        full_width: image_rect.w,
        full_height: image_rect.h,
    });

    let protocol = encoder.cache_get(&request.key).or_else(|| {
        let font_size = image_support::picker_snapshot().font_size();
        let pixels = u32::from(visible.w)
            * u32::from(font_size.width)
            * u32::from(visible.h)
            * u32::from(font_size.height);
        if pixels <= SYNC_CROP_MAX_PIXELS {
            encoder.encode_synchronously(request)
        } else {
            encoder.enqueue(request);
            None
        }
    });
    match protocol {
        Some(protocol) => protocol.render(f, to_ratatui_rect(visible)),
        None => {
            clear_image_region(f, draw_rect, style);
            render_placeholder_frame_clipped(f, image_rect, draw_rect, style, None);
        }
    }
}

pub(crate) fn render_image_inline_fallback(
    f: &mut ratatui::Frame<'_>,
    node: &ImageNode,
    theme: &Theme,
    rect: Rect,
    clip_rect: Option<Rect>,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }

    let draw_rect = clip_rect
        .map(|clip| rect.intersection(&clip))
        .unwrap_or(rect);
    if draw_rect.is_empty() {
        return;
    }

    let image_rect = resolve_image_render_rect(node, rect);
    let fallback_rect = image_rect.intersection(&draw_rect);
    let mut style = to_ratatui_style(resolve_base_style(theme, node.style));
    if style.bg.is_none()
        && let Some((r, g, b)) = sample_background_rgb(f, draw_rect)
    {
        style.bg = Some(ratatui::style::Color::Rgb(r, g, b));
    }

    clear_image_region(f, draw_rect, style);

    let fallback = node
        .alt
        .as_deref()
        .unwrap_or("[image unavailable in inline mode]");
    let line = Line::from(vec![Span::styled(fallback.to_string(), style)]);
    let paragraph = Paragraph::new(line).alignment(Alignment::Center);
    f.render_widget(paragraph, to_ratatui_rect(fallback_rect));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_encode_wakes_the_event_loop_while_registered() {
        let wake = crate::callback::CommandWake::default();
        {
            let _guard = super::wake_on_protocol_ready(&wake);
            super::wake_for_ready_protocol();
            assert!(
                wake.wait(std::time::Duration::ZERO),
                "registered loop is woken"
            );
        }
        super::wake_for_ready_protocol();
        assert!(
            !wake.wait(std::time::Duration::ZERO),
            "an exited loop is no longer woken"
        );
    }

    /// A mark must survive a buffer diff as one narrow cell, round-trip its index, and never match
    /// anything a widget draws, private-use icons included.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn capture_image_marks_are_one_cell_and_never_text() {
        use unicode_width::UnicodeWidthStr as _;

        for index in [0, 1, 239, 240, CAPTURE_IMAGE_LIMIT - 1] {
            let mark = capture_image_mark(index);
            assert_eq!(mark.width(), 1, "mark {index} must be one cell wide");
            assert_eq!(capture_image_mark_index(&mark), Some(index));
        }
        for text in [
            " ",
            "a",
            "\u{F0000}",
            "\u{F05B2}",
            "\u{10F000}",
            "\u{10EEEE}",
            "\u{FFFF}",
            "",
        ] {
            assert_eq!(capture_image_mark_index(text), None, "{text:?}");
        }
        let mut longer = capture_image_mark(3);
        longer.push('x');
        assert_eq!(capture_image_mark_index(&longer), None);
    }

    /// A hole in the middle of a row must split it, and stacked holes must merge, so a placeholder
    /// walk never writes into a cell an overlay is about to own.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn overlay_rects_punch_holes_in_a_placeholder_row() {
        let hole = ratatui::layout::Rect {
            x: 4,
            y: 1,
            width: 3,
            height: 1,
        };
        assert_eq!(
            uncovered_x_spans(0, 10, 1, &[hole]),
            vec![(0, 4), (7, 10)],
            "the walk has to resume after the overlay, not cover it"
        );
        assert_eq!(
            uncovered_x_spans(0, 10, 0, &[hole]),
            vec![(0, 10)],
            "a hole on another row must not punch this one"
        );
        let overlap = ratatui::layout::Rect {
            x: 5,
            y: 1,
            width: 4,
            height: 1,
        };
        assert_eq!(
            uncovered_x_spans(0, 10, 1, &[hole, overlap]),
            vec![(0, 4), (9, 10)],
            "overlapping overlays are one cut, not a gap between them"
        );
        let full = ratatui::layout::Rect {
            x: 0,
            y: 1,
            width: 10,
            height: 1,
        };
        assert!(
            uncovered_x_spans(0, 10, 1, &[full]).is_empty(),
            "a row the overlay owns entirely has no placeholders"
        );
    }

    /// A placement with nowhere to draw must be found out before it is decoded, not after: the
    /// discovery is worth a whole frame of pipeline.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_placement_entirely_under_an_overlay_is_known_to_be_invisible() {
        let area = ratatui::layout::Rect {
            x: 2,
            y: 2,
            width: 6,
            height: 3,
        };
        clear_image_occlusions();
        assert!(
            !image_area_fully_occluded(area),
            "nothing is covered when nothing occludes"
        );

        set_image_occlusions(vec![ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 20,
            height: 4,
        }]);
        assert!(
            !image_area_fully_occluded(area),
            "a placement whose last row shows is still worth drawing"
        );

        set_image_occlusions(vec![ratatui::layout::Rect {
            x: 0,
            y: 0,
            width: 20,
            height: 20,
        }]);
        assert!(
            image_area_fully_occluded(area),
            "every row covered means the frame is decoded for nobody"
        );

        // Two overlays that only cover it between them still cover it.
        set_image_occlusions(vec![
            ratatui::layout::Rect {
                x: 0,
                y: 0,
                width: 5,
                height: 20,
            },
            ratatui::layout::Rect {
                x: 5,
                y: 0,
                width: 15,
                height: 20,
            },
        ]);
        assert!(
            image_area_fully_occluded(area),
            "adjacent overlays leave no gap to draw into"
        );
        clear_image_occlusions();
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_local_dialog_still_to_draw_is_a_hole_until_it_draws() {
        use crate::backend::ratatui_backend::renderers::image_effects::{
            PendingImageLayer, clear_pending_image_effects, image_effects_applied,
            set_pending_image_effects,
        };

        let area = ratatui::layout::Rect::new(2, 2, 6, 3);
        let dialog = crate::core::node::NodeId::new(7, 0);
        clear_image_occlusions();
        set_pending_image_effects(PendingImageLayer {
            occlusions: vec![(dialog, ratatui::layout::Rect::new(0, 0, 20, 20))],
            draws_images: true,
            ..PendingImageLayer::default()
        });
        assert!(image_area_fully_occluded(area), "the dialog will cover it");
        image_effects_applied(dialog);
        assert!(
            !image_area_fully_occluded(area),
            "an image drawn after the dialog is drawn over it"
        );
        clear_pending_image_effects();
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn scoped_terminal_layer_holes_restore_the_frame_wide_occlusions() {
        let area = ratatui::layout::Rect::new(0, 0, 2, 1);
        set_image_occlusions(vec![ratatui::layout::Rect::new(0, 0, 1, 1)]);
        assert!(!image_area_fully_occluded(area));

        {
            let _scope = push_image_occlusions([ratatui::layout::Rect::new(1, 0, 1, 1)]);
            assert!(
                image_area_fully_occluded(area),
                "the lower terminal sees both the overlay and floating-pane holes"
            );
        }

        assert!(
            !image_area_fully_occluded(area),
            "the upper terminal must not inherit the lower terminal's pane hole"
        );
        clear_image_occlusions();
    }

    /// Overlay columns stay writable so later paint can put text there; uncovered cells stay Skip
    /// so the first-cell walk is the only thing that draws them.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_kitty_row_does_not_skip_cells_under_an_opaque_overlay() {
        let kitty = CompressedKitty {
            id: 7,
            z_index: 0,
            pixels: (1, 1),
            upload: Arc::new(KittyUpload {
                cache_key: OnceLock::new(),
                native_lease: OnceLock::new(),
                transmit: Mutex::new(None),
                attempted: AtomicBool::new(false),
                reused: AtomicBool::new(false),
                placeholder_prefix: String::new(),
                id_extra: crate::widgets::kitty_diacritic(0),
                shared: Mutex::new(None),
                file: Mutex::new(None),
            }),
            id_color: "\x1b[38;2;1;2;3m".into(),
            id_extra: 0,
            size: ratatui::layout::Size {
                width: 10,
                height: 2,
            },
        };
        set_image_occlusions(vec![ratatui::layout::Rect {
            x: 4,
            y: 0,
            width: 3,
            height: 1,
        }]);
        let backend = ratatui::backend::TestBackend::new(10, 2);
        let mut terminal = ratatui::Terminal::new(backend).expect("terminal");
        terminal
            .draw(|f| {
                kitty.render(
                    f,
                    ratatui::layout::Rect {
                        x: 0,
                        y: 0,
                        width: 10,
                        height: 2,
                    },
                );
                let buffer = f.buffer_mut();
                std::assert_matches!(
                    buffer.cell((0, 0)).map(|cell| cell.diff_option),
                    Some(CellDiffOption::ForcedWidth(_)),
                    "the first uncovered cell carries the row walk"
                );
                for x in [1, 2, 3] {
                    assert_eq!(
                        buffer.cell((x, 0)).map(|cell| cell.diff_option),
                        Some(CellDiffOption::Skip),
                        "uncovered cell {x} should be drawn by the walk, not the diff"
                    );
                }
                for x in 4..7 {
                    assert_ne!(
                        buffer.cell((x, 0)).map(|cell| cell.diff_option),
                        Some(CellDiffOption::Skip),
                        "overlay cell {x} must remain writable for the modal"
                    );
                }
                std::assert_matches!(
                    buffer.cell((7, 0)).map(|cell| cell.diff_option),
                    Some(CellDiffOption::ForcedWidth(_)),
                    "the run to the right of the overlay is a new walk, not a gap in the first one"
                );
                for x in [8, 9] {
                    assert_eq!(
                        buffer.cell((x, 0)).map(|cell| cell.diff_option),
                        Some(CellDiffOption::Skip),
                        "uncovered cell {x} should be drawn by the walk, not the diff"
                    );
                }
            })
            .expect("draw");
        assert_eq!(
            painted_image_occlusions(),
            vec![ratatui::layout::Rect::new(4, 0, 3, 1)],
            "only holes touched by a real placeholder walk need forced repaint"
        );
        clear_image_occlusions();
    }

    /// A picture the size of its box, or a little over, is the host's to scale; a picture many times
    /// the size of its box is not.
    ///
    /// This is what a program redrawing its whole window costs or does not cost. Scaling here means
    /// resampling every pixel of every frame - nine milliseconds against two tenths for handing the
    /// frame over as it arrived - so the case that has to stay on the cheap side is a window drawn
    /// at some multiple of the cell resolution, which is what any program asking the terminal how
    /// big a cell is will produce.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_frame_near_its_box_is_scaled_by_the_host_and_a_far_larger_one_here() {
        fn image(width: u32, height: u32) -> image::DynamicImage {
            image::DynamicImage::ImageRgb8(image::RgbImage::new(width, height))
        }

        assert!(
            host_scales_into_cells(ImageFit::Scale, &image(880, 440), 880, 440),
            "a frame already the size of its box needs nothing done to it"
        );
        assert!(
            host_scales_into_cells(ImageFit::Contain, &image(1760, 880), 880, 440),
            "twice the cell resolution is the case worth passing on whole"
        );
        assert!(
            !host_scales_into_cells(ImageFit::Scale, &image(4000, 3000), 880, 440),
            "a photograph shown small is worth shrinking once here"
        );
        assert!(
            !host_scales_into_cells(ImageFit::Crop, &image(900, 450), 880, 440),
            "a crop chooses which pixels to keep, which a box size cannot express"
        );
        assert!(
            !host_scales_into_cells(ImageFit::Scale, &image(880, 440), 0, 0),
            "a box with no pixels in it is not a box to scale into"
        );
    }

    /// A cover fills its box at any source size: a small wide image is scaled up to the box
    /// height and loses its sides, a tall one loses its top and bottom.
    #[test]
    fn cover_fills_the_box_and_crops_the_overflow_evenly() {
        let mut wide = image::RgbImage::new(40, 10);
        for (x, _, pixel) in wide.enumerate_pixels_mut() {
            *pixel = if (10..30).contains(&x) {
                image::Rgb([255, 255, 255])
            } else {
                image::Rgb([0, 0, 0])
            };
        }
        let covered = cover_image(&image::DynamicImage::ImageRgb8(wide), 80, 80);
        assert_eq!((covered.width(), covered.height()), (80, 80));
        let covered = covered.to_rgb8();
        assert_eq!(covered.get_pixel(0, 40), &image::Rgb([255, 255, 255]));
        assert_eq!(covered.get_pixel(79, 40), &image::Rgb([255, 255, 255]));

        let tall = image::DynamicImage::ImageRgb8(image::RgbImage::new(10, 400));
        let covered = cover_image(&tall, 90, 30);
        assert_eq!((covered.width(), covered.height()), (90, 30));
    }

    /// An image scrolled one row out of the top of its view keeps the rows below: the crop is cut
    /// from the image as laid out at full size, not squeezed into the visible rows.
    #[test]
    fn a_crop_keeps_the_visible_cells_of_the_full_layout() {
        let mut halves = image::RgbaImage::new(20, 40);
        for (_, y, pixel) in halves.enumerate_pixels_mut() {
            *pixel = if y < 20 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            };
        }
        let crop = CellCrop {
            x: 0,
            y: 1,
            full_width: 2,
            full_height: 2,
        };
        let mut key = key(1);
        (key.width, key.height, key.crop, key.fit) = (2, 1, Some(crop), ImageFit::Crop);
        let request = EncodeRequest::new(
            1,
            key,
            Arc::new(image::DynamicImage::ImageRgba8(halves)),
            CacheRetention::Variants,
        );

        let cropped = crop_to_visible_cells(&request, (10, 20).into(), crop).to_rgba8();
        assert_eq!((cropped.width(), cropped.height()), (20, 20));
        assert!(
            cropped
                .pixels()
                .all(|pixel| *pixel == image::Rgba([0, 0, 255, 255]))
        );
    }

    /// A Kitty placement whose top row is above the screen starts its first visible row at image
    /// row one, and draws nothing outside the clip.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn clipped_kitty_placeholders_name_the_rows_they_show() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::new(40, 60));
        let protocol = CompressedKitty::new(&image, ratatui::layout::Size::new(4, 3), 7, 0)
            .expect("kitty encode should succeed");
        let area = ratatui::layout::Rect::new(0, 0, 6, 3);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(area.width, area.height))
                .expect("terminal should init");
        terminal
            .draw(|f| {
                protocol.render_clipped(f, (1, -1), ratatui::layout::Rect::new(0, 0, 6, 1));
            })
            .expect("render should succeed");
        let buffer = terminal.backend().buffer();

        let first = buffer[(1, 0)].symbol();
        let row_one = format!(
            "{}{}",
            crate::widgets::kitty_diacritic(1),
            crate::widgets::kitty_diacritic(0)
        );
        assert!(
            first.contains(&row_one),
            "first visible row should name image row 1, got {first:?}"
        );
        assert_eq!(
            buffer[(0, 0)].symbol(),
            " ",
            "left of the image stays empty"
        );
        for x in 0..area.width {
            assert_eq!(
                buffer[(x, 1)].symbol(),
                " ",
                "row below the clip stays empty"
            );
        }
    }

    /// A picture scaled into a box it does not fill is centered on the spare axis; a crop stays at
    /// the top-left, where the pixels it kept came from.
    #[test]
    fn fitted_pictures_are_centered_in_their_box() {
        let rect_for = |width: u32, height: u32, fit: ImageFit| {
            let mut node = ImageNode::from(crate::widgets::Image::from_bytes(Vec::new()).fit(fit));
            node.decoded = Some(Arc::new(image::DynamicImage::new_rgba8(width, height)));
            let bounds = Rect {
                x: 2,
                y: 1,
                w: 40,
                h: 20,
            };
            let rect = resolve_image_render_rect(&node, bounds);
            (rect.x, rect.y, rect.w, rect.h)
        };
        // 10x20 pixel cells: a 2:1 picture fills the width and half the height.
        assert_eq!(rect_for(200, 100, ImageFit::Scale), (2, 6, 40, 10));
        assert_eq!(rect_for(100, 200, ImageFit::Scale), (12, 1, 20, 20));
        assert_eq!(rect_for(100, 100, ImageFit::Contain), (17, 8, 10, 5));
        assert_eq!(rect_for(100, 100, ImageFit::Crop), (2, 1, 10, 5));
    }

    fn dim_half() -> PixelEffect {
        BackdropBackgroundEffect::from_style(crate::style::Style::new().dim_by(0.5), None)
            .expect("a dim changes backgrounds")
            .into()
    }

    /// The fast paths in [`Recolorer`] give exactly the colors of the effects they stand in for,
    /// alone and stacked, whether they use per-channel tables or not.
    #[test]
    fn the_recolorer_matches_the_effects_it_stands_in_for() {
        use crate::style::{Color, ColorTransform, Style};

        let terminal_bg = Some(ratatui::style::Color::Rgb(18, 20, 28));
        let styles = [
            Style::new().dim_by(0.6),
            Style::new().tint_by(Color::Rgb(0, 0, 40), 0.5),
            Style::new().lighten_by(0.3),
            Style::new().transform_bg(ColorTransform::elevate(0.5)),
            Style::new().transform_bg(ColorTransform::opacity(0.4)),
            Style::new().transform_bg(ColorTransform::OpacityToward {
                factor: 0.3.into(),
                target: Color::Rgb(200, 10, 90),
            }),
            Style::new().bg(Color::Rgb(40, 40, 40)).dim_by(0.2),
            Style::new()
                .bg(Color::Reset)
                .tint_by(Color::Rgb(90, 0, 0), 0.3),
            Style::new().bg(Color::Blue).dim_by(0.4),
        ];
        let effects: Vec<_> = styles
            .iter()
            .map(|style| BackdropBackgroundEffect::from_style(*style, terminal_bg).unwrap())
            .collect();
        let mut seed = 0x2545_f491_u32;
        let colors: Vec<[u8; 3]> = (0..2000)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                [seed as u8, (seed >> 8) as u8, (seed >> 16) as u8]
            })
            .chain([[0; 3], [255; 3], [255, 0, 0], [0, 255, 0], [0, 0, 255]])
            .collect();

        let full = ratatui::layout::Rect::new(0, 0, 1, 1);
        let mut stacks: Vec<Vec<BackdropBackgroundEffect>> =
            effects.iter().map(|effect| vec![*effect]).collect();
        stacks.push(vec![effects[0], effects[1]]);
        stacks.push(vec![effects[1], effects[3], effects[0]]);
        for stack in stacks {
            let mask = BackdropMask {
                columns: 1,
                rows: 1,
                layers: stack
                    .iter()
                    .map(|effect| (full, (*effect).into()))
                    .collect(),
            };
            let layers = (1u64 << stack.len()) - 1;
            let mut recolorer = Recolorer::new(&mask);
            for &rgb in &colors {
                let expected = stack
                    .iter()
                    .fold((rgb[0], rgb[1], rgb[2]), |color, effect| {
                        effect.apply_rgb(color)
                    });
                assert_eq!(
                    recolorer.recolor(layers, rgb),
                    [expected.0, expected.1, expected.2],
                    "{rgb:?} under {stack:?}"
                );
            }
        }
    }

    /// A photo under an effect that mixes channels has more colors than are worth computing one by
    /// one: the first ones stay exact, and each later one is the exact color of an input at most two
    /// levels away per channel.
    #[test]
    fn photographic_pixels_past_the_budget_are_computed_at_fewer_levels() {
        use crate::style::{ColorTransform, Style};

        let elevate = BackdropBackgroundEffect::from_style(
            Style::new().transform_bg(ColorTransform::elevate(0.5)),
            None,
        )
        .unwrap();
        assert!(!elevate.is_per_channel());
        let mask = BackdropMask {
            columns: 1,
            rows: 1,
            layers: vec![(ratatui::layout::Rect::new(0, 0, 1, 1), elevate.into())],
        };
        let exact = |rgb: [u8; 3]| {
            let (r, g, b) = elevate.apply_rgb((rgb[0], rgb[1], rgb[2]));
            [r, g, b]
        };
        let mut recolorer = Recolorer::new(&mask);
        let color = |index: usize| {
            let packed = (index as u32).wrapping_mul(2_654_435_761) >> 8;
            [packed as u8, (packed >> 8) as u8, (packed >> 16) as u8]
        };

        for index in 0..Recolorer::EXACT_BUDGET {
            assert_eq!(recolorer.recolor(1, color(index)), exact(color(index)));
        }
        let nearest = |rgb: [u8; 3]| rgb.map(|value| value / 4 * 4 + 2);
        for index in Recolorer::EXACT_BUDGET..Recolorer::EXACT_BUDGET + 20_000 {
            let rgb = color(index);
            assert!(
                rgb.iter()
                    .zip(nearest(rgb))
                    .all(|(value, near)| value.abs_diff(near) <= 2)
            );
            assert_eq!(recolorer.recolor(1, rgb), exact(nearest(rgb)), "{rgb:?}");
        }
        assert!(matches!(
            recolorer.mappings[0].1,
            Mapping::Mixed {
                quantized: Some(_),
                ..
            }
        ));
    }

    /// The exact budget counts distinct colors, so a small palette whose colors share a hash slot
    /// stays exact however many pixels repeat them.
    #[test]
    fn a_small_palette_stays_exact_however_often_its_colors_collide() {
        use crate::style::{ColorTransform, Style};

        let elevate = BackdropBackgroundEffect::from_style(
            Style::new().transform_bg(ColorTransform::elevate(0.5)),
            None,
        )
        .unwrap();
        let mask = BackdropMask {
            columns: 1,
            rows: 1,
            layers: vec![(ratatui::layout::Rect::new(0, 0, 1, 1), elevate.into())],
        };
        let exact = |rgb: [u8; 3]| {
            let (r, g, b) = elevate.apply_rgb((rgb[0], rgb[1], rgb[2]));
            [r, g, b]
        };
        let mut recolorer = Recolorer::new(&mask);
        // `[0, 0, 4]` and `[0, 69, 51]` hash to the same slot; `[0, 42, 198]` shared one with the
        // first in an earlier direct-mapped cache.
        let palette = [[0, 0, 4], [0, 69, 51], [0, 42, 198]];
        for i in 0..=Recolorer::EXACT_BUDGET * 2 {
            let rgb = palette[i % palette.len()];
            assert_eq!(
                recolorer.recolor(1, rgb),
                exact(rgb),
                "{rgb:?} at pixel {i}"
            );
        }
        assert_eq!(recolorer.exact_len, palette.len());
        assert!(matches!(
            recolorer.mappings[0].1,
            Mapping::Mixed {
                quantized: None,
                ..
            }
        ));
    }

    fn cells(x: i16, y: i16, w: u16, h: u16) -> Rect {
        Rect { x, y, w, h }
    }

    /// Runs `body` with `backdrops` installed, and clears them even if it panics.
    fn with_backdrops<R>(backdrops: Vec<ImageBackdrop>, body: impl FnOnce() -> R) -> R {
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) {
                clear_image_backdrops();
            }
        }
        let _clear = Clear;
        set_image_backdrops(backdrops);
        body()
    }

    /// A backdrop over the right half of an image dims the pixels of the cells it covers and
    /// leaves the rest, down to the cell edge, as they were.
    #[test]
    fn only_the_cells_a_backdrop_covers_dim() {
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            40,
            20,
            image::Rgb([200, 100, 50]),
        ));
        let mask = with_backdrops(
            vec![ImageBackdrop {
                rect: ratatui::layout::Rect::new(12, 0, 10, 10),
                effect: dim_half(),
            }],
            || backdrop_mask_for(cells(10, 3, 4, 1)).expect("half the image is covered"),
        );
        assert_eq!(mask.layers[0].0, ratatui::layout::Rect::new(2, 0, 2, 1));

        let dimmed = mask.apply(&image, (10, 20), None).to_rgb8();
        let lit = image::Rgb([200, 100, 50]);
        let dark = image::Rgb([100, 50, 25]);
        for x in 0..40 {
            let expected = if x < 20 { lit } else { dark };
            assert_eq!(*dimmed.get_pixel(x, 10), expected, "pixel column {x}");
        }
    }

    /// Pixels map to cells the way the host lays the image out: fitted from the top-left, so a
    /// half-height picture ends inside the first row and a backdrop over the second row misses it.
    #[test]
    fn a_mask_follows_the_fitted_layout_not_a_stretch() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            20,
            10,
            image::Rgba([200, 100, 50, 255]),
        ));
        let mask = BackdropMask {
            columns: 2,
            rows: 2,
            layers: vec![(ratatui::layout::Rect::new(0, 1, 2, 1), dim_half())],
        };
        let dimmed = mask.apply(&image, (10, 20), None).to_rgba8();
        assert!(
            dimmed.pixels().all(|pixel| pixel.0 == [200, 100, 50, 255]),
            "a 20x10 picture in a 20x40 box is drawn in the top 10 pixel rows only"
        );
    }

    /// Alpha is the picture's shape, not its color, so it is kept; a protocol without alpha
    /// composites onto its background first, and that composite is what dims.
    #[test]
    fn dimming_keeps_alpha_unless_the_protocol_flattens() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            10,
            20,
            image::Rgba([200, 100, 50, 0]),
        ));
        let mask = BackdropMask {
            columns: 1,
            rows: 1,
            layers: vec![(ratatui::layout::Rect::new(0, 0, 1, 1), dim_half())],
        };
        let kept = mask.apply(&image, (10, 20), None).to_rgba8();
        assert_eq!(kept.get_pixel(0, 0).0[3], 0);
        let flattened = mask.apply(&image, (10, 20), Some((80, 40, 20))).to_rgba8();
        assert_eq!(flattened.get_pixel(0, 0).0, [40, 20, 10, 255]);
    }

    #[test]
    fn nothing_is_masked_outside_a_backdrop_or_without_one() {
        assert!(backdrop_mask_for(cells(0, 0, 4, 2)).is_none());
        let mask = with_backdrops(
            vec![ImageBackdrop {
                rect: ratatui::layout::Rect::new(10, 10, 5, 5),
                effect: dim_half(),
            }],
            || backdrop_mask_for(cells(0, 0, 4, 2)),
        );
        assert!(
            mask.is_none(),
            "a backdrop elsewhere does not touch the image"
        );
    }

    /// Half blocks are cells the backdrop dims itself, so their pixels must not be dimmed as well.
    #[test]
    fn half_blocks_are_left_for_the_backdrop_to_dim() {
        let backdrops = vec![ImageBackdrop {
            rect: ratatui::layout::Rect::new(0, 0, 20, 10),
            effect: dim_half(),
        }];
        with_backdrops(backdrops, || {
            let area = cells(0, 0, 4, 2);
            assert!(live_backdrop_mask(area, ImageProtocol::Halfblocks).is_none());
            for protocol in [
                ImageProtocol::Kitty,
                ImageProtocol::Sixel,
                ImageProtocol::Iterm2,
            ] {
                assert!(
                    live_backdrop_mask(area, protocol).is_some(),
                    "{protocol:?} pixels must be dimmed before encoding"
                );
            }
        });
    }

    /// The dimmed encode is its own cache entry beside the undimmed one, so closing an overlay over
    /// unchanged pixels is a cache hit.
    #[test]
    fn dimmed_and_undimmed_encodes_are_cached_side_by_side() {
        let mask = Arc::new(BackdropMask {
            columns: 80,
            rows: 24,
            layers: vec![(ratatui::layout::Rect::new(0, 0, 80, 24), dim_half())],
        });
        let plain = request(7, 10);
        let dimmed = request(7, 10).with_backdrop(Some(Arc::clone(&mask)));
        assert_ne!(plain.key, dimmed.key);
        assert_ne!(dimmed.key.backdrop, 0);
        assert_eq!(
            request(7, 10).with_backdrop(None).key,
            plain.key,
            "no backdrop is the plain key"
        );

        let mut cache = ImageRenderCache::default();
        cache.insert(7, plain.key, protocol(), 10, CacheRetention::LatestOnly);
        cache.insert(7, dimmed.key, protocol(), 10, CacheRetention::LatestOnly);
        assert!(cache.get(&dimmed.key).is_some(), "the overlay is open");
        assert!(
            cache.get(&plain.key).is_some(),
            "closing the overlay finds the undimmed encode still cached"
        );
        assert!(
            stream_encoding_compatible(7, &plain.key, 7, &dimmed.key),
            "the other variant bridges while one encodes"
        );
    }

    /// A terminal stream keeps one host image id across frames, so the dimmed variant needs its
    /// own: transmitting it under the shared id would overwrite the undimmed pixels on the host.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_dimmed_terminal_stream_gets_its_own_kitty_image() {
        let mask = Arc::new(BackdropMask {
            columns: 80,
            rows: 24,
            layers: vec![(ratatui::layout::Rect::new(0, 0, 80, 24), dim_half())],
        });
        let plain = request(7, 10);
        let dimmed = request(7, 10).with_backdrop(Some(mask));
        assert_ne!(kitty_image_id(&plain), kitty_image_id(&dimmed));
        assert_eq!(
            kitty_image_id(&dimmed),
            kitty_image_id(&request(7, 11).with_backdrop(dimmed.backdrop.clone())),
            "a dimmed stream is still one image across frames"
        );
    }

    /// The `Image` widget draws through the same host protocols as a terminal pane, so its pixels
    /// dim under a backdrop too, except as half blocks.
    #[test]
    fn an_image_widget_under_a_backdrop_encodes_a_dimmed_variant() {
        let request_for = |protocol: ImageProtocol| {
            let mut node = ImageNode::from(
                crate::widgets::Image::from_bytes(Vec::new())
                    .fit(ImageFit::Scale)
                    .protocol(protocol),
            );
            node.decoded = Some(Arc::new(image::DynamicImage::new_rgba8(40, 40)));
            build_encode_request(&node, cells(2, 1, 4, 2), None).expect("a decoded image")
        };
        let plain = request_for(ImageProtocol::Kitty);
        assert_eq!(plain.key.backdrop, 0);

        with_backdrops(
            vec![ImageBackdrop {
                rect: ratatui::layout::Rect::new(0, 0, 20, 10),
                effect: dim_half(),
            }],
            || {
                let dimmed = request_for(ImageProtocol::Kitty);
                assert!(dimmed.backdrop.is_some());
                assert_ne!(dimmed.key, plain.key, "the dimmed encode caches apart");
                let half_blocks = request_for(ImageProtocol::Halfblocks);
                assert!(half_blocks.backdrop.is_none());
                assert_eq!(half_blocks.key.backdrop, 0);
            },
        );
    }

    /// The encoder puts the pixels through the mask before encoding, whatever the protocol.
    #[test]
    fn the_encoder_dims_before_it_encodes() {
        let red = Arc::new(image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            10,
            20,
            image::Rgb([200, 0, 0]),
        )));
        let mask = Arc::new(BackdropMask {
            columns: 1,
            rows: 1,
            layers: vec![(ratatui::layout::Rect::new(0, 0, 1, 1), dim_half())],
        });
        let mut key = key(1);
        (key.width, key.height) = (1, 1);
        let request =
            EncodeRequest::new(1, key, red, CacheRetention::LatestOnly).with_backdrop(Some(mask));
        let encoded = encode_request(&request).expect("half blocks encode");

        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).expect("terminal");
        terminal
            .draw(|f| encoded.render(f, f.area()))
            .expect("draw");
        let cell = terminal.backend().buffer()[(0, 0)].clone();
        assert!(
            [cell.fg, cell.bg].contains(&ratatui::style::Color::Rgb(100, 0, 0)),
            "the encoded cell carries the dimmed red, got {cell:?}"
        );
    }

    fn key(source_hash: u64) -> RenderCacheKey {
        RenderCacheKey {
            source_hash,
            frame_index: 0,
            width: 80,
            height: 24,
            crop: None,
            background_rgb: None,
            fit: ImageFit::Scale,
            protocol: ImageProtocol::Auto,
            resolved_protocol: ImageProtocol::Halfblocks,
            z_index: 0,
            backdrop: 0,
        }
    }

    fn request(stream_key: u64, source_hash: u64) -> EncodeRequest {
        EncodeRequest::new(
            stream_key,
            key(source_hash),
            Arc::new(image::DynamicImage::new_rgba8(1, 1)),
            CacheRetention::LatestOnly,
        )
    }

    fn protocol() -> Arc<EncodedProtocol> {
        Arc::new(EncodedProtocol::ratatui(
            Protocol::Halfblocks(Default::default()),
            ImageProtocol::Halfblocks,
        ))
    }

    fn pending_protocol() -> Arc<EncodedProtocol> {
        Arc::new(EncodedProtocol::ratatui(
            Protocol::Halfblocks(Default::default()),
            ImageProtocol::Kitty,
        ))
    }

    #[test]
    fn newer_frame_replaces_queued_work_for_the_same_stream() {
        let encoder = AsyncEncoder::default();
        encoder.enqueue(request(7, 10));
        encoder.enqueue(request(7, 11));

        let inner = encoder.inner.lock().unwrap();
        assert_eq!(inner.queue.iter().copied().collect::<Vec<_>>(), vec![7]);
        assert_eq!(inner.queued.len(), 1);
        assert_eq!(inner.queued.get(&7).unwrap().key.source_hash, 11);
    }

    #[test]
    fn previous_pixels_are_compatible_with_the_same_stream_only() {
        let previous = key(10);
        let next = key(11);

        assert!(stream_encoding_compatible(7, &previous, 7, &next));
        assert!(!stream_encoding_compatible(7, &previous, 8, &next));
    }

    #[test]
    fn previous_pixels_with_another_z_index_are_not_compatible() {
        let previous = key(10);
        let mut moved_behind_text = key(11);
        moved_behind_text.z_index = -1;

        assert!(!stream_encoding_compatible(
            7,
            &previous,
            7,
            &moved_behind_text
        ));
    }

    #[cfg(feature = "terminal-images")]
    fn kitty_protocol(sent: bool) -> Arc<EncodedProtocol> {
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        if sent {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
            terminal
                .draw(|frame| encoded.render(frame, frame.area()))
                .unwrap();
            let mut host =
                crate::backend::ratatui_backend::native_terminal::HostBackend::new(Vec::new());
            ratatui::backend::Backend::draw(
                &mut host,
                std::iter::once((0, 0, &terminal.backend().buffer()[(0, 0)])),
            )
            .unwrap();
            ratatui::backend::Backend::flush(&mut host).unwrap();
            assert!(!encoded.transmission_pending());
        }
        Arc::new(EncodedProtocol::CompressedKitty(encoded))
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn returning_to_earlier_terminal_pixels_sends_them_again() {
        let (green, blue) = (key(10), key(11));
        let mut cache = ImageRenderCache::default();
        cache.insert(
            7,
            green,
            kitty_protocol(true),
            10,
            CacheRetention::LatestOnly,
        );
        cache.insert(
            7,
            blue,
            kitty_protocol(true),
            10,
            CacheRetention::LatestOnly,
        );
        assert!(cache.get(&blue).is_some());
        assert!(
            cache.get(&green).is_none(),
            "the stream's host image now holds blue, so green must be encoded and sent again"
        );

        // Until the newer frame reaches the host, the image still holds the older one.
        let mut cache = ImageRenderCache::default();
        cache.insert(
            7,
            green,
            kitty_protocol(true),
            10,
            CacheRetention::LatestOnly,
        );
        cache.insert(
            7,
            blue,
            kitty_protocol(false),
            10,
            CacheRetention::LatestOnly,
        );
        assert!(cache.get(&green).is_some());

        // Under another backdrop the frame is a different host image, which blue does not touch.
        let mut cache = ImageRenderCache::default();
        let mut dimmed = green;
        dimmed.backdrop = 1;
        cache.insert(
            7,
            dimmed,
            kitty_protocol(true),
            10,
            CacheRetention::LatestOnly,
        );
        cache.insert(
            7,
            blue,
            kitty_protocol(true),
            10,
            CacheRetention::LatestOnly,
        );
        assert!(cache.get(&dimmed).is_some());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn discarded_frame_keeps_its_kitty_upload_pending() {
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        terminal
            .draw(|frame| encoded.render(frame, frame.area()))
            .unwrap();
        // Rendering into an offscreen/discarded buffer is not delivery to the host terminal.
        assert!(encoded.transmission_pending());
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(Vec::new());
        ratatui::backend::Backend::draw(
            &mut host,
            std::iter::once((0, 0, &terminal.backend().buffer()[(0, 0)])),
        )
        .unwrap();
        assert!(encoded.transmission_pending());
        ratatui::backend::Backend::flush(&mut host).unwrap();
        assert!(!encoded.transmission_pending());
        terminal
            .draw(|frame| encoded.render(frame, frame.area()))
            .unwrap();
        assert!(
            !terminal.backend().buffer()[(0, 0)]
                .symbol()
                .contains("\x1b_G")
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn clipped_upload_moves_before_the_first_surviving_placeholder() {
        begin_kitty_frame();
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 3),
            ratatui::layout::Size::new(1, 3),
            0x80ab_cdef,
            0,
        )
        .unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 3)).unwrap();
        terminal
            .draw(|frame| encoded.render(frame, frame.area()))
            .unwrap();
        let mut output = Vec::new();
        {
            let mut host =
                crate::backend::ratatui_backend::native_terminal::HostBackend::new(&mut output);
            // A startup effect removed row zero, including its original transmission.
            ratatui::backend::Backend::draw(
                &mut host,
                (1..3).map(|y| (0, y, &terminal.backend().buffer()[(0, y)])),
            )
            .unwrap();
            ratatui::backend::Backend::flush(&mut host).unwrap();
        }
        let output = String::from_utf8(output).unwrap();
        assert_eq!(output.matches("\x1b_G").count(), 1);
        assert!(
            output.find("\x1b_G").unwrap()
                < output.find(crate::widgets::KITTY_PLACEHOLDER).unwrap()
        );
        assert!(!encoded.transmission_pending());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_relocated_upload_is_not_sent_again_at_its_original_cell() {
        begin_kitty_frame();
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 2),
            ratatui::layout::Size::new(1, 2),
            7,
            0,
        )
        .unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 2)).unwrap();
        terminal
            .draw(|frame| encoded.render(frame, frame.area()))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let PreparedKittyDraw { cells, uploads, .. } = HostKittyUploads::default()
            .prepare([(0, 1, &buffer[(0, 1)]), (0, 0, &buffer[(0, 0)])].into_iter())
            .unwrap();
        assert_eq!(uploads.len(), 1);
        assert!(cells[0].2.symbol().starts_with("\x1b_G"));
        assert!(!cells[1].2.symbol().contains("\x1b_G"));
        begin_kitty_frame();
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn queued_upload_survives_cache_eviction_until_host_write() {
        begin_kitty_frame();
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        let upload = Arc::downgrade(&encoded.upload);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        terminal
            .draw(|frame| encoded.render(frame, frame.area()))
            .unwrap();
        drop(encoded);
        assert!(upload.upgrade().is_some());
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(Vec::new());
        ratatui::backend::Backend::draw(
            &mut host,
            std::iter::once((0, 0, &terminal.backend().buffer()[(0, 0)])),
        )
        .unwrap();
        assert!(upload.upgrade().is_some());
        ratatui::backend::Backend::flush(&mut host).unwrap();
        assert!(upload.upgrade().is_none());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn next_frame_releases_discarded_uploads() {
        begin_kitty_frame();
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        let upload = Arc::downgrade(&encoded.upload);
        encoded.pending_transmission().unwrap();
        drop(encoded);
        assert!(upload.upgrade().is_some());
        begin_kitty_frame();
        assert!(upload.upgrade().is_none());
    }

    #[cfg(feature = "terminal-images")]
    #[derive(Clone, Default)]
    struct GraphicsOutput(std::rc::Rc<RefCell<Vec<u8>>>);

    #[cfg(feature = "terminal-images")]
    impl std::io::Write for GraphicsOutput {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[cfg(feature = "terminal-images")]
    fn paint_terminal_scene(
        screen: &mut crate::widgets::TerminalScreen,
        frame: &mut ratatui::Terminal<ratatui::backend::TestBackend>,
        host: &mut crate::backend::ratatui_backend::native_terminal::HostBackend<GraphicsOutput>,
        output: &GraphicsOutput,
    ) -> String {
        use ratatui::backend::Backend;
        use std::hash::{Hash, Hasher};
        let before = output.0.borrow().len();
        let area = frame.get_frame().area();
        let snapshot = screen.render_snapshot();
        let placements =
            crate::widgets::composite_terminal_images(&snapshot.images, area.width, area.height);
        let use_placements = crate::widgets::terminal_images_use_placements(
            &placements,
            image_support::host_is_behind_tmux(),
        );
        begin_kitty_frame();
        frame
            .draw(|f| {
                for placement in &placements {
                    let mut stream = std::collections::hash_map::DefaultHasher::new();
                    (
                        placement.image.stream_namespace(),
                        placement.image_id,
                        placement.source_crop,
                    )
                        .hash(&mut stream);
                    let stream = stream.finish();
                    let mut source = std::collections::hash_map::DefaultHasher::new();
                    (stream, placement.image.source_hash()).hash(&mut source);
                    let crop = placement.source_crop;
                    assert!(draw_encoded_image(
                        f,
                        ratatui::layout::Rect::new(
                            placement.col as u16,
                            placement.row as u16,
                            placement.cols,
                            placement.rows
                        ),
                        stream,
                        source.finish(),
                        placement.z,
                        TerminalImageRender {
                            alive: placement.image.image_lifetime(),
                            use_placements
                        },
                        || {
                            let pixels = placement.image.pixels().unwrap();
                            crop.map_or_else(
                                || Arc::clone(pixels),
                                |c| Arc::new(pixels.crop_imm(c.x, c.y, c.width, c.height)),
                            )
                        },
                    ));
                }
            })
            .unwrap();
        // Send a whole buffer to exercise host suppression even when a text repaint includes an
        // unchanged image anchor. The real backend, upload acknowledgement and flush still run.
        let buffer = frame.backend().buffer();
        host.draw(
            (area.y..area.bottom())
                .flat_map(|y| (area.x..area.right()).map(move |x| (x, y, &buffer[(x, y)]))),
        )
        .unwrap();
        Backend::flush(host).unwrap();
        String::from_utf8(output.0.borrow()[before..].to_vec()).unwrap()
    }

    #[cfg(feature = "terminal-images")]
    fn evict_terminal_scene_encodes(screen: &mut crate::widgets::TerminalScreen, size: (u16, u16)) {
        use std::hash::{Hash, Hasher};
        let snapshot = screen.render_snapshot();
        let placements =
            crate::widgets::composite_terminal_images(&snapshot.images, size.0, size.1);
        let keys: HashSet<_> = placements
            .iter()
            .map(|placement| {
                let mut stream = std::collections::hash_map::DefaultHasher::new();
                (
                    placement.image.stream_namespace(),
                    placement.image_id,
                    placement.source_crop,
                )
                    .hash(&mut stream);
                let mut source = std::collections::hash_map::DefaultHasher::new();
                (stream.finish(), placement.image.source_hash()).hash(&mut source);
                source.finish()
            })
            .collect();
        let mut inner = async_encoder().inner.lock().unwrap();
        while let Some(index) = inner
            .cache
            .entries
            .iter()
            .position(|entry| keys.contains(&entry.key.source_hash))
        {
            inner.cache.remove_at(index);
        }
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn yazi_per_cell_stream_keeps_all_592_cells_and_is_quiet_on_repaint() {
        use crate::widgets::{TerminalCellSize, TerminalScreen};
        let _host = image_support::test_kitty_host((14, 32), true);
        let mut screen = TerminalScreen::new(16, 37, 0);
        screen.set_cell_size(TerminalCellSize::new(14, 32));
        let payload = BASE64.encode([100, 150, 200].repeat(512 * 512));
        screen.process_bytes(
            format!("\x1b_Ga=t,f=24,s=512,v=512,i=7,q=2;{payload}\x1b\\").as_bytes(),
        );
        for row in 0..16 {
            for col in 0..37 {
                let x = col * 512 / 37;
                let end = (col + 1) * 512 / 37;
                let id = row * 37 + col + 1;
                screen.process_bytes(format!(
                    "\x1b[{};{}H\x1b_Ga=p,i=7,p={id},x={x},y={},w={},h=32,c=1,r=1,z=-1,C=1,q=2;\x1b\\",
                    row + 1, col + 1, row * 32, end - x,
                ).as_bytes());
            }
        }
        let snapshot = screen.render_snapshot();
        assert_eq!(
            snapshot.images.len(),
            592,
            "every cell must survive ingestion"
        );
        assert!(
            snapshot
                .images
                .iter()
                .all(|p| p.image.geometry().unwrap().size == (14, 32))
        );
        let composed = crate::widgets::composite_terminal_images(&snapshot.images, 37, 16);
        assert_eq!(
            composed.len(),
            592,
            "aligned crops must bypass tile composition"
        );
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(37, 16)).unwrap();
        let output = GraphicsOutput::default();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(output.clone());
        let initial = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert_eq!(initial.matches("a=p,").count(), 592);
        assert_eq!(initial.matches("a=T,").count(), 592);
        evict_terminal_scene_encodes(&mut screen, (37, 16));
        let repaint = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert!(
            !repaint.contains("\x1b_G"),
            "static image emitted Kitty traffic: {repaint:?}"
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn an_image_placed_again_after_leaving_the_host_scene_uploads_again() {
        use crate::widgets::{TerminalCellSize, TerminalScreen};
        let _host = image_support::test_kitty_host((10, 20), true);
        let mut screen = TerminalScreen::new(4, 8, 0);
        screen.set_cell_size(TerminalCellSize::new(10, 20));
        let payload = BASE64.encode([100, 150, 200].repeat(20 * 40));
        screen
            .process_bytes(format!("\x1b_Ga=t,f=24,s=20,v=40,i=7,q=2;{payload}\x1b\\").as_bytes());
        let place = "\x1b[H\x1b_Ga=p,i=7,p=1,z=-1,C=1,q=2;\x1b\\";
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(8, 4)).unwrap();
        let output = GraphicsOutput::default();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(output.clone());
        screen.process_bytes(place.as_bytes());
        let initial = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert_eq!(initial.matches("a=T,").count(), 1);
        // Without a placement the host may evict the image to stay within its storage limit.
        screen.process_bytes(b"\x1b_Ga=d,d=i,i=7,p=1,q=2;\x1b\\");
        let removed = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert!(
            removed.contains("a=d,"),
            "placement must be deleted: {removed:?}"
        );
        // The encode is still cached and has handed its pixels over; placing the image again
        // must still carry a transmission, since the host copy may be gone.
        screen.process_bytes(place.as_bytes());
        let restored = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert_eq!(
            restored.matches("a=T,").count(),
            1,
            "an image placed again after leaving the host scene must be uploaded again: {restored:?}"
        );
        assert!(restored.contains("a=p,"));
        let repaint = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert!(
            !repaint.contains("\x1b_G"),
            "the restored image stays quiet: {repaint:?}"
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn changing_one_source_pixel_only_uploads_its_composed_tile() {
        use crate::widgets::{TerminalCellSize, TerminalScreen};
        let _host = image_support::test_kitty_host((2, 2), true);
        let mut screen = TerminalScreen::new(48, 160, 0);
        screen.set_cell_size(TerminalCellSize::new(2, 2));
        let mut pixels = [100, 150, 200, 255].repeat(320 * 96);
        let upload = |screen: &mut TerminalScreen, pixels: &[u8]| {
            let payload = BASE64.encode(pixels);
            screen.process_bytes(
                format!("\x1b[H\x1b_Ga=T,f=32,s=320,v=96,i=7,p=1,X=1,z=0,C=1,q=2;{payload}\x1b\\")
                    .as_bytes(),
            );
        };
        let mut frame =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(160, 48)).unwrap();
        let output = GraphicsOutput::default();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(output.clone());
        upload(&mut screen, &pixels);
        let initial = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert_eq!(initial.matches("a=T,").count(), 60);
        pixels[0] ^= 0xff;
        upload(&mut screen, &pixels);
        let update = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert_eq!(
            update.matches("a=T,").count(),
            1,
            "only one tile changed: {update:?}"
        );
        evict_terminal_scene_encodes(&mut screen, (160, 48));
        let repaint = paint_terminal_scene(&mut screen, &mut frame, &mut host, &output);
        assert!(
            !repaint.contains("\x1b_G"),
            "unchanged tiles emitted Kitty traffic: {repaint:?}"
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn ordinary_kitty_planes_preserve_text_and_cleanup_on_the_next_frame() {
        use ratatui::backend::Backend;
        begin_kitty_frame();
        let size = ratatui::layout::Size::new(1, 2);
        let base = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(10, 40),
            size,
            7,
            i32::MIN / 2 - 1,
        )
        .unwrap();
        let patch =
            CompressedKitty::new(&image::DynamicImage::new_rgba8(10, 40), size, 8, 1).unwrap();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 2)).unwrap();
        frame
            .draw(|f| {
                f.buffer_mut()[(0, 0)]
                    .set_symbol("t")
                    .set_bg(ratatui::style::Color::Red);
                base.render_placed(f, (0, 0), f.area());
                patch.render_placed(f, (0, 0), f.area());
            })
            .unwrap();
        let buffer = frame.backend().buffer();
        assert!(buffer[(0, 0)].symbol().ends_with('t'));
        assert_eq!(buffer[(0, 0)].bg, ratatui::style::Color::Red);
        assert!(
            !buffer[(0, 0)]
                .symbol()
                .contains(crate::widgets::KITTY_PLACEHOLDER)
        );
        let mut output = Vec::new();
        {
            let mut host =
                crate::backend::ratatui_backend::native_terminal::HostBackend::new(&mut output);
            // Row zero, including both initial uploads, was clipped away by a later effect.
            Backend::draw(&mut host, std::iter::once((0, 1, &buffer[(0, 1)]))).unwrap();
            Backend::flush(&mut host).unwrap();
            assert!(!base.transmission_pending());
            assert!(!patch.transmission_pending());
            // The next frame removed the pane. Every surviving placement must be deleted.
            begin_kitty_frame();
            Backend::draw(&mut host, std::iter::empty()).unwrap();
            Backend::flush(&mut host).unwrap();
        }
        let output = String::from_utf8(output).unwrap();
        assert_eq!(output.matches("a=T").count(), 2);
        assert_eq!(output.matches("a=p,").count(), 2);
        assert_eq!(output.matches("a=d,").count(), 2);
        assert!(output.contains("z=-1073741825"));
        assert!(output.contains("z=1,C=1"));
        assert!(output.find("a=T").unwrap() < output.find("a=p,").unwrap());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn composed_placements_survive_text_updates_and_retire_overwritten_anchors() {
        use ratatui::backend::Backend;
        let image = CompressedKitty::new(
            &image::DynamicImage::new_rgb8(20, 40),
            ratatui::layout::Size::new(2, 2),
            77,
            -1,
        )
        .unwrap();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(2, 2)).unwrap();
        let output = GraphicsOutput::default();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(output.clone());
        for text in ["a", "b", "c"] {
            begin_kitty_frame();
            frame
                .draw(|f| {
                    f.buffer_mut()[(0, 0)].set_symbol(text);
                    image.render_placed(f, (0, 0), f.area());
                })
                .unwrap();
            let buffer = frame.backend().buffer();
            host.draw((0..2).map(|y| (0, y, &buffer[(0, y)]))).unwrap();
            Backend::flush(&mut host).unwrap();
            let wire = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
            assert!(wire.contains(text));
            assert_eq!(
                wire.matches("a=p,").count(),
                if text == "a" { 2 } else { 0 }
            );
            assert!(!wire.contains("a=d,"));
        }
        // The bottom row is not repainted. Its placement must remain, while an anchor overwritten
        // by an ordinary widget retires only the placement that actually disappeared.
        begin_kitty_frame();
        frame
            .draw(|f| {
                image.render_placed(f, (0, 0), f.area());
                f.buffer_mut()[(0, 0)].set_symbol("overlay");
            })
            .unwrap();
        let buffer = frame.backend().buffer();
        host.draw(std::iter::once((0, 0, &buffer[(0, 0)]))).unwrap();
        Backend::flush(&mut host).unwrap();
        let wire = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
        assert!(wire.contains("overlay"));
        assert_eq!(wire.matches("a=d,").count(), 1);
        assert!(!wire.contains("a=p,"));
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn composed_partial_repaints_preserve_untouched_rows_and_span_ids() {
        use ratatui::backend::Backend;
        let image = CompressedKitty::new(
            &image::DynamicImage::new_rgb8(20, 60),
            ratatui::layout::Size::new(2, 3),
            77,
            -1,
        )
        .unwrap();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(2, 3)).unwrap();
        let output = GraphicsOutput::default();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(output.clone());
        begin_kitty_frame();
        frame
            .draw(|f| image.render_placed(f, (0, 0), f.area()))
            .unwrap();
        let buffer = frame.backend().buffer();
        host.draw((0..3).map(|y| (0, y, &buffer[(0, y)]))).unwrap();
        Backend::flush(&mut host).unwrap();
        let initial = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
        assert_eq!(initial.matches("a=p,").count(), 3);
        for row in [1, 1, 0, 2] {
            begin_kitty_frame();
            begin_partial_image_scene(&[]);
            frame
                .draw(|f| image.render_placed(f, (0, 0), ratatui::layout::Rect::new(0, row, 2, 1)))
                .unwrap();
            let buffer = frame.backend().buffer();
            host.draw(std::iter::once((0, row, &buffer[(0, row)])))
                .unwrap();
            Backend::flush(&mut host).unwrap();
            let wire = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
            assert!(
                !wire.contains("a=d,"),
                "partial row {row} deleted a retained placement: {wire:?}"
            );
            assert!(
                !wire.contains("a=p,"),
                "partial paints must preserve unchanged span IDs: {wire:?}"
            );
        }
        begin_kitty_frame();
        host.draw(std::iter::empty()).unwrap();
        Backend::flush(&mut host).unwrap();
        let cleanup = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
        assert_eq!(
            cleanup.matches("a=d,").count(),
            3,
            "full paint must still retire absent rows"
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn composed_partial_repaint_splits_only_the_damaged_span() {
        use ratatui::backend::Backend;
        let image = CompressedKitty::new(
            &image::DynamicImage::new_rgb8(30, 40),
            ratatui::layout::Size::new(3, 2),
            77,
            -1,
        )
        .unwrap();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(3, 2)).unwrap();
        let output = GraphicsOutput::default();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(output.clone());
        begin_kitty_frame();
        frame
            .draw(|f| image.render_placed(f, (0, 0), f.area()))
            .unwrap();
        let buffer = frame.backend().buffer();
        host.draw((0..2).map(|y| (0, y, &buffer[(0, y)]))).unwrap();
        Backend::flush(&mut host).unwrap();
        output.0.borrow_mut().clear();

        begin_kitty_frame();
        begin_partial_image_scene(&[Rect {
            x: 1,
            y: 0,
            w: 1,
            h: 1,
        }]);
        let text = ratatui::buffer::Cell::new("X");
        host.draw(std::iter::once((1, 0, &text))).unwrap();
        Backend::flush(&mut host).unwrap();
        let wire = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
        assert_eq!(
            wire.matches("a=d,").count(),
            1,
            "only the intersecting row is retired: {wire:?}"
        );
        assert_eq!(
            wire.matches("a=p,").count(),
            2,
            "both untouched fragments survive: {wire:?}"
        );
        assert!(wire.contains("x=0,y=0,w=10,h=20,c=1,r=1"));
        assert!(wire.contains("x=20,y=0,w=10,h=20,c=1,r=1"));
        assert!(wire.contains("\x1b[1;1H\x1b_Ga=p,"));
        assert!(wire.contains("\x1b[1;3H\x1b_Ga=p,"));
        assert!(!wire.contains("a=T"));

        begin_kitty_frame();
        begin_partial_image_scene(&[Rect {
            x: 1,
            y: 0,
            w: 1,
            h: 1,
        }]);
        host.draw(std::iter::once((1, 0, &text))).unwrap();
        Backend::flush(&mut host).unwrap();
        let wire = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
        assert!(
            !wire.contains("\x1b_G"),
            "unchanged fragments must remain stable: {wire:?}"
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn composed_partial_upload_restores_unpainted_rows_after_replacing_the_image_id() {
        use ratatui::backend::Backend;
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(2, 3)).unwrap();
        let output = GraphicsOutput::default();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(output.clone());
        let image = CompressedKitty::new(
            &image::DynamicImage::new_rgb8(20, 60),
            ratatui::layout::Size::new(2, 3),
            77,
            -1,
        )
        .unwrap();
        begin_kitty_frame();
        frame
            .draw(|f| image.render_placed(f, (0, 0), f.area()))
            .unwrap();
        let buffer = frame.backend().buffer();
        host.draw((0..3).map(|y| (0, y, &buffer[(0, y)]))).unwrap();
        Backend::flush(&mut host).unwrap();
        output.0.borrow_mut().clear();

        let replacement = CompressedKitty::new(
            &image::DynamicImage::new_rgb8(20, 60),
            ratatui::layout::Size::new(2, 3),
            77,
            -1,
        )
        .unwrap();
        begin_kitty_frame();
        begin_partial_image_scene(&[Rect {
            x: 0,
            y: 1,
            w: 2,
            h: 1,
        }]);
        frame
            .draw(|f| replacement.render_placed(f, (0, 0), ratatui::layout::Rect::new(0, 1, 2, 1)))
            .unwrap();
        let buffer = frame.backend().buffer();
        host.draw(std::iter::once((0, 1, &buffer[(0, 1)]))).unwrap();
        Backend::flush(&mut host).unwrap();
        let wire = String::from_utf8(std::mem::take(&mut *output.0.borrow_mut())).unwrap();
        assert_eq!(wire.matches("a=T").count(), 1);
        assert_eq!(
            wire.matches("a=p,").count(),
            3,
            "the upload destroys all old placements: {wire:?}"
        );
        assert!(!wire.contains("a=d,"));
        assert!(wire.find("a=T").unwrap() < wire.find("a=p,").unwrap());
        for y in [0, 20, 40] {
            assert!(wire.contains(&format!("x=0,y={y},w=20,h=20,c=2,r=1")));
        }
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn discarded_placement_cleanup_is_retried_after_recovery() {
        use ratatui::backend::Backend;
        begin_kitty_frame();
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(10, 20),
            ratatui::layout::Size::new(1, 1),
            7,
            -1,
        )
        .unwrap();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        frame
            .draw(|f| encoded.render_placed(f, (0, 0), f.area()))
            .unwrap();
        let (mut host, _state) =
            crate::backend::ratatui_backend::native_terminal::buffered_test_output();
        Backend::draw(
            &mut host,
            std::iter::once((0, 0, &frame.backend().buffer()[(0, 0)])),
        )
        .unwrap();
        Backend::flush(&mut host).unwrap();
        let before = host.test_output().len();
        begin_kitty_frame();
        Backend::draw(&mut host, std::iter::empty()).unwrap();
        crate::app::job_control::with_released_terminal(&_state, || {
            Backend::flush(&mut host).unwrap()
        });
        assert_eq!(host.test_output().len(), before);
        Backend::draw(&mut host, std::iter::empty()).unwrap();
        Backend::flush(&mut host).unwrap();
        let output = host.test_output();
        let cleanup = std::str::from_utf8(&output[before..]).unwrap();
        assert_eq!(cleanup.matches("a=d,").count(), 1);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn buffered_upload_survives_discarded_flush_and_retransmits_after_recovery() {
        use ratatui::backend::Backend;
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        frame.draw(|f| encoded.render(f, f.area())).unwrap();
        let cell = &frame.backend().buffer()[(0, 0)];
        let (mut host, _state) =
            crate::backend::ratatui_backend::native_terminal::buffered_test_output();
        Backend::draw(&mut host, std::iter::once((0, 0, cell))).unwrap();
        assert!(
            encoded.transmission_pending(),
            "draw only fills the 64 KiB buffer"
        );
        assert!(host.test_output().is_empty());
        crate::app::job_control::with_released_terminal(&_state, || {
            Backend::flush(&mut host).unwrap()
        });
        assert!(
            encoded.transmission_pending(),
            "discarded successful write is not delivery"
        );
        assert!(host.test_output().is_empty());
        Backend::draw(&mut host, std::iter::once((0, 0, cell))).unwrap();
        assert!(encoded.transmission_pending());
        Backend::flush(&mut host).unwrap();
        assert!(!encoded.transmission_pending());
    }

    #[cfg(feature = "terminal-images")]
    fn retry_consumed_media(encoded: CompressedKitty, pixels: &[u8]) {
        use ratatui::backend::Backend;

        #[derive(Default)]
        struct Consumer {
            output: String,
            scanned: usize,
            names: Vec<String>,
            pixels: Vec<Vec<u8>>,
            reject: bool,
            fail_after_upload: bool,
        }
        struct Writer(Arc<Mutex<Consumer>>);
        impl std::io::Write for Writer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                let mut state = self.0.lock().unwrap();
                if state.reject {
                    return Err(std::io::Error::other("write after consumed upload failed"));
                }
                state.output.push_str(std::str::from_utf8(bytes).unwrap());
                while let Some(end) = state.output[state.scanned..].find("\x1b\\") {
                    let end = state.scanned + end + 2;
                    let escape = state.output[state.scanned..end].to_owned();
                    state.scanned = end;
                    if !escape.contains("a=T,") {
                        continue;
                    }
                    let escape = escape.rsplit_once("\x1b_G").unwrap().1;
                    let payload = escape.split_once(';').unwrap().1.trim_end_matches("\x1b\\");
                    let name = String::from_utf8(BASE64.decode(payload).unwrap()).unwrap();
                    let path = if escape.contains("t=s,") {
                        format!("/dev/shm{name}")
                    } else {
                        name.clone()
                    };
                    let bytes = std::fs::read(&path).expect("retry names a live resource");
                    std::fs::remove_file(&path).unwrap();
                    state.names.push(name);
                    state.pixels.push(bytes);
                    state.reject = state.fail_after_upload;
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                if self.0.lock().unwrap().reject {
                    Err(std::io::Error::other("flush after consumed upload failed"))
                } else {
                    Ok(())
                }
            }
        }

        begin_kitty_frame();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        frame
            .draw(|f| {
                if encoded.z_index < 0 {
                    encoded.render_placed(f, (0, 0), f.area());
                } else {
                    encoded.render(f, f.area());
                }
            })
            .unwrap();
        let cell = &frame.backend().buffer()[(0, 0)];
        let consumer = Arc::new(Mutex::new(Consumer {
            fail_after_upload: true,
            ..Default::default()
        }));
        let mut host = crate::backend::ratatui_backend::native_terminal::HostBackend::new(
            std::io::BufWriter::with_capacity(1, Writer(Arc::clone(&consumer))),
        );
        assert!(Backend::draw(&mut host, std::iter::once((0, 0, cell))).is_err());
        assert_eq!(
            consumer.lock().unwrap().names.len(),
            1,
            "draw auto-flushed the upload"
        );
        assert!(Backend::flush(&mut host).is_err());
        assert!(encoded.transmission_pending());
        {
            let mut state = consumer.lock().unwrap();
            state.reject = false;
            state.fail_after_upload = false;
        }
        Backend::draw(&mut host, std::iter::once((0, 0, cell))).unwrap();
        Backend::flush(&mut host).unwrap();
        assert!(!encoded.transmission_pending());
        let state = consumer.lock().unwrap();
        assert_eq!(state.names.len(), 2);
        assert_ne!(
            state.names[0], state.names[1],
            "retry needs a fresh consumable name"
        );
        assert_eq!(state.pixels, vec![pixels.to_vec(), pixels.to_vec()]);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn auto_flushed_temporary_file_upload_retries_after_host_consumption() {
        use std::io::Write as _;
        let pixels = [1, 2, 3, 255];
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&pixels).unwrap();
        let file =
            crate::backend::ratatui_backend::file_frame::FilePixels::snapshot(source.path(), 4, 32)
                .unwrap();
        let encoded =
            CompressedKitty::from_file(&file, (1, 1), ratatui::layout::Size::new(1, 1), 7, -1)
                .unwrap();
        drop(file);
        drop(source);
        retry_consumed_media(encoded, &pixels);
    }

    #[cfg(all(feature = "terminal-images", target_os = "linux"))]
    #[test]
    fn auto_flushed_shared_memory_upload_retries_after_host_consumption() {
        let pixels = [1, 2, 3, 255];
        let shared = SharedFrame::write(&pixels).unwrap();
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        *encoded.upload.transmit.lock().unwrap() = Some(kitty_transmit_shared_memory(
            shared.name(),
            shared.medium(),
            1,
            1,
            32,
            7,
            ratatui::layout::Size::new(1, 1),
        ));
        *encoded.upload.shared.lock().unwrap() = Some(shared);
        retry_consumed_media(encoded, &pixels);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn buffered_upload_survives_failed_flush() {
        use ratatui::backend::Backend;
        struct Reject;
        impl std::io::Write for Reject {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("rejected flush"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        let mut frame = ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        frame.draw(|f| encoded.render(f, f.area())).unwrap();
        let mut host = crate::backend::ratatui_backend::native_terminal::HostBackend::new(
            std::io::BufWriter::with_capacity(64 * 1024, Reject),
        );
        Backend::draw(
            &mut host,
            std::iter::once((0, 0, &frame.backend().buffer()[(0, 0)])),
        )
        .unwrap();
        assert!(Backend::flush(&mut host).is_err());
        assert!(encoded.transmission_pending());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn failed_host_write_keeps_the_upload_pending() {
        struct Reject;
        impl std::io::Write for Reject {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("rejected host write"))
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let encoded = CompressedKitty::new(
            &image::DynamicImage::new_rgba8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        terminal
            .draw(|frame| encoded.render(frame, frame.area()))
            .unwrap();
        let mut host = crate::backend::ratatui_backend::native_terminal::HostBackend::new(Reject);
        assert!(
            ratatui::backend::Backend::draw(
                &mut host,
                std::iter::once((0, 0, &terminal.backend().buffer()[(0, 0)]))
            )
            .is_err()
        );
        assert!(encoded.transmission_pending());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn host_write_acknowledges_the_payload_not_a_reused_image_id() {
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            1,
            1,
            image::Rgb([1, 2, 3]),
        ));
        let older = CompressedKitty::new(&image, ratatui::layout::Size::new(1, 1), 7, 0).unwrap();
        let newer = CompressedKitty::new(
            &image::DynamicImage::new_rgb8(1, 1),
            ratatui::layout::Size::new(1, 1),
            7,
            0,
        )
        .unwrap();
        let mut old_frame =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        let mut new_frame =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(1, 1)).unwrap();
        old_frame
            .draw(|frame| older.render(frame, frame.area()))
            .unwrap();
        new_frame
            .draw(|frame| newer.render(frame, frame.area()))
            .unwrap();
        let mut host =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(Vec::new());
        ratatui::backend::Backend::draw(
            &mut host,
            std::iter::once((0, 0, &old_frame.backend().buffer()[(0, 0)])),
        )
        .unwrap();
        assert!(older.transmission_pending());
        ratatui::backend::Backend::flush(&mut host).unwrap();
        assert!(!older.transmission_pending());
        assert!(newer.transmission_pending());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn raw_file_upload_names_an_immutable_host_link() {
        use crate::backend::ratatui_backend::file_frame::FilePixels;
        use std::io::Write;
        let mut source = tempfile::NamedTempFile::new().unwrap();
        source.write_all(&[1, 2, 3, 255]).unwrap();
        let frame = FilePixels::snapshot(source.path(), 4, 32).unwrap();
        let encoded =
            CompressedKitty::from_file(&frame, (1, 1), ratatui::layout::Size::new(1, 1), 7, 0)
                .unwrap();
        let link = encoded
            .upload
            .file
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .path()
            .to_owned();
        let transmit = encoded.pending_transmission().unwrap();
        assert!(transmit.contains("f=32,t=t,s=1,v=1,c=1,r=1"));
        assert!(transmit.contains(&BASE64.encode(link.to_str().unwrap())));
        encoded.upload.handed_over();
        drop(encoded);
        drop(frame);
        assert_eq!(std::fs::read(&link).unwrap(), [1, 2, 3, 255]);
        std::fs::remove_file(link).unwrap();
        crate::backend::ratatui_backend::file_frame::reap_host_links();
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn terminal_kitty_image_id_stays_stable_across_frames() {
        assert_eq!(
            kitty_image_id(&request(7, 10)),
            kitty_image_id(&request(7, 11))
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn terminal_kitty_image_id_is_isolated_per_stream() {
        assert_ne!(
            kitty_image_id(&request(7, 10)),
            kitty_image_id(&request(8, 10))
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn terminal_kitty_frame_can_encode_without_worker_round_trip() {
        let encoder = AsyncEncoder::default();
        let mut request = request(7, 10);
        request.key.width = 1;
        request.key.height = 1;
        request.key.resolved_protocol = ImageProtocol::Kitty;
        let key = request.key;

        let encoded = encoder.encode_synchronously(request).unwrap();

        assert!(encoded.transmission_pending());
        assert!(encoder.cache_get(&key).is_some());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn terminal_kitty_encoding_preserves_the_child_z_index() {
        let mut request = request(7, 10);
        request.key.width = 1;
        request.key.height = 1;
        request.key.resolved_protocol = ImageProtocol::Kitty;
        request.key.z_index = -1_500_000_000;

        let EncodedProtocol::CompressedKitty(encoded) =
            encode_request(&request).expect("Kitty encoding")
        else {
            panic!("terminal Kitty pixels should use the compressed encoder");
        };
        let transmission = encoded.upload.transmit.lock().expect("transmission lock");
        let transmission = transmission.as_deref().expect("pending transmission");

        assert!(transmission.contains("a=T,U=1"));
        assert!(transmission.contains(",z=-1500000000"));
    }

    /// A terminal placement is encoded onto the cells the pane laid it out on. The picture here
    /// was drawn for a cell shorter than the host's, so its pixels alone would round to six rows,
    /// and the host would fit it into a box two rows short of the placement.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_terminal_placement_is_encoded_onto_its_own_cells() {
        let font = image_support::picker_snapshot().font_size();
        let (width, height) = (32 * u32::from(font.width), 6 * u32::from(font.height));
        let placement = |fills_box: bool, backdrop: u64| {
            let mut request = EncodeRequest::new(
                7,
                key(10),
                Arc::new(image::DynamicImage::new_rgb8(width, height)),
                CacheRetention::LatestOnly,
            );
            request.key.width = 32;
            request.key.height = 8;
            request.key.resolved_protocol = ImageProtocol::Kitty;
            request.key.backdrop = backdrop;
            if fills_box {
                request = request.filling_its_box();
            }
            let EncodedProtocol::CompressedKitty(encoded) =
                encode_request(&request).expect("Kitty encoding")
            else {
                panic!("terminal Kitty pixels should use the compressed encoder");
            };
            encoded.size
        };

        let rounded = placement(false, 0);
        assert_eq!((rounded.width, rounded.height), (32, 6), "the pixels alone");
        for backdrop in [0, 1] {
            let size = placement(true, backdrop);
            assert_eq!(
                (size.width, size.height),
                (32, 8),
                "dimmed or not, the placement keeps its box (backdrop {backdrop})"
            );
        }
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn widget_kitty_image_id_remains_frame_specific() {
        let mut first = request(7, 10);
        let mut second = request(7, 11);
        first.retention = CacheRetention::Variants;
        second.retention = CacheRetention::Variants;

        assert_ne!(kitty_image_id(&first), kitty_image_id(&second));
    }

    #[test]
    fn latest_only_cache_keeps_one_previous_frame_for_replacement() {
        let mut cache = ImageRenderCache::default();
        cache.insert(7, key(10), protocol(), 10, CacheRetention::LatestOnly);
        cache.insert(7, key(11), protocol(), 20, CacheRetention::LatestOnly);
        cache.insert(7, key(12), protocol(), 30, CacheRetention::LatestOnly);

        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.entries[0].key.source_hash, 11);
        assert_eq!(cache.entries[1].key.source_hash, 12);
        assert_eq!(cache.total_estimated_bytes, 50);
    }

    #[test]
    fn latest_only_cache_replaces_pending_work_before_presented_pixels() {
        let mut cache = ImageRenderCache::default();
        cache.insert(7, key(10), protocol(), 10, CacheRetention::LatestOnly);
        cache.insert(
            7,
            key(11),
            pending_protocol(),
            20,
            CacheRetention::LatestOnly,
        );
        cache.insert(
            7,
            key(12),
            pending_protocol(),
            30,
            CacheRetention::LatestOnly,
        );

        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.entries[0].key.source_hash, 10);
        assert_eq!(cache.entries[1].key.source_hash, 12);
        assert_eq!(cache.total_estimated_bytes, 40);
    }

    #[test]
    fn pending_compatible_frame_bootstraps_before_exact_frame_is_ready() {
        let mut cache = ImageRenderCache::default();
        cache.insert(7, key(10), pending_protocol(), 10, CacheRetention::Variants);

        let bootstrap = cache.get_latest_compatible(7, &key(11)).unwrap();

        assert!(bootstrap.protocol.transmission_pending());
    }

    fn dimmed(mut key: RenderCacheKey) -> RenderCacheKey {
        key.backdrop = 5;
        key
    }

    fn widget_request(key: RenderCacheKey) -> EncodeRequest {
        EncodeRequest::new(
            7,
            key,
            Arc::new(image::DynamicImage::new_rgba8(1, 1)),
            CacheRetention::Variants,
        )
    }

    /// One animated source shown twice, under a modal and above it: both copies keep advancing
    /// frames, and neither may keep replacing the other's queued work.
    #[test]
    fn backdrop_variants_of_one_image_queue_independently() {
        let frame = |index: usize, backdrop: bool| {
            let mut key = key(10);
            key.frame_index = index;
            widget_request(if backdrop { dimmed(key) } else { key })
        };
        let encoder = AsyncEncoder::default();
        for index in 17..20 {
            encoder.enqueue(frame(index, true));
            encoder.enqueue(frame(index, false));
        }
        assert_eq!(encoder.inner.lock().unwrap().queue.len(), 2);

        let first = encoder.next_request_blocking();
        encoder.enqueue(frame(20, true));
        encoder.enqueue(frame(20, false));
        let second = encoder.next_request_blocking();

        assert_eq!(first.key, frame(19, true).key);
        assert_eq!(
            second.key,
            frame(20, false).key,
            "the undimmed copy encodes while the dimmed one is in flight"
        );
        encoder.complete_request(&first, None);
        assert_eq!(
            encoder.next_request_blocking().key,
            frame(20, true).key,
            "the dimmed copy's newest frame waited for its own worker"
        );
    }

    #[test]
    fn a_terminal_stream_keeps_one_queue_slot_across_backdrops() {
        let encoder = AsyncEncoder::default();
        encoder.enqueue(request(7, 10));
        let mut under_modal = request(7, 11);
        under_modal.key = dimmed(under_modal.key);
        encoder.enqueue(under_modal);

        let inner = encoder.inner.lock().unwrap();
        assert_eq!(inner.queue.len(), 1);
        assert_eq!(inner.queued.get(&7).unwrap().key.backdrop, 5);
    }

    #[test]
    fn a_stand_in_dimmed_the_same_way_is_preferred() {
        let mut cache = ImageRenderCache::default();
        cache.insert(7, key(10), protocol(), 10, CacheRetention::Variants);
        cache.insert(7, dimmed(key(11)), protocol(), 10, CacheRetention::Variants);

        let stand_in = cache.get_latest_compatible(7, &key(12)).unwrap();
        assert!(stand_in.same_backdrop);
        assert_eq!(cache.entries.last().unwrap().key, key(10));

        let stand_in = cache.get_latest_compatible(7, &dimmed(key(12))).unwrap();
        assert!(stand_in.same_backdrop);
        assert_eq!(cache.entries.last().unwrap().key, dimmed(key(11)));
    }

    /// Pixels that changed while a modal was open have only dimmed encodes. Closing it encodes the
    /// undimmed frame at once instead of queuing it behind a dimmed stand-in.
    #[test]
    fn a_stand_in_dimmed_the_other_way_is_replaced_by_an_encode() {
        let small = |source_hash| {
            let mut key = key(source_hash);
            key.width = 1;
            key.height = 1;
            key
        };
        let encoder = AsyncEncoder::default();
        encoder.inner.lock().unwrap().cache.insert(
            7,
            dimmed(small(11)),
            protocol(),
            10,
            CacheRetention::LatestOnly,
        );

        let closed = request_for_key(small(12));
        assert!(matches!(
            encoder.resolve_miss(closed, EncodeWait::Always),
            ProtocolResolve::Ready(_)
        ));
        assert!(encoder.cache_get(&small(12)).is_some());
        assert!(encoder.inner.lock().unwrap().queue.is_empty());

        let next = request_for_key(small(13));
        assert!(
            matches!(
                encoder.resolve_miss(next, EncodeWait::Always),
                ProtocolResolve::Stale(_)
            ),
            "later frames queue behind the undimmed stand-in as usual"
        );
        assert_eq!(encoder.inner.lock().unwrap().queue.len(), 1);
    }

    /// Recoloring a large video frame outlasts the frame, so only the first one under a backdrop may
    /// hold up a paint.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_dimmed_stream_waits_only_for_its_first_frame() {
        let frame = |source_hash| {
            let mut key = dimmed(key(source_hash));
            key.width = 1;
            key.height = 1;
            request_for_key(key)
        };
        let encoder = AsyncEncoder::default();
        assert!(matches!(
            encoder.resolve_miss(frame(11), EncodeWait::ForStandIn),
            ProtocolResolve::Ready(_)
        ));
        assert!(matches!(
            encoder.resolve_miss(frame(12), EncodeWait::ForStandIn),
            ProtocolResolve::Stale(_)
        ));
        assert_eq!(encoder.inner.lock().unwrap().queue.len(), 1);
    }

    /// A worker that finishes after a backdrop change must not displace the newer frame the paint
    /// encoded, or stand in for it later.
    #[test]
    fn a_late_older_encode_does_not_replace_a_newer_synchronous_one() {
        let frame = |source_hash, backdrop| {
            let mut key = key(source_hash);
            key.width = 1;
            key.height = 1;
            key.backdrop = backdrop;
            request_for_key(key)
        };
        let encoder = AsyncEncoder::default();
        encoder.enqueue(frame(11, 5));
        let late = encoder.next_request_blocking();
        encoder.enqueue(frame(12, 5));

        let newer = frame(13, 6);
        let newer_key = newer.key;
        assert!(encoder.encode_synchronously(newer).is_some());
        assert!(encoder.inner.lock().unwrap().queue.is_empty());

        let finished = encode_request(&late);
        assert!(finished.is_some());
        encoder.complete_request(&late, finished);
        assert!(encoder.cache_get(&late.key).is_none());
        assert!(encoder.cache_get(&newer_key).is_some());

        encoder.enqueue(frame(14, 6));
        let next = encoder.next_request_blocking();
        let finished = encode_request(&next);
        encoder.complete_request(&next, finished);
        assert!(encoder.cache_get(&next.key).is_some());
    }

    /// Only the cells a later layer may overwrite get placements of their own.
    #[cfg(feature = "terminal-images")]
    #[test]
    fn rows_split_into_cells_only_under_uncertain_layers() {
        let _layers = uncertain_layer_scope(vec![ratatui::layout::Rect::new(4, 1, 2, 1)]);
        assert_eq!(terminal_image_cell_spans(vec![(0, 10)], 0), [(0, 10)]);
        assert_eq!(
            terminal_image_cell_spans(vec![(0, 5), (8, 10)], 1),
            [(0, 4), (4, 5), (8, 10)]
        );
        assert_eq!(
            terminal_image_cell_spans(vec![(0, 10)], 1),
            [(0, 4), (4, 5), (5, 6), (6, 10)]
        );
    }

    #[test]
    fn a_failed_encode_never_falls_back_to_the_wrong_dimming() {
        let stand_in = |same_backdrop| {
            Some(StandIn {
                protocol: protocol(),
                same_backdrop,
            })
        };

        assert!(matches!(
            synchronous_resolve(None, stand_in(false)),
            ProtocolResolve::Unavailable
        ));
        assert!(matches!(
            synchronous_resolve(None, stand_in(true)),
            ProtocolResolve::Stale(_)
        ));
        assert!(matches!(
            synchronous_resolve(None, None),
            ProtocolResolve::Unavailable
        ));
        assert!(matches!(
            synchronous_resolve(Some(protocol()), stand_in(false)),
            ProtocolResolve::Ready(_)
        ));
    }

    fn request_for_key(key: RenderCacheKey) -> EncodeRequest {
        EncodeRequest::new(
            7,
            key,
            Arc::new(image::DynamicImage::new_rgba8(1, 1)),
            CacheRetention::LatestOnly,
        )
    }

    #[test]
    fn workers_do_not_encode_two_frames_of_one_stream_concurrently() {
        let encoder = AsyncEncoder::default();
        encoder.enqueue(request(7, 10));
        let first = encoder.next_request_blocking();
        encoder.enqueue(request(7, 11));
        encoder.enqueue(request(8, 20));

        let second = encoder.next_request_blocking();

        assert_eq!(first.stream_key, 7);
        assert_eq!(second.stream_key, 8);
    }

    #[test]
    fn cache_can_retain_size_variants_for_static_images() {
        let mut cache = ImageRenderCache::default();
        let mut resized = key(10);
        resized.width = 40;
        cache.insert(7, key(10), protocol(), 10, CacheRetention::Variants);
        cache.insert(7, resized, protocol(), 20, CacheRetention::Variants);

        assert_eq!(cache.entries.len(), 2);
        assert_eq!(cache.total_estimated_bytes, 30);
    }

    #[test]
    fn kitty_cache_accounting_uses_encoded_pixel_footprint() {
        let mut kitty_key = key(10);
        kitty_key.resolved_protocol = ImageProtocol::Kitty;
        let image = image::DynamicImage::new_rgba8(1600, 900);

        let estimated = estimate_protocol_bytes_at_font(
            kitty_key,
            &image,
            ratatui_image::FontSize::new(10, 20),
        );

        assert!(estimated > 2_000_000);
    }

    #[test]
    #[cfg(feature = "terminal-images")]
    fn closing_a_terminal_releases_encodes_and_rejects_late_worker_results() {
        let encoder = AsyncEncoder::default();
        let alive = Arc::new(AtomicBool::new(true));
        let mut in_flight = request(8, 20);
        in_flight.terminal_alive = Some(Arc::clone(&alive));
        encoder.enqueue(in_flight);
        let in_flight = encoder.next_request_blocking();
        let mut queued = request(7, 11);
        queued.terminal_alive = Some(Arc::clone(&alive));
        encoder.enqueue(queued);
        encoder.enqueue(request(9, 30));
        let cached = protocol();
        let weak = Arc::downgrade(&cached);
        {
            let mut inner = encoder.inner.lock().unwrap();
            inner
                .cache
                .insert(7, key(10), cached, 10, CacheRetention::LatestOnly);
            inner
                .cache
                .mark_terminal_owner(&key(10), Some(Arc::clone(&alive)));
        }
        alive.store(false, Ordering::Release);
        encoder.release_closed_terminals();
        assert!(weak.upgrade().is_none());
        let late = EncodedProtocol::ratatui(
            Protocol::Halfblocks(Default::default()),
            ImageProtocol::Halfblocks,
        );
        encoder.complete_request(&in_flight, Some(late));
        let inner = encoder.inner.lock().unwrap();
        assert!(inner.cache.entries.is_empty());
        assert_eq!(inner.cache.total_estimated_bytes, 0);
        assert_eq!(inner.queue.iter().copied().collect::<Vec<_>>(), [9]);
        assert_eq!(
            inner.queued.len(),
            1,
            "unrelated widgets keep their queued work"
        );
        assert!(inner.in_flight.is_empty());
    }

    #[test]
    fn cache_expires_inactive_streams() {
        let mut cache = ImageRenderCache::default();
        cache.insert(7, key(10), protocol(), 10, CacheRetention::LatestOnly);
        let after_ttl = cache.entries[0].last_used + Duration::from_secs(31);

        cache.evict_expired(after_ttl);

        assert!(cache.entries.is_empty());
        assert_eq!(cache.total_estimated_bytes, 0);
    }

    #[test]
    fn ratatui_kitty_transmits_before_switching_native_placeholders() {
        use ratatui_image::protocol::kitty::Kitty;

        let image = image::DynamicImage::new_rgb8(10, 20);
        let size = ratatui::layout::Size::new(1, 1);
        let next = EncodedProtocol::ratatui(
            Protocol::Kitty(Kitty::new(image, size, 8, false, false).unwrap()),
            ImageProtocol::Kitty,
        );
        let backend = ratatui::backend::TestBackend::new(1, 1);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        terminal
            .draw(|frame| next.render(frame, frame.area()))
            .unwrap();
        let cell = terminal.backend().buffer().cell((0, 0)).unwrap();
        let symbol = cell.symbol();
        let transmission = symbol.find("i=8").expect("kitty transmission");
        let placeholder = symbol
            .find('\u{10EEEE}')
            .expect("kitty unicode placeholder");
        assert!(
            transmission < placeholder,
            "transmission must precede the placeholder; got {symbol:?}"
        );
        assert_eq!(cell.fg, ratatui::style::Color::Rgb(0, 0, 8));
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn compressed_kitty_releases_transmission_after_host_write() {
        let image = image::DynamicImage::new_rgba8(400, 200);
        let protocol =
            CompressedKitty::new(&image, ratatui::layout::Size::new(40, 10), 7, 0).unwrap();
        let encoded_len = protocol
            .upload
            .transmit
            .lock()
            .unwrap()
            .as_ref()
            .map(String::len)
            .unwrap();
        assert!(encoded_len < 400 * 200 * 4 / 4);

        let backend =
            crate::backend::ratatui_backend::native_terminal::HostBackend::new(Vec::new());
        let mut terminal = ratatui::Terminal::with_options(
            backend,
            ratatui::TerminalOptions {
                viewport: ratatui::Viewport::Fixed(ratatui::layout::Rect::new(0, 0, 40, 10)),
            },
        )
        .unwrap();
        terminal
            .draw(|frame| protocol.render(frame, frame.area()))
            .unwrap();

        assert!(protocol.upload.transmit.lock().unwrap().is_none());
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn compressed_kitty_transmits_before_switching_native_placeholders() {
        let image = image::DynamicImage::new_rgb8(10, 20);
        let size = ratatui::layout::Size::new(1, 1);
        let next =
            EncodedProtocol::CompressedKitty(CompressedKitty::new(&image, size, 8, 0).unwrap());
        let backend = ratatui::backend::TestBackend::new(1, 1);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        terminal
            .draw(|frame| next.render(frame, frame.area()))
            .unwrap();
        let symbol = terminal.backend().buffer().cell((0, 0)).unwrap().symbol();
        let transmission = symbol.find("i=8").unwrap();
        let placeholders = symbol.find("\x1b[s").unwrap();
        assert!(transmission < placeholders);
        assert!(symbol.contains("\x1b[38;2;0;0;8m"));
    }
}
