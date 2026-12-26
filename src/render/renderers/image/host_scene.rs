//! Images for a host that draws them itself.
//!
//! A paint for such a host draws no image. It records where each goes and marks the cells it
//! covers, as a capture does, so that whatever is painted over a cell later hides the image there.
//! At the end of the paint the marks tell what shows, and the cells get back the text they held.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::render::buffer::Buffer;
use crate::render::layout::Rect as RRect;

use super::{BackdropMask, PixelEffect, uncovered_x_spans};
use crate::core::node::NodeId;
use crate::host::{
    ImagePixels, PixelRect, PixelSize, RecolorKey, RecolorTable, RecolorTables, SourcePixels,
};
use crate::widgets::ImageFit;
#[cfg(feature = "terminal-images")]
use crate::widgets::TerminalImagePlacement;

/// Stands in for the text of a cell an image covers. No text holds this noncharacter.
const MARK: &str = "\u{fdd1}";

/// Names one image of one widget: its place among that widget's.
pub(crate) type ImageOwner = (NodeId, u32);

/// What makes two images the same one to a host.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SourceIdentity {
    /// A source a terminal program transmitted.
    #[cfg(feature = "terminal-images")]
    Terminal(crate::widgets::ImageSourceKey),
    #[cfg(all(feature = "terminal-images", feature = "ui-snapshot-png"))]
    Preview(u64),
    /// Pixels without an identity beyond themselves: a still image, or one frame of a moving one.
    Pixels { hash: u64, frame: usize },
    /// Pixels that show beside another revision of the same image.
    Frozen(Box<SourceIdentity>, u64),
}

/// Consecutive cells of one row, as columns `left..right`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellRun {
    pub(crate) row: u16,
    pub(crate) left: u16,
    pub(crate) right: u16,
}

/// One image as it was painted.
#[derive(Clone)]
pub(crate) struct RecordedImage {
    pub(crate) owner: ImageOwner,
    pub(crate) identity: SourceIdentity,
    pub(crate) revision: u64,
    pub(crate) source_rect: PixelRect,
    /// Relative to the frame.
    pub(crate) dest: PixelRect,
    pub(crate) z: i32,
    pub(crate) above_text: bool,
    pub(crate) pixels: Rc<dyn SourcePixels>,
    /// How what is drawn over it recolors it.
    pub(crate) recolor: Option<Rc<Recolor>>,
    /// The cells that show it, top to bottom.
    pub(crate) visible: Vec<CellRun>,
    /// For a terminal program's image, the pane's content it was laid out in.
    #[cfg_attr(not(feature = "terminal-images"), allow(dead_code))]
    pub(crate) pane: Option<crate::style::Rect>,
    /// The size of the picture, in its own pixels.
    size: Option<(u32, u32)>,
}

impl RecordedImage {
    /// Whether `other` is the same image at the same place, whatever its pixels and what shows.
    pub(crate) fn same_place(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.source_rect == other.source_rect
            && self.dest == other.dest
            && self.z == other.z
            && self.above_text == other.above_text
    }

    /// The pixels `placement` now has, where it is the same terminal image at the same place. What
    /// recolors it there still does.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn refreshed(
        &self,
        placement: &TerminalImagePlacement,
        cell: PixelSize,
    ) -> Option<Refreshed> {
        let pane = self.pane?;
        let image = terminal_image(placement, pane, cell);
        let same = image.source_rect == self.source_rect
            && image.dest == self.dest
            && image.z == self.z
            && image.above_text == self.above_text;
        same.then(|| Refreshed::of(image.identity, image.revision, image.picture))
    }

    /// The picture an `Image` widget shows now, where it is the next frame of the one recorded:
    /// the same source at the same size, so it lands where that did.
    pub(crate) fn next_frame(
        &self,
        node: &crate::widgets::internal::ImageNode,
    ) -> Option<Refreshed> {
        let SourceIdentity::Pixels { hash, .. } = self.identity else {
            return None;
        };
        let picture = node.current_image()?;
        let same = hash == node.source_hash
            && self.pane.is_none()
            && self.size == Some((picture.width(), picture.height()));
        let identity = SourceIdentity::Pixels {
            hash,
            frame: node.current_frame_index(),
        };
        same.then(|| Refreshed::of(identity, 0, Picture::Decoded(picture)))
    }

    /// The parts of [`Self::dest`] that are recolored, each with the layers that recolor it, in
    /// the order they apply.
    pub(crate) fn recolor_areas(&self, cell: PixelSize) -> Vec<(PixelRect, RecolorLayers)> {
        let Some(recolor) = &self.recolor else {
            return Vec::new();
        };
        let mask = &recolor.mask;
        let (columns, rows) = (usize::from(mask.columns), usize::from(mask.rows));
        let mut cells = vec![0u64; columns * rows];
        for (bit, layer) in mask.layers.iter().enumerate() {
            let bit_mask = 1u64 << bit;
            for y in layer.rect.top()..layer.rect.bottom().min(mask.rows) {
                for x in layer.rect.left()..layer.rect.right().min(mask.columns) {
                    cells[usize::from(y) * columns + usize::from(x)] |= bit_mask;
                }
            }
            for hole in &layer.exclusions {
                for y in hole.top()..hole.bottom().min(mask.rows) {
                    for x in hole.left()..hole.right().min(mask.columns) {
                        cells[usize::from(y) * columns + usize::from(x)] &= !bit_mask;
                    }
                }
            }
        }
        // Rectangles of cells under the same layers: a run of a row, and the rows below it that
        // have the same run.
        let mut rects: Vec<(usize, usize, usize, usize, u64)> = Vec::new();
        let mut above: Vec<usize> = Vec::new();
        for y in 0..rows {
            let row = &cells[y * columns..(y + 1) * columns];
            let mut open = Vec::new();
            let mut x = 0;
            while x < columns {
                let layers = row[x];
                let start = x;
                while x < columns && row[x] == layers {
                    x += 1;
                }
                if layers == 0 {
                    continue;
                }
                let same = above.iter().copied().find(|&index| {
                    let (left, _, right, _, seen) = rects[index];
                    (left, right, seen) == (start, x, layers)
                });
                let index = same.unwrap_or_else(|| {
                    rects.push((start, y, x, y, layers));
                    rects.len() - 1
                });
                rects[index].3 = y + 1;
                open.push(index);
            }
            above = open;
        }
        let dest = self.dest;
        let clip = |start: i64, end: i64, low: i32, length: u32| {
            let low = i64::from(low);
            let (start, end) = (start.max(low), end.min(low + i64::from(length)));
            Some((i32::try_from(start).ok()?, u32::try_from(end - start).ok()?))
                .filter(|(_, size)| *size > 0)
        };
        rects
            .into_iter()
            .filter_map(|(left, top, right, bottom, layers)| {
                let along = |cell: usize, size: u32, origin: i32| {
                    i64::from(origin) + cell as i64 * i64::from(size)
                };
                let x = along(left, cell.width, recolor.origin.0);
                let x_end = along(right, cell.width, recolor.origin.0);
                let y = along(top, cell.height, recolor.origin.1);
                let y_end = along(bottom, cell.height, recolor.origin.1);
                let (x, width) = clip(x, x_end, dest.x, dest.width)?;
                let (y, height) = clip(y, y_end, dest.y, dest.height)?;
                let effects = mask.layers.iter().enumerate();
                let effects = effects
                    .filter(|(bit, _)| layers & (1 << bit) != 0)
                    .map(|(_, layer)| layer.effect.clone())
                    .collect();
                let rect = PixelRect {
                    x,
                    y,
                    width,
                    height,
                };
                Some((rect, RecolorLayers(effects)))
            })
            .collect()
    }

    /// Take what [`Self::refreshed`] or [`Self::next_frame`] found.
    pub(crate) fn refresh(&mut self, refreshed: Refreshed) {
        self.identity = refreshed.identity;
        self.revision = refreshed.revision;
        self.pixels = refreshed.pixels;
    }
}

/// New pixels for a recorded image.
pub(crate) struct Refreshed {
    identity: SourceIdentity,
    revision: u64,
    pixels: Rc<dyn SourcePixels>,
}

impl Refreshed {
    fn of(identity: SourceIdentity, revision: u64, picture: Picture) -> Self {
        Self {
            identity,
            revision,
            pixels: Rc::new(ScenePixels {
                picture,
                converted: OnceCell::new(),
            }),
        }
    }
}

/// The images of one paint.
pub(crate) struct RecordedScene {
    /// What was painted, or `None` for the whole frame.
    pub(crate) areas: Option<Vec<RRect>>,
    /// The widgets whose images were looked at.
    pub(crate) owners: HashSet<NodeId>,
    pub(crate) images: Vec<RecordedImage>,
}

/// An image to record.
pub(super) struct HostImage {
    pub(super) identity: SourceIdentity,
    pub(super) revision: u64,
    pub(super) picture: Picture,
    pub(super) source_rect: PixelRect,
    pub(super) dest: PixelRect,
    pub(super) z: i32,
    pub(super) above_text: bool,
    pub(super) pane: Option<crate::style::Rect>,
}

pub(super) enum Picture {
    #[cfg(feature = "terminal-images")]
    Terminal(crate::widgets::TerminalImage),
    Decoded(Arc<image::DynamicImage>),
}

impl Picture {
    fn decoded(&self) -> Option<&Arc<image::DynamicImage>> {
        match self {
            #[cfg(feature = "terminal-images")]
            Self::Terminal(image) => image.pixels(),
            Self::Decoded(image) => Some(image),
        }
    }
}

/// How the cells over an image recolor it.
pub(crate) struct Recolor {
    pub(super) mask: Arc<BackdropMask>,
    /// The mask's top-left cell, in frame pixels.
    pub(super) origin: (i32, i32),
}

/// The layers over part of an image, in the order they recolor it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct RecolorLayers(Vec<PixelEffect>);

impl RecolorLayers {
    /// The name of what these layers do to a color.
    pub(crate) fn key(&self) -> RecolorKey {
        use std::hash::{Hash as _, Hasher as _};

        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash(&mut hasher);
        RecolorKey(hasher.finish())
    }

    /// What these layers do to a color, worked out when a host first asks.
    pub(crate) fn tables(self) -> Rc<dyn RecolorTables> {
        Rc::new(LayerTables {
            layers: self,
            table: OnceCell::new(),
        })
    }

    fn apply(&self, rgb: [u8; 3]) -> [u8; 3] {
        let color = self
            .0
            .iter()
            .fold((rgb[0], rgb[1], rgb[2]), |color, effect| {
                effect.apply_rgb(color)
            });
        [color.0, color.1, color.2]
    }
}

struct LayerTables {
    layers: RecolorLayers,
    table: OnceCell<Table>,
}

enum Table {
    Channels(Box<[[u8; 256]; 3]>),
    Cube(Box<[[u8; 3]]>),
}

impl LayerTables {
    /// Tables a channel when every layer works channel by channel, as the cells over the image
    /// do; a cube of the colors otherwise.
    fn compute(&self) -> Table {
        let layers = &self.layers;
        if layers.0.iter().all(PixelEffect::is_per_channel) {
            let mut channels = Box::new([[0u8; 256]; 3]);
            for value in 0..=255u8 {
                let out = layers.apply([value; 3]);
                for (channel, table) in channels.iter_mut().enumerate() {
                    table[usize::from(value)] = out[channel];
                }
            }
            return Table::Channels(channels);
        }
        let levels = RecolorTable::CUBE_LEVELS;
        let step = 256 / levels;
        let middle = |level: usize| (level * step + step / 2) as u8;
        let mut cube = Vec::with_capacity(levels.pow(3));
        for r in 0..levels {
            for g in 0..levels {
                for b in 0..levels {
                    cube.push(layers.apply([middle(r), middle(g), middle(b)]));
                }
            }
        }
        Table::Cube(cube.into_boxed_slice())
    }
}

impl RecolorTables for LayerTables {
    fn table(&self) -> RecolorTable<'_> {
        match self.table.get_or_init(|| self.compute()) {
            Table::Channels(channels) => RecolorTable::Channels(channels),
            Table::Cube(cube) => RecolorTable::Cube(cube),
        }
    }
}

struct ScenePixels {
    picture: Picture,
    /// The pixels as 8-bit RGBA, where the picture's own are not.
    converted: OnceCell<Option<image::RgbaImage>>,
}

impl SourcePixels for ScenePixels {
    fn pixels(&self) -> Option<ImagePixels<'_>> {
        let decoded = self.picture.decoded()?;
        let image = match decoded.as_rgba8() {
            Some(image) => image,
            None => self
                .converted
                .get_or_init(|| Some(decoded.to_rgba8()))
                .as_ref()?,
        };
        let stride = usize::try_from(image.width()).ok()?.checked_mul(4)?;
        ImagePixels::new(
            image.width(),
            image.height(),
            stride,
            image.as_raw().as_slice(),
        )
    }
}

/// Records a paint's images. See the [module](self).
pub(super) struct SceneRecorder {
    cell: PixelSize,
    area: RRect,
    areas: Option<Vec<RRect>>,
    owners: HashSet<NodeId>,
    images: Vec<RecordedImage>,
    /// For each cell, the uppermost of the images that cover it, as one more than its index in
    /// `layers`.
    top: Vec<u32>,
    /// An image over a cell, and the layer it is over.
    layers: Vec<(usize, u32)>,
    /// The text of marked cells that held any.
    text: HashMap<(u16, u16), String>,
}

impl SceneRecorder {
    pub(super) fn new(cell: PixelSize, areas: Option<Vec<RRect>>) -> Self {
        Self {
            cell,
            area: RRect::ZERO,
            areas,
            owners: HashSet::new(),
            images: Vec::new(),
            top: Vec::new(),
            layers: Vec::new(),
            text: HashMap::new(),
        }
    }

    pub(super) fn cell(&self) -> PixelSize {
        self.cell
    }

    pub(super) fn begin_owner(&mut self, owner: NodeId) {
        self.owners.insert(owner);
    }

    /// The cells `dest` reaches into, inside `clip`.
    fn cells(&self, dest: PixelRect, clip: RRect) -> RRect {
        let reach = self.reach(dest);
        let bound = |value: i64, low: u16, high: u16| value.clamp(low.into(), high.into()) as u16;
        let (left, right) = (
            bound(reach.0, clip.left(), clip.right()),
            bound(reach.2, clip.left(), clip.right()),
        );
        let (top, bottom) = (
            bound(reach.1, clip.top(), clip.bottom()),
            bound(reach.3, clip.top(), clip.bottom()),
        );
        RRect::new(left, top, right - left, bottom - top)
    }

    /// Those cells wherever they are: left, top, right and bottom.
    fn reach(&self, dest: PixelRect) -> (i64, i64, i64, i64) {
        let span = |start: i32, length: u32, cell: u32| {
            let cell = i64::from(cell.max(1));
            let end = i64::from(start) + i64::from(length);
            (
                i64::from(start).div_euclid(cell),
                (end + cell - 1).div_euclid(cell),
            )
        };
        let (left, right) = span(dest.x, dest.width, self.cell.width);
        let (top, bottom) = span(dest.y, dest.height, self.cell.height);
        (left, top, right, bottom)
    }

    /// The cells `dest` reaches into, as layout places them.
    pub(super) fn layout_cells(&self, dest: PixelRect) -> crate::style::Rect {
        let (left, top, right, bottom) = self.reach(dest);
        let at = |value: i64| value.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        let size = |from: i64, to: i64| (to - from).clamp(0, i16::MAX.into()) as u16;
        crate::style::Rect {
            x: at(left),
            y: at(top),
            w: size(left, right),
            h: size(top, bottom),
        }
    }

    /// Record `image` as the next one of `owner`, over the cells of `clip` outside `holes`. The
    /// text it covers stays where `keeps_text`, and is blank otherwise.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn record(
        &mut self,
        buffer: &mut Buffer,
        owner: NodeId,
        image: HostImage,
        recolor: Option<Recolor>,
        clip: RRect,
        holes: &[RRect],
        keeps_text: bool,
    ) {
        if self.area != buffer.area() {
            self.area = buffer.area();
            self.top = vec![0; buffer.as_slice().len()];
        }
        let ordinal = self.images.iter().filter(|image| image.owner.0 == owner);
        let owner = (owner, u32::try_from(ordinal.count()).unwrap_or(u32::MAX));
        let index = self.images.len();
        let cells = self.cells(image.dest, clip.intersection(buffer.area()));
        let HostImage {
            identity,
            revision,
            picture,
            source_rect,
            dest,
            z,
            above_text,
            pane,
        } = image;
        let size = (picture.decoded()).map(|picture| (picture.width(), picture.height()));
        self.images.push(RecordedImage {
            owner,
            identity,
            revision,
            source_rect,
            dest,
            z,
            above_text,
            pixels: Rc::new(ScenePixels {
                picture,
                converted: OnceCell::new(),
            }),
            recolor: recolor.map(Rc::new),
            visible: Vec::new(),
            pane,
            size,
        });
        for y in cells.top()..cells.bottom() {
            for (left, right) in uncovered_x_spans(cells.left(), cells.right(), y, holes) {
                for x in left..right {
                    self.mark(buffer, (x, y), index, z, keeps_text);
                }
            }
        }
    }

    fn mark(
        &mut self,
        buffer: &mut Buffer,
        (x, y): (u16, u16),
        image: usize,
        z: i32,
        keeps_text: bool,
    ) {
        let at = buffer.index_of(x, y);
        let cell = &mut buffer.as_mut_slice()[at];
        let has_background = cell.bg != crate::render::style::Color::Reset
            || cell
                .modifier
                .contains(crate::render::style::Modifier::REVERSED);
        // The lowest planes are below cell backgrounds.
        if z < i32::MIN / 2 && has_background {
            return;
        }
        let under = if cell.symbol() == MARK {
            self.top[at]
        } else {
            // Text painted over the images below hides them here.
            self.text.remove(&(x, y));
            if cell.symbol() != " " || cell.width() != 1 {
                self.text.insert((x, y), cell.symbol().to_owned());
            }
            cell.replace_glyph(MARK);
            0
        };
        if !keeps_text {
            self.text.remove(&(x, y));
        }
        self.layers.push((image, under));
        self.top[at] = u32::try_from(self.layers.len()).unwrap_or(0);
    }

    /// Take the marks out of `buffer`, and tell from them what shows.
    pub(super) fn finish(mut self, buffer: &mut Buffer) -> RecordedScene {
        if !self.layers.is_empty() && self.area == buffer.area() {
            let width = usize::from(self.area.width.max(1));
            for (at, cell) in buffer.as_mut_slice().iter_mut().enumerate() {
                if cell.symbol() != MARK {
                    continue;
                }
                let x = self.area.x + (at % width) as u16;
                let y = self.area.y + (at / width) as u16;
                match self.text.get(&(x, y)) {
                    Some(text) => cell.replace_glyph(text),
                    None => {
                        cell.set_symbol(" ");
                    }
                };
                let mut layer = self.top[at];
                while let Some(&(image, under)) = (layer as usize)
                    .checked_sub(1)
                    .and_then(|index| self.layers.get(index))
                {
                    show(&mut self.images[image].visible, x, y);
                    layer = under;
                }
            }
        }
        RecordedScene {
            areas: self.areas,
            owners: self.owners,
            images: self.images,
        }
    }
}

/// Add a cell right of, or below, every cell in `runs`.
fn show(runs: &mut Vec<CellRun>, x: u16, y: u16) {
    match runs.last_mut() {
        Some(run) if run.row == y && run.right == x => run.right = x + 1,
        _ => runs.push(CellRun {
            row: y,
            left: x,
            right: x + 1,
        }),
    }
}

/// Take `areas` out of `runs`, and put in what `painted` shows there.
pub(crate) fn repaint_runs(runs: &mut Vec<CellRun>, areas: &[RRect], painted: &[CellRun]) {
    for area in areas {
        let mut kept = Vec::with_capacity(runs.len());
        for run in runs.drain(..) {
            if run.row < area.top() || run.row >= area.bottom() {
                kept.push(run);
                continue;
            }
            let left = CellRun {
                right: run.right.min(area.left()),
                ..run
            };
            let right = CellRun {
                left: run.left.max(area.right()),
                ..run
            };
            kept.extend([left, right].into_iter().filter(|run| run.left < run.right));
        }
        *runs = kept;
    }
    runs.extend_from_slice(painted);
    runs.sort_unstable_by_key(|run| (run.row, run.left));
    runs.dedup_by(|next, run| {
        let joins = next.row == run.row && next.left <= run.right;
        if joins {
            run.right = run.right.max(next.right);
        }
        joins
    });
}

/// Where a terminal program's image goes, in frame pixels, and the part of it that does.
#[cfg(feature = "terminal-images")]
pub(super) fn terminal_image(
    placement: &TerminalImagePlacement,
    content: crate::style::Rect,
    cell: PixelSize,
) -> HostImage {
    let image = &placement.image;
    let crop = placement
        .source_crop
        .unwrap_or(crate::widgets::TerminalImageCrop {
            x: 0,
            y: 0,
            width: image.width(),
            height: image.height(),
        });
    // The program laid its pixels out at its own cell size.
    let (offset, size, laid_out) = image.geometry().map_or(
        (
            (0, 0),
            (
                u32::from(placement.cols) * cell.width,
                u32::from(placement.rows) * cell.height,
            ),
            cell,
        ),
        |geometry| {
            let laid_out = PixelSize {
                width: u32::from(geometry.cell.0.max(1)),
                height: u32::from(geometry.cell.1.max(1)),
            };
            (geometry.offset, geometry.size, laid_out)
        },
    );
    let along = |at: i32, offset: u32, size: u32, cell: u32, laid_out: u32| {
        let scaled = |pixels: u32| i64::from(pixels) * i64::from(cell) / i64::from(laid_out);
        let start = i64::from(at) * i64::from(cell) + scaled(offset);
        let length = scaled(offset.saturating_add(size)) - scaled(offset);
        (
            i32::try_from(start).unwrap_or(i32::MAX),
            u32::try_from(length).unwrap_or(0),
        )
    };
    let (x, width) = along(
        i32::from(content.x) + placement.col,
        offset.0,
        size.0,
        cell.width,
        laid_out.width,
    );
    let (y, height) = along(
        i32::from(content.y) + placement.row,
        offset.1,
        size.1,
        cell.height,
        laid_out.height,
    );
    let key = image.source_key();
    let (identity, revision) = if key == crate::widgets::ImageSourceKey::default() {
        let hash = image.source_hash();
        (SourceIdentity::Pixels { hash, frame: 0 }, 0)
    } else {
        (SourceIdentity::Terminal(key), image.source_revision().0)
    };
    HostImage {
        identity,
        revision,
        picture: Picture::Terminal(image.clone()),
        source_rect: pixel_rect((crop.x, crop.y), (crop.width, crop.height)),
        dest: PixelRect {
            x,
            y,
            width,
            height,
        },
        z: placement.z,
        above_text: placement.z >= 0,
        pane: Some(content),
    }
}

pub(super) fn pixel_rect(origin: (u32, u32), size: (u32, u32)) -> PixelRect {
    PixelRect {
        x: i32::try_from(origin.0).unwrap_or(i32::MAX),
        y: i32::try_from(origin.1).unwrap_or(i32::MAX),
        width: size.0,
        height: size.1,
    }
}

/// Where an `Image` widget's picture goes inside the cells laid out for it, and the part of it
/// that does. Fitted from the top-left corner, as a terminal draws it.
pub(super) fn widget_image(
    node: &crate::widgets::internal::ImageNode,
    picture: Arc<image::DynamicImage>,
    cells: crate::style::Rect,
    cell: PixelSize,
) -> HostImage {
    let size = (picture.width(), picture.height());
    let room = (
        u32::from(cells.w) * cell.width,
        u32::from(cells.h) * cell.height,
    );
    let whole = pixel_rect((0, 0), size);
    let (source_rect, drawn) = match node.fit {
        ImageFit::Contain => {
            let room = (room.0.min(size.0), room.1.min(size.1));
            let fitted = super::fit_pixels_proportionally(size.0, size.1, room.0, room.1);
            (whole, fitted)
        }
        ImageFit::Scale => {
            let fitted = super::fit_pixels_proportionally(size.0, size.1, room.0, room.1);
            (whole, fitted)
        }
        ImageFit::Crop => {
            let kept = (room.0.min(size.0), room.1.min(size.1));
            (pixel_rect((0, 0), kept), kept)
        }
        ImageFit::Cover => (covering(size, room), room),
    };
    let corner = |at: i16, cell: u32| {
        let pixels = i64::from(at) * i64::from(cell);
        i32::try_from(pixels).unwrap_or(i32::MAX)
    };
    HostImage {
        identity: SourceIdentity::Pixels {
            hash: node.source_hash,
            frame: node.current_frame_index(),
        },
        revision: 0,
        picture: Picture::Decoded(picture),
        source_rect,
        dest: PixelRect {
            x: corner(cells.x, cell.width),
            y: corner(cells.y, cell.height),
            width: drawn.0,
            height: drawn.1,
        },
        z: 0,
        above_text: true,
        pane: None,
    }
}

/// The largest part of an image of `size` with the shape of `room`, from its middle.
fn covering(size: (u32, u32), room: (u32, u32)) -> PixelRect {
    let (width, height) = (u64::from(size.0), u64::from(size.1));
    let (room_w, room_h) = (u64::from(room.0.max(1)), u64::from(room.1.max(1)));
    let kept = if width * room_h > height * room_w {
        (height * room_w / room_h, height)
    } else {
        (width, width * room_h / room_w)
    };
    let kept = (kept.0.max(1) as u32, kept.1.max(1) as u32);
    let origin = (
        size.0.saturating_sub(kept.0) / 2,
        size.1.saturating_sub(kept.1) / 2,
    );
    pixel_rect(origin, kept)
}
