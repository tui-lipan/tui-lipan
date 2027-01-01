//! Self-contained native pane frames. A receiver can discard a frame under
//! backpressure and resume with the newest one without retaining a delta chain.

use serde::{Deserialize, Serialize};
use std::{fmt, io, sync::Arc};

use super::{
    BackdropChannels, BackdropTransform, ImagePlane, PixelPoint, PixelRect, PixelSize,
    PresentationFrame, Surface, SurfaceGlass, SurfaceShadow,
};
use crate::{
    capture::CursorShape,
    render::{buffer::Buffer, common::to_cell_color},
    style::Color,
};

mod recolor;
#[cfg(all(test, feature = "terminal"))]
mod tests;
mod wire;
use recolor::{Table, Tables};

const MAX_IMAGES: usize = 64;
const MAX_REGIONS: usize = 1024;
const MAX_PIXELS: usize = 4 * 1024 * 1024;
const MAX_COORD: u32 = 1 << 20;

/// A bounded snapshot of a native application's presentation layers.
///
/// Capture on the application's UI thread, then hand the snapshot to a
/// background writer. The receiving host can show it in a terminal pane.
/// The stream carries no commands, file names or clipboard operations.
/// Its versioned framing is private to matching releases of the two ends.
pub struct PaneFrame {
    header: Header,
    layers: Vec<Layer>,
}

/// Shared UI-thread snapshot for a terminal showing a local app.
///
/// Install a clone with [`Terminal::pane_frame`](crate::widgets::Terminal::pane_frame).
/// As frames arrive, call [`set`](Self::set) and request [`Update::paint`](crate::Update::paint)
/// to refresh the presentation without rebuilding the terminal or laying out its siblings.
#[cfg(feature = "terminal")]
#[derive(Clone)]
pub struct PaneFrameHandle {
    frame: std::rc::Rc<std::cell::RefCell<Arc<PaneFrame>>>,
    input: Option<std::rc::Rc<dyn Fn(super::PaneInput) -> bool>>,
    pub(crate) accessibility: bool,
    accessibility_actions: bool,
    pub(crate) drag_and_drop: bool,
    route: std::rc::Rc<super::pane_input::Route>,
}

#[cfg(feature = "terminal")]
impl fmt::Debug for PaneFrameHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaneFrameHandle")
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "terminal")]
impl PaneFrameHandle {
    /// Start showing the first complete frame received from an app.
    pub fn new(frame: Arc<PaneFrame>) -> Self {
        Self {
            frame: std::rc::Rc::new(std::cell::RefCell::new(frame)),
            accessibility: false,
            accessibility_actions: false,
            drag_and_drop: false,
            input: None,
            route: Default::default(),
        }
    }

    /// Allow a trusted pane to contribute read-only children to the hosted
    /// accessibility tree while its native layers are visible. Off by default.
    pub fn accessibility(mut self, enabled: bool) -> Self {
        self.accessibility = enabled;
        self
    }

    /// Allow a trusted local app to receive focus and activation requests for
    /// its visible public controls. Off by default. Requires [accessibility](Self::accessibility),
    /// [direct input](Self::on_input) and a frame offering these actions.
    pub fn accessibility_actions(mut self, enabled: bool) -> Self {
        self.accessibility_actions = enabled;
        self
    }

    pub(crate) fn can_send_actions(&self) -> bool {
        self.accessibility && self.accessibility_actions && self.input.is_some()
    }

    /// Let this trusted local app take positioned copies of text and files.
    /// Both sides opt in. The displayed [`PaneFrame`] must
    /// [accept direct drops](PaneFrame::accepts_direct_drops).
    /// Off by default. The outer app registers for drops with
    /// [`AcceptDrops`](crate::dnd::ProgramCommand::AcceptDrops). While a native frame
    /// is visible the recipient gets [`Component::on_direct_drop`](crate::Component::on_direct_drop)
    /// through [`Self::on_input`]. A refused transfer never falls back to paste.
    pub fn drag_and_drop(mut self, enabled: bool) -> Self {
        self.drag_and_drop = enabled;
        self
    }

    /// Replace the snapshot for all terminals using this handle.
    pub fn set(&self, frame: Arc<PaneFrame>) {
        self.frame.replace(frame);
    }

    /// Deliver high-resolution pointer, scroll and IME events over this connection.
    /// Return true only if the worker has accepted the event. Otherwise the host
    /// keeps its usual terminal handling. Never perform blocking I/O here.
    pub fn on_input(mut self, send: impl Fn(super::PaneInput) -> bool + 'static) -> Self {
        self.input = Some(std::rc::Rc::new(send));
        self
    }

    /// Forward a file drop explicitly targeted at this app to
    /// [its root component](crate::Component::on_files_dropped). Only call
    /// this for a trusted recipient after the user drops on its pane.
    /// Returns true if queued. A hidden pane, a refused queue or an invalid
    /// batch returns false without sending any paths. Nothing goes to the PTY.
    #[cfg(unix)]
    pub fn drop_files(&self, paths: &[std::path::PathBuf]) -> bool {
        if paths.len() > 64 || paths.iter().any(|p| p.as_os_str().len() > 4096) {
            return false;
        }
        self.send(super::HostEvent::FilesDropped(paths.to_vec()))
    }

    pub(crate) fn send(&self, event: super::HostEvent) -> bool {
        use super::HostEvent;
        if !self.route.visible.get() {
            return false;
        }
        let Some(send) = &self.input else {
            return false;
        };
        let pointer = match &event {
            HostEvent::Pointer(p) => Some(p.kind),
            _ => None,
        };
        let commit = matches!(event, HostEvent::Text(_));
        let composition = match &event {
            HostEvent::Preedit(p) => Some(!p.text.is_empty()),
            HostEvent::Text(_) => Some(false),
            _ => None,
        };
        let accepted = super::PaneInput::from_event(event).is_some_and(|p| send(p));
        if accepted {
            if let Some(kind) = pointer {
                use super::HostPointerKind;
                match kind {
                    HostPointerKind::Down(button) => self.route.grab.set(Some(button)),
                    HostPointerKind::Up(_) | HostPointerKind::Moved => self.route.grab.set(None),
                    _ => {}
                }
                self.route.hovering.set(true);
            }
            if let Some(active) = composition {
                self.route.composing.set(active);
            }
        } else if commit {
            // The PTY may carry committed text to synchronized panes. It
            // cannot end the composition we showed on this connection.
            self.end_composition();
        }
        accepted
    }

    pub(crate) fn can_drop(&self, previewed: bool) -> bool {
        self.input.is_some()
            && self.route.visible.get()
            && (!previewed || self.route.drag_over.get())
    }

    pub(crate) fn send_drop(&self, drop: crate::dnd::DirectDrop) -> bool {
        let over = matches!(drop, crate::dnd::DirectDrop::Over { .. });
        if self.drag_and_drop && self.send(super::HostEvent::DirectDrop(drop)) {
            self.route.drag_over.set(over);
            return true;
        }
        false
    }

    pub(crate) fn leave_drop(&self) {
        if self.route.drag_over.replace(false) {
            self.send(super::HostEvent::DirectDrop(crate::dnd::DirectDrop::Leave));
        }
    }

    pub(crate) fn grabs(&self, button: crate::core::event::MouseButton) -> bool {
        self.route.grab.get() == Some(button)
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        if !visible {
            self.route.grab.set(None);
            self.leave();
            self.leave_drop();
            self.end_composition();
        }
        self.route.visible.set(visible);
    }

    pub(crate) fn leave(&self) {
        if self.route.hovering.replace(false) {
            self.send(super::HostEvent::PointerLeft);
        }
    }

    pub(crate) fn end_composition(&self) {
        if self.route.composing.replace(false) {
            self.send(super::HostEvent::Preedit(super::Preedit::default()));
        }
    }

    pub(crate) fn same_route(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.route, &other.route)
    }

    pub(crate) fn snapshot(&self) -> Arc<PaneFrame> {
        self.frame.borrow().clone()
    }
}

#[cfg(feature = "terminal")]
impl From<Arc<PaneFrame>> for PaneFrameHandle {
    fn from(frame: Arc<PaneFrame>) -> Self {
        Self::new(frame)
    }
}

#[cfg(feature = "terminal")]
impl PaneFrame {
    pub(crate) fn layer_count(&self) -> usize {
        self.layers.len()
    }
}

impl PaneFrame {
    /// Advertise a receiver for positioned file and text copies in this frame.
    /// Off by default. The terminal runner sets this from
    /// [`Component::accepts_direct_drops`](crate::Component::accepts_direct_drops).
    pub fn accept_direct_drops(&mut self, enabled: bool) {
        self.header.direct_drops = enabled;
        if enabled && !self.header.outline.is_empty() {
            self.check_outline_budget();
        }
    }

    /// Whether this frame advertises a receiver for positioned copies.
    /// Older senders that omit this flag are treated as declining.
    pub fn accepts_direct_drops(&self) -> bool {
        self.header.direct_drops
    }

    /// Include a read-only accessibility outline of the visible controls in this
    /// frame. Only share it with a trusted host that requested accessibility.
    /// Returns false and leaves plain terminal semantics if the outline exceeds
    /// the frame metadata budget or the tree has a different viewport.
    pub fn include_semantics(&mut self, tree: &crate::automation::SemanticTree) -> bool {
        self.set_outline(tree, false)
    }

    pub(crate) fn set_outline(
        &mut self,
        tree: &crate::automation::SemanticTree,
        interactive: bool,
    ) -> bool {
        self.header.outline.clear();
        self.header.action_generation = None;
        if self.size() != (tree.viewport.w, tree.viewport.h) {
            return false;
        }
        let Some(nodes) = crate::automation::PaneNode::outline(tree, interactive) else {
            return false;
        };
        if nodes.is_empty() || !crate::automation::PaneNode::valid(&nodes) {
            return false;
        }
        self.header.action_generation = interactive.then_some(tree.generation);
        self.header.outline = nodes;
        self.check_outline_budget()
    }

    fn check_outline_budget(&mut self) -> bool {
        if serde_json::to_vec(&self.header).is_ok_and(|data| data.len() <= usize::from(u16::MAX)) {
            return true;
        }
        self.header.outline.clear();
        self.header.action_generation = None;
        false
    }

    #[cfg(any(feature = "terminal", unix))]
    pub(crate) fn action_generation(&self) -> Option<u64> {
        self.header.action_generation
    }

    #[cfg(any(feature = "terminal", all(test, unix)))]
    pub(crate) fn outline(&self) -> &[crate::automation::PaneNode] {
        &self.header.outline
    }
}

impl fmt::Debug for PaneFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaneFrame")
            .field("size", &self.size())
            .field("layers", &self.layers.len())
            .finish_non_exhaustive()
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    direct_drops: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    outline: Vec<crate::automation::PaneNode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    action_generation: Option<u64>,
    cell: PixelSize,
    background: Option<Color>,
    cursor: Option<Caret>,
    layers: u8,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Caret {
    layer: u8,
    column: u16,
    row: u16,
    shape: u8,
    color: Option<Color>,
    blinking: bool,
}

// Only reference text operations in this layer. Rebuild the hit map from
// the final cells on the desktop, never from wire byte offsets.
#[derive(Serialize, Deserialize)]
struct Paragraph {
    first: u16,
    columns: u16,
    breaks: Vec<(u16, u16)>,
}

impl Paragraph {
    // Limit reconstructed text and source mappings as well as wire bytes.
    // Even 4096 rows of two four-digit counts fit a u16 record.
    fn fits(&self, size: (u16, u16), remaining: &mut usize) -> bool {
        if self.breaks.is_empty()
            || self.breaks.len() > usize::from(size.1)
            || self.columns == 0
            || self.columns > size.0
            || self
                .breaks
                .iter()
                .any(|&(gap, tail)| gap > 4096 || tail > self.columns)
        {
            return false;
        }
        let spaces: usize = self.breaks.iter().map(|b| usize::from(b.0)).sum();
        let cost = usize::from(self.columns) * self.breaks.len() + spaces;
        if cost > *remaining {
            return false;
        }
        *remaining -= cost;
        true
    }
}

struct Layer {
    paragraphs: Vec<Paragraph>,
    primitives: Vec<super::NativePrimitive>,
    info: Geometry,
    cells: Arc<Buffer>,
    images: Vec<Picture>,
    tables: Vec<Table>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Geometry {
    size: (u16, u16),
    origin: PixelPoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_origin: Option<PixelPoint>,
    clip: PixelRect,
    opacity: f32,
    backdrop: Option<BackdropTransform>,
    backdrop_channels: BackdropChannels,
    corner_radius: f32,
    shadow: Option<SurfaceShadow>,
    shadow_clip: Option<PixelRect>,
    chrome_box: Option<PixelRect>,
    glass: Option<SurfaceGlass>,
    images: u8,
    tables: u16,
    primitives: u16,
    #[serde(default, skip_serializing_if = "is_zero")]
    paragraphs: u16,
}

#[derive(Serialize, Deserialize)]
struct Placement {
    width: u32,
    height: u32,
    source: PixelRect,
    dest: PixelRect,
    regions: Vec<PixelRect>,
    recolors: Vec<(PixelRect, u16)>,
    above_text: bool,
    z: i32,
}

struct Picture {
    placement: Placement,
    rgba: Arc<[u8]>,
}

// Validate before allocating any grid or image. Limits are per frame so
// independent overlays cannot multiply the receiver's working set.
#[derive(Default)]
struct Budget {
    cells: usize,
    images: usize,
    regions: usize,
    pixels: usize,
    table_bytes: usize,
    primitives: usize,
}

fn point_ok(point: PixelPoint) -> bool {
    point.x.unsigned_abs() <= MAX_COORD && point.y.unsigned_abs() <= MAX_COORD
}

fn rect_ok(rect: PixelRect) -> bool {
    point_ok(PixelPoint {
        x: rect.x,
        y: rect.y,
    }) && rect.width <= MAX_COORD
        && rect.height <= MAX_COORD
}

fn unit(x: f32) -> bool {
    (0.0..=1.0).contains(&x)
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

impl Budget {
    fn layer(&mut self, g: &Geometry) -> bool {
        let (w, h) = g.size;
        if w == 0 || h == 0 || w > 4096 || h > 4096 {
            return false;
        }
        self.cells += usize::from(w) * usize::from(h);
        self.images += usize::from(g.images);
        self.primitives += usize::from(g.primitives);
        g.paragraphs <= g.primitives
            && self.primitives <= 16384
            && self.cells <= PaneFrame::MAX_CELLS
            && self.images <= MAX_IMAGES
            && usize::from(g.tables) <= MAX_REGIONS
            && point_ok(g.origin)
            && g.input_origin.is_none_or(point_ok)
            && rect_ok(g.clip)
            && unit(g.opacity)
            && (0.0..=4096.0).contains(&g.corner_radius)
            && g.shadow_clip.is_none_or(rect_ok)
            && g.chrome_box.is_none_or(rect_ok)
            && g.shadow.is_none_or(|s| {
                unit(s.opacity)
                    && (0.0..=4096.0).contains(&s.blur)
                    && [s.offset_x, s.offset_y, s.spread]
                        .iter()
                        .all(|n| n.abs() <= 4096.0)
            })
            && g.glass.is_none_or(|s| unit(s.alpha))
            && g.backdrop.is_none_or(|b| match b {
                BackdropTransform::Dim(a) | BackdropTransform::Tint { amount: a, .. } => unit(a),
            })
    }

    fn image(&mut self, p: &Placement, tables: usize) -> Option<usize> {
        if p.width == 0 || p.height == 0 || p.width > 8192 || p.height > 8192 {
            return None;
        }
        let pixels = (p.width * p.height) as usize;
        self.pixels += pixels;
        self.regions += p.regions.len() + p.recolors.len();
        let s = p.source;
        (self.pixels <= MAX_PIXELS
            && self.regions <= MAX_REGIONS
            && s.x >= 0
            && s.y >= 0
            && s.width > 0
            && s.height > 0
            && rect_ok(s)
            && s.x as u32 + s.width <= p.width
            && s.y as u32 + s.height <= p.height
            && rect_ok(p.dest)
            && p.dest.width > 0
            && p.dest.height > 0
            && p.regions.iter().copied().all(rect_ok)
            && p.recolors
                .iter()
                .all(|&(rect, index)| rect_ok(rect) && usize::from(index) < tables))
        .then_some(pixels * 4)
    }
}

impl Header {
    fn valid(&self) -> bool {
        crate::automation::PaneNode::valid(&self.outline)
            && (1..=PaneFrame::MAX_LAYERS).contains(&usize::from(self.layers))
            && (1..=PaneFrame::MAX_CELL).contains(&self.cell.width)
            && (1..=PaneFrame::MAX_CELL).contains(&self.cell.height)
    }
}

impl PaneFrame {
    pub(crate) const MAX_LAYERS: usize = 16;
    pub(crate) const MAX_CELLS: usize = 256 * 1024;
    pub(crate) const MAX_CELL: u32 = 512;

    /// Capture one complete frame, including overlay placement and image
    /// pixels. Returns `None` if it exceeds the native connection limits.
    pub fn capture(frame: &PresentationFrame<'_>) -> Option<Self> {
        let cursor = frame.cursor.and_then(|c| {
            let layer = frame.surfaces.iter().position(|s| s.id == c.surface)?;
            Some(Caret {
                layer: u8::try_from(layer).ok()?,
                column: c.column,
                row: c.row,
                shape: match c.shape {
                    None => 0,
                    Some(CursorShape::Block) => 1,
                    Some(CursorShape::HollowBlock) => 2,
                    Some(CursorShape::Underline) => 3,
                    Some(CursorShape::Bar) => 4,
                },
                color: c.color,
                blinking: c.blinking,
            })
        });
        let header = Header {
            direct_drops: false,
            outline: Vec::new(),
            action_generation: None,
            cell: frame.cell_size,
            background: frame.background,
            cursor,
            layers: u8::try_from(frame.surfaces.len()).ok()?,
        };
        if !header.valid() {
            return None;
        }
        let mut budget = Budget::default();
        let mut layers = Vec::new();
        for (i, s) in frame.surfaces.iter().enumerate() {
            // Keep each layer atomic. If one operation exceeds the wire limits,
            // retain the full cell paint, including any associated labels.
            let primitives = if s.primitives.len() <= 16384 - budget.primitives
                && s.primitives.iter().all(super::NativePrimitive::valid)
            {
                s.primitives
            } else {
                &[]
            };
            let size = (s.cells.width(), s.cells.height());
            let mut remaining = 2 * usize::from(size.0) * usize::from(size.1);
            let paragraphs: Vec<_> = s
                .paragraphs
                .iter()
                .filter_map(|p| {
                    let lines = primitives.get(p.primitives.clone())?;
                    let hint = Paragraph {
                        first: u16::try_from(p.primitives.start).ok()?,
                        columns: (p.rect.width / frame.cell_size.width as f32) as u16,
                        breaks: p.pane_breaks(lines)?,
                    };
                    hint.fits(size, &mut remaining).then_some(hint)
                })
                .collect();
            let input_origin = s.input_origin(frame.cell_size);
            let mut info = Geometry {
                paragraphs: u16::try_from(paragraphs.len()).ok()?,
                size,
                origin: s.origin,
                input_origin: (input_origin != s.origin).then_some(input_origin),
                clip: s.clip,
                opacity: s.opacity,
                backdrop: s.backdrop,
                backdrop_channels: s.backdrop_channels,
                corner_radius: s.corner_radius,
                shadow: s.shadow,
                shadow_clip: s.shadow_clip,
                chrome_box: s.chrome_box,
                glass: s.glass,
                images: u8::try_from(s.images.placements().len()).ok()?,
                tables: 0,
                primitives: primitives.len() as u16,
            };
            if !budget.layer(&info) {
                return None;
            }
            let mut images = Vec::new();
            let mut colors = if info.images > 0 {
                Tables::new(&frame.surfaces[i + 1..])
            } else {
                Tables::default()
            };
            for placement in s.images.placements() {
                let Some(source) = s.images.source(placement.source) else {
                    continue;
                };
                let Some(pixels) = source.pixels() else {
                    continue;
                };
                let regions = s.images.region(placement.visible);
                if regions.len() > MAX_REGIONS {
                    return None;
                }
                let placement = Placement {
                    width: pixels.width(),
                    height: pixels.height(),
                    source: placement.source_rect,
                    dest: placement.dest,
                    regions: regions.to_vec(),
                    recolors: colors.areas(s.images, placement, &mut budget)?,
                    above_text: placement.plane == ImagePlane::AboveText,
                    z: placement.z,
                };
                let len = budget.image(&placement, colors.tables.len())?;
                let mut rgba = Vec::with_capacity(len);
                for row in pixels
                    .data()
                    .chunks_exact(pixels.stride())
                    .take(pixels.height() as usize)
                {
                    rgba.extend_from_slice(&row[..pixels.width() as usize * 4]);
                }
                images.push(Picture {
                    placement,
                    rgba: rgba.into(),
                });
            }
            info.images = images.len() as u8;
            info.tables = u16::try_from(colors.tables.len()).ok()?;
            layers.push(Layer {
                paragraphs,
                info,
                cells: Arc::new(s.cells.buffer().clone()),
                images,
                tables: colors.tables,
                primitives: primitives.to_vec(),
            });
        }
        let mut captured = Self { header, layers };
        if !captured.valid_cursor() {
            captured.header.cursor = None;
        }
        Some(captured)
    }

    fn valid_cursor(&self) -> bool {
        self.header.cursor.is_none_or(|c| {
            self.layers.get(usize::from(c.layer)).is_some_and(|layer| {
                c.shape <= 4 && c.column < layer.info.size.0 && c.row < layer.info.size.1
            })
        })
    }

    /// Columns and rows of the base layer.
    pub fn size(&self) -> (u16, u16) {
        self.layers[0].info.size
    }

    /// Write one length-prefixed snapshot. A failed write may leave the stream
    /// incomplete. Drop the connection in that case.
    pub fn write_to(&self, writer: impl io::Write) -> io::Result<()> {
        wire::write(self, writer)
    }

    /// Read and validate exactly one snapshot. Discard the connection on error.
    pub fn read_from(reader: impl io::Read) -> io::Result<Self> {
        wire::read(reader)
    }
}

#[cfg(feature = "terminal")]
mod composite;
#[cfg(feature = "terminal")]
pub(crate) use composite::PreparedPane;
