//! Unsigned, half-open bounds of the addressable part of a paint target.
//! Layout continues to use signed coordinates until the clip is known.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Position {
    pub x: u16,
    pub y: u16,
}

impl Position {
    pub const ORIGIN: Self = Self::new(0, 0);
    pub const fn new(x: u16, y: u16) -> Self {
        Self { x, y }
    }
}

impl From<(u16, u16)> for Position {
    fn from((x, y): (u16, u16)) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Size {
    pub width: u16,
    pub height: u16,
}

impl Size {
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    #[cfg(feature = "image")]
    pub const ZERO: Self = Self::new(0, 0, 0, 0);
    pub fn area(self) -> u32 {
        u32::from(self.width) * u32::from(self.height)
    }
    pub fn intersects(self, other: Self) -> bool {
        !self.intersection(other).is_empty()
    }
    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }
    pub const fn new(x: u16, y: u16, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub const fn left(self) -> u16 {
        self.x
    }
    pub const fn top(self) -> u16 {
        self.y
    }
    pub const fn right(self) -> u16 {
        self.x.saturating_add(self.width)
    }
    pub const fn bottom(self) -> u16 {
        self.y.saturating_add(self.height)
    }
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
    pub const fn as_size(self) -> Size {
        Size::new(self.width, self.height)
    }
    pub fn contains(self, point: Position) -> bool {
        (self.x..self.right()).contains(&point.x) && (self.y..self.bottom()).contains(&point.y)
    }
    pub fn positions(self) -> impl Iterator<Item = Position> {
        (self.y..self.bottom())
            .flat_map(move |y| (self.x..self.right()).map(move |x| Position::new(x, y)))
    }
    pub fn intersection(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self::new(
            x,
            y,
            self.right().min(other.right()).saturating_sub(x),
            self.bottom().min(other.bottom()).saturating_sub(y),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Alignment {
    #[default]
    Left,
    Center,
    Right,
}
impl From<Size> for Rect {
    fn from(size: Size) -> Self {
        Self::new(0, 0, size.width, size.height)
    }
}
