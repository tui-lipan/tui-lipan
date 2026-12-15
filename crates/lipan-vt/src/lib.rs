#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]
mod types;
pub use types::*;
mod damage;
pub use damage::{DamagedRow, TerminalDamage};
#[doc(hidden)]
pub mod engine;
mod palette;
#[doc(hidden)]
pub mod replay;
#[cfg(feature = "image-placeholders")]
const PLACEHOLDER: char = '\u{10EEEE}';

mod terminal;
#[doc(inline)]
pub use engine::{Cell, CellAttrs, CellColor, NamedColor, Row};
pub use terminal::{Cursor, Terminal};
