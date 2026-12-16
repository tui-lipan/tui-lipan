/// A world position or displacement measured in terminal cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    /// Column, increasing rightward.
    pub x: i32,
    /// Row, increasing downward.
    pub y: i32,
}

impl Point {
    /// Construct a position or displacement.
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// A cell rectangle. Right and bottom edges are exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// Top left corner.
    pub origin: Point,
    /// Number of columns.
    pub width: u16,
    /// Number of rows.
    pub height: u16,
}

impl Bounds {
    /// Construct a rectangle. A zero extent on either axis makes it empty.
    pub const fn new(origin: Point, width: u16, height: u16) -> Self {
        Self {
            origin,
            width,
            height,
        }
    }

    /// Whether a position lies inside this rectangle.
    pub fn contains(self, point: Point) -> bool {
        point.x >= self.origin.x
            && point.x.abs_diff(self.origin.x) < u32::from(self.width)
            && point.y >= self.origin.y
            && point.y.abs_diff(self.origin.y) < u32::from(self.height)
    }

    /// Visit representable cells in row-major order.
    pub fn points(self) -> impl Iterator<Item = Point> {
        fn axis(start: i32, length: u16) -> impl Iterator<Item = i32> {
            (0..length).map_while(move |offset| start.checked_add(i32::from(offset)))
        }
        axis(self.origin.y, self.height)
            .flat_map(move |y| axis(self.origin.x, self.width).map(move |x| Point::new(x, y)))
    }

    /// Test two axis-aligned hitboxes. Touching edges do not collide.
    pub fn intersects(self, other: Self) -> bool {
        self.intersection(other).is_some()
    }

    /// Nonempty area shared by the two rectangles.
    pub fn intersection(self, other: Self) -> Option<Self> {
        let origin = Point::new(
            self.origin.x.max(other.origin.x),
            self.origin.y.max(other.origin.y),
        );
        if !self.contains(origin) || !other.contains(origin) {
            return None;
        }
        let remaining = |rect: Self| {
            (
                rect.width - (origin.x - rect.origin.x) as u16,
                rect.height - (origin.y - rect.origin.y) as u16,
            )
        };
        let (w, h) = remaining(self);
        let (ow, oh) = remaining(other);
        Some(Self::new(origin, w.min(ow), h.min(oh)))
    }
}

/// A viewport into the world. The camera never scales or stretches cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Camera {
    /// Visible world rectangle.
    pub view: Bounds,
}

impl Camera {
    /// Start at the world origin.
    pub const fn new(width: u16, height: u16) -> Self {
        Self {
            view: Bounds::new(Point::new(0, 0), width, height),
        }
    }

    /// Pan freely to a new top left corner.
    #[must_use]
    pub fn at(mut self, origin: Point) -> Self {
        self.view.origin = origin;
        self
    }

    /// Center the view on a target and clamp against the world edges.
    /// On axes where the world is smaller, center the whole world instead.
    #[must_use]
    pub fn follow(self, target: Point, world: Bounds) -> Self {
        fn axis(target: i32, start: i32, size: u16, visible: u16) -> i32 {
            let travel = i32::from(size) - i32::from(visible);
            if travel < 0 {
                start.saturating_add(travel / 2)
            } else {
                target
                    .saturating_sub(i32::from(visible / 2))
                    .clamp(start, start.saturating_add(travel))
            }
        }
        self.at(Point::new(
            axis(target.x, world.origin.x, world.width, self.view.width),
            axis(target.y, world.origin.y, world.height, self.view.height),
        ))
    }

    /// Translate a visible world position to a zero-based viewport cell.
    pub fn project(self, point: Point) -> Option<(u16, u16)> {
        self.view.contains(point).then(|| {
            (
                (point.x - self.view.origin.x) as u16,
                (point.y - self.view.origin.y) as u16,
            )
        })
    }

    /// Translate a local cell (for example a pointer hit) to a world position.
    /// Returns `None` for out-of-view or unrepresentable coordinates.
    pub fn unproject(self, x: u16, y: u16) -> Option<Point> {
        if x >= self.view.width || y >= self.view.height {
            return None;
        }
        Some(Point::new(
            self.view.origin.x.checked_add(i32::from(x))?,
            self.view.origin.y.checked_add(i32::from(y))?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_and_empty_boxes_have_half_open_edges() {
        let a = Bounds::new(Point::new(-2, -3), 5, 6);
        assert!(!a.intersects(Bounds::new(Point::new(3, 0), 2, 1)));
        assert!(!a.intersects(Bounds::new(Point::default(), 0, 1)));
        let b = Bounds::new(Point::new(-4, 1), 4, 7);
        assert_eq!(
            a.intersection(b),
            Some(Bounds::new(Point::new(-2, 1), 2, 2))
        );
        assert_eq!(b.intersection(a), a.intersection(b));
    }

    #[test]
    fn follow_clamps_then_centers_small_world_on_resize() {
        let world = Bounds::new(Point::new(-20, 10), 80, 16);
        let target = Point::new(59, 11);
        let small = Camera::new(20, 10).follow(target, world);
        assert_eq!(small.project(target), Some((19, 1)));
        assert_eq!(small.unproject(20, 1), None);
        let wide = Camera::new(100, 30).follow(target, world);
        assert_eq!(wide.project(target), Some((89, 8)));
        assert_eq!(wide.unproject(89, 8), Some(target));
        assert_eq!(wide.project(Point::new(-31, 11)), None);
    }

    #[test]
    fn projection_does_not_wrap_between_extreme_positions() {
        let last = Point::new(i32::MAX, 0);
        let view = Camera::new(3, 1).at(last);
        assert_eq!(view.project(Point::new(i32::MIN, 0)), None);
        assert_eq!(view.unproject(1, 0), None);
        assert_eq!(view.view.points().collect::<Vec<_>>(), [last]);
    }
}
