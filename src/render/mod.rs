//! Shared cell painting. Only presenters interact with a display.
pub(crate) mod buffer;
pub(crate) mod columns;
mod frame;
pub(crate) mod layout;
pub(crate) mod primitives;
pub(crate) mod style;
pub(crate) mod symbols;
pub(crate) mod text;

pub(crate) use frame::Frame;
