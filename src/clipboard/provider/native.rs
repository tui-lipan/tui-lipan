use super::{
    ClipboardContent, ClipboardError, ClipboardOperation as Op, ClipboardPasteContent,
    ClipboardProvider, PathBuf,
};
#[cfg(feature = "clipboard-images")]
use super::{ImageContent, ImageFormat};

#[cfg(target_os = "linux")]
mod wayland;

type Result<T, E = Box<dyn std::error::Error>> = std::result::Result<T, E>;

#[derive(Default)]
pub(crate) struct SystemClipboardProvider {
    clipboard: Option<arboard::Clipboard>,
    #[cfg(target_os = "linux")]
    using_wayland: bool,
}

// Each operation examines one Wayland selection, even when it needs to check
// files, image and text. Keep arboard alive for X11 clipboard ownership.
enum Clipboard<'a> {
    System(&'a mut arboard::Clipboard),
    #[cfg(target_os = "linux")]
    Wayland(wayland::Clipboard),
}

impl SystemClipboardProvider {
    pub fn new() -> Self {
        Self::default()
    }

    fn open(&mut self) -> Result<Clipboard<'_>> {
        #[cfg(target_os = "linux")]
        if self.clipboard.is_none() && std::env::var_os("WAYLAND_DISPLAY").is_some() {
            match wayland::Clipboard::connect() {
                Ok(clipboard) => {
                    self.using_wayland = true;
                    return Ok(Clipboard::Wayland(clipboard));
                }
                // Compositors without data-control can still provide X11.
                // Never switch providers on a subsequent transfer failure.
                Err(err) if self.using_wayland => return Err(err),
                Err(_) => {}
            }
        }
        let clipboard = match &mut self.clipboard {
            Some(clipboard) => clipboard,
            slot @ None => slot.insert(arboard::Clipboard::new()?),
        };
        Ok(Clipboard::System(clipboard))
    }

    fn with<T>(
        &mut self,
        op: Op,
        f: impl FnOnce(Clipboard<'_>) -> Result<T>,
    ) -> Result<T, ClipboardError> {
        self.open().and_then(f).map_err(provider_error(op))
    }
}

fn provider_error(op: Op) -> impl FnOnce(Box<dyn std::error::Error>) -> ClipboardError {
    move |err| ClipboardError::provider(op, err.to_string())
}

fn available<T>(value: std::result::Result<T, arboard::Error>) -> Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

impl Clipboard<'_> {
    fn text(&mut self) -> Result<Option<String>> {
        match self {
            Self::System(clipboard) => available(clipboard.get_text()),
            #[cfg(target_os = "linux")]
            Self::Wayland(clipboard) => clipboard.text(false),
        }
    }

    fn files(&mut self) -> Result<Vec<PathBuf>> {
        match self {
            Self::System(clipboard) => {
                Ok(available(clipboard.get().file_list())?.unwrap_or_default())
            }
            #[cfg(target_os = "linux")]
            Self::Wayland(clipboard) => clipboard.files(),
        }
    }

    #[cfg(feature = "clipboard-images")]
    fn image(&mut self) -> Result<Option<ImageContent>> {
        let bytes = match self {
            Self::System(clipboard) => {
                let Some(image) = available(clipboard.get_image())? else {
                    return Ok(None);
                };
                let rgba = image::RgbaImage::from_raw(
                    image.width as u32,
                    image.height as u32,
                    image.bytes.into_owned(),
                )
                .ok_or("invalid image buffer dimensions")?;
                png(&rgba)?
            }
            #[cfg(target_os = "linux")]
            Self::Wayland(clipboard) => {
                let Some(bytes) = clipboard.png()? else {
                    return Ok(None);
                };
                bytes
            }
        };
        Ok(Some(ImageContent::from_bytes(&bytes, ImageFormat::Png)))
    }

    #[cfg(feature = "clipboard-images")]
    fn has_image(&mut self) -> Result<bool> {
        match self {
            Self::System(clipboard) => Ok(available(clipboard.get_image())?.is_some()),
            #[cfg(target_os = "linux")]
            Self::Wayland(clipboard) => Ok(clipboard.has_png()),
        }
    }
}

#[cfg(feature = "clipboard-images")]
fn png(rgba: &image::RgbaImage) -> Result<Vec<u8>> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    rgba.write_to(&mut buffer, image::ImageFormat::Png)?;
    Ok(buffer.into_inner())
}

impl ClipboardProvider for SystemClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        self.with(Op::ReadClipboard, |mut clipboard| {
            clipboard
                .text()?
                .ok_or_else(|| arboard::Error::ContentNotAvailable.into())
        })
    }

    fn write_clipboard_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.with(Op::WriteClipboard, |clipboard| match clipboard {
            Clipboard::System(c) => Ok(c.set_text(text.to_owned())?),
            #[cfg(target_os = "linux")]
            Clipboard::Wayland(c) => c.set_text(text, false),
        })
    }

    fn read_clipboard_content(&mut self) -> Result<Option<ClipboardContent>, ClipboardError> {
        let mut clipboard = self.open().map_err(provider_error(Op::ReadFileClipboard))?;
        let files = clipboard
            .files()
            .map_err(provider_error(Op::ReadFileClipboard))?;
        if !files.is_empty() {
            return Ok(Some(ClipboardContent::Files(files)));
        }
        #[cfg(feature = "clipboard-images")]
        if let Some(image) = clipboard
            .image()
            .map_err(provider_error(Op::ReadImageClipboard))?
        {
            return Ok(Some(ClipboardContent::Image(image)));
        }
        Ok(clipboard
            .text()
            .map_err(provider_error(Op::ReadClipboard))?
            .map(ClipboardContent::Text))
    }

    fn read_terminal_paste(&mut self) -> Result<ClipboardPasteContent, ClipboardError> {
        let mut clipboard = self.open().map_err(provider_error(Op::ReadClipboard))?;
        if !clipboard
            .files()
            .map_err(provider_error(Op::ReadClipboard))?
            .is_empty()
        {
            return Ok(ClipboardPasteContent::Rich);
        }
        #[cfg(feature = "clipboard-images")]
        if clipboard
            .has_image()
            .map_err(provider_error(Op::ReadImageClipboard))?
        {
            return Ok(ClipboardPasteContent::Rich);
        }
        Ok(
            match clipboard
                .text()
                .map_err(provider_error(Op::ReadClipboard))?
            {
                Some(text) => ClipboardPasteContent::Text(text),
                None => ClipboardPasteContent::Unavailable,
            },
        )
    }

    #[cfg(target_os = "linux")]
    fn read_primary_selection_text(&mut self) -> Result<String, ClipboardError> {
        use arboard::{GetExtLinux, LinuxClipboardKind};
        self.with(Op::ReadPrimarySelection, |clipboard| match clipboard {
            Clipboard::System(c) => Ok(c.get().clipboard(LinuxClipboardKind::Primary).text()?),
            Clipboard::Wayland(c) => c
                .text(true)?
                .ok_or_else(|| arboard::Error::ContentNotAvailable.into()),
        })
    }

    #[cfg(target_os = "linux")]
    fn write_primary_selection_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        use arboard::{LinuxClipboardKind, SetExtLinux};
        self.with(Op::WritePrimarySelection, |clipboard| match clipboard {
            Clipboard::System(c) => Ok(c
                .set()
                .clipboard(LinuxClipboardKind::Primary)
                .text(text.to_owned())?),
            Clipboard::Wayland(c) => c.set_text(text, true),
        })
    }

    fn supports_primary_selection(&self) -> bool {
        cfg!(target_os = "linux")
    }

    fn read_clipboard_files(&mut self) -> Result<Vec<PathBuf>, ClipboardError> {
        self.with(Op::ReadFileClipboard, |mut clipboard| clipboard.files())
    }

    fn write_clipboard_files(&mut self, paths: &[PathBuf]) -> Result<(), ClipboardError> {
        self.with(Op::WriteFileClipboard, |clipboard| match clipboard {
            Clipboard::System(c) => Ok(c.set().file_list(paths)?),
            #[cfg(target_os = "linux")]
            Clipboard::Wayland(c) => c.set_files(paths),
        })
    }

    fn supports_file_clipboard(&self) -> bool {
        true
    }

    #[cfg(feature = "clipboard-images")]
    fn read_clipboard_image(&mut self) -> Result<ImageContent, ClipboardError> {
        self.with(Op::ReadImageClipboard, |mut clipboard| {
            clipboard
                .image()?
                .ok_or_else(|| "clipboard has no image".into())
        })
    }

    #[cfg(feature = "clipboard-images")]
    fn write_clipboard_image(&mut self, content: &ImageContent) -> Result<(), ClipboardError> {
        self.with(Op::WriteImageClipboard, |clipboard| {
            let bytes = content.to_bytes()?;
            let rgba = image::load_from_memory(&bytes)?.into_rgba8();
            match clipboard {
                Clipboard::System(c) => Ok(c.set_image(arboard::ImageData {
                    width: rgba.width() as usize,
                    height: rgba.height() as usize,
                    bytes: std::borrow::Cow::Owned(rgba.into_raw()),
                })?),
                #[cfg(target_os = "linux")]
                Clipboard::Wayland(c) => c.set_png(png(&rgba)?),
            }
        })
    }
}
