//! Cached terminal representations. Raster escapes own a rectangle, half blocks
//! remain ordinary colored cells, and Kitty placeholders can be covered individually.
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::{DynamicImage, ImageFormat, Rgb, imageops::FilterType};
use std::sync::Arc;

use super::{ImagePaintState, ImageProtocol, image_support};
use crate::render::Frame;
use crate::render::buffer::{Buffer, Output};
use crate::render::layout::{Rect, Size};
use crate::render::style::Color;

pub(super) enum EncodedProtocol {
    Blocks {
        size: Size,
        cells: Vec<(char, Color, Color)>,
    },
    Raster {
        size: Size,
        escape: Arc<String>,
    },
    // Without terminal panes there is no native scene or shared-memory transport.
    #[cfg(any(test, not(feature = "terminal-core-images")))]
    DirectKitty {
        size: Size,
        id: u32,
        upload: Arc<String>,
    },
    #[cfg(feature = "terminal-core-images")]
    CompressedKitty(super::CompressedKitty),
}

fn png(image: &DynamicImage) -> Option<Vec<u8>> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    image.write_to(&mut buffer, ImageFormat::Png).ok()?;
    Some(buffer.into_inner())
}

impl EncodedProtocol {
    pub(super) fn blocks(image: &DynamicImage, size: Size) -> Self {
        let grid = image
            .resize_exact(
                u32::from(size.width),
                u32::from(size.height) * 2,
                FilterType::Triangle,
            )
            .into_rgb8();
        let mut cells = Vec::with_capacity(usize::from(size.width) * usize::from(size.height));
        let mut rows = grid.rows();
        while let (Some(top), Some(bottom)) = (rows.next(), rows.next()) {
            cells.extend(top.zip(bottom).map(|(&upper, &lower)| block(upper, lower)));
        }
        Self::Blocks { size, cells }
    }

    pub(super) fn raster(
        image: &DynamicImage,
        size: Size,
        protocol: ImageProtocol,
        tmux: bool,
    ) -> Option<Self> {
        let mut clear_underlay = false;
        let data = match protocol {
            ImageProtocol::Sixel => {
                let converted;
                let pixels = match image.as_rgba8() {
                    Some(pixels) => pixels,
                    None => {
                        converted = image.to_rgba8();
                        &converted
                    }
                };
                clear_underlay =
                    image.color().has_alpha() && pixels.pixels().any(|pixel| pixel[3] < 255);
                super::sixel::encode(pixels, image.width() as usize, image.height() as usize)?
            }
            ImageProtocol::Iterm2 => {
                let pixels = png(image)?;
                let mut command = format!(
                    "\x1b]1337;File=inline=1;size={};width={};height={};preserveAspectRatio=0:",
                    pixels.len(),
                    size.width,
                    size.height
                );
                STANDARD.encode_string(pixels, &mut command);
                command.push('\x07');
                command
            }
            _ => return None,
        };
        // A raster can move the host cursor vertically. Restore it to the anchor
        // before any further text or cursor positioning in the same diff.
        let mut escape = String::new();
        if clear_underlay {
            // The final cell may only be partially covered. Erase stale text or the
            // previous animation frame under transparent pixels. Sixel's opaque mode
            // can fill an extra six-pixel band beyond the image on some hosts.
            escape.push_str("\x1b[s");
            let erase = format!("\x1b[{}X", size.width);
            for row in 0..size.height {
                if row != 0 {
                    escape.push_str("\x1b[B");
                }
                escape.push_str(&erase);
            }
            escape.push_str("\x1b[u");
        }
        escape.push_str("\x1b[s");
        escape.push_str(&image_support::passthrough(data, tmux));
        escape.push_str("\x1b[u");
        Some(Self::Raster {
            size,
            escape: Arc::new(escape),
        })
    }

    #[cfg(any(test, not(feature = "terminal-core-images")))]
    pub(super) fn direct_kitty(
        image: &DynamicImage,
        size: Size,
        id: u32,
        tmux: bool,
    ) -> Option<Self> {
        let mut sequence = super::kitty_transmit_inline(
            &png(image)?,
            (image.width(), image.height()),
            100,
            id,
            size,
            0,
            tmux,
        );
        use image_support::kitty::{PLACEHOLDER, diacritic};
        sequence.extend([
            PLACEHOLDER,
            diacritic(0),
            diacritic(0),
            diacritic(u16::from(id.to_be_bytes()[0])),
        ]);
        Some(Self::DirectKitty {
            size,
            id,
            upload: Arc::new(sequence),
        })
    }

    pub(super) fn render(&self, frame: &mut Frame<'_>, area: Rect, paint: &mut ImagePaintState) {
        match self {
            Self::Blocks { size, cells } => {
                let buffer = frame.buffer_mut();
                for y in 0..size.height.min(area.height) {
                    let start = usize::from(y) * usize::from(size.width);
                    for x in 0..size.width.min(area.width) {
                        if let Some(cell) = buffer.cell_mut((area.x + x, area.y + y)) {
                            let (symbol, fg, bg) = cells[start + usize::from(x)];
                            cell.set_char(symbol).set_fg(fg).set_bg(bg);
                        }
                    }
                }
            }
            Self::Raster { size, escape } => paint_raster(frame.buffer_mut(), area, *size, escape),
            #[cfg(any(test, not(feature = "terminal-core-images")))]
            Self::DirectKitty { size, id, upload } => {
                use image_support::kitty::{PLACEHOLDER, diacritic};
                let buffer = frame.buffer_mut();
                paint.mark_placeholders_painted();
                let [extra, r, g, b] = id.to_be_bytes();
                // Keep the command in the cached representation. The output diff suppresses
                // identical anchors, and a lost baseline automatically resends the upload.
                let mut symbol = String::new();
                for y in 0..size.height.min(area.height) {
                    for x in 0..size.width.min(area.width) {
                        let (col, row) = (area.x + x, area.y + y);
                        if buffer.area().contains((col, row).into()) {
                            if (x, y) == (0, 0) {
                                buffer.stage_graphic(col, row, Arc::clone(upload), false);
                            } else {
                                symbol.clear();
                                symbol.extend([
                                    PLACEHOLDER,
                                    diacritic(y),
                                    diacritic(x),
                                    diacritic(u16::from(extra)),
                                ]);
                                buffer[(col, row)].set_symbol_width(&symbol, 1);
                            }
                            buffer[(col, row)].fg = Color::Rgb(r, g, b);
                        }
                    }
                }
            }
            #[cfg(feature = "terminal-core-images")]
            Self::CompressedKitty(protocol) => protocol.render(frame, area, paint),
        }
    }

    /// The compressed protocol can reuse one full-size upload as the image scrolls.
    pub(super) fn render_clipped(
        &self,
        frame: &mut Frame<'_>,
        image_rect: crate::style::Rect,
        clip: crate::style::Rect,
        paint: &mut ImagePaintState,
    ) -> bool {
        #[cfg(feature = "terminal-core-images")]
        if let Self::CompressedKitty(protocol) = self {
            protocol.render_clipped(
                frame,
                (i32::from(image_rect.x), i32::from(image_rect.y)),
                super::to_buffer_rect(clip),
                paint,
            );
            return true;
        }
        let _ = (frame, image_rect, clip, paint);
        false
    }

    pub(super) fn transmission_pending(&self) -> bool {
        match self {
            #[cfg(any(test, not(feature = "terminal-core-images")))]
            Self::DirectKitty { .. } => false,
            #[cfg(feature = "terminal-core-images")]
            Self::CompressedKitty(protocol) => protocol.transmission_pending(),
            Self::Blocks { .. } | Self::Raster { .. } => false,
        }
    }

    pub(super) fn retained_estimated_bytes(&self, encoded_estimate: usize) -> usize {
        #[cfg(feature = "terminal-core-images")]
        if let Self::CompressedKitty(protocol) = self
            && !protocol.transmission_pending()
        {
            return encoded_estimate.min(4 * 1024);
        }
        encoded_estimate
    }
}

// Use the brighter channel for the ink, so thin gaps between cells stay dark.
pub(super) fn block(upper: Rgb<u8>, lower: Rgb<u8>) -> (char, Color, Color) {
    let luma =
        |Rgb([r, g, b]): Rgb<u8>| 2126 * u32::from(r) + 7152 * u32::from(g) + 722 * u32::from(b);
    let rgb = |Rgb([r, g, b])| Color::Rgb(r, g, b);
    if upper == lower {
        (' ', rgb(upper), rgb(upper))
    } else if luma(upper) < luma(lower) {
        ('▄', rgb(lower), rgb(upper))
    } else {
        ('▀', rgb(upper), rgb(lower))
    }
}

fn paint_raster(buffer: &mut Buffer, area: Rect, size: Size, escape: &Arc<String>) {
    let raster = Rect::new(area.x, area.y, size.width, size.height);
    if raster.intersection(area).intersection(buffer.area()) != raster {
        // A single escape cannot be clipped. The caller must encode the visible crop.
        return;
    }
    for y in raster.top()..raster.bottom() {
        for x in raster.left()..raster.right() {
            if (x, y) == (area.x, area.y) {
                buffer.stage_graphic(x, y, Arc::clone(escape), false);
            } else {
                buffer.set_output(x, y, Output::Skip);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "terminal-core")]
    #[test]
    fn sixel_clears_the_loading_border_inside_the_image_only() {
        let mut pixels = image::RgbaImage::new(8, 12);
        pixels.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let EncodedProtocol::Raster { escape, .. } = EncodedProtocol::raster(
            &DynamicImage::ImageRgba8(pixels),
            Size::new(2, 2),
            ImageProtocol::Sixel,
            false,
        )
        .unwrap() else {
            unreachable!()
        };
        let mut screen = crate::TerminalScreen::new(3, 4, 0);
        screen.process_bytes(b"A++B\r\nC++D\r\nEFGH\x1b[1;2H");
        screen.process_bytes(escape.as_bytes());
        screen.process_bytes(b"!");
        assert_eq!(screen.render_snapshot().text.as_ref(), "A! B\nC  D\nEFGH");
    }

    #[test]
    fn inline_images_survive_tmux_and_skip_exactly_the_covered_cells() {
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(8, 6, Rgb([255, 0, 0])));
        let area = Rect::new(1, 0, 2, 2);
        for protocol in [ImageProtocol::Iterm2, ImageProtocol::Sixel] {
            let encoded = EncodedProtocol::raster(&image, Size::new(2, 2), protocol, true).unwrap();
            let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 3));
            encoded.render(
                &mut Frame::new(&mut buffer),
                area,
                &mut ImagePaintState::default(),
            );
            buffer.finish_graphics();
            assert_eq!(buffer[(1, 0)].symbol(), " ");
            let anchor = buffer.output_cell(1, 0);
            let data = anchor
                .symbol()
                .strip_prefix("\x1b[s\x1bPtmux;")
                .unwrap()
                .strip_suffix("\x1b\\\x1b[u")
                .unwrap()
                .replace("\x1b\x1b", "\x1b");
            assert_eq!(anchor.width(), 1);
            if protocol == ImageProtocol::Iterm2 {
                let payload = data
                    .split_once(':')
                    .unwrap()
                    .1
                    .strip_suffix('\x07')
                    .unwrap();
                let decoded = image::load_from_memory(&STANDARD.decode(payload).unwrap()).unwrap();
                assert_eq!(decoded.to_rgb8(), image.to_rgb8());
            } else {
                // Square pixels, 8 × 6 raster, red register 0 and eight solid columns.
                assert_eq!(data, "\x1bP9;1;0q\"1;1;8;6#0;2;100;0;0#0!8~\x1b\\");
            }
            for y in 0..3 {
                for x in 0..4 {
                    assert_eq!(
                        buffer.output(x, y) == &Output::Skip,
                        (1..=2).contains(&x) && y < 2 && (x, y) != (1, 0)
                    );
                }
            }
        }
    }
}
