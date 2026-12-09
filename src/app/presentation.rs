//! The frame the app shows, what of it a host has yet to show, and what waits for that.
//!
//! Painting goes into the [`RetainedFrame`], which records what it changed. [`Presentation::frame`]
//! hands that out under a generation, and [`Presentation::presented`] takes the host's answer for
//! it. Until the answer is yes, the changes are part of the next frame too, and the presentation
//! tokens of the terminals in it are not released.

use std::collections::HashMap;
use std::ops::{Deref, Range};

use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Position;

use crate::backend::ratatui_backend::cell_extras::{CellExtras, embed};
use crate::backend::ratatui_backend::image_target::ImageTarget;
use crate::core::node::NodeId;
use crate::host::{
    BackdropChannels, BackdropTransform, CellGrid, Cursor, Damage, ImageScene, PixelPoint,
    PixelRect, PixelSize, PresentOutcome, PresentationFrame, RowDamage, SceneData, Surface,
    SurfaceId, SurfaceShadow, cell_width,
};
use crate::overlay::OverlayId;
use crate::style::{Color, Rect};
#[cfg(feature = "terminal")]
use crate::widgets::PresentedTerminal;

#[cfg(feature = "image")]
use super::host_images::{HostImages, ImageKeyRegistry};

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

/// The cells of the latest paint and what Ratatui's cannot hold. Every change of either goes
/// through here, so they cannot come apart, and is recorded as damage.
#[derive(Clone, Debug)]
pub(crate) struct RetainedFrame {
    cells: Buffer,
    extras: CellExtras,
    transparent: Option<Vec<bool>>,
    damage: DamageLog,
}

impl PartialEq for RetainedFrame {
    fn eq(&self, other: &Self) -> bool {
        self.cells == other.cells
            && self.extras == other.extras
            && self.transparent == other.transparent
    }
}

impl Eq for RetainedFrame {}

#[cfg(test)]
impl From<Buffer> for RetainedFrame {
    fn from(cells: Buffer) -> Self {
        Self::new(cells, CellExtras::default())
    }
}

#[cfg(test)]
impl RetainedFrame {
    pub(crate) fn into_cells(self) -> Buffer {
        self.cells
    }
}

impl Deref for RetainedFrame {
    type Target = Buffer;

    fn deref(&self) -> &Buffer {
        &self.cells
    }
}

impl RetainedFrame {
    pub(crate) fn new(cells: Buffer, extras: CellExtras) -> Self {
        Self::new_with_transparency(cells, extras, None)
    }

    pub(crate) fn new_with_transparency(
        cells: Buffer,
        extras: CellExtras,
        transparent: Option<Vec<bool>>,
    ) -> Self {
        Self {
            cells,
            extras,
            transparent,
            damage: DamageLog::Full,
        }
    }

    pub(crate) fn extras(&self) -> &CellExtras {
        &self.extras
    }

    pub(crate) fn cell_grid(&self) -> CellGrid<'_> {
        CellGrid::with_transparency(&self.cells, &self.extras, self.transparent.as_deref())
    }

    /// A cell to paint elsewhere: with its extras, but without its link, which belongs here.
    pub(crate) fn detached_cell(&self, x: u16, y: u16) -> Option<Cell> {
        let mut cell = self.cells.cell((x, y))?.clone();
        if let Some(extra) = self.extras.get(x, y) {
            embed(&mut cell, extra);
        }
        Some(cell)
    }

    /// Take over a whole paint.
    pub(crate) fn replace(&mut self, painted: &Buffer, extras: CellExtras) {
        self.replace_with_transparency(painted, extras, None);
    }

    /// Take over a whole paint with optional per-cell transparency flags.
    pub(crate) fn replace_with_transparency(
        &mut self,
        painted: &Buffer,
        extras: CellExtras,
        transparent: Option<Vec<bool>>,
    ) {
        if self.cells.area != painted.area {
            *self = Self::new_with_transparency(painted.clone(), extras, transparent);
            return;
        }
        for y in painted.area.top()..painted.area.bottom() {
            self.replace_row(y, painted, &extras, transparent.as_deref());
        }
        self.extras = extras;
        self.transparent = transparent;
    }

    /// Take over the paint of one area, which `painted` covers and no more.
    pub(crate) fn patch(&mut self, painted: &Buffer, extras: &CellExtras) {
        let area = painted.area.intersection(self.cells.area);
        for y in area.top()..area.bottom() {
            self.replace_row(y, painted, extras, None);
        }
        self.extras.replace_area(area, extras);
    }

    /// Copy row `y` of `painted`, as far as it reaches, and record what that changes.
    fn replace_row(
        &mut self,
        y: u16,
        painted: &Buffer,
        extras: &CellExtras,
        transparent: Option<&[bool]>,
    ) {
        let area = painted.area.intersection(self.cells.area);
        let columns = area.left()..area.right();
        let old = row_cells(&self.cells, y, &columns);
        let new = row_cells(painted, y, &columns);
        let differs = |(old, new): (&Cell, &Cell)| old != new;
        let first = old.iter().zip(new).position(differs);
        let last = old.iter().zip(new).rposition(differs);
        let cells = first
            .zip(last)
            .map(|(first, last)| first as u16..last as u16 + 1)
            .map(|changed| columns.start + changed.start..columns.start + changed.end);
        let extras = self.extras.changed(extras, y, &columns);
        let transparent_changed = transparent_row_diff(
            &self.cells,
            self.transparent.as_deref(),
            painted,
            transparent,
            y,
            &columns,
        );
        let mut changed = match (&cells, extras) {
            (None, None) => None,
            (Some(cells), None) => Some(cells.clone()),
            (None, Some(extras)) => Some(extras),
            (Some(cells), Some(extras)) => {
                Some(cells.start.min(extras.start)..cells.end.max(extras.end))
            }
        };
        if let Some(trans) = transparent_changed {
            changed = Some(match changed {
                Some(prev) => prev.start.min(trans.start)..prev.end.max(trans.end),
                None => trans,
            });
        }
        let Some(changed) = changed else {
            return;
        };
        let left = self.cells.area.x;
        let offset = usize::from(columns.start - left);
        let local = changed.start - left..changed.end - left;
        let old = row_cells(&self.cells, y, &(left..self.cells.area.right()));
        let mut damage = whole_glyphs(old, local.clone());
        if let Some(cells) = cells {
            let width = usize::from(self.cells.area.width);
            let start = usize::from(y - self.cells.area.y) * width;
            let row = &mut self.cells.content[start..start + width];
            let range = usize::from(cells.start - left)..usize::from(cells.end - left);
            for (old, new) in row[range.clone()]
                .iter_mut()
                .zip(&new[range.start - offset..range.end - offset])
            {
                if old != new {
                    old.clone_from(new);
                }
            }
        }
        let new = row_cells(&self.cells, y, &(left..self.cells.area.right()));
        let after = whole_glyphs(new, local);
        damage.start = damage.start.min(after.start);
        damage.end = damage.end.max(after.end);
        self.damage.add(RowDamage {
            row: y - self.cells.area.y,
            columns: damage,
        });
    }
}

fn transparent_row_diff(
    old_buf: &Buffer,
    old_flags: Option<&[bool]>,
    new_buf: &Buffer,
    new_flags: Option<&[bool]>,
    y: u16,
    columns: &Range<u16>,
) -> Option<Range<u16>> {
    if old_flags.is_none() && new_flags.is_none() {
        return None;
    }
    let len = usize::from(columns.end - columns.start);
    let old_start = old_buf.index_of(columns.start, y);
    let new_start = new_buf.index_of(columns.start, y);
    let flag_at = |flags: Option<&[bool]>, index: usize| {
        flags
            .and_then(|slice| slice.get(index))
            .copied()
            .unwrap_or(false)
    };
    let differs = |i: usize| flag_at(old_flags, old_start + i) != flag_at(new_flags, new_start + i);
    let first = (0..len).find(|&i| differs(i))?;
    let last = (0..len).rfind(|&i| differs(i))?;
    Some(columns.start + first as u16..columns.start + last as u16 + 1)
}

fn row_cells<'a>(buffer: &'a Buffer, y: u16, columns: &Range<u16>) -> &'a [Cell] {
    let start = buffer.index_of(columns.start, y);
    &buffer.content[start..start + usize::from(columns.end - columns.start)]
}

/// Widen `columns` of a row until no glyph reaches across either end.
fn whole_glyphs(row: &[Cell], mut columns: Range<u16>) -> Range<u16> {
    // No glyph is wider than three columns: two and a standalone sound mark.
    let covers = |start: u16, distance: u16| {
        start
            .checked_sub(distance)
            .and_then(|column| row.get(usize::from(column)))
            .is_some_and(|cell| cell_width(cell) > distance)
    };
    while let Some(distance) = (1..=2).find(|distance| covers(columns.start, *distance)) {
        columns.start -= distance;
    }
    if let Some(reach) = (1..=2)
        .filter_map(|distance| {
            let start = columns.end.checked_sub(distance)?;
            Some(start + cell_width(row.get(usize::from(start))?))
        })
        .max()
    {
        let width = u16::try_from(row.len()).unwrap_or(u16::MAX);
        columns.end = columns.end.max(reach.min(width));
    }
    columns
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
    pub(crate) scroll_meta: Option<ScrollSurfaceMeta>,
    pub(crate) local_cursor: Option<Position>,
    pub(crate) cells: Buffer,
    pub(crate) extras: CellExtras,
    pub(crate) transparent: Option<Vec<bool>>,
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

    /// Take over a whole paint of surface 0.
    pub(crate) fn painted(&mut self, cells: &Buffer, extras: CellExtras) {
        match &mut self.frame {
            Some(frame) => frame.replace(cells, extras),
            None => self.frame = Some(RetainedFrame::new(cells.clone(), extras)),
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
                width: overlay.frame.area.width,
                height: overlay.frame.area.height,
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

        for item in painted {
            if let Some(mut existing) = previous.remove(&item.key) {
                if existing.origin != item.origin
                    || existing.clip != item.clip
                    || existing.opacity.to_bits() != item.opacity.to_bits()
                    || !same_backdrop(existing.backdrop, item.backdrop)
                    || existing.backdrop_channels != item.backdrop_channels
                    || existing.corner_radius.to_bits() != item.corner_radius.to_bits()
                    || !same_shadow(existing.shadow, item.shadow)
                    || existing.shadow_clip != item.shadow_clip
                    || existing.chrome_box != item.chrome_box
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
                    structure_changed = true;
                }
                existing.scroll_meta = item.scroll_meta;
                existing.local_cursor = item.local_cursor;
                existing.frame.replace_with_transparency(
                    &item.cells,
                    item.extras,
                    item.transparent,
                );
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
                    scroll_meta: item.scroll_meta,
                    local_cursor: item.local_cursor,
                    frame: RetainedFrame::new_with_transparency(
                        item.cells,
                        item.extras,
                        item.transparent,
                    ),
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

    /// The frame to present, or `None` when a host that showed the last one shows this one. A
    /// frame handed out earlier and not answered for was not presented.
    pub(crate) fn frame(
        &mut self,
        cell_size: PixelSize,
        background: Option<Color>,
    ) -> Option<PresentationFrame<'_>> {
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
        let frame: &RetainedFrame = frame;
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
        let changes = self.in_flight.insert(std::mem::take(&mut self.pending));
        let mut surfaces = Vec::with_capacity(1 + self.overlays.len());
        surfaces.push(Surface::whole(
            frame.cell_grid(),
            changes.damage.as_damage(),
            ImageScene::new(&self.scene),
            changes.images,
            cell_size,
        ));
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
        use crate::backend::ratatui_backend::common::{
            apply_color_transforms_to_cell, to_ratatui_color,
        };
        use crate::style::ColorTransform;

        let base = self.frame.as_ref()?;
        let mut flat = base.clone();
        let area = flat.cells.area;
        let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
        let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
        let terminal_bg = terminal_bg.map(to_ratatui_color);
        for overlay in &self.overlays {
            if let Some(backdrop) = overlay.backdrop {
                let transform = match backdrop {
                    BackdropTransform::Dim(amount) => ColorTransform::dim(amount),
                    BackdropTransform::Tint { color, amount } => {
                        ColorTransform::tint(color, amount)
                    }
                };
                let fg = (overlay.backdrop_channels == BackdropChannels::All).then_some(transform);
                for cell in &mut flat.cells.content {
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
            let o_area = overlay.frame.cells.area;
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
                    if overlay
                        .frame
                        .transparent
                        .as_ref()
                        .and_then(|flags| flags.get(idx))
                        .copied()
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    let dst = (sx as u16, sy as u16);
                    flat.cells[dst] = overlay.frame.cells[(o_area.x + lx, o_area.y + ly)].clone();
                    let src_area = ratatui::layout::Rect::new(o_area.x + lx, o_area.y + ly, 1, 1);
                    let dst_area = ratatui::layout::Rect::new(dst.0, dst.1, 1, 1);
                    let mut shifted = CellExtras::default();
                    if let Some(extra) = overlay.frame.extras.get(src_area.x, src_area.y) {
                        shifted.insert_for_test(dst.0, dst.1, extra.clone());
                    }
                    flat.extras.replace_area(dst_area, &shifted);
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
        *shown = Some(frame.clone());
        return;
    };
    let area = frame.cells.area;
    for row in rows {
        for column in row.columns.clone() {
            let position = (area.x + column, area.y + row.row);
            shown.cells[position] = frame.cells[position].clone();
            if let (Some(dst), Some(src)) = (shown.transparent.as_mut(), frame.transparent.as_ref())
            {
                let idx = shown.cells.index_of(position.0, position.1);
                if idx < dst.len() && idx < src.len() {
                    dst[idx] = src[idx];
                }
            }
        }
        let columns = row.columns.end - row.columns.start;
        let changed =
            ratatui::layout::Rect::new(area.x + row.columns.start, area.y + row.row, columns, 1);
        shown.extras.replace_area(changed, &frame.extras);
    }
    if shown.transparent.is_some() != frame.transparent.is_some() && !rows.is_empty() {
        shown.transparent = frame.transparent.clone();
    }
    assert_eq!(*shown, *frame, "the damage left out a change: {damage:?}");
}

#[cfg(test)]
mod tests {
    use super::*;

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
            retained.replace(&frame(new), CellExtras::default());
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
        let buf = Buffer::with_lines(["abcd"]);
        let mut retained = RetainedFrame::new_with_transparency(
            buf.clone(),
            CellExtras::default(),
            Some(vec![true, false, true, false]),
        );
        retained.damage = DamageLog::default();
        assert!(retained.cell_grid().cell(0, 0).unwrap().is_transparent());
        assert!(!retained.cell_grid().cell(1, 0).unwrap().is_transparent());

        retained.replace_with_transparency(
            &buf,
            CellExtras::default(),
            Some(vec![true, false, false, false]),
        );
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
