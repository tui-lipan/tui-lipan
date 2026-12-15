use std::path::PathBuf;
use std::task::Poll;

use crate::Callback;
use crate::clipboard::error::{ClipboardError, ClipboardOperation};
use crate::host::{ClipboardSelection, ServiceResult};

/// Supported image formats for clipboard operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    /// PNG format (lossless, larger file size).
    Png,
    /// JPEG format (lossy, smaller file size).
    Jpeg,
}

impl ImageFormat {
    /// Returns the MIME type for this image format.
    pub const fn mime_type(&self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
        }
    }
}

/// Image content read from or written to the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageContent {
    /// Base64-encoded image data.
    pub data: String,
    /// MIME type of the image (e.g., "image/png", "image/jpeg").
    pub mime: &'static str,
    /// Optional source filename for attachments created from local files.
    pub filename: Option<String>,
}

/// Content a terminal host can paste or transfer to another machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardContent {
    /// Plain text, including paths emitted by an outer terminal's file drop.
    Text(String),
    /// Encoded image data from the local desktop clipboard.
    Image(ImageContent),
    /// Local file paths from the desktop clipboard. Reading the files is the host's job.
    Files(Vec<PathBuf>),
}

/// Where a terminal paste entered the framework.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteOrigin {
    /// A framework clipboard gesture, including shortcuts, mouse paste, or an explicit command.
    Clipboard,
    /// Text emitted by the outer terminal. This can be a text paste or a file-drop path.
    Terminal,
}

/// Clipboard content classification used by performable terminal paste shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPasteContent {
    /// Plain text that the terminal host can paste directly.
    Text(String),
    /// A file list, image, or another richer format that the child should inspect itself.
    Rich,
    /// No known text or rich format was available. This may also represent an empty clipboard.
    Unavailable,
}

impl ImageContent {
    /// Creates new image content from raw bytes, encoding as base64.
    pub fn from_bytes(bytes: &[u8], format: ImageFormat) -> Self {
        use base64::{Engine as _, engine::general_purpose};
        Self {
            data: general_purpose::STANDARD.encode(bytes),
            mime: format.mime_type(),
            filename: None,
        }
    }

    /// Returns this image content with source filename metadata attached.
    pub fn with_filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = Some(filename.into());
        self
    }

    /// Decodes the base64 data back to raw bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, base64::DecodeError> {
        use base64::{Engine as _, engine::general_purpose};
        general_purpose::STANDARD.decode(&self.data)
    }
}

/// Abstraction over clipboard backends.
pub trait ClipboardProvider {
    /// Read text from the system clipboard.
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError>;
    /// Write text to the system clipboard.
    fn write_clipboard_text(&mut self, text: &str) -> Result<(), ClipboardError>;

    /// Write a mouse selection to its main destination.
    ///
    /// The default implementation returns [`Poll::Ready`] and the framework notifies the app.
    /// An asynchronous provider returns [`Poll::Pending`] and calls `done`, if supplied,
    /// exactly once when the write finishes. The framework never retries a pending write.
    fn write_mouse_text(
        &mut self,
        selection: ClipboardSelection,
        text: &str,
        _done: Option<Callback<ServiceResult<ClipboardSelection>>>,
    ) -> Poll<Result<(), ClipboardError>> {
        Poll::Ready(match selection {
            ClipboardSelection::Clipboard => self.write_clipboard_text(text),
            ClipboardSelection::Primary => self.write_primary_selection_text(text),
        })
    }

    /// Read files, then an image, then text, without using terminal classification.
    ///
    /// Optional readers returning `Unsupported` are skipped. Other failures propagate rather
    /// than silently downgrading rich content to text. Providers with native format-absence
    /// detection can override this operation to return `None` for an empty clipboard.
    fn read_clipboard_content(&mut self) -> Result<Option<ClipboardContent>, ClipboardError> {
        match self.read_clipboard_files() {
            Ok(files) if !files.is_empty() => return Ok(Some(ClipboardContent::Files(files))),
            Ok(_) | Err(ClipboardError::Unsupported { .. }) => {}
            Err(err) => return Err(err),
        }
        match self.read_clipboard_image() {
            Ok(image) => return Ok(Some(ClipboardContent::Image(image))),
            Err(ClipboardError::Unsupported { .. }) => {}
            Err(err) => return Err(err),
        }
        self.read_clipboard_text()
            .map(|text| Some(ClipboardContent::Text(text)))
    }

    /// Classify content for a terminal's performable paste shortcut.
    ///
    /// Providers with richer format support should prefer files/images over a text fallback. The
    /// default keeps custom providers source-compatible and treats text read failures as genuine
    /// provider failures rather than guessing that the clipboard contains another format.
    fn read_terminal_paste(&mut self) -> Result<ClipboardPasteContent, ClipboardError> {
        self.read_clipboard_text().map(ClipboardPasteContent::Text)
    }

    /// Update any provider-side cache used to satisfy sync clipboard reads.
    fn set_clipboard_text_cache(&mut self, _text: String) {}

    /// Read text from the primary selection, if supported.
    fn read_primary_selection_text(&mut self) -> Result<String, ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::ReadPrimarySelection,
        ))
    }

    /// Write text to the primary selection, if supported.
    fn write_primary_selection_text(&mut self, _text: &str) -> Result<(), ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::WritePrimarySelection,
        ))
    }

    /// Returns true when primary selection is supported.
    fn supports_primary_selection(&self) -> bool {
        false
    }

    /// Read an image from the system clipboard.
    /// Returns the image as base64-encoded data.
    fn read_clipboard_image(&mut self) -> Result<ImageContent, ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::ReadImageClipboard,
        ))
    }

    /// Write an image to the system clipboard.
    /// Accepts base64-encoded image data.
    fn write_clipboard_image(&mut self, _content: &ImageContent) -> Result<(), ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::WriteImageClipboard,
        ))
    }

    /// Read a file list from the system clipboard.
    ///
    /// Returns an empty vector when the clipboard holds no file list, which is
    /// distinct from the provider being unable to read one at all.
    fn read_clipboard_files(&mut self) -> Result<Vec<PathBuf>, ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::ReadFileClipboard,
        ))
    }

    /// Write a file list to the system clipboard.
    ///
    /// Paths are expected to be absolute and to exist; callers going through
    /// [`ClipboardHandle::copy_files`](crate::ClipboardHandle::copy_files)
    /// get that guaranteed for them.
    fn write_clipboard_files(&mut self, _paths: &[PathBuf]) -> Result<(), ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::WriteFileClipboard,
        ))
    }

    /// Returns true when the provider can exchange file lists.
    fn supports_file_clipboard(&self) -> bool {
        false
    }
}

/// Clipboard provider that reports all operations as unsupported.
///
/// Used as the default when the `clipboard` feature is disabled.
#[cfg(not(feature = "clipboard"))]
pub(crate) struct NoOpClipboardProvider;

#[cfg(not(feature = "clipboard"))]
impl ClipboardProvider for NoOpClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::ReadClipboard,
        ))
    }

    fn write_clipboard_text(&mut self, _text: &str) -> Result<(), ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::WriteClipboard,
        ))
    }
}

#[cfg(all(feature = "clipboard", not(target_arch = "wasm32")))]
mod native;
#[cfg(all(feature = "clipboard", not(target_arch = "wasm32")))]
pub(crate) use native::SystemClipboardProvider;

#[cfg(all(target_arch = "wasm32", feature = "web"))]
#[derive(Default)]
pub(crate) struct WebClipboardProvider {
    cache: std::rc::Rc<std::cell::RefCell<Option<String>>>,
}

#[cfg(all(target_arch = "wasm32", feature = "web"))]
impl WebClipboardProvider {
    pub fn new() -> Self {
        Self::default()
    }

    fn write_text(
        &self,
        text: &str,
        done: Option<Callback<ServiceResult<ClipboardSelection>>>,
    ) -> Result<(), ClipboardError> {
        let window = web_sys::window().ok_or_else(|| {
            ClipboardError::provider(ClipboardOperation::WriteClipboard, "window is unavailable")
        })?;
        let clipboard = window.navigator().clipboard();
        if clipboard.is_undefined() || clipboard.is_null() {
            return Err(ClipboardError::unsupported(
                ClipboardOperation::WriteClipboard,
            ));
        }
        let write = wasm_bindgen_futures::JsFuture::from(clipboard.write_text(text));
        let cache = self.cache.clone();
        let text = text.to_owned();
        wasm_bindgen_futures::spawn_local(async move {
            let result = match write.await {
                Ok(_) => {
                    *cache.borrow_mut() = Some(text);
                    Ok(ClipboardSelection::Clipboard)
                }
                Err(error) => {
                    web_sys::console::warn_1(&error);
                    Err(crate::host::ServiceError::Failed(
                        "The browser rejected the clipboard write".into(),
                    ))
                }
            };
            if let Some(done) = done {
                done.emit(result);
            }
        });
        Ok(())
    }
}

#[cfg(all(target_arch = "wasm32", feature = "web"))]
impl ClipboardProvider for WebClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        if let Some(cached) = self.cache.borrow().clone() {
            return Ok(cached);
        }

        Err(ClipboardError::provider(
            ClipboardOperation::ReadClipboard,
            "web clipboard read requires a primed cache from a paste gesture",
        ))
    }

    fn write_clipboard_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.write_text(text, None)
    }

    fn write_mouse_text(
        &mut self,
        selection: ClipboardSelection,
        text: &str,
        done: Option<Callback<ServiceResult<ClipboardSelection>>>,
    ) -> Poll<Result<(), ClipboardError>> {
        if selection == ClipboardSelection::Primary {
            return Poll::Ready(self.write_primary_selection_text(text));
        }
        match self.write_text(text, done) {
            Ok(()) => Poll::Pending,
            Err(error) => Poll::Ready(Err(error)),
        }
    }

    fn set_clipboard_text_cache(&mut self, text: String) {
        *self.cache.borrow_mut() = Some(text);
    }

    fn supports_primary_selection(&self) -> bool {
        false
    }
}
