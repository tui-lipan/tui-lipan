#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod clock;
mod geometry;
mod map;
mod scene;

pub use clock::FixedStep;
pub use geometry::{Bounds, Camera, Point};
pub use map::TileMap;
pub use scene::{Scene, Sprite};
