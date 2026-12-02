pub(crate) mod asking;
mod commands;
pub(crate) mod error;
mod feedback;
mod handle;
mod osc52;
mod provider;
mod service;

pub use commands::ClipboardCommand;
pub use error::{ClipboardError, ClipboardOperation};
pub use feedback::{CopyFeedback, CopyFeedbackEffect, UnknownCopyFeedbackEffect};
pub use handle::ClipboardHandle;
#[cfg(not(any(feature = "clipboard", all(target_arch = "wasm32", feature = "web"))))]
pub(crate) use provider::NoOpClipboardProvider;
#[cfg(all(feature = "clipboard", not(target_arch = "wasm32")))]
pub(crate) use provider::SystemClipboardProvider;
#[cfg(all(target_arch = "wasm32", feature = "web"))]
pub(crate) use provider::WebClipboardProvider;
pub use provider::{
    ClipboardContent, ClipboardPasteContent, ClipboardProvider, ImageContent, ImageFormat,
    PasteOrigin,
};
pub use service::{
    ClipboardConfig, ClipboardReporter, ClipboardService, CopyOnSelect, PasteShiftInsertBehavior,
    PasteSource, RightClickAction,
};
pub(crate) use service::{
    default_clipboard_reporter, normalize_config_for_primary_support, validate_image_size,
};

/// The clipboard of the platform this runs on.
pub(crate) fn platform_provider() -> Box<dyn ClipboardProvider> {
    #[cfg(all(feature = "clipboard", not(target_arch = "wasm32")))]
    {
        Box::new(SystemClipboardProvider::new())
    }
    #[cfg(all(target_arch = "wasm32", feature = "web"))]
    {
        Box::new(WebClipboardProvider::new())
    }
    #[cfg(not(any(
        all(feature = "clipboard", not(target_arch = "wasm32")),
        all(target_arch = "wasm32", feature = "web")
    )))]
    {
        Box::new(NoOpClipboardProvider)
    }
}

/// A clipboard that takes everything and holds nothing.
pub(crate) struct TestClipboard;

impl ClipboardProvider for TestClipboard {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        Ok(String::new())
    }

    fn write_clipboard_text(&mut self, _text: &str) -> Result<(), ClipboardError> {
        Ok(())
    }
}

/// Create a no-op `Rc<ClipboardService>` for use in tests.
#[cfg(test)]
pub(crate) fn test_clipboard() -> std::rc::Rc<ClipboardService> {
    std::rc::Rc::new(ClipboardService::new(
        Box::new(TestClipboard),
        default_clipboard_reporter(),
    ))
}
