pub(crate) mod ratatui_backend;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod terminal;
