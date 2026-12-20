//! Repainting retained frame rows and areas from live content and runtime-owned damage.
//!
//! Planning is separated from drawing so eligibility can be asserted without rendering anything:
//! a test can hand this a tree and a refresh result and check *why* a case was rejected. `None`
//! is always the safe answer, and means the caller does an ordinary paint over the tree it has
//! already refreshed.
//!
//! The draw is deliberately not a second renderer. It runs the ordinary tree walk through the
//! production render context, clipped to a band of rows, so a patched row is by construction the
//! same cells a full paint would have produced there.

#[cfg(not(target_arch = "wasm32"))]
use crate::backend::terminal::{Backend, Terminal};
use crate::render::buffer::Buffer;
use crate::render::layout::Rect as BufferRect;

use crate::app::AppRunner;
use crate::app::interaction_state::PaintDamage;
use crate::app::presentation::RetainedFrame;
use crate::core::component::Component;
use crate::core::node::NodeId;
#[cfg(feature = "terminal-core")]
use crate::core::node::{LiveTerminalRefresh, NodeKind};
use crate::render::{RenderContext, render_regions};
#[cfg(feature = "terminal-core")]
use crate::widgets::internal::TerminalDamage;

/// Why a frame could not be repainted from damage. Recorded rather than returned as a bare `None`
/// so the reason is testable and shows up in debug logs instead of being inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DamageRejection {
    /// No live content or runtime-owned widget reported anything.
    NothingMoved,
    /// More than half the frame's rows changed, so patching them costs more than an ordinary
    /// single tree walk.
    DenseDamage,
    /// The terminal reported `Full` and its entire paint cannot be isolated to a small pane.
    #[cfg(feature = "terminal-core")]
    FullDamage,
    /// A snapshot changed but its damage was already consumed by another screen observer.
    #[cfg(feature = "terminal-core")]
    MissingDamage,
    /// A damaged node is gone or a terminal damage entry no longer names a terminal.
    NodeMissing,
    /// There is no retained frame to patch, or it does not match the current geometry.
    NoMatchingRetainedFrame,
    /// An overlay painting on a damaged row, an overlay with a backdrop or partial opacity, a
    /// drag preview or inline surface composites over the tree, so a terminal row is not the only
    /// thing that could occupy those cells. The DevTools panel is not one: it is part of the tree,
    /// and a row repaint paints it over the row exactly as a full paint does.
    CompositeSurface,
    /// The terminal is showing scrollback rather than the live viewport.
    #[cfg(feature = "terminal-core")]
    ScrolledBack,
    /// The terminal carries images, which are not painted from the cell grid.
    #[cfg_attr(not(feature = "terminal-core-images"), allow(dead_code))]
    HasImages,
    /// The terminal draws a border, so which physical row a viewport row lands on depends on
    /// which borders the clip leaves visible. Padding is a fixed offset and stays eligible.
    #[cfg(feature = "terminal-core")]
    BorderedTerminal,
    /// Every damaged row falls outside the frame, so there is nothing to repaint.
    NothingVisible,
}

/// Live content and runtime-owned damage, resolved to physical frame rows and areas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RowDamagePlan {
    /// Physical frame rows to paint across the whole width, ascending and inside the frame.
    /// Include the caret row unless an area paints the caret or the plan [keeps it](Self::keeps_caret).
    ///
    /// Resolved here rather than in the draw: the mapping from a viewport row to a screen row is
    /// geometry, and geometry is what the planner is for. The draw only paints rows.
    pub rows: Vec<u16>,
    /// Frame areas to paint on their own, narrower than the frame: changed animations and
    /// terminal panes. Inside the frame, clear of any double-width glyph straddling their
    /// edges in the retained frame.
    pub areas: Vec<BufferRect>,
    /// Whether the caret stays where the latest draw recorded it. Only animation areas changed,
    /// which moves no content, focus or layout, so the caret's row is not repainted to place it.
    pub keeps_caret: bool,
}

/// The most undamaged rows a band paints to join two damaged rows into one tree walk.
///
/// Each band costs one walk of the whole tree, and every widget on its rows pays its own setup
/// again, which for a terminal includes resolving the image layers above it. An extra row costs
/// one row of cells to blank, paint and compare, and sends nothing when it did not change. Rows
/// that change together, such as the spinners of a list, usually sit a row or two apart.
const BAND_GAP: u16 = 4;

impl RowDamagePlan {
    /// The rows to paint in a frame `frame_height` rows tall, as ascending half-open bands. Each
    /// damaged row is in exactly one band.
    ///
    /// Two damaged rows share a band when at most [`BAND_GAP`] undamaged rows lie between them.
    /// Joining is transitive, so damage spread evenly down the frame could otherwise grow into one
    /// band nearly as tall as the frame. The bands are held to the same half-frame budget the
    /// planner applies to damaged rows: past it, every damaged row is its own band again.
    pub(crate) fn bands(&self, frame_height: u16) -> impl Iterator<Item = std::ops::Range<u16>> {
        // The rows are sorted and unique. Only gaps small enough to join
        // count against the budget for extra rows.
        let spare = (usize::from(frame_height) / 2).saturating_sub(self.rows.len());
        let extra: usize = self
            .rows
            .windows(2)
            .map(|pair| pair[1] - pair[0] - 1)
            .filter(|&gap| gap <= BAND_GAP)
            .map(usize::from)
            .sum();
        self.rows
            .chunk_by(move |a, b| extra <= spare && b - a <= BAND_GAP + 1)
            .map(|band| band[0]..band[band.len() - 1] + 1)
    }
}

impl<C> AppRunner<C>
where
    C: Component + 'static,
{
    fn validate_damage_surface(
        &self,
        frame_area: crate::render::layout::Rect,
    ) -> Result<(), DamageRejection> {
        self.validate_damage_compositing()?;
        self.validate_retained_damage_frame(frame_area)?;
        #[cfg(feature = "terminal-core-images")]
        self.validate_damage_images(frame_area)?;
        Ok(())
    }

    fn validate_damage_compositing(&self) -> Result<(), DamageRejection> {
        // Overlays are checked against the damaged rows once those are known: one that paints
        // none of them leaves them exactly as the base tree paints them.
        if self.surface.is_inline() {
            return Err(DamageRejection::CompositeSurface);
        }
        if !matches!(self.drag.active, crate::app::runner::ActiveDrag::None) {
            return Err(DamageRejection::CompositeSurface);
        }
        // The inspector outline is drawn over the finished frame by `render`, and `render_regions`
        // has no equivalent. A repainted row would erase the part of the outline crossing it.
        if self.highlight().is_some() {
            return Err(DamageRejection::CompositeSurface);
        }
        Ok(())
    }

    /// A row repaint draws the base tree alone, so no overlay may paint on any row it repaints.
    /// That includes the caret's row, so a caret inside an overlay always takes the full paint.
    fn validate_rows_beside_overlays(
        &self,
        plan: &RowDamagePlan,
        frame_area: crate::render::layout::Rect,
    ) -> Result<(), DamageRejection> {
        let tree = &self.core.tree;
        if tree.overlay_roots().is_empty() {
            return Ok(());
        }
        let spans = crate::render::tree::overlay_row_spans(tree)
            .ok_or(DamageRejection::CompositeSurface)?;
        // Joined bands paint the gaps too. Checking only the original
        // damage could allow a base-tree paint to erase a notice in a gap.
        let bands = plan.bands(frame_area.height);
        let areas = plan.areas.iter().map(|area| area.top()..area.bottom());
        let covered = bands.chain(areas).any(|range| {
            let start = i32::from(range.start) - i32::from(frame_area.y);
            let end = i32::from(range.end) - i32::from(frame_area.y);
            spans
                .iter()
                .any(|span| start < span.end && span.start < end)
        });
        if covered {
            return Err(DamageRejection::CompositeSurface);
        }
        Ok(())
    }

    fn validate_retained_damage_frame(
        &self,
        frame_area: crate::render::layout::Rect,
    ) -> Result<(), DamageRejection> {
        if !self.core.tree.is_valid(self.core.tree.root) {
            return Err(DamageRejection::NodeMissing);
        }
        let snapshot = self
            .presentation
            .frame
            .as_ref()
            .ok_or(DamageRejection::NoMatchingRetainedFrame)?;
        if snapshot.area() != frame_area || frame_area.width == 0 || frame_area.height == 0 {
            return Err(DamageRejection::NoMatchingRetainedFrame);
        }
        Ok(())
    }

    #[cfg(feature = "terminal-core-images")]
    fn validate_damage_images(
        &self,
        frame_area: crate::render::layout::Rect,
    ) -> Result<(), DamageRejection> {
        // A host that draws images itself keeps each where the partial paint leaves it.
        if self.images.is_host() {
            return Ok(());
        }
        // Static native images can keep their complete scene while cells are painted at a row
        // clip. Composed images still require a whole paint to preserve their protocol placements.
        let cached_plans_valid =
            self.graphics_plan_epoch == Some(self.graphics_presentation_epochs(frame_area));
        if self.core.tree.iter().any(|node| {
            matches!(&node.kind, NodeKind::Terminal(terminal)
            if !terminal.images.is_empty() && (!self.native_terminal_plans.contains(&node.id)
                || !cached_plans_valid))
        }) {
            return Err(DamageRejection::HasImages);
        }
        Ok(())
    }

    /// Combine terminal viewport damage and fixed-allocation node damage before any drawing.
    /// Unknown changes or an unsafe surface always fall back to the ordinary full paint.
    #[cfg(feature = "terminal-core")]
    pub(crate) fn plan_live_damage(
        &self,
        refresh: &LiveTerminalRefresh,
        damage: &PaintDamage,
        frame_area: crate::render::layout::Rect,
    ) -> Result<RowDamagePlan, DamageRejection> {
        self.validate_damage_surface(frame_area)?;
        if refresh.damage.is_empty()
            && refresh.text_damage.is_empty()
            && damage.nodes.is_empty()
            && damage.areas.is_empty()
        {
            return Err(DamageRejection::NothingMoved);
        }
        // Anything but animation areas may have moved content or the caret with it.
        let colours_only =
            refresh.damage.is_empty() && refresh.text_damage.is_empty() && damage.nodes.is_empty();
        let mut rows = Vec::new();
        let mut areas = std::borrow::Cow::Borrowed(damage.areas.as_slice());
        let multiple = refresh.damage.len() > 1;
        for pane in &refresh.damage {
            self.add_terminal_damage(&mut rows, &mut areas, pane, multiple, frame_area)?;
        }
        self.add_node_damage(&mut rows, &refresh.text_damage, frame_area)?;
        self.add_node_damage(&mut rows, &damage.nodes, frame_area)?;
        self.finish_damage_plan(rows, &areas, colours_only, frame_area)
    }

    #[cfg(feature = "terminal-core")]
    fn add_terminal_damage(
        &self,
        rows: &mut Vec<u16>,
        areas: &mut std::borrow::Cow<'_, [crate::style::Rect]>,
        pane_damage: &crate::core::node::LivePaneDamage,
        multiple: bool,
        frame_area: crate::render::layout::Rect,
    ) -> Result<(), DamageRejection> {
        let node = pane_damage.node;
        let damage = &pane_damage.cells;
        if matches!(damage, TerminalDamage::None) {
            // A shared screen observer already consumed this widget's damage.
            return Err(DamageRejection::MissingDamage);
        }
        if !self.core.tree.is_valid(node) {
            return Err(DamageRejection::NodeMissing);
        }
        let feedback = self.copy_feedback.is_active(node);
        let node = self.core.tree.node(node);
        let NodeKind::Terminal(terminal) = &node.kind else {
            return Err(DamageRejection::NodeMissing);
        };
        if terminal.scrollback_offset != 0 {
            return Err(DamageRejection::ScrolledBack);
        }
        if terminal.border {
            return Err(DamageRejection::BorderedTerminal);
        }
        #[cfg(feature = "terminal-core-images")]
        if !terminal.images.is_empty() && !self.images.is_host() {
            return Err(DamageRejection::HasImages);
        }
        if node.rect.w == 0 || node.rect.h == 0 {
            return Err(DamageRejection::NoMatchingRetainedFrame);
        }
        // With several panes scrolling, stop comparing as soon as the
        // pane exceeds its share of the planner's half-frame budget.
        let budget = if multiple && matches!(damage, TerminalDamage::Full) {
            node.rect.w / 2
        } else {
            node.rect.w
        };
        if let Some(previous) = &pane_damage.previous
            && !feedback
            && usize::from(node.rect.w) == terminal.viewport_cols
            && terminal.screen.as_ref().and_then(|screen| screen.size())
                == Some((node.rect.w, node.rect.h))
            && let Ok(mut pane) = self.full_pane_area(node, terminal, frame_area)
            && let Some(width) = terminal.damage_width(previous, damage, budget)
            && width < node.rect.w
        {
            // Include the old caret even when the new one is hidden.
            pane.w = width.max(
                pane_damage
                    .previous_cursor_col
                    .saturating_add(1)
                    .min(pane.w),
            );
            match damage {
                TerminalDamage::Full => areas.to_mut().push(pane),
                TerminalDamage::Rows(damaged) => {
                    for row in damaged {
                        if row.row < pane.h {
                            areas.to_mut().push(crate::style::Rect {
                                y: pane.y.saturating_add_unsigned(row.row),
                                h: 1,
                                ..pane
                            });
                        }
                    }
                }
                TerminalDamage::None => return Err(DamageRejection::MissingDamage),
            }
            return Ok(());
        }
        let TerminalDamage::Rows(damaged) = damage else {
            let pane = self.full_pane_area(node, terminal, frame_area)?;
            areas.to_mut().push(pane);
            return Ok(());
        };
        let content_top = i32::from(node.rect.y) + i32::from(terminal.padding.top);
        let content_rows = node.rect.h.saturating_sub(terminal.padding.vertical());
        let frame_top = i32::from(frame_area.y);
        let frame_bottom = frame_top + i32::from(frame_area.height);
        rows.extend(
            damaged
                .iter()
                .filter(|row| row.row < content_rows)
                .map(|row| content_top + i32::from(row.row))
                .filter(|row| *row >= frame_top && *row < frame_bottom)
                .map(|row| row as u16),
        );
        Ok(())
    }

    /// A scroll or screen swap can replace a whole pane while its neighbours stay put.
    /// Include the track on an ancestor frame when the pane paints its scrollbar there.
    #[cfg(feature = "terminal-core")]
    fn full_pane_area(
        &self,
        node: &crate::core::node::Node,
        terminal: &crate::widgets::internal::TerminalNode,
        frame: BufferRect,
    ) -> Result<crate::style::Rect, DamageRejection> {
        use crate::style::{Rect, ScrollbarVariant, VisualEffect};

        let tree = &self.core.tree;
        let mut pane = node.rect;
        if terminal.scrollbar
            && terminal.scrollbar_variant == ScrollbarVariant::Integrated
            && let Some(x) = tree.ancestor_frame_integrated_vscrollbar_x(node.parent)
        {
            pane = pane.bounding(&Rect { x, w: 1, ..pane });
        }
        if frame.x != 0
            || frame.y != 0
            || u32::from(pane.w) * u32::from(pane.h)
                > u32::from(frame.width) * u32::from(frame.height) / 2
        {
            return Err(DamageRejection::FullDamage);
        }
        // Even a now-empty pane can owe an image retirement. A cached layout plan alone
        // says nothing about image usage, as text-only panes also have one on Kitty.
        #[cfg(feature = "terminal-core-images")]
        if terminal.live_graphics_generation != 0 || !terminal.images.is_empty() {
            return Err(DamageRejection::HasImages);
        }
        let mut parent = node.parent;
        while let Some(id) = parent {
            let ancestor = tree.node(id);
            let contained = match &ancestor.kind {
                NodeKind::EffectScope(scope) => scope
                    .effects
                    .iter()
                    .all(|effect| matches!(effect, VisualEffect::ColorTransform { .. })),
                NodeKind::Animated(animated) => animated.visual_position_offset_cells() == (0, 0),
                _ => true,
            };
            if !contained {
                return Err(DamageRejection::CompositeSurface);
            }
            parent = ancestor.parent;
        }
        Ok(pane)
    }

    /// Fixed-allocation nodes without live terminals use the same planner and retained-row draw.
    #[cfg(not(feature = "terminal-core"))]
    pub(crate) fn plan_node_damage(
        &self,
        damage: &PaintDamage,
        frame_area: crate::render::layout::Rect,
    ) -> Result<RowDamagePlan, DamageRejection> {
        self.validate_damage_surface(frame_area)?;
        if damage.nodes.is_empty() && damage.areas.is_empty() {
            return Err(DamageRejection::NothingMoved);
        }
        let mut rows = Vec::new();
        self.add_node_damage(&mut rows, &damage.nodes, frame_area)?;
        self.finish_damage_plan(rows, &damage.areas, damage.nodes.is_empty(), frame_area)
    }

    /// Repaint exactly `areas`, which nothing but the tree inside them changed. The caret stays
    /// where it was unless a focused widget inside them places it.
    #[cfg(feature = "devtools")]
    pub(crate) fn plan_area_damage(
        &self,
        areas: &[crate::style::Rect],
        frame_area: crate::render::layout::Rect,
    ) -> Result<RowDamagePlan, DamageRejection> {
        self.validate_damage_surface(frame_area)?;
        self.finish_damage_plan(Vec::new(), areas, true, frame_area)
    }

    /// Repaint `rows` for the pictures a paint of them tells of. Their cells are as they were.
    #[cfg(feature = "terminal-core")]
    pub(super) fn plan_graphics_rows(
        &self,
        rows: Vec<u16>,
        frame_area: crate::render::layout::Rect,
    ) -> Option<RowDamagePlan> {
        self.validate_damage_surface(frame_area).ok()?;
        self.finish_damage_plan(rows, &[], true, frame_area).ok()
    }

    fn add_node_damage(
        &self,
        rows: &mut Vec<u16>,
        nodes: &[NodeId],
        frame_area: crate::render::layout::Rect,
    ) -> Result<(), DamageRejection> {
        let frame_top = i32::from(frame_area.y);
        let frame_bottom = frame_top + i32::from(frame_area.height);
        for id in nodes {
            if !self.core.tree.is_valid(*id) {
                return Err(DamageRejection::NodeMissing);
            }
            let rect = self.core.tree.node(*id).rect;
            rows.extend(
                (i32::from(rect.y)..i32::from(rect.y) + i32::from(rect.h))
                    .filter(|row| *row >= frame_top && *row < frame_bottom)
                    .map(|row| row as u16),
            );
        }
        Ok(())
    }

    fn finish_damage_plan(
        &self,
        mut rows: Vec<u16>,
        areas: &[crate::style::Rect],
        colours_only: bool,
        frame_area: crate::render::layout::Rect,
    ) -> Result<RowDamagePlan, DamageRejection> {
        let frame_top = i32::from(frame_area.y);
        let frame_bottom = frame_top + i32::from(frame_area.height);
        let mut areas = self.plan_areas(areas, &mut rows, frame_area);
        rows.sort_unstable();
        rows.dedup();
        areas.retain(|area| (area.top()..area.bottom()).any(|row| !rows.contains(&row)));
        if rows.is_empty() && areas.is_empty() {
            return Err(DamageRejection::NothingVisible);
        }

        // The caret is placed by whichever row paints the focused widget: the renderers record it
        // through `CursorPlacement` as that row is drawn, exactly as in a full paint. A caret on a
        // row the terminal did not damage would therefore never be recorded, and the draw would
        // have nothing to place - leaving the host caret wherever the last cell write left it.
        // Painting that one extra row is what lets the draw treat the recorded position as the
        // whole answer, including its decision *not* to show a caret at all.
        //
        // When only animation colours changed, nothing that moves or hides the caret did, so the
        // draw re-places it where the latest draw recorded it instead. Its row can be a long walk
        // through every pane on the screen, many times the cost of the colours themselves.
        let keeps_caret = colours_only;
        if !keeps_caret
            && let Some(caret) = self.incremental_cursor_position()
            && i32::from(caret.y) >= frame_top
            && i32::from(caret.y) < frame_bottom
            && !rows.contains(&caret.y)
            && !areas.iter().any(|area| area.contains(caret))
        {
            rows.push(caret.y);
            rows.sort_unstable();
        }

        let width = usize::from(frame_area.width);
        let painted = rows.len() * width
            + areas
                .iter()
                .map(|area| usize::from(area.width) * usize::from(area.height))
                .sum::<usize>();
        if rows.len() > usize::from(frame_area.height) / 2
            || painted > width * usize::from(frame_area.height) / 2
        {
            return Err(DamageRejection::DenseDamage);
        }
        let plan = RowDamagePlan {
            rows,
            areas,
            keeps_caret,
        };
        self.validate_rows_beside_overlays(&plan, frame_area)?;
        Ok(plan)
    }

    /// Bring damaged areas into the frame and into as few tree walks as they reasonably fit.
    ///
    /// An area whose edge would split a double-width glyph in the retained frame cannot be
    /// repainted on its own: its paint clips the glyph, and the half left outside would no longer
    /// match the host. Its rows are repainted whole instead, through `rows`.
    fn plan_areas(
        &self,
        areas: &[crate::style::Rect],
        rows: &mut Vec<u16>,
        frame_area: crate::render::layout::Rect,
    ) -> Vec<BufferRect> {
        let frame = crate::style::Rect {
            x: frame_area.x as i16,
            y: frame_area.y as i16,
            w: frame_area.width,
            h: frame_area.height,
        };
        let mut planned: Vec<BufferRect> = Vec::new();
        for area in areas {
            let area = area.intersection(&frame);
            if area.is_empty() {
                continue;
            }
            let area = BufferRect::new(area.x as u16, area.y as u16, area.w, area.h);
            merge_area(&mut planned, area);
        }
        let snapshot = self.presentation.frame.as_ref();
        // An area as wide as the frame is a band of rows, and bands already join their neighbours.
        planned.retain(|area| {
            let whole_rows = area.width >= frame_area.width
                || snapshot.is_some_and(|snapshot| splits_wide_glyph(snapshot, *area));
            if whole_rows {
                rows.extend(area.top()..area.bottom());
            }
            !whole_rows
        });
        planned
    }

    /// [`plan_live_damage`](Self::plan_live_damage) for terminal-only frames, logging any fallback.
    #[cfg(feature = "terminal-core")]
    pub(crate) fn prepare_terminal_damage_plan(
        &self,
        refresh: &LiveTerminalRefresh,
        frame_area: crate::render::layout::Rect,
    ) -> Option<RowDamagePlan> {
        match self.plan_live_damage(refresh, &PaintDamage::default(), frame_area) {
            Ok(plan) => Some(plan),
            Err(reason) => {
                crate::debug::internal_log!("[tui-lipan] terminal damage fallback: {reason:?}");
                None
            }
        }
    }
}

/// Only a physical terminal sends cells as they are painted. Other hosts
/// read the retained frame and damage after all the patches have landed.
pub(super) trait PatchTarget {
    fn scratch_frame(&mut self) -> crate::render::Frame<'_>;
    /// Return the painted buffer only once the target has accepted this patch.
    fn send_patch(&mut self, area: BufferRect) -> std::io::Result<&Buffer>;
}

impl PatchTarget for Buffer {
    fn scratch_frame(&mut self) -> crate::render::Frame<'_> {
        crate::render::Frame::new(self)
    }
    fn send_patch(&mut self, _: BufferRect) -> std::io::Result<&Buffer> {
        Ok(self)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<B: Backend> PatchTarget for Terminal<B> {
    fn scratch_frame(&mut self) -> crate::render::Frame<'_> {
        self.get_frame()
    }

    fn send_patch(&mut self, area: BufferRect) -> std::io::Result<&Buffer> {
        self.patch(area)
    }
}

/// Apply each patch before moving on to the next band.
pub(super) fn paint_plan(
    terminal: &mut impl PatchTarget,
    ctx: &RenderContext<'_>,
    mut snapshot: Option<&mut RetainedFrame>,
    frame_area: BufferRect,
    plan: &RowDamagePlan,
) -> std::io::Result<()> {
    for band in plan.bands(frame_area.height) {
        patch_rows(terminal, ctx, snapshot.as_deref_mut(), frame_area, band)?;
    }
    for &area in &plan.areas {
        let rows = area.top()..area.bottom();
        if !patch_area(terminal, ctx, snapshot.as_deref_mut(), area)? {
            // The new paint put a double-width glyph across the area's edge, so the rows
            // are painted whole instead.
            patch_rows(terminal, ctx, snapshot.as_deref_mut(), frame_area, rows)?;
        }
    }
    Ok(())
}

/// Repaint a band of physical rows in one tree walk and send only what changed to the host.
///
/// [`patch_area`] across the whole frame width, where no double-width glyph can be split.
///
pub(super) fn patch_rows(
    terminal: &mut impl PatchTarget,
    ctx: &RenderContext<'_>,
    snapshot: Option<&mut RetainedFrame>,
    frame_area: BufferRect,
    rows: std::ops::Range<u16>,
) -> std::io::Result<()> {
    let band = BufferRect::new(
        frame_area.x,
        rows.start,
        frame_area.width,
        rows.end.saturating_sub(rows.start),
    );
    paint_and_send(terminal, ctx, snapshot, band, false).map(|_| ())
}

/// Repaint one area of the frame in one tree walk and send only what changed to the host.
///
/// Returns `false`, having sent nothing and recorded nothing, when the new paint puts a
/// double-width glyph across the area's edge: half of it lies outside, so the area cannot be
/// brought to match on its own. The caller repaints its rows whole instead.
pub(super) fn patch_area(
    terminal: &mut impl PatchTarget,
    ctx: &RenderContext<'_>,
    snapshot: Option<&mut RetainedFrame>,
    area: BufferRect,
) -> std::io::Result<bool> {
    paint_and_send(terminal, ctx, snapshot, area, true)
}

/// Paint `area` and send what changed.
///
/// Only the destination is initialized. Both native and hosted scratch
/// can hold stale cells from previous full draws or other patches.
fn paint_and_send(
    terminal: &mut impl PatchTarget,
    ctx: &RenderContext<'_>,
    snapshot: Option<&mut RetainedFrame>,
    area: BufferRect,
    check_edges: bool,
) -> std::io::Result<bool> {
    if area.is_empty() {
        return Ok(true);
    }

    let splits = {
        let mut frame = terminal.scratch_frame();
        // A region has no root fill of its own. Erase old glyphs and
        // supply the viewport background in the same pass.
        frame.begin_region(
            area,
            crate::render::common::current_render_screen_background().unwrap_or_default(),
        );
        render_regions(
            &mut frame,
            ctx,
            &[crate::style::Rect {
                x: area.x as i16,
                y: area.y as i16,
                w: area.width,
                h: area.height,
            }],
        );
        // The cells left of the area are not painted here and still hold what the host shows,
        // which `plan_areas` checked. The paint can only put a new glyph across the right edge.
        check_edges && spills_right(frame.buffer_mut(), area)
    };

    if !splits {
        // On output failure the terminal invalidates and clears the whole scratch buffer.
        let painted = terminal.send_patch(area)?;
        if let Some(snapshot) = snapshot {
            snapshot.patch_area(painted, area);
        }
    }
    // Protocol payloads can be large. Release them as soon as the patch
    // has been sent, without visiting the logical cells a second time.
    terminal.scratch_frame().buffer_mut().reset_graphics();
    Ok(!splits)
}

/// A forced-width glyph may reach across a boundary from several columns away.
fn splits_wide_glyph(buffer: &Buffer, area: BufferRect) -> bool {
    (area.top()..area.bottom()).any(|y| {
        buffer
            .cell((area.left(), y))
            .is_some_and(|cell| cell.offset() != 0)
    }) || spills_right(buffer, area)
}

fn spills_right(buffer: &Buffer, area: BufferRect) -> bool {
    (area.top()..area.bottom()).any(|y| {
        buffer
            .cell((area.right(), y))
            .is_some_and(|cell| cell.offset() != 0)
    })
}

/// Add `area` to `planned`, joining it with any area it overlaps or adjoins when one rectangle
/// around both wastes little: each area is a tree walk of its own, and every cell joined in is
/// painted and compared for nothing.
fn merge_area(planned: &mut Vec<BufferRect>, mut area: BufferRect) {
    let cells = |rect: BufferRect| u32::from(rect.width) * u32::from(rect.height);
    loop {
        let joined = planned.iter().position(|known| {
            let grown = BufferRect::new(
                known.x.saturating_sub(1),
                known.y.saturating_sub(1),
                known.width.saturating_add(2),
                known.height.saturating_add(2),
            );
            let bounds = known.union(area);
            grown.intersects(area) && cells(bounds) * 4 <= (cells(*known) + cells(area)) * 5
        });
        match joined {
            Some(index) => area = planned.swap_remove(index).union(area),
            None => break,
        }
    }
    planned.push(area);
}
