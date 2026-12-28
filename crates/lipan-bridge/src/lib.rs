//! Embeddable language bridge and runner for `tui-lipan`.
#![forbid(unsafe_code)]

mod cli;
mod offscreen;
mod view;

pub mod embed {}

pub(crate) type Error = Box<dyn std::error::Error>;
pub(crate) type Result<T> = std::result::Result<T, Error>;

#[doc(hidden)]
pub fn run_cli() -> std::process::ExitCode {
    cli::main()
}
