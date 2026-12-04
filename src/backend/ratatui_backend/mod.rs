pub(crate) mod capture_render;
pub(crate) mod cell_extras;
pub(crate) mod common;
#[cfg(feature = "terminal-images")]
pub(crate) mod file_frame;
pub(crate) mod glyph_paint_cache;
#[cfg(feature = "image")]
pub(crate) mod image_support;
pub(crate) mod image_target;
#[cfg(all(test, feature = "terminal"))]
mod region_clip_tests;
pub(crate) mod render;
pub(crate) mod renderers;
#[cfg(feature = "terminal-images")]
pub(crate) mod shared_frame;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod host_input;
#[cfg(not(target_arch = "wasm32"))]
mod native_terminal;
#[cfg(not(target_arch = "wasm32"))]
pub mod terminal_handoff;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod terminal_transition;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native_terminal::{
    HostFrame, MAIN_SCREEN_KEYBOARD_PUSHED, MAIN_SCREEN_KEYBOARD_WANTED, SolidBackgroundMask,
    Terminal, TerminalGuard, create_inline_terminal, restore_terminal_on_panic,
    set_mouse_all_motion_enabled, set_mouse_capture_enabled,
};

#[cfg(all(feature = "terminal-images", not(target_arch = "wasm32")))]
pub(crate) use native_terminal::GraphicsPresentation;

pub(crate) use render::{RenderContext, render, render_regions};

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn assert_inline_surface_internal_wrap_policy_is_opaque() {
    native_terminal::assert_inline_surface_internal_wrap_policy_is_opaque();
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use native_terminal::create_test_terminal;
