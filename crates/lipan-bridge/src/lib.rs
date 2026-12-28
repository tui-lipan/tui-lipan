//! Embeddable language bridge and runner for `tui-lipan`.
#![forbid(unsafe_code)]

mod cli;
mod offscreen;
mod view;

pub mod embed;

/// Bundled client source files that host apps can copy into new extensions.
pub mod clients {
    /// Node.js / ESM client (`node/lipan.mjs`).
    pub const NODE: &str = include_str!("../node/lipan.mjs");
    /// TypeScript declarations for the Node.js client (`node/lipan.d.mts`).
    pub const NODE_TYPES: &str = include_str!("../node/lipan.d.mts");
    /// Python client (`python/lipan/__init__.py`).
    pub const PYTHON: &str = include_str!("../python/lipan/__init__.py");
}

pub(crate) type Error = Box<dyn std::error::Error>;
pub(crate) type Result<T> = std::result::Result<T, Error>;

#[doc(hidden)]
pub fn run_cli() -> std::process::ExitCode {
    cli::main()
}
