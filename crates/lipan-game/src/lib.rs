#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod clip;
mod clock;
mod geometry;
mod map;
mod scene;

pub use clip::{Playback, SpriteClip};
pub use clock::FixedStep;
pub use geometry::{Bounds, Camera, Point};
pub use map::TileMap;
pub use scene::{Scene, Sprite};
