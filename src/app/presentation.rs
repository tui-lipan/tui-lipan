//! The frame the app shows, what of it a host has yet to show, and what waits for that.
//!
//! Painting goes into the [`RetainedFrame`], which records what it changed. [`Presentation::frame`]
//! hands that out under a generation, and [`Presentation::presented`] takes the host's answer for
//! it. Until the answer is yes, the changes are part of the next frame too, and the presentation
//! tokens of the terminals in it are not released.

use std::collections::HashMap;
use std::ops::{Deref, Range};
use std::rc::Rc;

use crate::render::buffer::{Buffer, Cell};
use crate::render::layout::Position;

use crate::core::node::NodeId;
use crate::host::{
    BackdropChannels, BackdropTransform, CellGrid, Cursor, Damage, ImageScene, PixelPoint,
    PixelRect, PixelSize, PresentOutcome, PresentationFrame, RowDamage, SceneData, Surface,
    SurfaceGlass, SurfaceId, SurfaceShadow,
};
use crate::overlay::OverlayId;
use crate::render::common::{blend_paint_over_cell, to_cell_color};
use crate::render::image_target::ImageTarget;
use crate::style::{Color, Paint, Rect};
#[cfg(feature = "terminal")]
use crate::widgets::PresentedTerminal;

#[cfg(feature = "image")]
use super::host_images::{HostImages, ImageKeyRegistry};

#[cfg(all(feature = "native-pane", feature = "terminal"))]
mod panes;

/// What changed, as a hull of columns for each row that did.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DamageLog {
    Full,
    /// Ascending, each row once.
    Rows(Vec<RowDamage>),
}

impl Default for DamageLog {
    fn default() -> Self {
        Self::Rows(Vec::new())
    }
}

impl DamageLog {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Rows(rows) if rows.is_empty())
    }

    fn add(&mut self, damage: RowDamage) {
        let Self::Rows(rows) = self else {
            return;
        };
        if rows.last().is_none_or(|last| last.row < damage.row) {
            rows.push(damage);
            return;
        }
        match rows.binary_search_by_key(&damage.row, |known| known.row) {
            Ok(index) => {
                let known = &mut rows[index].columns;
                known.start = known.start.min(damage.columns.start);
                known.end = known.end.max(damage.columns.end);
            }
            Err(index) => rows.insert(index, damage),
        }
    }

    fn merge(&mut self, other: Self) {
        if self.is_empty() {
            *self = other;
            return;
        }
        match other {
            Self::Full => *self = Self::Full,
            Self::Rows(rows) => rows.into_iter().for_each(|damage| self.add(damage)),
        }
    }

    fn as_damage(&self) -> Damage<'_> {
        match self {
            Self::Full => Damage::Full,
            Self::Rows(rows) => Damage::Rows(rows),
        }
    }
}

/// Latest logical paint and the rows pending presentation.
#[derive(Clone, Debug)]
pub(crate) struct RetainedFrame {
    cells: Rc<Buffer>,
    #[cfg(feature = "native-render")]
    drawing: crate::render::tree::NativeDrawing,
    damage: DamageLog,
}

impl PartialEq for RetainedFrame {
    fn eq(&self, other: &Self) -> bool {
        self.cells.area() == other.cells.area() && self.cells.as_slice() == other.cells.as_slice()
    }
}

impl Eq for RetainedFrame {}

#[cfg(test)]
impl From<Buffer> for RetainedFrame {
    fn from(cells: Buffer) -> Self {
        Self::new(cells)
    }
}

#[cfg(all(test, feature = "terminal"))]
impl RetainedFrame {
    pub(crate) fn into_cells(self) -> Buffer {
        Rc::unwrap_or_clone(self.cells)
    }
}

impl Deref for RetainedFrame {
    type Target = Buffer;

    fn deref(&self) -> &Buffer {
        &self.cells
    }
}

impl RetainedFrame {
    pub(crate) fn new(mut cells: Buffer) -> Self {
        cells.discard_output();
        Self {
            cells: Rc::new(cells),
            #[cfg(feature = "native-render")]
            drawing: Default::default(),
            damage: DamageLog::Full,
        }
    }

    /// The native backend has already sent the output diff. Its runner
    /// reads the logical cells for later paints and never consumes row
    /// damage. Protocol instructions stay on the terminal's grid.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn native(cells: &Rc<Buffer>) -> Self {
        Self {
            cells: Rc::clone(cells),
            #[cfg(feature = "native-render")]
            drawing: Default::default(),
            damage: DamageLog::Full,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn shares(&self, cells: &Rc<Buffer>) -> bool {
        Rc::ptr_eq(&self.cells, cells)
    }

    pub(crate) fn cell_grid(&self) -> CellGrid<'_> {
        CellGrid::new(&self.cells)
    }

    /// Drag previews carry the painted decoration but cannot activate a pane link.
    pub(crate) fn detached_cell(&self, x: u16, y: u16) -> Option<Cell> {
        let mut cell = self.cells.cell((x, y))?.clone();
        cell.link = None;
        Some(cell)
    }

    /// A hosted full paint owns its scratch storage. Compare the edges of
    /// each changed row, then exchange the two grids without copying cells.
    fn exchange(&mut self, painted: &mut Buffer) {
        painted.discard_output();
        let area = self.cells.area();
        if area != painted.area() {
            self.damage = DamageLog::Full;
        } else if !matches!(self.damage, DamageLog::Full) && !area.is_empty() {
            for row in area.y..area.bottom() {
                if let Some(columns) = painted.row_damage(&self.cells, row) {
                    self.damage.add(RowDamage { row, columns });
                }
            }
        }
        std::mem::swap(Rc::make_mut(&mut self.cells), painted);
    }

    /// The scratch buffer may also hold stale rows outside this paint.
    pub(crate) fn patch_area(&mut self, painted: &Buffer, area: crate::render::layout::Rect) {
        let area = area
            .intersection(painted.area())
            .intersection(self.cells.area());
        if area.is_empty() {
            return;
        }
        for y in area.top()..area.bottom() {
            self.replace_row(y, painted, area.left()..area.right());
        }
    }

    fn replace_row(&mut self, y: u16, painted: &Buffer, columns: Range<u16>) {
        let old = row_cells(&self.cells, y, &columns);
        let new = row_cells(painted, y, &columns);
        let Some(changed) = changed_columns(old, new) else {
            return;
        };
        let left = self.cells.area().x;
        let offset = columns.start - left;
        let local = offset + changed.start..offset + changed.end;
        let old = row_cells(&self.cells, y, &(left..self.cells.area().right()));
        let mut damage = whole_glyphs(old, local.clone());
        {
            let width = usize::from(self.cells.area().width);
            let start = usize::from(y - self.cells.area().y) * width;
            let row = &mut Rc::make_mut(&mut self.cells).as_mut_slice()[start..start + width];
            let range = usize::from(local.start)..usize::from(local.end);
            let source = usize::from(changed.start)..usize::from(changed.end);
            for (old, new) in row[range].iter_mut().zip(&new[source]) {
                if old != new {
                    old.clone_from(new);
                }
            }
        }
        let new = row_cells(&self.cells, y, &(left..self.cells.area().right()));
        let after = whole_glyphs(new, local);
        damage.start = damage.start.min(after.start);
        damage.end = damage.end.max(after.end);
        self.damage.add(RowDamage {
            row: y - self.cells.area().y,
            columns: damage,
        });
    }
}

use lipan_render::damage::{changed_columns, whole_glyphs};

fn row_cells<'a>(buffer: &'a Buffer, y: u16, columns: &Range<u16>) -> &'a [Cell] {
    let start = buffer.index_of(columns.start, y);
    &buffer.as_slice()[start..start + usize::from(columns.end - columns.start)]
}

/// Stable identity of a split surface across frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OverlaySurfaceKey {
    /// A managed overlay entry (e.g. toast) whose [`OverlayId`] is monotonic.
    Managed(OverlayId),
    /// A declarative portal or popover content root whose generational [`NodeId`] stays stable
    /// while mounted.
    Node(NodeId),
    /// A scroll view (`ScrollView`, `List`, `DocumentView`, or `TextArea`) promoted to its own
    /// surface while pixel-scrolling at a non-zero sub-cell offset.
    Scroll(NodeId),
    /// An animating or explicitly promoted `Animated` subtree promoted to its own surface.
    Pane(NodeId),
    PaneEdge(NodeId, PaneEdge),
    /// Transparent topmost surface carrying an active cursor trail over split surfaces.
    CursorTrail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum PaneEdge {
    Right,
    Bottom,
    Corner,
}

/// Geometry and compositing metadata of one split surface.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceGeometry {
    pub(crate) origin: PixelPoint,
    pub(crate) clip: PixelRect,
    pub(crate) opacity: f32,
    pub(crate) backdrop: Option<BackdropTransform>,
    pub(crate) backdrop_channels: BackdropChannels,
    pub(crate) corner_radius: f32,
    pub(crate) shadow: Option<SurfaceShadow>,
    pub(crate) shadow_clip: Option<PixelRect>,
    pub(crate) chrome_box: Option<PixelRect>,
}

/// Viewport and overscan layout baked into a painted pixel-scroll surface's cell buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ScrollSurfaceMeta {
    pub(crate) viewport: Rect,
    pub(crate) extra_top: u16,
    pub(crate) extra_bottom: u16,
    pub(crate) extra_left: u16,
    pub(crate) extra_right: u16,
    pub(crate) skip_gutter: bool,
}

/// Read-only view of an active retained split surface used to validate pure surface-motion updates.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RetainedOverlayInfo {
    pub(crate) key: OverlaySurfaceKey,
    pub(crate) id: SurfaceId,
    pub(crate) origin: PixelPoint,
    pub(crate) clip: PixelRect,
    pub(crate) width: u16,
    pub(crate) height: u16,
    pub(crate) scroll_meta: Option<ScrollSurfaceMeta>,
    pub(crate) local_cursor: Option<Position>,
}

/// Give `cell` of a surface with `glass` the background it shows over `below`, as a host does.
/// `default_bg` is the color of a `below` without one, when known.
pub(crate) fn lay_glass(
    cell: &mut Cell,
    glass: SurfaceGlass,
    below: &Cell,
    default_bg: Option<Color>,
) {
    if cell.bg != to_cell_color(glass.cells) {
        return;
    }
    if glass.alpha == 0.0 {
        cell.bg = below.bg;
    } else {
        let under = match default_bg {
            Some(color) if below.bg == to_cell_color(Color::Reset) => to_cell_color(color),
            _ => below.bg,
        };
        let paint = Paint::from_color_alpha(glass.color, glass.alpha);
        cell.bg = blend_paint_over_cell(paint, under).unwrap_or(cell.bg);
    }
    cell.solid_background |= below.solid_background;
}

/// One painted overlay surface handed from the renderer to [`Presentation`].
pub(crate) struct PaintedOverlay {
    pub(crate) key: OverlaySurfaceKey,
    pub(crate) origin: PixelPoint,
    pub(crate) clip: PixelRect,
    pub(crate) opacity: f32,
    pub(crate) backdrop: Option<BackdropTransform>,
    pub(crate) backdrop_channels: BackdropChannels,
    pub(crate) corner_radius: f32,
    pub(crate) shadow: Option<SurfaceShadow>,
    pub(crate) shadow_clip: Option<PixelRect>,
    pub(crate) chrome_box: Option<PixelRect>,
    pub(crate) glass: Option<SurfaceGlass>,
    pub(crate) scroll_meta: Option<ScrollSurfaceMeta>,
    pub(crate) local_cursor: Option<Position>,
    pub(crate) cells: Buffer,
    #[cfg_attr(not(feature = "image"), allow(dead_code))]
    pub(crate) images: ImageTarget,
}

struct RetainedOverlay {
    key: OverlaySurfaceKey,
    id: SurfaceId,
    origin: PixelPoint,
    clip: PixelRect,
    opacity: f32,
    backdrop: Option<BackdropTransform>,
    backdrop_channels: BackdropChannels,
    corner_radius: f32,
    shadow: Option<SurfaceShadow>,
    shadow_clip: Option<PixelRect>,
    chrome_box: Option<PixelRect>,
    glass: Option<SurfaceGlass>,
    scroll_meta: Option<ScrollSurfaceMeta>,
    local_cursor: Option<Position>,
    frame: RetainedFrame,
    scene: SceneData,
    #[cfg(feature = "image")]
    images: HostImages,
    images_changed: bool,
}

fn same_shadow(a: Option<SurfaceShadow>, b: Option<SurfaceShadow>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.offset_x.to_bits() == y.offset_x.to_bits()
                && x.offset_y.to_bits() == y.offset_y.to_bits()
                && x.blur.to_bits() == y.blur.to_bits()
                && x.spread.to_bits() == y.spread.to_bits()
                && x.color == y.color
                && x.opacity.to_bits() == y.opacity.to_bits()
        }
        _ => false,
    }
}

fn same_backdrop(a: Option<BackdropTransform>, b: Option<BackdropTransform>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(BackdropTransform::Dim(x)), Some(BackdropTransform::Dim(y))) => {
            x.to_bits() == y.to_bits()
        }
        (
            Some(BackdropTransform::Tint {
                color: c1,
                amount: a1,
            }),
            Some(BackdropTransform::Tint {
                color: c2,
                amount: a2,
            }),
        ) => c1 == c2 && a1.to_bits() == a2.to_bits(),
        _ => false,
    }
}

/// What a frame has that the host was not yet known to show.
#[derive(Clone, Debug, Default)]
struct Changes {
    damage: DamageLog,
    overlay_damage: HashMap<SurfaceId, DamageLog>,
    overlay_images: HashMap<SurfaceId, bool>,
    /// The set, stacking order, or geometry (`origin`, `clip`, `opacity`) of overlay surfaces
    /// changed since the last presented frame.
    structure: bool,
    cursor: bool,
    images: bool,
    #[cfg(feature = "terminal")]
    tokens: Vec<PresentedTerminal>,
}

impl Changes {
    fn is_empty(&self) -> bool {
        #[cfg(feature = "terminal")]
        let tokens = !self.tokens.is_empty();
        #[cfg(not(feature = "terminal"))]
        let tokens = false;
        self.damage.is_empty()
            && !self.structure
            && !self.cursor
            && !self.images
            && !tokens
            && self.overlay_damage.values().all(DamageLog::is_empty)
            && !self.overlay_images.values().any(|&changed| changed)
    }

    /// Keep the newest token of each terminal.
    #[cfg(feature = "terminal")]
    fn hold(&mut self, tokens: Vec<PresentedTerminal>) {
        for token in tokens {
            let id = token.stable_terminal_id;
            match self
                .tokens
                .iter_mut()
                .find(|held| held.stable_terminal_id == id)
            {
                Some(held) => held.token = held.token.max(token.token),
                None => self.tokens.push(token),
            }
        }
    }

    /// Make `later` changes part of these.
    fn merge(&mut self, later: Self) {
        self.damage.merge(later.damage);
        for (id, damage) in later.overlay_damage {
            self.overlay_damage.entry(id).or_default().merge(damage);
        }
        for (id, changed) in later.overlay_images {
            if changed {
                self.overlay_images.insert(id, true);
            }
        }
        self.structure |= later.structure;
        self.cursor |= later.cursor;
        self.images |= later.images;
        #[cfg(feature = "terminal")]
        self.hold(later.tokens);
    }
}

/// The retained frame on its way to a host.
#[derive(Default)]
pub(crate) struct Presentation {
    #[cfg(feature = "native-render")]
    native_disabled: bool,
    #[cfg(all(feature = "native-pane", feature = "terminal"))]
    panes: panes::Panes,
    /// The fill behind reset cells can change without altering the grid.
    background: Option<Color>,
    /// The latest paint of surface 0. `None` when nothing painted so far still holds.
    pub(crate) frame: Option<RetainedFrame>,
    /// Split overlay surfaces above surface 0, ordered back to front.
    overlays: Vec<RetainedOverlay>,
    /// Active overlay surface ids, keyed by stable overlay identity. Entries are dropped as soon
    /// as an overlay leaves the active split set, so ids are never reused within a host lifetime.
    surface_ids: HashMap<OverlaySurfaceKey, SurfaceId>,
    /// Monotonic counter for allocating overlay [`SurfaceId`]s starting at `1`.
    next_surface_id: u64,
    cursor: Option<Cursor>,
    /// What a host that draws images itself draws on surface 0.
    scene: SceneData,
    #[cfg(feature = "image")]
    images: HostImages,
    #[cfg(feature = "image")]
    image_keys: ImageKeyRegistry,
    generation: u64,
    /// Not yet handed out, besides the retained frame's own damage.
    pending: Changes,
    /// Handed out under the current generation and not yet answered.
    in_flight: Option<Changes>,
    #[cfg(test)]
    shown: Option<RetainedFrame>,
    #[cfg(test)]
    shown_overlays: HashMap<SurfaceId, Option<RetainedFrame>>,
}

impl Presentation {
    /// Forget the retained frame: what is painted next shares nothing with it.
    pub(crate) fn invalidate(&mut self) {
        self.frame = None;
        self.clear_overlays();
        self.pending.damage = DamageLog::Full;
        self.pending.images = true;
    }

    /// Return the previous grid for the host to reuse on the next paint.
    pub(crate) fn exchange_host_frame(&mut self, scratch: &mut Buffer) {
        if let Some(frame) = &mut self.frame
            && frame.cells.area() == scratch.area()
        {
            frame.exchange(scratch);
        } else {
            let empty = Buffer::empty(scratch.area());
            self.frame = Some(RetainedFrame::new(std::mem::replace(scratch, empty)));
        }
    }

    /// Compute from this app's own painted layers, before appending any
    /// embedded panes. Those already carry their own drawing operations.
    /// Retain the result alongside the cells for motion-only frames and retries.
    #[cfg(feature = "native-render")]
    pub(crate) fn update_native(
        &mut self,
        tree: &crate::core::node::NodeTree,
        focused: Option<NodeId>,
        cell_size: PixelSize,
        disabled: bool,
        native: Option<(bool, bool, bool)>,
    ) {
        let changed = self.native_disabled != disabled;
        self.native_disabled = disabled;
        let lists = if let Some((native_text, paragraphs, links)) = native.filter(|_| !disabled) {
            let Some(frame) = self.local_frame(cell_size, None, &self.pending) else {
                return;
            };
            crate::render::tree::native_display_list(
                tree,
                focused,
                &frame,
                native_text,
                paragraphs,
                links,
            )
        } else if changed {
            Vec::new()
        } else {
            return;
        };
        let mut lists = lists.into_iter();
        let layers = self
            .frame
            .iter_mut()
            .chain(self.overlays.iter_mut().map(|o| &mut o.frame));
        for layer in layers {
            let list = lists.next().unwrap_or_default();
            if changed || layer.drawing != list {
                // A slider can move less than a cell. Removing a replacement
                // also needs to restore any glyphs the host had suppressed.
                layer.drawing = list;
                layer.damage = DamageLog::Full;
            }
        }
    }

    /// Drop any active split overlay surfaces (used when a frame falls back to a single surface).
    pub(crate) fn clear_overlays(&mut self) {
        if self.overlays.is_empty() {
            return;
        }
        self.overlays.clear();
        self.surface_ids.clear();
        self.pending.overlay_damage.clear();
        self.pending.overlay_images.clear();
        self.pending.structure = true;
    }

    /// Whether any dynamic motion surfaces (pixel-scrolling viewports or animating panes) are
    /// active above surface 0.
    pub(crate) fn has_dynamic_surfaces(&self) -> bool {
        self.overlays.iter().any(|overlay| {
            matches!(
                overlay.key,
                OverlaySurfaceKey::Scroll(_)
                    | OverlaySurfaceKey::Pane(_)
                    | OverlaySurfaceKey::CursorTrail
            )
        })
    }

    /// Whether any split overlay surfaces are currently active above surface 0.
    pub(crate) fn has_overlays(&self) -> bool {
        !self.overlays.is_empty()
    }

    /// Snapshot of currently active split surfaces (back to front) for motion-only geometry updates.
    pub(crate) fn overlay_infos(&self) -> Vec<RetainedOverlayInfo> {
        self.overlays
            .iter()
            .map(|overlay| RetainedOverlayInfo {
                key: overlay.key,
                id: overlay.id,
                origin: overlay.origin,
                clip: overlay.clip,
                width: overlay.frame.area().width,
                height: overlay.frame.area().height,
                scroll_meta: overlay.scroll_meta,
                local_cursor: overlay.local_cursor,
            })
            .collect()
    }

    /// Update only the geometry/compositing fields (`origin`, `clip`, `opacity`, `backdrop`) of
    /// existing split surfaces without touching cell buffers or computing cell diffs.
    ///
    /// Returns `false` if the update list does not match the active overlay set 1:1.
    pub(crate) fn update_overlay_geometries(
        &mut self,
        updates: &[(OverlaySurfaceKey, SurfaceGeometry)],
    ) -> bool {
        if updates.len() != self.overlays.len() {
            return false;
        }
        let mut structure_changed = false;
        for (overlay, &(key, geom)) in self.overlays.iter_mut().zip(updates.iter()) {
            if overlay.key != key {
                return false;
            }
            if overlay.origin != geom.origin
                || overlay.clip != geom.clip
                || overlay.opacity.to_bits() != geom.opacity.to_bits()
                || !same_backdrop(overlay.backdrop, geom.backdrop)
                || overlay.backdrop_channels != geom.backdrop_channels
                || overlay.corner_radius.to_bits() != geom.corner_radius.to_bits()
                || !same_shadow(overlay.shadow, geom.shadow)
                || overlay.shadow_clip != geom.shadow_clip
                || overlay.chrome_box != geom.chrome_box
            {
                overlay.origin = geom.origin;
                overlay.clip = geom.clip;
                overlay.opacity = geom.opacity;
                overlay.backdrop = geom.backdrop;
                overlay.backdrop_channels = geom.backdrop_channels;
                overlay.corner_radius = geom.corner_radius;
                overlay.shadow = geom.shadow;
                overlay.shadow_clip = geom.shadow_clip;
                overlay.chrome_box = geom.chrome_box;
                structure_changed = true;
            }
        }
        self.pending.structure |= structure_changed;
        true
    }

    /// Current presented cursor, if any.
    pub(crate) fn cursor(&self) -> Option<Cursor> {
        self.cursor
    }

    /// Whether every active overlay surface is at rest (full opacity and cell-aligned origin).
    #[cfg(test)]
    pub(crate) fn overlays_at_rest(&self, cell_size: PixelSize) -> bool {
        let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
        let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
        self.overlays.iter().all(|overlay| {
            (overlay.opacity - 1.0).abs() <= f32::EPSILON
                && overlay.origin.x % cw == 0
                && overlay.origin.y % ch == 0
        })
    }

    /// The [`SurfaceId`] currently assigned to `key`, if it is active as a split surface.
    pub(crate) fn overlay_surface_id(&self, key: OverlaySurfaceKey) -> Option<SurfaceId> {
        self.surface_ids.get(&key).copied()
    }

    /// Replace the active split overlay surfaces with `painted` (back to front), retaining each
    /// surviving overlay's cells and computing per-surface damage.
    pub(crate) fn set_overlays(&mut self, painted: Vec<PaintedOverlay>) {
        if painted.is_empty() {
            self.clear_overlays();
            return;
        }
        let prev_order: Vec<SurfaceId> = self.overlays.iter().map(|s| s.id).collect();
        let mut previous: HashMap<OverlaySurfaceKey, RetainedOverlay> = self
            .overlays
            .drain(..)
            .map(|overlay| (overlay.key, overlay))
            .collect();
        let mut next_overlays = Vec::with_capacity(painted.len());
        let mut next_ids = HashMap::with_capacity(painted.len());
        let mut structure_changed = false;

        for mut item in painted {
            if let Some(mut existing) = previous.remove(&item.key) {
                let glass_changed = existing.glass != item.glass;
                if existing.origin != item.origin
                    || existing.clip != item.clip
                    || existing.opacity.to_bits() != item.opacity.to_bits()
                    || !same_backdrop(existing.backdrop, item.backdrop)
                    || existing.backdrop_channels != item.backdrop_channels
                    || existing.corner_radius.to_bits() != item.corner_radius.to_bits()
                    || !same_shadow(existing.shadow, item.shadow)
                    || existing.shadow_clip != item.shadow_clip
                    || existing.chrome_box != item.chrome_box
                    || glass_changed
                {
                    existing.origin = item.origin;
                    existing.clip = item.clip;
                    existing.opacity = item.opacity;
                    existing.backdrop = item.backdrop;
                    existing.backdrop_channels = item.backdrop_channels;
                    existing.corner_radius = item.corner_radius;
                    existing.shadow = item.shadow;
                    existing.shadow_clip = item.shadow_clip;
                    existing.chrome_box = item.chrome_box;
                    existing.glass = item.glass;
                    structure_changed = true;
                }
                existing.scroll_meta = item.scroll_meta;
                existing.local_cursor = item.local_cursor;
                existing.frame.exchange(&mut item.cells);
                if glass_changed {
                    // The same cells now stand for other colors.
                    existing.frame.damage = DamageLog::Full;
                }
                #[cfg(feature = "image")]
                update_overlay_images(
                    &mut existing.images,
                    &mut existing.scene,
                    &mut existing.images_changed,
                    &item.images,
                    &mut self.image_keys,
                );
                next_ids.insert(existing.key, existing.id);
                next_overlays.push(existing);
            } else {
                self.next_surface_id = self.next_surface_id.saturating_add(1);
                let id = SurfaceId::new(self.next_surface_id);
                structure_changed = true;
                #[cfg_attr(not(feature = "image"), allow(unused_mut))]
                let mut overlay = RetainedOverlay {
                    key: item.key,
                    id,
                    origin: item.origin,
                    clip: item.clip,
                    opacity: item.opacity,
                    backdrop: item.backdrop,
                    backdrop_channels: item.backdrop_channels,
                    corner_radius: item.corner_radius,
                    shadow: item.shadow,
                    shadow_clip: item.shadow_clip,
                    chrome_box: item.chrome_box,
                    glass: item.glass,
                    scroll_meta: item.scroll_meta,
                    local_cursor: item.local_cursor,
                    frame: RetainedFrame::new(item.cells),
                    scene: SceneData::default(),
                    #[cfg(feature = "image")]
                    images: HostImages::default(),
                    images_changed: false,
                };
                #[cfg(feature = "image")]
                update_overlay_images(
                    &mut overlay.images,
                    &mut overlay.scene,
                    &mut overlay.images_changed,
                    &item.images,
                    &mut self.image_keys,
                );
                next_ids.insert(overlay.key, overlay.id);
                next_overlays.push(overlay);
            }
        }

        if !previous.is_empty() {
            structure_changed = true;
            for (_, removed) in previous {
                self.pending.overlay_damage.remove(&removed.id);
                self.pending.overlay_images.remove(&removed.id);
            }
        }
        let next_order: Vec<SurfaceId> = next_overlays.iter().map(|s| s.id).collect();
        if prev_order != next_order {
            structure_changed = true;
        }
        self.overlays = next_overlays;
        self.surface_ids = next_ids;
        self.pending.structure |= structure_changed;
    }

    /// Take over the images paints left with `target`, if it is a host that draws them.
    #[cfg_attr(not(feature = "image"), allow(unused_variables))]
    pub(crate) fn take_images(&mut self, target: &ImageTarget) {
        #[cfg(feature = "image")]
        if let Some(cell) = target.host_cell() {
            let recorded = target.take_recorded();
            if recorded.is_empty() {
                return;
            }
            for scene in recorded {
                if self.images.record(scene).is_err() {
                    target.defer();
                }
            }
            let scene = self.images.scene(cell, &self.scene, &mut self.image_keys);
            self.pending.images |= !scene.draws_like(&self.scene);
            self.scene = scene;
        }
    }

    /// Take panes' new pixels without a paint, for a host whose frame has not moved otherwise.
    /// `false` unless each pane shows its images where they were painted.
    #[cfg(feature = "terminal-images")]
    pub(crate) fn refresh_images(
        &mut self,
        panes: &[(
            crate::core::node::NodeId,
            Vec<crate::widgets::TerminalImagePlacement>,
        )],
        cell: PixelSize,
    ) -> bool {
        if self.frame.is_none() {
            return false;
        }
        for (owner, placements) in panes {
            if !self.images.refresh(*owner, placements, cell) {
                return false;
            }
        }
        let scene = self.images.scene(cell, &self.scene, &mut self.image_keys);
        self.pending.images |= !scene.draws_like(&self.scene);
        self.scene = scene;
        true
    }

    /// Take the frames `Image` widgets show now without a paint, for a host whose frame has not
    /// moved otherwise. `false` unless each is the next frame of the picture painted there.
    #[cfg(feature = "image")]
    pub(crate) fn next_image_frames(
        &mut self,
        nodes: &[(
            crate::core::node::NodeId,
            &crate::widgets::internal::ImageNode,
        )],
        cell: PixelSize,
    ) -> bool {
        if self.frame.is_none() || !self.images.next_frames(nodes) {
            return false;
        }
        let scene = self.images.scene(cell, &self.scene, &mut self.image_keys);
        self.pending.images |= !scene.draws_like(&self.scene);
        self.scene = scene;
        true
    }

    /// The images a host would draw, and where each shows.
    #[cfg(all(test, feature = "terminal-images"))]
    pub(crate) fn scene_for_test(
        &self,
    ) -> (
        Vec<crate::host::ImagePlacement>,
        Vec<Vec<crate::host::PixelRect>>,
    ) {
        (self.scene.placements.clone(), self.scene.regions.clone())
    }

    /// Whether a host draws any image of the frame.
    pub(crate) fn has_images(&self) -> bool {
        !self.scene.placements.is_empty()
            || self
                .overlays
                .iter()
                .any(|overlay| !overlay.scene.placements.is_empty())
    }

    /// Where the latest paint left the cursor.
    pub(crate) fn set_cursor(&mut self, cursor: Option<Cursor>) {
        if self.cursor != cursor {
            self.cursor = cursor;
            self.pending.cursor = true;
        }
    }

    /// Hold terminals' tokens until the host shows the frame they were painted into.
    #[cfg(feature = "terminal")]
    pub(crate) fn hold_tokens(&mut self, tokens: Vec<PresentedTerminal>) {
        self.pending.hold(tokens);
    }

    /// Hand off the pending damage and tokens. A native terminal has
    /// already written its diff, so it only needs the generation to settle.
    pub(crate) fn begin_presentation(&mut self) -> Option<u64> {
        if let Some(mut unanswered) = self.in_flight.take() {
            unanswered.merge(std::mem::take(&mut self.pending));
            self.pending = unanswered;
        }
        let frame = self.frame.as_mut()?;
        self.pending.damage.merge(std::mem::take(&mut frame.damage));
        let active_ids: Vec<SurfaceId> = self.overlays.iter().map(|overlay| overlay.id).collect();
        self.pending
            .overlay_damage
            .retain(|id, _| active_ids.contains(id));
        self.pending
            .overlay_images
            .retain(|id, _| active_ids.contains(id));
        for overlay in &mut self.overlays {
            let damage = std::mem::take(&mut overlay.frame.damage);
            if !damage.is_empty() {
                self.pending
                    .overlay_damage
                    .entry(overlay.id)
                    .or_default()
                    .merge(damage);
            }
            if std::mem::take(&mut overlay.images_changed) {
                self.pending.overlay_images.insert(overlay.id, true);
            }
        }
        if self.pending.is_empty() {
            return None;
        }
        self.generation += 1;
        #[cfg(test)]
        {
            show(&mut self.shown, frame, &self.pending.damage);
            self.shown_overlays.retain(|id, _| active_ids.contains(id));
            for overlay in &self.overlays {
                let damage = self
                    .pending
                    .overlay_damage
                    .get(&overlay.id)
                    .cloned()
                    .unwrap_or_default();
                let slot = self.shown_overlays.entry(overlay.id).or_default();
                show(slot, &overlay.frame, &damage);
            }
        }
        self.in_flight = Some(std::mem::take(&mut self.pending));
        Some(self.generation)
    }

    /// The frame to present, or `None` when a host that showed the last one shows this one. A
    /// frame handed out earlier and not answered for was not presented.
    pub(crate) fn frame(
        &mut self,
        cell_size: PixelSize,
        background: Option<Color>,
    ) -> Option<PresentationFrame<'_>> {
        if self.background != background {
            self.background = background;
            self.pending.damage = DamageLog::Full;
            for overlay in &mut self.overlays {
                overlay.frame.damage = DamageLog::Full;
            }
        }
        self.begin_presentation()?;
        let frame = self.local_frame(cell_size, background, self.in_flight.as_ref()?)?;
        #[cfg(feature = "native-render")]
        let frame = {
            let mut frame = frame;
            for (surface, overlay) in frame.surfaces.iter_mut().skip(1).zip(&self.overlays) {
                let drawing = &overlay.frame.drawing;
                if drawing.square_contour {
                    surface.corner_radius = 0.;
                }
                // Follow the live box during motion and keep the original
                // clip so integrated thumbs can extend beyond the rails.
                if let Some((left, right)) = drawing.pane_insets
                    && let Some(chrome) = &mut surface.chrome_box
                    && chrome.width > left.saturating_add(right)
                {
                    chrome.x = chrome.x.saturating_add_unsigned(left);
                    chrome.width -= left + right;
                    surface.corner_radius = 0.;
                }
            }
            frame
        };
        #[cfg(all(feature = "native-pane", feature = "terminal"))]
        let frame = {
            let mut frame = frame;
            frame.cursor = self.panes.compose(&mut frame.surfaces, frame.cursor);
            frame
        };
        #[cfg(feature = "native-render")]
        let frame = {
            let mut frame = frame;
            if self.native_disabled {
                // Embedded apps supply their own operations independently of our paint.
                for surface in &mut frame.surfaces {
                    surface.primitives = &[];
                    surface.paragraphs = &[];
                    surface.corner_radius = 0.0;
                    surface.shadow = None;
                    surface.chrome_box = None;
                }
            }
            frame
        };
        Some(frame)
    }

    fn local_frame<'a>(
        &'a self,
        cell_size: PixelSize,
        background: Option<Color>,
        changes: &'a Changes,
    ) -> Option<PresentationFrame<'a>> {
        let frame = self.frame.as_ref()?;
        let mut surfaces = Vec::with_capacity(1 + self.overlays.len());
        surfaces.push(Surface::whole(
            frame.cell_grid(),
            changes.damage.as_damage(),
            ImageScene::new(&self.scene),
            changes.images,
            cell_size,
        ));
        #[cfg(feature = "native-render")]
        {
            surfaces[0].primitives = &frame.drawing.primitives;
            surfaces[0].paragraphs = &frame.drawing.paragraphs;
        }
        for overlay in &self.overlays {
            let damage = changes
                .overlay_damage
                .get(&overlay.id)
                .map_or(Damage::Rows(&[]), DamageLog::as_damage);
            let images_changed = changes
                .overlay_images
                .get(&overlay.id)
                .copied()
                .unwrap_or(false);
            surfaces.push(Surface {
                #[cfg(feature = "native-render")]
                primitives: &overlay.frame.drawing.primitives,
                #[cfg(feature = "native-render")]
                paragraphs: &overlay.frame.drawing.paragraphs,
                #[cfg(feature = "native-render")]
                native_scroll: overlay.scroll_meta,
                #[cfg(feature = "native-pane")]
                pane_input_origin: None,
                #[cfg(feature = "native-render")]
                native_owner: Some(overlay.key),
                id: overlay.id,
                origin: overlay.origin,
                clip: overlay.clip,
                opacity: overlay.opacity,
                backdrop: overlay.backdrop,
                backdrop_channels: overlay.backdrop_channels,
                corner_radius: overlay.corner_radius,
                shadow: overlay.shadow,
                shadow_clip: overlay.shadow_clip,
                chrome_box: overlay.chrome_box,
                glass: overlay.glass,
                cells: overlay.frame.cell_grid(),
                images: ImageScene::new(&overlay.scene),
                damage,
                images_changed,
            });
        }
        Some(PresentationFrame {
            generation: self.generation,
            surfaces,
            cursor: self.cursor,
            background,
            cell_size,
        })
    }

    /// Take the answer for the in-flight generation and return what it releases.
    pub(crate) fn presented(
        &mut self,
        generation: u64,
        outcome: PresentOutcome,
    ) -> Option<Released> {
        if generation != self.generation {
            return None;
        }
        let mut changes = self.in_flight.take()?;
        #[cfg(all(feature = "native-pane", feature = "terminal"))]
        self.panes.presented(outcome);
        if outcome == PresentOutcome::Presented {
            return Some(Released {
                #[cfg(feature = "terminal")]
                tokens: changes.tokens,
            });
        }
        if outcome == PresentOutcome::Lost {
            changes.damage = DamageLog::Full;
            for overlay in &self.overlays {
                changes.overlay_damage.insert(overlay.id, DamageLog::Full);
                changes.overlay_images.insert(overlay.id, true);
            }
            changes.structure = true;
            changes.cursor = true;
            changes.images = true;
        }
        changes.merge(std::mem::take(&mut self.pending));
        self.pending = changes;
        Some(Released::default())
    }

    /// Flatten surface 0 and all active split overlays into one [`RetainedFrame`] for test
    /// equivalence assertions.
    #[cfg(test)]
    pub(crate) fn flattened_for_test(
        &self,
        cell_size: PixelSize,
        terminal_bg: Option<Color>,
    ) -> Option<RetainedFrame> {
        use crate::render::common::apply_color_transforms_to_cell;
        use crate::style::ColorTransform;

        let base = self.frame.as_ref()?;
        let mut flat = base.clone();
        let area = flat.cells.area();
        let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
        let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
        let terminal_bg = terminal_bg.map(to_cell_color);
        for overlay in &self.overlays {
            if let Some(backdrop) = overlay.backdrop {
                let transform = match backdrop {
                    BackdropTransform::Dim(amount) => ColorTransform::dim(amount),
                    BackdropTransform::Tint { color, amount } => {
                        ColorTransform::tint(color, amount)
                    }
                };
                let fg = (overlay.backdrop_channels == BackdropChannels::All).then_some(transform);
                for cell in Rc::make_mut(&mut flat.cells).as_mut_slice() {
                    apply_color_transforms_to_cell(cell, fg, Some(transform), terminal_bg);
                }
            }
            let ox = overlay.origin.x / cw;
            let oy = overlay.origin.y / ch;
            let clip_left = overlay.clip.x / cw;
            let clip_top = overlay.clip.y / ch;
            let clip_right = (overlay.clip.x + i32::try_from(overlay.clip.width).unwrap_or(0)) / cw;
            let clip_bottom =
                (overlay.clip.y + i32::try_from(overlay.clip.height).unwrap_or(0)) / ch;
            let o_area = overlay.frame.cells.area();
            for ly in 0..o_area.height {
                let sy = oy + i32::from(ly);
                if sy < clip_top
                    || sy >= clip_bottom
                    || sy < i32::from(area.y)
                    || sy >= i32::from(area.bottom())
                {
                    continue;
                }
                for lx in 0..o_area.width {
                    let sx = ox + i32::from(lx);
                    if sx < clip_left
                        || sx >= clip_right
                        || sx < i32::from(area.x)
                        || sx >= i32::from(area.right())
                    {
                        continue;
                    }
                    let idx = usize::from(ly) * usize::from(o_area.width) + usize::from(lx);
                    if overlay.frame.cells.as_slice()[idx].transparent {
                        continue;
                    }
                    let dst = (sx as u16, sy as u16);
                    let mut cell = overlay.frame.cells[(o_area.x + lx, o_area.y + ly)].clone();
                    let below = &mut Rc::make_mut(&mut flat.cells)[dst];
                    if let Some(glass) = overlay.glass {
                        lay_glass(&mut cell, glass, below, None);
                    }
                    *below = cell;
                }
            }
        }
        Some(flat)
    }

    /// Drop the tokens of frames that were not shown, for a host that only ever gets out of that
    /// by having everything painted again, which stages them anew.
    #[cfg(feature = "terminal")]
    pub(crate) fn drop_tokens(&mut self) {
        self.pending.tokens.clear();
    }
}

#[cfg(feature = "image")]
fn update_overlay_images(
    images: &mut HostImages,
    scene: &mut SceneData,
    images_changed: &mut bool,
    target: &ImageTarget,
    registry: &mut ImageKeyRegistry,
) {
    if let Some(cell) = target.host_cell() {
        let recorded = target.take_recorded();
        if recorded.is_empty() {
            return;
        }
        for rec in recorded {
            if images.record(rec).is_err() {
                target.defer();
            }
        }
        let next = images.scene(cell, scene, registry);
        *images_changed |= !next.draws_like(scene);
        *scene = next;
    }
}

/// What waited for a frame to be presented.
#[derive(Debug, Default)]
pub(crate) struct Released {
    #[cfg(feature = "terminal")]
    pub(crate) tokens: Vec<PresentedTerminal>,
}

/// Apply a frame's damage to what a host shows, and check that nothing else changed.
#[cfg(test)]
fn show(shown: &mut Option<RetainedFrame>, frame: &RetainedFrame, damage: &DamageLog) {
    let (Some(shown), DamageLog::Rows(rows)) = (shown.as_mut(), damage) else {
        // Keep the test oracle independent without pinning a live terminal buffer.
        *shown = Some(RetainedFrame::new((*frame.cells).clone()));
        return;
    };
    let area = frame.cells.area();
    let cells = Rc::make_mut(&mut shown.cells);
    for row in rows {
        for column in row.columns.clone() {
            let position = (area.x + column, area.y + row.row);
            cells[position] = frame.cells[position].clone();
        }
    }
    assert_eq!(*shown, *frame, "the damage left out a change: {damage:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_only_the_app_background_refreshes_reset_cells() {
        let cell = PixelSize {
            width: 10,
            height: 20,
        };
        let mut app = Presentation {
            frame: Some(RetainedFrame::new(Buffer::with_lines(["hello"]))),
            ..Presentation::default()
        };
        let first = app.frame(cell, Some(Color::Black)).unwrap().generation;
        app.presented(first, PresentOutcome::Presented);
        assert!(app.frame(cell, Some(Color::Black)).is_none());
        let next = app.frame(cell, Some(Color::Blue)).unwrap();
        assert_eq!(next.background, Some(Color::Blue));
        assert_eq!(next.surfaces[0].damage, Damage::Full);
    }

    #[test]
    fn damage_never_splits_a_wide_glyph() {
        let frame = |text: &str| Buffer::with_lines([text]);
        for (old, new, columns) in [
            ("ab界c", "ab界d", 4..5),
            ("ab界c", "ab世c", 2..4),
            ("ab界c", "a界bc", 1..4),
            ("ab界c", "abxyc", 2..4),
            ("a界b界", "a界c界", 3..4),
        ] {
            let mut retained = RetainedFrame::from(frame(old));
            retained.damage = DamageLog::default();
            retained.patch_area(&frame(new), retained.area());
            let damage = RowDamage { row: 0, columns };
            assert_eq!(
                retained.damage,
                DamageLog::Rows(vec![damage]),
                "{old} to {new}"
            );
        }
    }

    #[test]
    fn transparency_flag_diff_marks_cell_damaged_and_reports_via_cell_ref() {
        let mut buf = Buffer::with_lines(["abcd"]);
        buf[(0, 0)].transparent = true;
        buf[(2, 0)].transparent = true;
        let mut retained = RetainedFrame::new(buf.clone());
        retained.damage = DamageLog::default();
        assert!(retained.cell_grid().cell(0, 0).unwrap().is_transparent());
        assert!(!retained.cell_grid().cell(1, 0).unwrap().is_transparent());

        buf[(2, 0)].transparent = false;
        retained.patch_area(&buf, buf.area());
        assert_eq!(
            retained.damage,
            DamageLog::Rows(vec![RowDamage {
                row: 0,
                columns: 2..3,
            }])
        );
        assert!(!retained.cell_grid().cell(2, 0).unwrap().is_transparent());
    }
}
