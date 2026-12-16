#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Present RGB frames with [`VideoView`]. Native players use external FFmpeg
//! tools so applications that only display frames need no executables.

use std::sync::Arc;

use tui_lipan::{AsciiCanvas, AsciiCell, Color, Element, Length, SemanticRole, Style, Text};

/// An invalid RGB buffer or an encoding failure.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    /// RGB24 requires exactly three bytes per pixel and nonempty dimensions.
    #[error("invalid RGB24 frame ({width} × {height}, {bytes} bytes)")]
    InvalidSize {
        /// Width in pixels.
        width: u16,
        /// Height in pixels.
        height: u16,
        /// Supplied byte count.
        bytes: usize,
    },
    /// Failed to prepare a native image.
    #[cfg(not(target_arch = "wasm32"))]
    #[error("could not encode video frame: {0}")]
    Encode(#[from] png::EncodingError),
}

/// An immutable, cheaply cloned picture in row-major RGB24 order.
#[derive(Clone)]
pub struct VideoFrame {
    width: u16,
    height: u16,
    rgb: Arc<[u8]>,
    #[cfg(not(target_arch = "wasm32"))]
    png: Arc<[u8]>,
}

impl VideoFrame {
    /// Prepare a frame once, outside the UI's view method. No row padding.
    pub fn from_rgb(
        width: u16,
        height: u16,
        rgb: impl Into<Arc<[u8]>>,
    ) -> Result<Self, FrameError> {
        let rgb = rgb.into();
        let pixels = width as usize * height as usize;
        if pixels == 0 || pixels.checked_mul(3) != Some(rgb.len()) {
            return Err(FrameError::InvalidSize {
                width,
                height,
                bytes: rgb.len(),
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        let png = {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, width.into(), height.into());
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_compression(png::Compression::Fastest);
            encoder.write_header()?.write_image_data(&rgb)?;
            bytes.into()
        };
        Ok(Self {
            width,
            height,
            rgb,
            #[cfg(not(target_arch = "wasm32"))]
            png,
        })
    }

    /// Picture width and height in pixels.
    pub fn dimensions(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    /// Read the original packed RGB24 bytes.
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    fn cells(&self, columns: u16, rows: u16) -> AsciiCanvas {
        // A cell holds two square samples. Letterbox with black on both axes.
        let w = u32::from(columns);
        let h = u32::from(rows) * 2;
        let sw = u32::from(self.width);
        let sh = u32::from(self.height);
        let dw = w.min(h * sw / sh).max(1);
        let dh = h.min(w * sh / sw).max(1);
        let sample = |x: u16, y: u32| {
            let x = u32::from(x).wrapping_sub((w - dw) / 2);
            let y = y.wrapping_sub((h - dh) / 2);
            if x >= dw || y >= dh {
                return Color::rgb(0, 0, 0);
            }
            let offset = ((y * sh / dh) * sw + x * sw / dw) as usize * 3;
            Color::rgb(self.rgb[offset], self.rgb[offset + 1], self.rgb[offset + 2])
        };
        AsciiCanvas::with_cell_fn(columns, rows, |x, y| {
            let y = u32::from(y) * 2;
            AsciiCell::new('▀').style(Style::new().fg(sample(x, y)).bg(sample(x, y + 1)))
        })
    }
}

/// A passive, accessible frame display. Defaults to 40 × 12 cells.
/// Native hosts use [`tui_lipan`]'s image widget. Web uses colored half blocks.
#[derive(Clone)]
pub struct VideoView {
    frame: Option<VideoFrame>,
    alt: Arc<str>,
    columns: u16,
    rows: u16,
    cells: bool,
}

impl VideoView {
    /// Display a picture, or the alt label until one is available.
    pub fn new(frame: Option<&VideoFrame>) -> Self {
        Self {
            frame: frame.cloned(),
            alt: "Video".into(),
            columns: 40,
            rows: 12,
            cells: false,
        }
    }

    /// Set the accessible name and placeholder.
    pub fn alt(mut self, alt: impl Into<Arc<str>>) -> Self {
        self.alt = alt.into();
        self
    }

    /// Set the bounding box in terminal cells. Capped at 1024 × 512.
    pub fn size(mut self, columns: u16, rows: u16) -> Self {
        self.columns = columns.clamp(1, 1024);
        self.rows = rows.clamp(1, 512);
        self
    }

    /// Force a portable, synchronous half-block projection, including in captures.
    pub fn cells(mut self, cells: bool) -> Self {
        self.cells = cells;
        self
    }
}

impl From<VideoView> for Element {
    fn from(view: VideoView) -> Self {
        let width = Length::Px(view.columns);
        let height = Length::Px(view.rows);
        let content: Element = match view.frame {
            None => Text::new(view.alt.clone())
                .width(width)
                .height(height)
                .into(),
            #[cfg(not(target_arch = "wasm32"))]
            Some(frame) if !view.cells => tui_lipan::Image::from_bytes(frame.png)
                .fit(tui_lipan::ImageFit::Scale)
                .alt(view.alt.clone())
                .width(width)
                .height(height)
                .into(),
            Some(frame) => frame.cells(view.columns, view.rows).into(),
        };
        content
            .semantic_role(SemanticRole::Image)
            .semantic_name(view.alt)
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{AudioMix, MediaError, MediaPlayer, PlaybackState};
