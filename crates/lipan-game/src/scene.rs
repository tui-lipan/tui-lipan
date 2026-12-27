use std::time::Duration;

use tui_lipan::{AsciiCanvas, AsciiCanvasBuffer, AsciiCell};

use crate::{Bounds, Camera, Point, SpriteClip, TileMap};

/// A reusable stamp of styled, single-column cells with transparent holes.
#[derive(Clone, Debug)]
pub struct Sprite {
    cells: TileMap<Option<AsciiCell>>,
}

impl Sprite {
    /// Decode character art through a palette. Map a character to `None`
    /// to leave the underlying cell untouched. An explicit space erases it.
    /// Returns `None` for empty, ragged or oversized art.
    pub fn from_rows(
        rows: &[&str],
        mut palette: impl FnMut(char) -> Option<AsciiCell>,
    ) -> Option<Self> {
        let height = u16::try_from(rows.len()).ok()?;
        let width = u16::try_from(rows.first()?.chars().count()).ok()?;
        if width == 0
            || rows
                .iter()
                .any(|row| row.chars().count() != usize::from(width))
        {
            return None;
        }
        let cells = rows
            .iter()
            .flat_map(|row| row.chars())
            .map(&mut palette)
            .collect();
        Some(Self {
            cells: TileMap::from_vec(width, height, cells)?,
        })
    }

    /// Import a canvas buffer, including one from a tui-lipan animation frame.
    /// Use `Some(' ')` for transparent spaces or `None` to keep every cell.
    pub fn from_buffer(buffer: &AsciiCanvasBuffer, transparent: Option<char>) -> Self {
        let cells = TileMap::from_fn(buffer.width(), buffer.height(), |p| {
            let cell = buffer.cells()[p.y as usize * usize::from(buffer.width()) + p.x as usize];
            (Some(cell.ch) != transparent).then_some(cell)
        });
        Self { cells }
    }

    /// Rectangular footprint at a top left position, including transparent cells.
    /// Games can use a separate, smaller [`Bounds`] as their hitbox.
    pub fn bounds(&self, origin: Point) -> Bounds {
        Bounds {
            origin,
            ..self.cells.bounds()
        }
    }

    pub(crate) fn from_cells(cells: TileMap<Option<AsciiCell>>) -> Self {
        Self { cells }
    }

    pub(crate) fn cells(&self) -> &TileMap<Option<AsciiCell>> {
        &self.cells
    }
}

/// A viewport-sized composition in painter's order. Only visible cells
/// are visited. The final canvas works in cell and text capture hosts.
pub struct Scene {
    camera: Camera,
    buffer: AsciiCanvasBuffer,
}

impl Scene {
    /// Allocate a blank frame. Size the camera to the visible area, since
    /// storage grows with `width * height`.
    pub fn new(camera: Camera) -> Self {
        Self {
            camera,
            buffer: AsciiCanvasBuffer::new(camera.view.width, camera.view.height),
        }
    }

    /// Paint visible tiles at their map positions. Return `None` to
    /// show a lower layer. Use single-column glyphs for cell-aligned art.
    pub fn tiles<T>(
        &mut self,
        map: &TileMap<T>,
        paint: impl FnMut(Point, &T) -> Option<AsciiCell>,
    ) -> &mut Self {
        self.blit(map, Point::default(), paint)
    }

    /// Stamp a sprite at a world position. Omitted background colors
    /// inherit from the cell underneath.
    pub fn sprite(&mut self, sprite: &Sprite, origin: Point) -> &mut Self {
        self.blit(&sprite.cells, origin, |_, cell| *cell)
    }

    /// Stamp the frame of a [`SpriteClip`] active at `elapsed` at a world
    /// position, using the same viewport clipping and layering rules as
    /// [`Scene::sprite`].
    pub fn clip(&mut self, clip: &SpriteClip, elapsed: Duration, origin: Point) -> &mut Self {
        self.sprite(clip.frame(elapsed), origin)
    }

    fn blit<T>(
        &mut self,
        map: &TileMap<T>,
        origin: Point,
        mut paint: impl FnMut(Point, &T) -> Option<AsciiCell>,
    ) -> &mut Self {
        let area = Bounds {
            origin,
            ..map.bounds()
        };
        let Some(visible) = self.camera.view.intersection(area) else {
            return self;
        };
        for world in visible.points() {
            let local = Point::new(world.x - origin.x, world.y - origin.y);
            let Some(mut cell) = map.get(local).and_then(|tile| paint(world, tile)) else {
                continue;
            };
            let Some((x, y)) = self.camera.project(world) else {
                continue;
            };
            if cell.style.bg.is_none() {
                let index = usize::from(y) * usize::from(self.buffer.width()) + usize::from(x);
                cell.style.bg = self.buffer.cells()[index].style.bg;
            }
            self.buffer.set(x, y, cell);
        }
        self
    }

    /// Finish the frame. Use the canvas builder to add any widget styling.
    pub fn into_canvas(self) -> AsciiCanvas {
        self.buffer.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_lipan::{Color, Style};

    #[test]
    fn only_visible_tiles_are_painted_and_clipped_stamps_preserve_lower_layers() {
        let mut scene = Scene::new(Camera::new(4, 2).at(Point::new(5, 6)));
        let terrain = TileMap::from_fn(80, 60, |p| char::from(b'a' + (p.x % 26) as u8));
        let mut calls = 0;
        let sea = Style::new().bg(Color::Blue);
        scene.tiles(&terrain, |_, ch| {
            calls += 1;
            Some(AsciiCell::new(*ch).style(sea))
        });
        assert_eq!(calls, 8);
        let art = Sprite::from_rows(&[".....", "AB. D", "EFGHI"], |ch| {
            (ch != '.').then(|| AsciiCell::new(ch))
        })
        .unwrap();
        scene.sprite(&art, Point::new(4, 5));
        let mut overlay = AsciiCanvasBuffer::new(2, 2);
        overlay.set(0, 0, AsciiCell::new('!').style(Style::new().bg(Color::Red)));
        scene.sprite(&Sprite::from_buffer(&overlay, Some(' ')), Point::new(7, 7));
        let cells = scene.into_canvas().cells.unwrap();
        assert_eq!(cells.iter().map(|c| c.ch).collect::<String>(), "Bg DFG!I");
        assert_eq!(cells[0].style.bg, sea.bg);
        assert_eq!(cells[6].style.bg, Style::new().bg(Color::Red).bg);
    }

    #[test]
    fn reject_ragged_sprites_even_when_total_area_matches() {
        assert!(Sprite::from_rows(&["ab", "c", "def"], |c| Some(c.into())).is_none());
    }

    #[test]
    fn clip_draws_selected_frame_through_scene_clipping_and_transparency() {
        use crate::Playback;

        let terrain = TileMap::from_fn(20, 10, |_| '.');
        let sea = Style::new().bg(Color::Blue);
        let flash = Style::new().fg(Color::Yellow);
        let frame0 = Sprite::from_rows(&["A B", " C "], |ch| {
            (ch != ' ').then(|| AsciiCell::new(ch).style(flash))
        })
        .unwrap();
        let frame1 = Sprite::from_rows(&["## ", " !#"], |ch| {
            let cell = if ch == ' ' {
                AsciiCell::new(' ')
            } else {
                AsciiCell::new(ch).style(Style::new().bg(Color::Red))
            };
            Some(cell)
        })
        .unwrap();
        let clip = SpriteClip::new(
            [
                (frame0, Duration::from_millis(100)),
                (frame1, Duration::from_millis(200)),
            ],
            Playback::Once,
        )
        .unwrap();

        // Draw partially clipped on the left edge of the viewport.
        let render_at = |elapsed| {
            let mut scene = Scene::new(Camera::new(3, 2).at(Point::new(5, 5)));
            scene
                .tiles(&terrain, |_, ch| Some(AsciiCell::new(*ch).style(sea)))
                .clip(&clip, elapsed, Point::new(4, 5));
            scene.into_canvas().cells.unwrap()
        };

        let first = render_at(Duration::from_millis(50));
        assert_eq!(first.iter().map(|c| c.ch).collect::<String>(), ".B.C..");
        assert_eq!(first[1].style.bg, sea.bg);
        assert_eq!(first[1].style.fg, flash.fg);

        // Once the clip finishes, frame 1 is held, clipping its left column,
        // clearing the terrain glyph with an explicit space and inheriting bg.
        let held = render_at(Duration::from_secs(5));
        assert_eq!(held.iter().map(|c| c.ch).collect::<String>(), "# .!#.");
        assert_eq!(held[0].style.bg, Style::new().bg(Color::Red).bg);
        assert_eq!(held[1].style.bg, sea.bg);
        assert_eq!(held[3].style.bg, Style::new().bg(Color::Red).bg);

        // Completely offscreen clip draws nothing without panicking.
        let mut offscreen = Scene::new(Camera::new(2, 1).at(Point::new(5, 5)));
        offscreen
            .tiles(&terrain, |_, ch| Some(AsciiCell::new(*ch)))
            .clip(&clip, Duration::ZERO, Point::new(0, 0));
        assert_eq!(
            offscreen
                .into_canvas()
                .cells
                .unwrap()
                .iter()
                .map(|c| c.ch)
                .collect::<String>(),
            ".."
        );
    }
}
