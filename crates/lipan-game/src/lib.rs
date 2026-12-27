#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod atlas;
mod clip;
mod clock;
mod gamepad;
mod geometry;
mod map;
mod replay;
mod scene;
mod tilemap;

pub use atlas::{AtlasGrid, SpriteAtlas};
pub use clip::{Playback, SpriteClip};
pub use clock::FixedStep;
pub use gamepad::{
    GamepadAxis, GamepadButton, GamepadEvent, GamepadId, GamepadMap, GamepadPoller, GamepadState,
    LINUX_JS_EVENT_SIZE, LinuxJsAxisTarget, LinuxJsMapping, StandardGamepadSnapshot, axis_from_f32,
    axis_to_f32,
};
pub use geometry::{Bounds, Camera, Point};
pub use map::TileMap;
pub use replay::{InputRecorder, InputRecording, InputReplay, RecordedInput, ReplayError};
pub use scene::{Scene, Sprite};
pub use tilemap::{TileMapError, TiledGid, TiledLayer, TiledMap, TiledObject, TiledObjectLayer};
