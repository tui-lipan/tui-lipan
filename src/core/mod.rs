//! Core framework definitions.

/// Component trait and related types.
pub mod component;
/// Context value marker trait.
pub mod context_value;
/// Element (VDOM) and key types.
pub mod element;
#[cfg(debug_assertions)]
pub(crate) mod element_debug;
/// Event handling types.
pub mod event;
/// Focus group navigation config.
pub(crate) mod focus_group;
/// Keys.
pub mod key;
/// Cell bitmask shared by visual clipping and pointer hit testing.
pub mod mask;
/// Element-level memoization wrapper.
pub mod memo;
/// Nested component support.
pub(crate) mod nested;
/// Render node tree and layout node types.
pub mod node;
/// Shared runtime environment passed to every component.
pub(crate) mod runtime_env;

pub(crate) mod terminal_metrics;
/// Child dispatch used by the `ui!` and `rsx!` macros.
pub(crate) mod ui_children;
