use crate::{Bounds, Point};

/// A dense, zero-origin grid. Each tile occupies one world cell.
/// The app chooses the tile type, appearance and collision rules.
#[derive(Clone, Debug)]
pub struct TileMap<T> {
    bounds: Bounds,
    tiles: Vec<T>,
}

impl<T> TileMap<T> {
    /// Load row-major tiles. Returns `None` if the dimensions and length disagree.
    pub fn from_vec(width: u16, height: u16, tiles: Vec<T>) -> Option<Self> {
        (tiles.len() == usize::from(width) * usize::from(height)).then_some(Self {
            bounds: Bounds::new(Point::default(), width, height),
            tiles,
        })
    }

    /// Generate a grid by visiting each position once in row-major order.
    pub fn from_fn(width: u16, height: u16, tile: impl FnMut(Point) -> T) -> Self {
        let bounds = Bounds::new(Point::default(), width, height);
        let tiles = bounds.points().map(tile).collect();
        Self { bounds, tiles }
    }

    /// World area occupied by the grid.
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    fn index(&self, point: Point) -> Option<usize> {
        self.bounds
            .contains(point)
            .then(|| point.y as usize * usize::from(self.bounds.width) + point.x as usize)
    }

    /// Read a tile, returning `None` outside the grid.
    pub fn get(&self, point: Point) -> Option<&T> {
        self.tiles.get(self.index(point)?)
    }

    /// Mutate a tile, returning `None` outside the grid.
    pub fn get_mut(&mut self, point: Point) -> Option<&mut T> {
        let index = self.index(point)?;
        self.tiles.get_mut(index)
    }

    /// Test a hitbox against solid tiles. Space outside the grid is solid.
    /// Empty boxes collide with nothing.
    pub fn blocked(&self, body: Bounds, solid: impl Fn(&T) -> bool) -> bool {
        if body.width == 0 || body.height == 0 {
            return false;
        }
        self.bounds.intersection(body) != Some(body)
            || body
                .points()
                .any(|point| self.get(point).is_none_or(&solid))
    }

    /// Move a nonempty hitbox as far as the grid allows, first horizontally,
    /// then vertically. Each new leading edge is tested so a fast body cannot
    /// skip a thin wall. Diagonal motion slides along walls. An empty or
    /// already blocked body stays put. Returns the final world rectangle.
    pub fn slide(&self, mut body: Bounds, delta: Point, solid: impl Fn(&T) -> bool) -> Bounds {
        if body.width == 0 || body.height == 0 || self.blocked(body, &solid) {
            return body;
        }
        // A valid starting box is inside the u16-sized grid. Each sweep
        // stops at the border, even when the requested displacement is huge.
        for _ in 0..delta.x.unsigned_abs() {
            let x = body.origin.x
                + if delta.x > 0 {
                    i32::from(body.width)
                } else {
                    -1
                };
            let edge = Bounds::new(Point::new(x, body.origin.y), 1, body.height);
            if self.blocked(edge, &solid) {
                break;
            }
            body.origin.x += delta.x.signum();
        }
        for _ in 0..delta.y.unsigned_abs() {
            let y = body.origin.y
                + if delta.y > 0 {
                    i32::from(body.height)
                } else {
                    -1
                };
            let edge = Bounds::new(Point::new(body.origin.x, y), body.width, 1);
            if self.blocked(edge, &solid) {
                break;
            }
            body.origin.y += delta.y.signum();
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweeps_the_entire_leading_edge_and_slides_along_a_wall() {
        let mut map = TileMap::from_fn(12, 8, |_| false);
        *map.get_mut(Point::new(5, 2)).unwrap() = true;
        let body = Bounds::new(Point::new(1, 1), 3, 2);
        let end = map.slide(body, Point::new(8, 3), |tile| *tile);
        assert_eq!(end.origin, Point::new(2, 4));
        assert_eq!(
            map.slide(end, Point::new(i32::MAX, i32::MIN), |t| *t)
                .origin,
            Point::new(9, 0)
        );
        assert_eq!(
            map.slide(end, Point::new(-8, 12), |t| *t).origin,
            Point::new(0, 6)
        );
        *map.get_mut(Point::new(5, 2)).unwrap() = false;
        assert_eq!(
            map.slide(body, Point::new(8, 0), |t| *t).origin,
            Point::new(9, 1)
        );
    }

    #[test]
    fn malformed_grids_and_outside_queries_cannot_alias_another_row() {
        assert!(TileMap::from_vec(2, 2, vec![1, 2, 3]).is_none());
        let map = TileMap::from_vec(2, 2, vec![1, 2, 3, 4]).unwrap();
        assert_eq!(map.get(Point::new(2, 0)), None);
        assert_eq!(map.get(Point::new(-1, 1)), None);
        assert!(map.blocked(Bounds::new(Point::new(1, 1), 2, 1), |_| false));
        assert!(map.blocked(Bounds::new(Point::new(0, 0), 2, 2), |t| *t == 3));
    }
}
