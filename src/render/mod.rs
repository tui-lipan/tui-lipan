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

pub(crate) mod capture_render;
pub(crate) mod common;
pub(crate) mod decorations;
pub(crate) mod glyph_paint_cache;
pub(crate) mod image_target;
#[cfg(all(test, feature = "terminal-core"))]
mod region_clip_tests;
pub(crate) mod renderers;
pub(crate) mod tree;
pub(crate) use tree::{RenderContext, render, render_regions};
