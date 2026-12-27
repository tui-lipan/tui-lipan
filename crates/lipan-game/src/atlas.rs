use std::collections::BTreeMap;
use std::time::Duration;

use tui_lipan::{AsciiCanvasBuffer, AsciiCell};

use crate::{Bounds, Playback, Point, Sprite, SpriteClip, TileMap};

/// Uniform cell layout inside a [`SpriteAtlas`], with optional origin offset
/// and horizontal or vertical gutter spacing between frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AtlasGrid {
    cell_width: u16,
    cell_height: u16,
    origin: Point,
    spacing_x: u16,
    spacing_y: u16,
}

impl AtlasGrid {
    /// Define a uniform cell size. Returns `None` if either dimension is zero.
    pub const fn new(cell_width: u16, cell_height: u16) -> Option<Self> {
        if cell_width == 0 || cell_height == 0 {
            return None;
        }
        Some(Self {
            cell_width,
            cell_height,
            origin: Point::new(0, 0),
            spacing_x: 0,
            spacing_y: 0,
        })
    }

    /// Set the top-left offset of cell `(0, 0)` within the atlas sheet.
    #[must_use]
    pub const fn origin(mut self, origin: Point) -> Self {
        self.origin = origin;
        self
    }

    /// Set horizontal and vertical gutter columns/rows skipped between cells.
    #[must_use]
    pub const fn spacing(mut self, x: u16, y: u16) -> Self {
        self.spacing_x = x;
        self.spacing_y = y;
        self
    }

    /// Width of each sliced cell.
    pub const fn cell_width(self) -> u16 {
        self.cell_width
    }

    /// Height of each sliced cell.
    pub const fn cell_height(self) -> u16 {
        self.cell_height
    }

    /// Top-left offset of cell `(0, 0)`.
    pub const fn grid_origin(self) -> Point {
        self.origin
    }

    /// Horizontal and vertical spacing between adjacent cells.
    pub const fn cell_spacing(self) -> (u16, u16) {
        (self.spacing_x, self.spacing_y)
    }

    /// Compute the atlas [`Bounds`] for `(col, row)`, returning `None` on overflow.
    pub fn region(self, col: u16, row: u16) -> Option<Bounds> {
        let stride_x = i32::from(self.cell_width) + i32::from(self.spacing_x);
        let stride_y = i32::from(self.cell_height) + i32::from(self.spacing_y);
        let dx = i32::from(col).checked_mul(stride_x)?;
        let dy = i32::from(row).checked_mul(stride_y)?;
        let x = self.origin.x.checked_add(dx)?;
        let y = self.origin.y.checked_add(dy)?;
        Some(Bounds::new(
            Point::new(x, y),
            self.cell_width,
            self.cell_height,
        ))
    }
}

/// A sprite sheet that slices rectangular sub-sprites, uniform grids, named
/// regions, and [`SpriteClip`] animations while preserving cell transparency.
#[derive(Clone, Debug)]
pub struct SpriteAtlas {
    sheet: Sprite,
    regions: BTreeMap<String, Bounds>,
}

impl SpriteAtlas {
    /// Wrap an existing [`Sprite`] as a sliceable sheet.
    pub fn from_sprite(sheet: Sprite) -> Self {
        Self {
            sheet,
            regions: BTreeMap::new(),
        }
    }

    /// Build a sprite atlas from equal-width rows through a character palette.
    pub fn from_rows(
        rows: &[&str],
        palette: impl FnMut(char) -> Option<AsciiCell>,
    ) -> Option<Self> {
        Sprite::from_rows(rows, palette).map(Self::from_sprite)
    }

    /// Build a sprite atlas from multiline text (`\n` or `\r\n`).
    pub fn from_text(text: &str, palette: impl FnMut(char) -> Option<AsciiCell>) -> Option<Self> {
        let rows: Vec<&str> = text.lines().collect();
        Self::from_rows(&rows, palette)
    }

    /// Import a canvas buffer as a sprite atlas.
    pub fn from_buffer(buffer: &AsciiCanvasBuffer, transparent: Option<char>) -> Self {
        Self::from_sprite(Sprite::from_buffer(buffer, transparent))
    }

    /// Full sheet rectangle rooted at `(0, 0)`.
    pub fn bounds(&self) -> Bounds {
        self.sheet.bounds(Point::default())
    }

    /// Sheet width in cells.
    pub fn width(&self) -> u16 {
        self.bounds().width
    }

    /// Sheet height in cells.
    pub fn height(&self) -> u16 {
        self.bounds().height
    }

    /// Slice a nonempty rectangle strictly inside the sheet.
    ///
    /// Preserves every cell's glyph, style, and transparency (`None` stays
    /// transparent; an explicit space stays an opaque clearing cell).
    pub fn slice(&self, region: Bounds) -> Option<Sprite> {
        if region.width == 0 || region.height == 0 {
            return None;
        }
        let sheet_bounds = self.bounds();
        if sheet_bounds.intersection(region) != Some(region) {
            return None;
        }
        let cells = TileMap::from_fn(region.width, region.height, |local| {
            let src = Point::new(region.origin.x + local.x, region.origin.y + local.y);
            *self
                .sheet
                .cells()
                .get(src)
                .expect("validated region within sheet")
        });
        Some(Sprite::from_cells(cells))
    }

    /// Slice one cell `(col, row)` from a uniform [`AtlasGrid`].
    pub fn slice_cell(&self, grid: AtlasGrid, col: u16, row: u16) -> Option<Sprite> {
        self.slice(grid.region(col, row)?)
    }

    /// Number of complete `(columns, rows)` that fit in the sheet for `grid`.
    pub fn grid_dimensions(&self, grid: AtlasGrid) -> (u16, u16) {
        fn count(origin: i32, limit: u16, cell: u16, spacing: u16) -> u16 {
            if origin < 0 {
                return 0;
            }
            let available = i32::from(limit) - origin;
            if available < i32::from(cell) {
                return 0;
            }
            let stride = i32::from(cell) + i32::from(spacing);
            (1 + (available - i32::from(cell)) / stride) as u16
        }
        (
            count(grid.origin.x, self.width(), grid.cell_width, grid.spacing_x),
            count(
                grid.origin.y,
                self.height(),
                grid.cell_height,
                grid.spacing_y,
            ),
        )
    }

    /// Slice all complete cells of `grid` in row-major order.
    pub fn slice_grid(&self, grid: AtlasGrid) -> Vec<Sprite> {
        let (cols, rows) = self.grid_dimensions(grid);
        let mut out = Vec::with_capacity(usize::from(cols) * usize::from(rows));
        for row in 0..rows {
            for col in 0..cols {
                if let Some(sprite) = self.slice_cell(grid, col, row) {
                    out.push(sprite);
                }
            }
        }
        out
    }

    /// Slice a specific set of columns from a single grid row.
    /// Returns `None` if any requested cell falls outside the sheet.
    pub fn slice_row(
        &self,
        grid: AtlasGrid,
        row: u16,
        cols: impl IntoIterator<Item = u16>,
    ) -> Option<Vec<Sprite>> {
        cols.into_iter()
            .map(|col| self.slice_cell(grid, col, row))
            .collect()
    }

    /// Register a named region inside the sheet.
    /// Returns `false` if the region is empty or extends outside the sheet.
    pub fn define(&mut self, name: impl Into<String>, region: Bounds) -> bool {
        if region.width == 0
            || region.height == 0
            || self.bounds().intersection(region) != Some(region)
        {
            return false;
        }
        self.regions.insert(name.into(), region);
        true
    }

    /// Register a named region corresponding to grid cell `(col, row)`.
    pub fn define_cell(
        &mut self,
        name: impl Into<String>,
        grid: AtlasGrid,
        col: u16,
        row: u16,
    ) -> bool {
        let Some(region) = grid.region(col, row) else {
            return false;
        };
        self.define(name, region)
    }

    /// Look up the [`Bounds`] registered under `name`.
    pub fn region(&self, name: &str) -> Option<Bounds> {
        self.regions.get(name).copied()
    }

    /// Slice the sprite registered under `name`.
    pub fn sprite(&self, name: &str) -> Option<Sprite> {
        self.slice(self.region(name)?)
    }

    /// Build a [`SpriteClip`] from `(col, row)` grid coordinates with per-frame durations.
    pub fn clip_from_grid(
        &self,
        grid: AtlasGrid,
        frames: impl IntoIterator<Item = ((u16, u16), Duration)>,
        playback: Playback,
    ) -> Option<SpriteClip> {
        let mut sliced = Vec::new();
        for ((col, row), duration) in frames {
            sliced.push((self.slice_cell(grid, col, row)?, duration));
        }
        SpriteClip::new(sliced, playback)
    }

    /// Build a uniform-duration [`SpriteClip`] from `(col, row)` grid coordinates.
    pub fn uniform_clip_from_grid(
        &self,
        grid: AtlasGrid,
        frames: impl IntoIterator<Item = (u16, u16)>,
        frame_duration: Duration,
        playback: Playback,
    ) -> Option<SpriteClip> {
        let mut sliced = Vec::new();
        for (col, row) in frames {
            sliced.push(self.slice_cell(grid, col, row)?);
        }
        SpriteClip::uniform(sliced, frame_duration, playback)
    }

    /// Build a [`SpriteClip`] from named regions with per-frame durations.
    pub fn clip_from_names<'a>(
        &self,
        frames: impl IntoIterator<Item = (&'a str, Duration)>,
        playback: Playback,
    ) -> Option<SpriteClip> {
        let mut sliced = Vec::new();
        for (name, duration) in frames {
            sliced.push((self.sprite(name)?, duration));
        }
        SpriteClip::new(sliced, playback)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, Scene};
    use tui_lipan::{Color, Style};

    #[test]
    fn grid_slicing_respects_origin_gutter_spacing_and_transparency() {
        let sheet = "\
..+..|..o..
-.*.-|.o*o.
..+..|..o..";
        let atlas = SpriteAtlas::from_text(sheet, |ch| {
            (ch != '.').then(|| AsciiCell::new(ch).style(Style::new().fg(Color::Yellow)))
        })
        .unwrap();

        let grid = AtlasGrid::new(5, 3).unwrap().spacing(1, 0);
        assert_eq!(atlas.grid_dimensions(grid), (2, 1));

        let frames = atlas.slice_grid(grid);
        assert_eq!(frames.len(), 2);
        assert_eq!(
            frames[0].bounds(Point::default()),
            Bounds::new(Point::default(), 5, 3)
        );

        let clip = atlas
            .clip_from_grid(
                grid,
                [
                    ((0, 0), Duration::from_millis(100)),
                    ((1, 0), Duration::from_millis(200)),
                ],
                Playback::Loop,
            )
            .unwrap();

        let render = |elapsed| {
            let mut scene = Scene::new(Camera::new(5, 3));
            let bg = TileMap::from_fn(5, 3, |_| '~');
            scene.tiles(&bg, |_, ch| Some(AsciiCell::new(*ch))).clip(
                &clip,
                elapsed,
                Point::default(),
            );
            scene
                .into_canvas()
                .cells
                .unwrap()
                .iter()
                .map(|c| c.ch)
                .collect::<String>()
        };

        assert_eq!(render(Duration::ZERO), "~~+~~-~*~-~~+~~");
        assert_eq!(render(Duration::from_millis(150)), "~~o~~~o*o~~~o~~");
    }

    #[test]
    fn named_regions_and_bounds_validation_reject_invalid_slices() {
        let mut atlas = SpriteAtlas::from_rows(&["ABCDE", "12345"], |ch| Some(ch.into())).unwrap();
        assert!(atlas.define("head", Bounds::new(Point::new(0, 0), 3, 2)));
        assert!(!atlas.define("oob", Bounds::new(Point::new(4, 0), 2, 1)));
        assert!(!atlas.define("empty", Bounds::new(Point::new(0, 0), 0, 1)));
        assert!(atlas.slice(Bounds::new(Point::new(-1, 0), 2, 1)).is_none());
        assert!(AtlasGrid::new(0, 2).is_none());

        let head = atlas.sprite("head").unwrap();
        let mut scene = Scene::new(Camera::new(3, 2));
        scene.sprite(&head, Point::default());
        let text: String = scene
            .into_canvas()
            .cells
            .unwrap()
            .iter()
            .map(|c| c.ch)
            .collect();
        assert_eq!(text, "ABC123");
    }
}
