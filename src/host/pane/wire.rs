//! One magic/version and a little-endian u32 payload length per frame. Metadata
//! records have u16-prefixed JSON. Dense grid data and RGBA bytes stay binary.
//! There is no object graph, unbounded decompression or stream resynchronization.
use super::{
    Arc, Budget, Buffer, Color, Geometry, Header, Layer, PaneFrame, Picture, Placement, Table,
    to_cell_color,
};
use crate::{
    capture::UnderlineStyle,
    render::{
        buffer::Cell,
        layout::Rect,
        style::{Modifier, Style},
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

const MAGIC: &[u8; 4] = b"LPN\x02";
const MAX_FRAME: usize = 24 * 1024 * 1024;
const MAX_SYMBOL: usize = 256;
const INK: u8 = 0;
const CLUSTER: u8 = 1;

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid native pane frame")
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Ink(Color, Color, Color, u16, u8, bool);

impl From<&Cell> for Ink {
    fn from(cell: &Cell) -> Self {
        Self(
            cell.fg.into(),
            cell.bg.into(),
            cell.underline_color.into(),
            cell.modifier.bits(),
            cell.underline.sgr_subparam().unwrap_or(1),
            cell.transparent,
        )
    }
}

fn record(data: &mut Vec<u8>, value: &impl Serialize) -> io::Result<()> {
    let start = data.len();
    data.extend_from_slice(&[0; 2]);
    serde_json::to_writer(&mut *data, value)?;
    let len = u16::try_from(data.len() - start - 2).map_err(|_| invalid())?;
    data[start..start + 2].copy_from_slice(&len.to_le_bytes());
    Ok(())
}

pub(super) fn write(frame: &PaneFrame, mut writer: impl Write) -> io::Result<()> {
    let mut data = Vec::new();
    record(&mut data, &frame.header)?;
    for layer in &frame.layers {
        record(&mut data, &layer.info)?;
        for primitive in &layer.primitives {
            record(&mut data, primitive)?;
            if data.len() > MAX_FRAME {
                return Err(invalid());
            }
        }
        for paragraph in &layer.paragraphs {
            record(&mut data, paragraph)?;
        }
        let mut previous = None;
        for cell in layer
            .cells
            .as_slice()
            .iter()
            .filter(|cell| cell.width() > 0)
        {
            let ink = Ink::from(cell);
            if previous != Some(ink) {
                data.push(INK);
                record(&mut data, &ink)?;
                previous = Some(ink);
            }
            if let Some(byte @ b' '..=b'~') = cell.ascii()
                && cell.width() == 1
            {
                data.push(byte);
            } else {
                let symbol = cell.symbol();
                if symbol.is_empty()
                    || symbol.len() > MAX_SYMBOL
                    || symbol.chars().any(char::is_control)
                {
                    return Err(invalid());
                }
                data.push(CLUSTER);
                data.extend_from_slice(&cell.width().to_le_bytes());
                data.extend_from_slice(&(symbol.len() as u16).to_le_bytes());
                data.extend_from_slice(symbol.as_bytes());
            }
            if data.len() > MAX_FRAME {
                return Err(invalid());
            }
        }
        for table in &layer.tables {
            match table {
                Table::Channels(rgb) => {
                    data.push(0);
                    data.extend_from_slice(rgb.as_flattened());
                }
                Table::Cube(colors) => {
                    data.push(1);
                    data.extend_from_slice(colors.as_flattened());
                }
            }
            if data.len() > MAX_FRAME {
                return Err(invalid());
            }
        }
        for image in &layer.images {
            record(&mut data, &image.placement)?;
            if data.len() + image.rgba.len() > MAX_FRAME {
                return Err(invalid());
            }
            data.extend_from_slice(&image.rgba);
        }
    }
    writer.write_all(MAGIC)?;
    writer.write_all(&(data.len() as u32).to_le_bytes())?;
    writer.write_all(&data)
}

fn take<'a>(data: &mut &'a [u8], len: usize) -> io::Result<&'a [u8]> {
    data.split_off(..len).ok_or_else(invalid)
}

fn read_u16(data: &mut &[u8]) -> io::Result<u16> {
    let bytes = take(data, 2)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn decode<T: DeserializeOwned>(data: &mut &[u8]) -> io::Result<T> {
    let len = usize::from(read_u16(data)?);
    serde_json::from_slice(take(data, len)?).map_err(|_| invalid())
}

fn cells(data: &mut &[u8], info: &Geometry) -> io::Result<Buffer> {
    let (columns, rows) = info.size;
    let mut grid = Buffer::empty(Rect::new(0, 0, columns, rows));
    let mut current = None;
    for y in 0..rows {
        let mut x = 0;
        while x < columns {
            let mut tag = take(data, 1)?[0];
            if tag == INK {
                let Ink(fg, bg, line, modifier, underline, transparent) = decode(data)?;
                let attrs = Style::new()
                    .fg(to_cell_color(fg))
                    .bg(to_cell_color(bg))
                    .underline_color(to_cell_color(line))
                    .add_modifier(Modifier::from_bits(modifier).ok_or_else(invalid)?);
                let underline = match underline {
                    1 => UnderlineStyle::Single,
                    2 => UnderlineStyle::Double,
                    3 => UnderlineStyle::Curly,
                    4 => UnderlineStyle::Dotted,
                    5 => UnderlineStyle::Dashed,
                    _ => return Err(invalid()),
                };
                current = Some((attrs, underline, transparent));
                tag = take(data, 1)?[0];
            }
            let (attrs, underline, transparent) = current.ok_or_else(invalid)?;
            let single = [tag];
            let (width, symbol) = match tag {
                b' '..=b'~' => (1, std::str::from_utf8(&single).map_err(|_| invalid())?),
                CLUSTER => {
                    let width = read_u16(data)?;
                    let len = usize::from(read_u16(data)?);
                    if width == 0 || width > columns - x || !(1..=MAX_SYMBOL).contains(&len) {
                        return Err(invalid());
                    }
                    let symbol = std::str::from_utf8(take(data, len)?).map_err(|_| invalid())?;
                    if symbol.chars().any(char::is_control) {
                        return Err(invalid());
                    }
                    (width, symbol)
                }
                _ => return Err(invalid()),
            };
            grid.put(x, y, symbol, width, attrs);
            let cell = &mut grid[(x, y)];
            cell.transparent = transparent;
            cell.underline = underline;
            x += width;
        }
    }
    Ok(grid)
}

pub(super) fn read(mut reader: impl Read) -> io::Result<PaneFrame> {
    let mut prefix = [0; 4];
    reader.read_exact(&mut prefix)?;
    if &prefix != MAGIC {
        return Err(invalid());
    }
    reader.read_exact(&mut prefix)?;
    let len = u32::from_le_bytes(prefix) as usize;
    if len > MAX_FRAME {
        return Err(invalid());
    }
    let mut payload = Vec::new();
    reader.take(len as u64).read_to_end(&mut payload)?;
    if payload.len() != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let data = &mut payload.as_slice();
    let header: Header = decode(data)?;
    if !header.valid() {
        return Err(invalid());
    }
    let mut budget = Budget::default();
    let mut layers = Vec::new();
    for _ in 0..header.layers {
        let info: Geometry = decode(data)?;
        if !budget.layer(&info) {
            return Err(invalid());
        }
        let mut primitives = Vec::new();
        for _ in 0..info.primitives {
            let item: crate::host::NativePrimitive = decode(data)?;
            if !item.valid() {
                return Err(invalid());
            }
            primitives.push(item);
        }
        let mut paragraphs = Vec::new();
        let mut previous_end = 0;
        let mut remaining = 2 * usize::from(info.size.0) * usize::from(info.size.1);
        for _ in 0..info.paragraphs {
            let p: super::Paragraph = decode(data)?;
            let first = usize::from(p.first);
            let end = first + p.breaks.len();
            if first < previous_end || end > primitives.len() || !p.fits(info.size, &mut remaining)
            {
                return Err(invalid());
            }
            previous_end = end;
            paragraphs.push(p);
        }
        let cells = Arc::new(cells(data, &info)?);
        let mut tables = Vec::new();
        for _ in 0..info.tables {
            let cube = match take(data, 1)?[0] {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            let bytes = take(data, budget.table(cube).ok_or_else(invalid)?)?;
            tables.push(if cube {
                Table::Cube(bytes.as_chunks::<3>().0.into())
            } else {
                Table::Channels(Arc::new(
                    bytes
                        .as_chunks::<256>()
                        .0
                        .try_into()
                        .map_err(|_| invalid())?,
                ))
            });
        }
        let mut images = Vec::new();
        for _ in 0..info.images {
            let placement: Placement = decode(data)?;
            let len = budget.image(&placement, tables.len()).ok_or_else(invalid)?;
            images.push(Picture {
                placement,
                rgba: take(data, len)?.into(),
            });
        }
        layers.push(Layer {
            paragraphs,
            primitives,
            info,
            cells,
            images,
            tables,
        });
    }
    let frame = PaneFrame { header, layers };
    if !data.is_empty() || !frame.valid_cursor() {
        return Err(invalid());
    }
    Ok(frame)
}
