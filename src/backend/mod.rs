//! Terminal input, lifecycle, graphics transport and presentation.
#[cfg(feature = "terminal-core-images")]
pub(crate) mod file_frame;
#[cfg(feature = "image")]
pub(crate) mod image_support;
#[cfg(feature = "terminal-core-images")]
pub(crate) mod shared_frame;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod terminal;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod host_input;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod native_terminal;
#[cfg(not(target_arch = "wasm32"))]
pub mod terminal_handoff;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod terminal_transition;
#[cfg(all(unix, not(target_arch = "wasm32")))]
pub(crate) mod unix_input;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native_terminal::{
    HostFrame, MAIN_SCREEN_KEYBOARD_PUSHED, MAIN_SCREEN_KEYBOARD_WANTED, Terminal, TerminalGuard,
    create_inline_terminal, restore_terminal_on_panic, set_mouse_all_motion_enabled,
    set_mouse_capture_enabled,
};

#[cfg(all(feature = "terminal-core-images", not(target_arch = "wasm32")))]
pub(crate) use native_terminal::GraphicsPresentation;

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn assert_inline_surface_internal_wrap_policy_is_opaque() {
    native_terminal::assert_inline_surface_internal_wrap_policy_is_opaque();
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use native_terminal::create_test_terminal;
