use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use crate::{Bounds, Point, TileMap};

const TILED_FLIP_H: u32 = 0x8000_0000;
const TILED_FLIP_V: u32 = 0x4000_0000;
const TILED_FLIP_D: u32 = 0x2000_0000;
const TILED_GID_MASK: u32 = 0x0FFF_FFFF;
const MAX_JSON_DEPTH: usize = 64;

/// Failure returned when importing a [`TileMap`] or [`TiledMap`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TileMapError {
    /// Input had zero rows or zero columns.
    Empty,
    /// Grid dimensions exceeded [`u16::MAX`].
    DimensionsOverflow {
        /// Parsed column count.
        width: usize,
        /// Parsed row count.
        height: usize,
    },
    /// A row had a different column count than the first row.
    RaggedRow {
        /// Zero-based row index.
        row: usize,
        /// Width established by row 0.
        expected: usize,
        /// Column count found on `row`.
        actual: usize,
    },
    /// The caller's tile mapping closure rejected a parsed tile.
    UnmappedTile {
        /// Cell coordinates of the rejected tile.
        point: Point,
        /// Text representation of the raw tile value.
        raw: String,
    },
    /// A CSV cell could not be parsed as a non-negative 32-bit integer.
    InvalidInteger {
        /// Zero-based row index.
        row: usize,
        /// Zero-based column index.
        column: usize,
    },
    /// Input JSON was syntactically invalid or too deeply nested.
    InvalidJson {
        /// Byte offset where parsing failed.
        offset: usize,
        /// Short description of the syntax error.
        message: &'static str,
    },
    /// A required Tiled JSON field was absent.
    MissingField(&'static str),
    /// A Tiled JSON field had an unexpected type or invalid value.
    InvalidField {
        /// Field name.
        field: &'static str,
        /// Description of the expected value.
        expected: &'static str,
    },
    /// A Tiled tile layer's cell count did not match `width * height`.
    LayerLengthMismatch {
        /// Layer name.
        layer: String,
        /// Expected number of tiles.
        expected: usize,
        /// Actual number of tiles in the layer.
        actual: usize,
    },
    /// A Tiled tile layer used an unsupported encoding or compression format.
    UnsupportedEncoding {
        /// Layer name.
        layer: String,
        /// Encoding or compression identifier from the map file.
        encoding: String,
    },
}

impl fmt::Display for TileMapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "tilemap input is empty"),
            Self::DimensionsOverflow { width, height } => {
                write!(f, "tilemap dimensions {width}x{height} exceed u16::MAX")
            }
            Self::RaggedRow {
                row,
                expected,
                actual,
            } => write!(
                f,
                "tilemap row {row} has {actual} columns, expected {expected}"
            ),
            Self::UnmappedTile { point, raw } => {
                write!(f, "unmapped tile '{raw}' at ({}, {})", point.x, point.y)
            }
            Self::InvalidInteger { row, column } => {
                write!(f, "invalid tile integer at row {row}, column {column}")
            }
            Self::InvalidJson { offset, message } => {
                write!(f, "invalid JSON at byte {offset}: {message}")
            }
            Self::MissingField(field) => write!(f, "missing required field '{field}'"),
            Self::InvalidField { field, expected } => {
                write!(f, "invalid field '{field}': expected {expected}")
            }
            Self::LayerLengthMismatch {
                layer,
                expected,
                actual,
            } => write!(
                f,
                "tile layer '{layer}' has {actual} cells, expected {expected}"
            ),
            Self::UnsupportedEncoding { layer, encoding } => write!(
                f,
                "tile layer '{layer}' uses unsupported encoding '{encoding}'"
            ),
        }
    }
}

impl Error for TileMapError {}

impl<T> TileMap<T> {
    /// Import a rectangular text map where each character maps to one tile.
    ///
    /// Accepts `\n` and `\r\n` line endings. The closure receives each cell's
    /// [`Point`] and character so callers can also collect markers (such as
    /// spawns or pickups) while building terrain.
    ///
    /// ```
    /// use lipan_game::{Point, TileMap};
    ///
    /// let map = TileMap::from_text("###\n#.#\n###\n", |_, ch| match ch {
    ///     '#' => Some(true),
    ///     '.' => Some(false),
    ///     _ => None,
    /// })
    /// .unwrap();
    /// assert_eq!(map.get(Point::new(1, 1)), Some(&false));
    /// assert_eq!(map.get(Point::new(0, 0)), Some(&true));
    /// ```
    pub fn from_text(
        text: &str,
        mut tile: impl FnMut(Point, char) -> Option<T>,
    ) -> Result<Self, TileMapError> {
        let rows: Vec<&str> = text.lines().collect();
        let Some(first) = rows.first() else {
            return Err(TileMapError::Empty);
        };
        let width_usize = first.chars().count();
        let height_usize = rows.len();
        if width_usize == 0 {
            return Err(TileMapError::Empty);
        }
        let width = u16::try_from(width_usize).map_err(|_| TileMapError::DimensionsOverflow {
            width: width_usize,
            height: height_usize,
        })?;
        let height = u16::try_from(height_usize).map_err(|_| TileMapError::DimensionsOverflow {
            width: width_usize,
            height: height_usize,
        })?;

        let mut tiles = Vec::with_capacity(width_usize * height_usize);
        for (row_idx, row) in rows.iter().enumerate() {
            let count = row.chars().count();
            if count != width_usize {
                return Err(TileMapError::RaggedRow {
                    row: row_idx,
                    expected: width_usize,
                    actual: count,
                });
            }
            for (col_idx, ch) in row.chars().enumerate() {
                let point = Point::new(col_idx as i32, row_idx as i32);
                let mapped = tile(point, ch).ok_or_else(|| TileMapError::UnmappedTile {
                    point,
                    raw: ch.to_string(),
                })?;
                tiles.push(mapped);
            }
        }
        Ok(Self::from_vec(width, height, tiles).expect("validated dimensions"))
    }

    /// Import a comma-separated grid of non-negative 32-bit tile IDs.
    ///
    /// Surrounding ASCII whitespace is trimmed from each cell, and a single
    /// trailing comma at the end of a row (as emitted by Tiled CSV exports) is
    /// accepted.
    ///
    /// ```
    /// use lipan_game::{Point, TileMap};
    ///
    /// let csv = "1, 1, 1,\n1, 0, 1\n";
    /// let map = TileMap::from_csv(csv, |_, id| Some(id)).unwrap();
    /// assert_eq!(map.get(Point::new(1, 1)), Some(&0));
    /// assert_eq!(map.get(Point::new(2, 0)), Some(&1));
    /// ```
    pub fn from_csv(
        text: &str,
        mut tile: impl FnMut(Point, u32) -> Option<T>,
    ) -> Result<Self, TileMapError> {
        let trimmed = text.trim_matches(|ch| ch == '\n' || ch == '\r');
        if trimmed.is_empty() {
            return Err(TileMapError::Empty);
        }
        let rows: Vec<&str> = trimmed.lines().collect();
        let height_usize = rows.len();
        let mut expected_width: Option<usize> = None;
        let mut parsed_rows: Vec<Vec<u32>> = Vec::with_capacity(height_usize);

        for (row_idx, raw_row) in rows.iter().enumerate() {
            let row = raw_row.trim();
            let row = row.strip_suffix(',').unwrap_or(row);
            if row.is_empty() {
                return Err(match expected_width {
                    Some(expected) => TileMapError::RaggedRow {
                        row: row_idx,
                        expected,
                        actual: 0,
                    },
                    None => TileMapError::Empty,
                });
            }
            let mut values = Vec::new();
            for (col_idx, cell) in row.split(',').enumerate() {
                let value =
                    cell.trim()
                        .parse::<u32>()
                        .map_err(|_| TileMapError::InvalidInteger {
                            row: row_idx,
                            column: col_idx,
                        })?;
                values.push(value);
            }
            match expected_width {
                None => expected_width = Some(values.len()),
                Some(expected) if values.len() != expected => {
                    return Err(TileMapError::RaggedRow {
                        row: row_idx,
                        expected,
                        actual: values.len(),
                    });
                }
                Some(_) => {}
            }
            parsed_rows.push(values);
        }

        let width_usize = expected_width.ok_or(TileMapError::Empty)?;
        let width = u16::try_from(width_usize).map_err(|_| TileMapError::DimensionsOverflow {
            width: width_usize,
            height: height_usize,
        })?;
        let height = u16::try_from(height_usize).map_err(|_| TileMapError::DimensionsOverflow {
            width: width_usize,
            height: height_usize,
        })?;

        let mut tiles = Vec::with_capacity(width_usize * height_usize);
        for (row_idx, row) in parsed_rows.into_iter().enumerate() {
            for (col_idx, id) in row.into_iter().enumerate() {
                let point = Point::new(col_idx as i32, row_idx as i32);
                let mapped = tile(point, id).ok_or_else(|| TileMapError::UnmappedTile {
                    point,
                    raw: id.to_string(),
                })?;
                tiles.push(mapped);
            }
        }
        Ok(Self::from_vec(width, height, tiles).expect("validated dimensions"))
    }
}

/// A raw 32-bit Tiled global tile identifier (GID) with optional flip bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TiledGid(pub u32);

impl TiledGid {
    /// Wrap a raw 32-bit Tiled GID.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Raw 32-bit value including any Tiled flip bits.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Tile identifier with Tiled flip flags masked off. Zero means empty.
    pub const fn id(self) -> u32 {
        self.0 & TILED_GID_MASK
    }

    /// Whether this cell has no tile (`id() == 0`).
    pub const fn is_empty(self) -> bool {
        self.id() == 0
    }

    /// Whether Tiled's horizontal flip bit (bit 31) is set.
    pub const fn flip_h(self) -> bool {
        (self.0 & TILED_FLIP_H) != 0
    }

    /// Whether Tiled's vertical flip bit (bit 30) is set.
    pub const fn flip_v(self) -> bool {
        (self.0 & TILED_FLIP_V) != 0
    }

    /// Whether Tiled's diagonal flip bit (bit 29) is set.
    pub const fn flip_d(self) -> bool {
        (self.0 & TILED_FLIP_D) != 0
    }
}

/// A tile layer imported from a Tiled JSON map (`.tmj` / `.json`).
#[derive(Clone, Debug)]
pub struct TiledLayer {
    name: String,
    visible: bool,
    tiles: TileMap<TiledGid>,
}

impl TiledLayer {
    /// Layer name from Tiled.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the layer was marked visible in Tiled.
    pub fn visible(&self) -> bool {
        self.visible
    }

    /// Width of the layer in tiles.
    pub fn width(&self) -> u16 {
        self.tiles.bounds().width
    }

    /// Height of the layer in tiles.
    pub fn height(&self) -> u16 {
        self.tiles.bounds().height
    }

    /// Underlying grid of raw [`TiledGid`] values.
    pub fn tiles(&self) -> &TileMap<TiledGid> {
        &self.tiles
    }

    /// Convert this layer into an application-defined [`TileMap<T>`].
    pub fn to_tile_map<T>(
        &self,
        mut tile: impl FnMut(Point, TiledGid) -> Option<T>,
    ) -> Result<TileMap<T>, TileMapError> {
        let bounds = self.tiles.bounds();
        let mut out = Vec::with_capacity(usize::from(bounds.width) * usize::from(bounds.height));
        for point in bounds.points() {
            let gid = *self.tiles.get(point).expect("point inside bounds");
            let mapped = tile(point, gid).ok_or_else(|| TileMapError::UnmappedTile {
                point,
                raw: gid.raw().to_string(),
            })?;
            out.push(mapped);
        }
        Ok(TileMap::from_vec(bounds.width, bounds.height, out).expect("matching size"))
    }
}

/// An object imported from a Tiled `objectgroup` layer.
#[derive(Clone, Debug, PartialEq)]
pub struct TiledObject {
    /// Numeric object ID assigned by Tiled.
    pub id: u32,
    /// Object name.
    pub name: String,
    /// Object class (`class` in Tiled 1.9+, falling back to `type`).
    pub kind: String,
    /// X coordinate in Tiled map pixels.
    pub x: f64,
    /// Y coordinate in Tiled map pixels.
    pub y: f64,
    /// Width in Tiled map pixels.
    pub width: f64,
    /// Height in Tiled map pixels.
    pub height: f64,
    /// Whether the object was marked visible in Tiled.
    pub visible: bool,
}

impl TiledObject {
    /// Convert the object's origin to cell coordinates using the map's tile size.
    pub fn cell(&self, tile_width: u16, tile_height: u16) -> Point {
        let tw = f64::from(tile_width.max(1));
        let th = f64::from(tile_height.max(1));
        Point::new(
            clamp_f64_to_i32((self.x / tw).floor()),
            clamp_f64_to_i32((self.y / th).floor()),
        )
    }

    /// Convert the object's rectangle to cell [`Bounds`].
    ///
    /// Point objects (`width == 0` or `height == 0`) produce a zero-sized extent
    /// on that axis. Non-zero extents round up to at least one cell.
    pub fn cell_bounds(&self, tile_width: u16, tile_height: u16) -> Bounds {
        let origin = self.cell(tile_width, tile_height);
        let tw = f64::from(tile_width.max(1));
        let th = f64::from(tile_height.max(1));
        let extent = |size: f64, step: f64| -> u16 {
            if !size.is_finite() || size <= 0.0 {
                0
            } else {
                let cells = (size / step).ceil();
                cells.clamp(1.0, f64::from(u16::MAX)) as u16
            }
        };
        Bounds::new(origin, extent(self.width, tw), extent(self.height, th))
    }
}

/// An `objectgroup` layer imported from a Tiled JSON map.
#[derive(Clone, Debug, PartialEq)]
pub struct TiledObjectLayer {
    name: String,
    visible: bool,
    objects: Vec<TiledObject>,
}

impl TiledObjectLayer {
    /// Layer name from Tiled.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the layer was marked visible in Tiled.
    pub fn visible(&self) -> bool {
        self.visible
    }

    /// All objects in this layer in file order.
    pub fn objects(&self) -> &[TiledObject] {
        &self.objects
    }

    /// Find the first object with an exact matching name.
    pub fn find(&self, name: &str) -> Option<&TiledObject> {
        self.objects.iter().find(|obj| obj.name == name)
    }

    /// Iterate over objects whose `kind` (`class`/`type`) matches.
    pub fn by_kind<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a TiledObject> {
        self.objects.iter().filter(move |obj| obj.kind == kind)
    }
}

/// A parsed Tiled JSON map (`.tmj` / `.json`) containing tile and object layers.
///
/// Supports uncompressed JSON array tile layers, CSV string tile layers, and
/// object layers without external dependencies. Compressed/base64 tile layers
/// return [`TileMapError::UnsupportedEncoding`].
#[derive(Clone, Debug)]
pub struct TiledMap {
    width: u16,
    height: u16,
    tile_width: u16,
    tile_height: u16,
    tile_layers: Vec<TiledLayer>,
    object_layers: Vec<TiledObjectLayer>,
}

impl TiledMap {
    /// Parse a Tiled JSON map document.
    pub fn from_json(json: &str) -> Result<Self, TileMapError> {
        let root = parse_json(json)?;
        let obj = root.as_object().ok_or(TileMapError::InvalidField {
            field: "<root>",
            expected: "JSON object",
        })?;

        let width = required_positive_u16(obj, "width")?;
        let height = required_positive_u16(obj, "height")?;
        let tile_width = optional_positive_u16(obj, "tilewidth", 1)?;
        let tile_height = optional_positive_u16(obj, "tileheight", 1)?;

        let layers_val = obj
            .get("layers")
            .ok_or(TileMapError::MissingField("layers"))?;
        let layers = layers_val.as_array().ok_or(TileMapError::InvalidField {
            field: "layers",
            expected: "array",
        })?;

        let mut tile_layers = Vec::new();
        let mut object_layers = Vec::new();

        for layer_val in layers {
            let layer = layer_val.as_object().ok_or(TileMapError::InvalidField {
                field: "layers[]",
                expected: "object",
            })?;
            let kind = layer
                .get("type")
                .and_then(JsonValue::as_str)
                .ok_or(TileMapError::MissingField("layers[].type"))?;
            let name = layer
                .get("name")
                .and_then(JsonValue::as_str)
                .unwrap_or_default()
                .to_owned();
            let visible = optional_bool(layer, "visible", true)?;

            match kind {
                "tilelayer" => {
                    let lw = optional_positive_u16(layer, "width", width)?;
                    let lh = optional_positive_u16(layer, "height", height)?;
                    if let Some(compression) = layer
                        .get("compression")
                        .and_then(JsonValue::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        return Err(TileMapError::UnsupportedEncoding {
                            layer: name,
                            encoding: compression.to_owned(),
                        });
                    }
                    let encoding = layer.get("encoding").and_then(JsonValue::as_str);
                    if let Some(enc) = encoding
                        && enc != "csv"
                    {
                        return Err(TileMapError::UnsupportedEncoding {
                            layer: name,
                            encoding: enc.to_owned(),
                        });
                    }
                    let data_val = layer
                        .get("data")
                        .ok_or(TileMapError::MissingField("layers[].data"))?;
                    let expected = usize::from(lw) * usize::from(lh);
                    let gids = match data_val {
                        JsonValue::Array(items) => {
                            if items.len() != expected {
                                return Err(TileMapError::LayerLengthMismatch {
                                    layer: name,
                                    expected,
                                    actual: items.len(),
                                });
                            }
                            let mut out = Vec::with_capacity(expected);
                            for item in items {
                                let raw = item.as_u32().ok_or(TileMapError::InvalidField {
                                    field: "layers[].data[]",
                                    expected: "non-negative u32 integer",
                                })?;
                                out.push(TiledGid::new(raw));
                            }
                            TileMap::from_vec(lw, lh, out).expect("validated length")
                        }
                        JsonValue::String(csv) if encoding == Some("csv") => {
                            let parsed = TileMap::from_csv(csv, |_, raw| Some(TiledGid::new(raw)))?;
                            let b = parsed.bounds();
                            if b.width != lw || b.height != lh {
                                return Err(TileMapError::LayerLengthMismatch {
                                    layer: name,
                                    expected,
                                    actual: usize::from(b.width) * usize::from(b.height),
                                });
                            }
                            parsed
                        }
                        JsonValue::String(_) => {
                            return Err(TileMapError::UnsupportedEncoding {
                                layer: name,
                                encoding: encoding.unwrap_or("string").to_owned(),
                            });
                        }
                        _ => {
                            return Err(TileMapError::InvalidField {
                                field: "layers[].data",
                                expected: "array of tile IDs",
                            });
                        }
                    };
                    tile_layers.push(TiledLayer {
                        name,
                        visible,
                        tiles: gids,
                    });
                }
                "objectgroup" => {
                    let objs_val = layer
                        .get("objects")
                        .ok_or(TileMapError::MissingField("layers[].objects"))?;
                    let objs = objs_val.as_array().ok_or(TileMapError::InvalidField {
                        field: "layers[].objects",
                        expected: "array",
                    })?;
                    let mut parsed = Vec::with_capacity(objs.len());
                    for item in objs {
                        let o = item.as_object().ok_or(TileMapError::InvalidField {
                            field: "layers[].objects[]",
                            expected: "object",
                        })?;
                        let id = optional_u32(o, "id", 0)?;
                        let obj_name = o
                            .get("name")
                            .and_then(JsonValue::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let obj_kind = o
                            .get("class")
                            .and_then(JsonValue::as_str)
                            .filter(|s| !s.is_empty())
                            .or_else(|| o.get("type").and_then(JsonValue::as_str))
                            .unwrap_or_default()
                            .to_owned();
                        let x = optional_f64(o, "x", 0.0)?;
                        let y = optional_f64(o, "y", 0.0)?;
                        let ow = optional_f64(o, "width", 0.0)?;
                        let oh = optional_f64(o, "height", 0.0)?;
                        let obj_visible = optional_bool(o, "visible", true)?;
                        parsed.push(TiledObject {
                            id,
                            name: obj_name,
                            kind: obj_kind,
                            x,
                            y,
                            width: ow,
                            height: oh,
                            visible: obj_visible,
                        });
                    }
                    object_layers.push(TiledObjectLayer {
                        name,
                        visible,
                        objects: parsed,
                    });
                }
                _ => {}
            }
        }

        Ok(Self {
            width,
            height,
            tile_width,
            tile_height,
            tile_layers,
            object_layers,
        })
    }

    /// Map width in tiles.
    pub fn width(&self) -> u16 {
        self.width
    }

    /// Map height in tiles.
    pub fn height(&self) -> u16 {
        self.height
    }

    /// Tile width in pixels (defaults to `1` when omitted).
    pub fn tile_width(&self) -> u16 {
        self.tile_width
    }

    /// Tile height in pixels (defaults to `1` when omitted).
    pub fn tile_height(&self) -> u16 {
        self.tile_height
    }

    /// All imported tile layers in file order.
    pub fn tile_layers(&self) -> &[TiledLayer] {
        &self.tile_layers
    }

    /// Find the first tile layer with an exact matching name.
    pub fn tile_layer(&self, name: &str) -> Option<&TiledLayer> {
        self.tile_layers.iter().find(|layer| layer.name == name)
    }

    /// All imported object layers in file order.
    pub fn object_layers(&self) -> &[TiledObjectLayer] {
        &self.object_layers
    }

    /// Find the first object layer with an exact matching name.
    pub fn object_layer(&self, name: &str) -> Option<&TiledObjectLayer> {
        self.object_layers.iter().find(|layer| layer.name == name)
    }

    /// Convert a [`TiledObject`]'s pixel origin to cell coordinates using this map's tile size.
    pub fn object_cell(&self, object: &TiledObject) -> Point {
        object.cell(self.tile_width, self.tile_height)
    }

    /// Convert a [`TiledObject`]'s pixel rectangle to cell [`Bounds`] using this map's tile size.
    pub fn object_bounds(&self, object: &TiledObject) -> Bounds {
        object.cell_bounds(self.tile_width, self.tile_height)
    }
}

fn clamp_f64_to_i32(value: f64) -> i32 {
    if !value.is_finite() {
        0
    } else {
        value.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    }
}

fn required_positive_u16(
    obj: &BTreeMap<String, JsonValue>,
    field: &'static str,
) -> Result<u16, TileMapError> {
    let val = obj.get(field).ok_or(TileMapError::MissingField(field))?;
    parse_positive_u16(val, field)
}

fn optional_positive_u16(
    obj: &BTreeMap<String, JsonValue>,
    field: &'static str,
    default: u16,
) -> Result<u16, TileMapError> {
    match obj.get(field) {
        None => Ok(default),
        Some(val) => parse_positive_u16(val, field),
    }
}

fn parse_positive_u16(val: &JsonValue, field: &'static str) -> Result<u16, TileMapError> {
    let n = val.as_u32().ok_or(TileMapError::InvalidField {
        field,
        expected: "positive u16 integer",
    })?;
    if n == 0 {
        return Err(TileMapError::InvalidField {
            field,
            expected: "positive u16 integer",
        });
    }
    u16::try_from(n).map_err(|_| TileMapError::InvalidField {
        field,
        expected: "positive u16 integer",
    })
}

fn optional_u32(
    obj: &BTreeMap<String, JsonValue>,
    field: &'static str,
    default: u32,
) -> Result<u32, TileMapError> {
    match obj.get(field) {
        None => Ok(default),
        Some(val) => val.as_u32().ok_or(TileMapError::InvalidField {
            field,
            expected: "non-negative u32 integer",
        }),
    }
}

fn optional_f64(
    obj: &BTreeMap<String, JsonValue>,
    field: &'static str,
    default: f64,
) -> Result<f64, TileMapError> {
    match obj.get(field) {
        None => Ok(default),
        Some(val) => val.as_f64().ok_or(TileMapError::InvalidField {
            field,
            expected: "number",
        }),
    }
}

fn optional_bool(
    obj: &BTreeMap<String, JsonValue>,
    field: &'static str,
    default: bool,
) -> Result<bool, TileMapError> {
    match obj.get(field) {
        None => Ok(default),
        Some(JsonValue::Bool(b)) => Ok(*b),
        Some(_) => Err(TileMapError::InvalidField {
            field,
            expected: "boolean",
        }),
    }
}

// ---------------------------------------------------------------------------
// Minimal zero-dependency RFC 8259 JSON parser for Tiled maps.
// ---------------------------------------------------------------------------

#[derive(Debug)]
enum JsonNumber {
    Uint(u64),
    Float(f64),
}

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(JsonNumber),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    fn as_u32(&self) -> Option<u32> {
        match self {
            Self::Number(JsonNumber::Uint(n)) => u32::try_from(*n).ok(),
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(JsonNumber::Uint(n)) => Some(*n as f64),
            Self::Number(JsonNumber::Float(f)) => Some(*f),
            _ => None,
        }
    }
}

fn parse_json(input: &str) -> Result<JsonValue, TileMapError> {
    let mut parser = JsonParser {
        bytes: input.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(parser.err("trailing characters after JSON value"));
    }
    Ok(value)
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn err(&self, message: &'static str) -> TileMapError {
        TileMapError::InvalidJson {
            offset: self.pos,
            message,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect_bytes(&mut self, lit: &[u8], msg: &'static str) -> Result<(), TileMapError> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(self.err(msg))
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, TileMapError> {
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err(self.err("unexpected end of input"));
        };
        match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => {
                self.expect_bytes(b"true", "expected 'true'")?;
                Ok(JsonValue::Bool(true))
            }
            b'f' => {
                self.expect_bytes(b"false", "expected 'false'")?;
                Ok(JsonValue::Bool(false))
            }
            b'n' => {
                self.expect_bytes(b"null", "expected 'null'")?;
                Ok(JsonValue::Null)
            }
            b'-' | b'0'..=b'9' => self.parse_number().map(JsonValue::Number),
            _ => Err(self.err("unexpected token")),
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, TileMapError> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err(self.err("maximum nesting depth exceeded"));
        }
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(self.err("expected object key string"));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(self.err("expected ':' after object key"));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => return Err(self.err("expected ',' or '}' in object")),
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonValue, TileMapError> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            return Err(self.err("maximum nesting depth exceeded"));
        }
        self.pos += 1; // '['
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, TileMapError> {
        self.pos += 1; // '"'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let Some(&esc) = self.bytes.get(self.pos) else {
                        return Err(self.err("unterminated escape sequence"));
                    };
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                self.expect_bytes(b"\\u", "expected low surrogate escape")?;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(self.err("invalid low surrogate"));
                                }
                                let cp = 0x10000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                let ch = char::from_u32(cp)
                                    .ok_or_else(|| self.err("invalid unicode scalar"))?;
                                out.push(ch);
                            } else {
                                let ch = char::from_u32(u32::from(code))
                                    .ok_or_else(|| self.err("invalid unicode scalar"))?;
                                out.push(ch);
                            }
                        }
                        _ => return Err(self.err("invalid escape character")),
                    }
                }
                0x00..=0x1F => return Err(self.err("unescaped control character in string")),
                _ => {
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| self.err("invalid UTF-8"))?;
                    let ch = rest
                        .chars()
                        .next()
                        .ok_or_else(|| self.err("invalid UTF-8"))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Err(self.err("unterminated string"))
    }

    fn parse_hex4(&mut self) -> Result<u16, TileMapError> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.err("truncated \\u escape"))?;
        let text = std::str::from_utf8(slice).map_err(|_| self.err("invalid \\u escape"))?;
        let val = u16::from_str_radix(text, 16).map_err(|_| self.err("invalid hex in \\u"))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<JsonNumber, TileMapError> {
        let start = self.pos;
        let mut is_float = false;
        if self.peek() == Some(b'-') {
            is_float = true;
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err("invalid number")),
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("expected digit after decimal point"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.err("expected digit in exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.err("invalid number bytes"))?;
        if !is_float && let Ok(u) = text.parse::<u64>() {
            return Ok(JsonNumber::Uint(u));
        }
        let f = text.parse::<f64>().map_err(|_| self.err("invalid float"))?;
        if !f.is_finite() {
            return Err(self.err("number out of range"));
        }
        Ok(JsonNumber::Float(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_import_parses_crlf_collects_markers_and_reports_errors() {
        let mut spawn = None;
        let map = TileMap::from_text("####\r\n#@.#\r\n####\r\n", |pt, ch| match ch {
            '#' => Some(true),
            '.' => Some(false),
            '@' => {
                spawn = Some(pt);
                Some(false)
            }
            _ => None,
        })
        .unwrap();

        assert_eq!(map.bounds(), Bounds::new(Point::new(0, 0), 4, 3));
        assert_eq!(spawn, Some(Point::new(1, 1)));
        assert_eq!(map.get(Point::new(1, 1)), Some(&false));
        assert_eq!(map.get(Point::new(3, 2)), Some(&true));

        assert_eq!(
            TileMap::from_text("", |_, c| Some(c)).unwrap_err(),
            TileMapError::Empty
        );
        assert_eq!(
            TileMap::from_text("##\n###", |_, c| Some(c)).unwrap_err(),
            TileMapError::RaggedRow {
                row: 1,
                expected: 2,
                actual: 3,
            }
        );
        assert_eq!(
            TileMap::from_text("#.\n?.", |_, c| (c != '?').then_some(c)).unwrap_err(),
            TileMapError::UnmappedTile {
                point: Point::new(0, 1),
                raw: "?".to_owned(),
            }
        );
    }

    #[test]
    fn csv_import_accepts_tiled_trailing_commas_and_rejects_bad_cells() {
        let csv = "1, 2, 3,\n4, 0, 5\n";
        let map = TileMap::from_csv(csv, |_, id| Some(id)).unwrap();
        assert_eq!(map.bounds(), Bounds::new(Point::new(0, 0), 3, 2));
        assert_eq!(map.get(Point::new(2, 0)), Some(&3));
        assert_eq!(map.get(Point::new(1, 1)), Some(&0));

        assert_eq!(
            TileMap::from_csv("1,2\n3,abc", |_, id| Some(id)).unwrap_err(),
            TileMapError::InvalidInteger { row: 1, column: 1 }
        );
        assert_eq!(
            TileMap::from_csv("1,2\n3", |_, id| Some(id)).unwrap_err(),
            TileMapError::RaggedRow {
                row: 1,
                expected: 2,
                actual: 1,
            }
        );
    }

    #[test]
    fn tiled_json_imports_tile_layers_flip_flags_and_object_layers() {
        // 0x8000_0002 = horizontal flip + tile ID 2.
        let flipped_two = 0x8000_0002u32;
        let json = format!(
            r#"{{
                "width": 3,
                "height": 2,
                "tilewidth": 16,
                "tileheight": 16,
                "layers": [
                    {{
                        "name": "ground",
                        "type": "tilelayer",
                        "visible": true,
                        "width": 3,
                        "height": 2,
                        "data": [1, {flipped_two}, 0, 1, 3, 1]
                    }},
                    {{
                        "name": "entities",
                        "type": "objectgroup",
                        "objects": [
                            {{ "id": 1, "name": "start", "class": "spawn", "x": 16, "y": 0, "width": 0, "height": 0 }},
                            {{ "id": 2, "name": "dock", "type": "goal", "x": 32, "y": 16, "width": 20, "height": 16 }}
                        ]
                    }}
                ]
            }}"#
        );

        let tiled = TiledMap::from_json(&json).unwrap();
        assert_eq!(tiled.width(), 3);
        assert_eq!(tiled.height(), 2);
        assert_eq!(tiled.tile_width(), 16);
        assert_eq!(tiled.tile_height(), 16);

        let ground = tiled.tile_layer("ground").unwrap();
        let gid = *ground.tiles().get(Point::new(1, 0)).unwrap();
        assert_eq!(gid.id(), 2);
        assert!(gid.flip_h());
        assert!(!gid.flip_v());
        assert!(ground.tiles().get(Point::new(2, 0)).unwrap().is_empty());

        let mapped = ground.to_tile_map(|_, g| Some(g.id())).unwrap();
        assert_eq!(mapped.get(Point::new(1, 0)), Some(&2));
        assert_eq!(mapped.get(Point::new(1, 1)), Some(&3));

        let entities = tiled.object_layer("entities").unwrap();
        let start = entities.find("start").unwrap();
        assert_eq!(start.kind, "spawn");
        assert_eq!(tiled.object_cell(start), Point::new(1, 0));
        assert_eq!(
            tiled.object_bounds(start),
            Bounds::new(Point::new(1, 0), 0, 0)
        );
        let dock = entities.by_kind("goal").next().unwrap();
        assert_eq!(dock.name, "dock");
        assert_eq!(
            tiled.object_bounds(dock),
            Bounds::new(Point::new(2, 1), 2, 1)
        );
    }

    #[test]
    fn tiled_json_rejects_compressed_or_mismatched_layers_and_deep_nesting() {
        let compressed = r#"{
            "width": 2, "height": 2,
            "layers": [{
                "name": "ground", "type": "tilelayer",
                "encoding": "base64", "compression": "zlib",
                "data": "eJztwQENAAAAwqD3T20PBxQAAQ=="
            }]
        }"#;
        assert_eq!(
            TiledMap::from_json(compressed).unwrap_err(),
            TileMapError::UnsupportedEncoding {
                layer: "ground".to_owned(),
                encoding: "zlib".to_owned(),
            }
        );

        let wrong_len = r#"{
            "width": 2, "height": 2,
            "layers": [{ "name": "ground", "type": "tilelayer", "data": [1, 2, 3] }]
        }"#;
        assert_eq!(
            TiledMap::from_json(wrong_len).unwrap_err(),
            TileMapError::LayerLengthMismatch {
                layer: "ground".to_owned(),
                expected: 4,
                actual: 3,
            }
        );

        let deep = "[".repeat(80) + &"]".repeat(80);
        assert!(matches!(
            TiledMap::from_json(&deep).unwrap_err(),
            TileMapError::InvalidJson { .. }
        ));
    }
}
