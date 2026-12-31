//! Splitting eligible overlay roots into separate presentation surfaces for multi-surface hosts.
//!
//! Follows the merge-first rule: an overlay becomes its own surface only when nothing painted
//! above it reads its cells and nothing in its own paint reads cells beneath it, except for what
//! the host can compose itself: unpainted cells and glass (see [`split_from_below`]). Overlays that
//! must merge — along with everything below them so Z-order is preserved — paint into surface 0.

use crate::render::Frame;
use crate::render::buffer::Buffer;
use crate::render::layout::{Position, Rect as BufferRect};
use crate::render::style::Color as RColor;
use std::cell::Cell as StdCell;

use crate::app::presentation::{
    OverlaySurfaceKey, PaintedOverlay, RetainedOverlayInfo, ScrollSurfaceMeta, SurfaceGeometry,
};
use crate::app::runner::scroll_input::{ActivePixelScroll, scroll_bounds_for_node};
use crate::core::node::{NodeId, NodeKind, NodeTree, OverlayAnimationSource, OverlayRoot};
use crate::host::{
    BackdropChannels, BackdropTransform, Cursor, PixelPoint, PixelRect, PixelSize, SurfaceGlass,
    SurfaceShadow,
};
use crate::overlay::{OverlayId, OverlayLayer};
use crate::render::common::{
    apply_effect_style_clipped, apply_visual_effects_over_backdrop,
    current_render_screen_background, from_cell_color, has_render_highlight, paint_to_cell_bg,
    push_render_terminal_bg, push_surface_caret_origin, to_cell_color,
};
use crate::render::glyph_paint_cache::ActiveMemoGuard;
use crate::render::image_target::ImageTarget;
use crate::render::renderers::document_view::{DocumentViewContentOverride, DocumentViewRenderCtx};
#[cfg(feature = "image")]
use crate::render::renderers::image::ImagePaintState;
#[cfg(feature = "terminal")]
use crate::render::renderers::terminal::render_terminal_content_only;
use crate::render::renderers::text_area::TextAreaContentOverride;
use crate::style::resolve::resolve_base_style;
use crate::style::{Color, ColorTransform, Paint, Rect, ScrollbarVariant, Style};

use super::offset::RenderOffset;
use super::overlay::{
    OverlayClearRestoreMode, is_clear_equivalent, overlay_clear_restore_mode,
    overlay_surface_alpha, overlay_surface_node, scale_transform_for_opacity,
};
use super::{
    RenderContext, RenderState, apply_overlay_ancestor_effect_scopes, build_focus_chain,
    collect_overlay_nodes, extra_root_wrapper_children, overlay_animation_frame,
    overlay_paint_offset, overlay_slide_offset, overlay_visibility,
    paint_with_overlay_limit_and_skips, preedit, render_offset_for_node, render_subtree,
    render_subtree_skipping,
};

mod pane_chrome;

use pane_chrome::{Chrome, pane_backing_size};

/// Result of painting one frame for a multi-surface host.
pub(crate) struct HostSurfacePaint {
    /// Split overlays painted into their own local buffers, ordered back to front.
    pub(crate) overlays: Vec<PaintedOverlay>,
    /// Caret placed inside a split overlay: `(overlay key, surface-local position, screen position)`.
    pub(crate) overlay_cursor: Option<(OverlaySurfaceKey, Position, Position)>,
    /// Where that caret comes to rest once its overlay's entry or exit slide ends: a cursor trail
    /// aims here, so it does not chase the overlay while it slides.
    pub(crate) caret_settles_at: Option<Position>,
}

/// Paint surface 0 into `f` and any eligible top-suffix overlays, animating terminal panes, and
/// active pixel-scrolling viewports into their own local buffers.
pub(crate) fn render_host_surfaces(
    f: &mut crate::render::Frame<'_>,
    ctx: &RenderContext<'_>,
    max_surfaces: usize,
    cell_size: PixelSize,
    pixel_scroll: Option<ActivePixelScroll>,
) -> HostSurfacePaint {
    let tree = ctx.tree;
    let total_overlays = tree.overlay_roots().len();
    let pane_candidates = if max_surfaces > 1 {
        collect_animating_pane_candidates(tree, pixel_scroll.map(|ps| ps.node))
    } else {
        Vec::new()
    };

    if !can_split_frame(ctx, max_surfaces, pixel_scroll, !pane_candidates.is_empty()) {
        finish_base_surface(f, ctx, total_overlays, &[]);
        return HostSurfacePaint {
            overlays: Vec::new(),
            overlay_cursor: None,
            caret_settles_at: None,
        };
    }

    let content = f.area();
    let content_rect = Rect {
        x: content.x as i16,
        y: content.y as i16,
        w: content.width,
        h: content.height,
    };
    let overlays = tree.overlay_roots();
    let focus_chain = build_focus_chain(tree, ctx.focused);

    let max_extra = max_surfaces.saturating_sub(1);
    let mut cand_start = total_overlays;
    let mut visible_candidates = 0usize;
    for index in (0..total_overlays).rev() {
        let is_noop = overlay_is_invisible_noop(tree, &overlays[index]);
        if !is_noop && visible_candidates >= max_extra {
            break;
        }
        if !is_noop && !overlay_pre_eligible(tree, &overlays[index], content_rect) {
            break;
        }
        if !is_noop {
            visible_candidates += 1;
        }
        cand_start = index;
        // A spotlight reads everything below the dialog. Keep those cells together on
        // surface 0 so the backdrop can exclude the keyed regions in a single pass.
        if !is_noop && spotlight_backdrop(&overlays[index]) {
            break;
        }
    }

    if cand_start >= total_overlays && pixel_scroll.is_none() && pane_candidates.is_empty() {
        finish_base_surface(f, ctx, total_overlays, &[]);
        return HostSurfacePaint {
            overlays: Vec::new(),
            overlay_cursor: None,
            caret_settles_at: None,
        };
    }

    // Paint overlay candidates top-down so the first post-paint rejection cleanly bounds the split suffix.
    // Only the lowest split overlay can leave its backdrop on the base surface.
    let mut painted_rev = Vec::with_capacity(total_overlays.saturating_sub(cand_start));
    let mut split_start = cand_start;
    for index in (cand_start..total_overlays).rev() {
        if overlay_is_invisible_noop(tree, &overlays[index]) {
            continue;
        }
        match paint_overlay_surface(&overlays[index], ctx, &focus_chain, content_rect, cell_size) {
            Some(painted) => painted_rev.push((index, painted)),
            None => {
                split_start = index + 1;
                break;
            }
        }
    }
    painted_rev.reverse();

    // A split dialog with a spotlight still paints its backdrop above the base tree.
    let can_promote_base = split_start == 0 && !overlays.first().is_some_and(spotlight_backdrop);
    #[cfg_attr(not(feature = "terminal"), allow(unused_mut))]
    let mut promoted_pane_ids: Vec<NodeId> = Vec::new();
    let mut painted_panes: Vec<LocalOverlayResult> = Vec::new();
    if can_promote_base && !pane_candidates.is_empty() {
        let budget = max_extra
            .saturating_sub(painted_rev.len())
            .saturating_sub(usize::from(pixel_scroll.is_some()));
        if budget > 0 {
            let mut remaining = budget;
            let mut eligible: Vec<NodeId> = pane_candidates
                .iter()
                .rev()
                .copied()
                .take_while(|&id| {
                    let cost = 1 + Chrome::for_pane(tree, id).edges().count();
                    if cost > remaining {
                        return false;
                    }
                    remaining -= cost;
                    true
                })
                .collect();
            eligible.reverse();
            // Drop any candidate overlapped by a later non-promoted base-tree node.
            loop {
                let before = eligible.len();
                let snapshot = eligible.clone();
                eligible.retain(|&pane_id| {
                    let vis_rect = pane_visual_cell_rect(tree, pane_id, content_rect);
                    !has_later_overlapping_node_skipping(
                        tree, tree.root, pane_id, vis_rect, &snapshot,
                    )
                });
                if eligible.len() == before {
                    break;
                }
            }
            // Deepest first: a pane that holds another promoted pane leaves it out of its own
            // cells, which it can only do once it knows the inner one got a surface.
            let mut painted = Vec::with_capacity(eligible.len());
            for &pane_id in eligible.iter().rev() {
                let inner: Vec<NodeId> = promoted_pane_ids
                    .iter()
                    .copied()
                    .filter(|&id| subtree_contains_node(tree, pane_id, id))
                    .collect();
                if let Some(results) =
                    paint_pane_surface(pane_id, ctx, &focus_chain, content_rect, cell_size, &inner)
                {
                    promoted_pane_ids.push(pane_id);
                    painted.push(results);
                }
            }
            // Back to tree order, so a pane's surfaces sit above the pane that holds it.
            for mut results in painted.into_iter().rev() {
                painted_panes.append(&mut results);
            }
        }
    }

    finish_base_surface(f, ctx, split_start, &promoted_pane_ids);

    let mut overlay_cursor = None;
    let mut caret_settles_at = None;
    let mut overlays_out = Vec::with_capacity(
        painted_panes.len() + painted_rev.len() + usize::from(pixel_scroll.is_some()),
    );
    let mut overlay_indices = Vec::with_capacity(painted_rev.len());
    for (overlay_index, item) in painted_rev {
        if let Some((local, screen)) = item.cursor {
            overlay_cursor = Some((item.painted.key, local, screen));
            caret_settles_at = Some(item.caret_settles_at.unwrap_or(screen));
        }
        overlay_indices.push(overlay_index);
        overlays_out.push(item.painted);
    }

    let pane_count = painted_panes.len();
    let mut pane_cursor = None;
    let mut pane_surfaces = Vec::with_capacity(pane_count);
    for item in painted_panes {
        if let Some((local, screen)) = item.cursor {
            pane_cursor = Some((item.painted.key, local, screen));
        }
        pane_surfaces.push(item.painted);
    }
    if overlay_cursor.is_none() {
        overlay_cursor = pane_cursor;
        caret_settles_at = pane_cursor.map(|(_, _, screen)| screen);
    }

    // Splice promoted panes above surface 0 and below all split overlays.
    let mut combined = Vec::with_capacity(pane_surfaces.len() + overlays_out.len() + 1);
    combined.extend(pane_surfaces);
    combined.extend(overlays_out);
    overlays_out = combined;

    if let Some(ps) = pixel_scroll
        && overlays_out.len() < max_extra
        && let Some((raw_insert_at, owner_root)) =
            scroll_surface_insert_pos(tree, overlays, can_promote_base, &overlay_indices, ps.node)
        && (raw_insert_at == 0 || !shows_below(&overlays_out[pane_count + raw_insert_at - 1]))
        && let Some(scroll_result) =
            paint_scroll_surface(ps, owner_root, ctx, &focus_chain, content_rect, cell_size)
    {
        if overlay_cursor.is_none()
            && let Some((local, screen)) = scroll_result.cursor
        {
            overlay_cursor = Some((scroll_result.painted.key, local, screen));
            caret_settles_at = Some(screen);
        }
        let insert_at = if raw_insert_at == 0 {
            0
        } else {
            raw_insert_at + pane_count
        };
        overlays_out.insert(insert_at, scroll_result.painted);
    }

    HostSurfacePaint {
        overlays: overlays_out,
        overlay_cursor,
        caret_settles_at,
    }
}

fn finish_base_surface(
    f: &mut crate::render::Frame<'_>,
    ctx: &RenderContext<'_>,
    overlay_limit: usize,
    skip_subtrees: &[NodeId],
) {
    #[cfg(feature = "image")]
    let images = paint_with_overlay_limit_and_skips(f, ctx, overlay_limit, skip_subtrees, true);
    #[cfg(not(feature = "image"))]
    paint_with_overlay_limit_and_skips(f, ctx, overlay_limit, skip_subtrees, true);
    preedit::paint(
        f.buffer_mut(),
        ctx.cursor_position,
        super::preedit_selection_style(ctx),
    );
    #[cfg(feature = "image")]
    images.finish(&ctx.images, f.buffer_mut());
    let area = f.area();
    f.buffer_mut().normalize(area);
}

/// Whether the frame as a whole has no post-overlay chrome that must sit above all overlays.
fn can_split_frame(
    ctx: &RenderContext<'_>,
    max_surfaces: usize,
    pixel_scroll: Option<ActivePixelScroll>,
    has_animating_panes: bool,
) -> bool {
    if max_surfaces <= 1
        || (ctx.tree.overlay_roots().is_empty() && pixel_scroll.is_none() && !has_animating_panes)
    {
        return false;
    }
    if ctx.drag_preview_label.is_some()
        || ctx.drag_preview_snapshot_rect.is_some()
        || ctx.drag_preview_node.is_some()
        || has_render_highlight()
        || preedit::showing()
    {
        return false;
    }
    if let Some((_base, extra)) = extra_root_wrapper_children(ctx.tree)
        && ctx.tree.is_valid(extra)
        && !collect_overlay_nodes(ctx.tree).contains(&extra)
    {
        return false;
    }
    true
}

pub(super) fn overlay_key(overlay: &OverlayRoot) -> OverlaySurfaceKey {
    match overlay.overlay_id {
        Some(id) => OverlaySurfaceKey::Managed(id),
        None => OverlaySurfaceKey::Node(overlay.id),
    }
}

/// An overlay at zero opacity with no custom effect paints nothing (both backdrop and content
/// restore what was beneath them), so it neither needs a surface nor blocks overlays below it.
pub(super) fn overlay_is_invisible_noop(tree: &NodeTree, overlay: &OverlayRoot) -> bool {
    if !tree.is_valid(overlay.id) {
        return true;
    }
    let animation = overlay_animation_frame(tree, overlay);
    if animation.is_some_and(|(recipe, _)| recipe.paints_effect()) {
        return false;
    }
    overlay_visibility(tree, overlay) <= f32::EPSILON
}

/// How far, in cells, the overlay's entry or exit animation has slid it from where it rests.
fn overlay_slide_fraction(tree: &NodeTree, overlay: &OverlayRoot) -> (f32, f32) {
    overlay_animation_frame(tree, overlay)
        .filter(|(recipe, _)| recipe.slides())
        .map(|(recipe, context)| {
            let rect = tree.node(overlay.id).rect;
            recipe.slide_offset_fractional(context.progress, rect.w, rect.h)
        })
        .unwrap_or((0.0, 0.0))
}

fn overlay_fractional_offset(tree: &NodeTree, overlay: &OverlayRoot) -> (f32, f32) {
    let (sx, sy) = overlay_slide_fraction(tree, overlay);
    let (ax, ay) = match &tree.node(overlay.id).kind {
        NodeKind::Animated(animated) => animated.visual_position_offset(),
        _ => (0.0, 0.0),
    };
    (sx + ax, sy + ay)
}

fn overlay_content_opacity(tree: &NodeTree, overlay: &OverlayRoot) -> f32 {
    let animation = overlay_animation_frame(tree, overlay);
    if animation.is_some_and(|(recipe, _)| recipe.paints_effect()) {
        1.0
    } else {
        overlay_visibility(tree, overlay)
    }
}

/// A host transform covers the whole viewport. Only the base painter can leave holes in it.
pub(super) fn spotlight_backdrop(overlay: &OverlayRoot) -> bool {
    !overlay.backdrop_spotlight.is_empty()
        && overlay.backdrop.is_some_and(|style| !style.is_empty())
}

/// The host transform, if any. An outer `None` requires merging the whole overlay.
fn compositable_backdrop(
    tree: &NodeTree,
    overlay: &OverlayRoot,
) -> Option<(Option<BackdropTransform>, BackdropChannels)> {
    let Some(style) = overlay.backdrop.filter(|style| !style.is_empty()) else {
        return Some((None, BackdropChannels::Background));
    };
    if spotlight_backdrop(overlay) {
        return Some((None, BackdropChannels::Background));
    }
    // `transform_bg` reaches backgrounds only; `dim_by` (or the same transform on both channels)
    // reaches text too.
    let bg_transform = style.bg_transform?;
    let channels = match style.fg_transform {
        None if style.dim_amount.is_none() => BackdropChannels::Background,
        Some(fg) if fg == bg_transform => match (bg_transform.resolved(), style.dim_amount) {
            (_, None) => BackdropChannels::All,
            (ColorTransform::Dim(amount), Some(dim))
                if (amount.resolved() - dim).abs() <= f32::EPSILON =>
            {
                BackdropChannels::All
            }
            _ => return None,
        },
        _ => return None,
    };
    if style.fg.is_some()
        || style.bg.is_some()
        || style.contrast_policy.is_some()
        || style.bold.is_some()
        || style.dim.is_some()
        || style.italic.is_some()
        || style.underline.is_some()
        || style.reverse.is_some()
        || style.strikethrough.is_some()
        || style.underline_color.is_some()
    {
        return None;
    }
    // tint_by records the same fixed tint both in the cell painter's hook and in
    // both transforms. The host can apply that once, just as the cell painter does.
    if let Some((color, amount)) = style.tint
        && (channels != BackdropChannels::All
            || bg_transform != ColorTransform::tint(color, amount))
    {
        return None;
    }
    let transform = bg_transform.resolved();
    let overlay_opacity = overlay_visibility(tree, overlay).clamp(0.0, 1.0);
    let scaled = scale_transform_for_opacity(transform, overlay_opacity);
    match scaled {
        ColorTransform::Dim(amount) => {
            let amount = amount.resolved().clamp(0.0, 1.0);
            Some((
                (amount > 0.0).then_some(BackdropTransform::Dim(amount)),
                channels,
            ))
        }
        ColorTransform::Tint(color, amount) => {
            if matches!(color, Color::Reset | Color::Backdrop | Color::Transparent) {
                return Some((None, channels));
            }
            let amount = amount.resolved().clamp(0.0, 1.0);
            Some((
                (amount > 0.0).then_some(BackdropTransform::Tint { color, amount }),
                channels,
            ))
        }
        _ => None,
    }
}

fn overlay_pre_eligible(tree: &NodeTree, overlay: &OverlayRoot, content_rect: Rect) -> bool {
    if overlay_is_invisible_noop(tree, overlay) {
        return true;
    }
    if !tree.is_valid(overlay.id) {
        return false;
    }
    if compositable_backdrop(tree, overlay).is_none() {
        return false;
    }
    let animation = overlay_animation_frame(tree, overlay);
    if animation.is_some_and(|(recipe, context)| {
        recipe.uses_backdrop_effect()
            || recipe
                .effect_at(context)
                .as_ref()
                .is_some_and(crate::style::VisualEffect::uses_backdrop)
    }) {
        return false;
    }

    let restore_mode = overlay_clear_restore_mode(overlay_surface_node(tree, overlay.id));
    if ancestor_effect_scope_blocks_split(tree, overlay.id, restore_mode) {
        return false;
    }

    let (fx, fy) = overlay_fractional_offset(tree, overlay);
    let is_moving = fx.abs() > f32::EPSILON || fy.abs() > f32::EPSILON;
    let paint_offset = overlay_paint_offset(tree, overlay);
    let overlay_rect = paint_offset.apply_to_rect(tree.node(overlay.id).rect);
    if overlay_rect.w == 0 || overlay_rect.h == 0 {
        return false;
    }
    // At rest, an overlay overflowing the viewport merges so wide-glyph edge clipping stays
    // identical to the one-surface renderer.
    if !is_moving && !rect_contains(content_rect, overlay_rect) {
        return false;
    }
    let slide_offset = overlay_slide_offset(tree, overlay);
    subtree_fits_inside(tree, overlay.id, slide_offset, overlay_rect)
}

fn ancestor_effect_scope_blocks_split(
    tree: &NodeTree,
    overlay_root: NodeId,
    restore_mode: OverlayClearRestoreMode,
) -> bool {
    let mut parent = tree.node(overlay_root).parent;
    while let Some(id) = parent {
        if !tree.is_valid(id) {
            break;
        }
        let node = tree.node(id);
        if let NodeKind::EffectScope(scope) = &node.kind
            && !scope.effects.is_empty()
            && (restore_mode != OverlayClearRestoreMode::Opaque
                || scope.effects.iter().any(|e| e.uses_backdrop()))
        {
            return true;
        }
        parent = node.parent;
    }
    false
}

fn rect_contains(outer: Rect, inner: Rect) -> bool {
    let outer_r = i32::from(outer.x) + i32::from(outer.w);
    let outer_b = i32::from(outer.y) + i32::from(outer.h);
    let inner_r = i32::from(inner.x) + i32::from(inner.w);
    let inner_b = i32::from(inner.y) + i32::from(inner.h);
    i32::from(inner.x) >= i32::from(outer.x)
        && i32::from(inner.y) >= i32::from(outer.y)
        && inner_r <= outer_r
        && inner_b <= outer_b
}

fn subtree_fits_inside(
    tree: &NodeTree,
    root: NodeId,
    slide_offset: RenderOffset,
    bounds: Rect,
) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !tree.is_valid(id) {
            continue;
        }
        let node = tree.node(id);
        let rect = render_offset_for_node(tree, id)
            .add(slide_offset)
            .apply_to_rect(node.rect);
        if rect.w > 0 && rect.h > 0 && !rect_contains(bounds, rect) {
            return false;
        }
        stack.extend(node.children.iter().copied());
    }
    true
}

struct LocalOverlayResult {
    painted: PaintedOverlay,
    cursor: Option<(Position, Position)>,
    /// The caret's screen position once the overlay's slide ends, when it slides.
    caret_settles_at: Option<Position>,
}

/// What an overlay's local paint leaves for the host to compose with the surfaces below.
struct ReadsBelow {
    glass: Option<SurfaceGlass>,
    unpainted: bool,
}

impl ReadsBelow {
    fn any(&self) -> bool {
        self.glass.is_some() || self.unpainted
    }
}

/// Hand the cells of a freshly painted overlay that depend on what it covers over to the host.
///
/// The one-surface renderer reads the cells below in three cases, which a surface describes instead
/// of baking them in: a translucent panel blends with the backgrounds below, a cell without a
/// background takes the one below, and an overlay with a transparent root shows whole cells below
/// where it painted none. The first two become [`SurfaceGlass`], the last transparent cells.
///
/// `None` when a cell needs something else from below, so the overlay has to merge.
fn split_from_below(
    cells: &mut Buffer,
    restore_mode: OverlayClearRestoreMode,
    surface_alpha: Option<Paint>,
    terminal_bg: Option<RColor>,
) -> Option<ReadsBelow> {
    if restore_mode == OverlayClearRestoreMode::Opaque {
        return Some(ReadsBelow {
            glass: None,
            unpainted: false,
        });
    }
    let mut unpainted = false;
    let mut inherits = false;
    let see_through = restore_mode == OverlayClearRestoreMode::PreserveForeground;
    for cell in cells.as_mut_slice() {
        if see_through && is_clear_equivalent(cell) {
            cell.transparent = true;
            unpainted = true;
            continue;
        }
        // Text without a color of its own would take that of the text it replaces.
        if see_through && cell.fg == RColor::Reset && !cell.symbol().trim().is_empty() {
            return None;
        }
        inherits |= cell.bg == RColor::Reset;
    }
    let panel = match surface_alpha {
        Some(paint) => {
            let color = paint.color();
            // Without a concrete color, how the panel mixes is up to the terminal.
            color.to_rgb()?;
            let flattened = paint_to_cell_bg(paint, terminal_bg.map(from_cell_color))?;
            (cells.as_slice().iter())
                .any(|cell| cell.bg == flattened)
                .then(|| SurfaceGlass {
                    cells: from_cell_color(flattened),
                    color,
                    alpha: paint.alpha(),
                })
        }
        None => None,
    };
    let glass = match (panel, inherits) {
        (panel, false) => panel,
        (None, true) => Some(SurfaceGlass::INHERITED),
        // A surface has one kind of glass.
        (Some(_), true) => return None,
    };
    Some(ReadsBelow { glass, unpainted })
}

/// `glass` after `style` was applied to every cell of its surface, or `None` when the style
/// painted a solid background over it.
fn styled_glass(
    glass: SurfaceGlass,
    style: Style,
    terminal_bg: Option<RColor>,
) -> Option<SurfaceGlass> {
    if style.bg.is_some() {
        return None;
    }
    let styled = |color: Color| {
        let mut probe = Buffer::empty(BufferRect::new(0, 0, 1, 1));
        probe[(0, 0)].set_bg(to_cell_color(color));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        };
        let mut frame = Frame::new(&mut probe);
        apply_effect_style_clipped(&mut frame, bounds, style, None, terminal_bg);
        from_cell_color(probe[(0, 0)].bg)
    };
    Some(SurfaceGlass {
        cells: styled(glass.cells),
        color: styled(glass.color),
        alpha: glass.alpha,
    })
}

fn paint_overlay_surface(
    overlay: &OverlayRoot,
    ctx: &RenderContext<'_>,
    focus_chain: &[NodeId],
    content_rect: Rect,
    cell_size: PixelSize,
) -> Option<LocalOverlayResult> {
    let tree = ctx.tree;
    let animation = overlay_animation_frame(tree, overlay);
    let custom_effect = animation.and_then(|(recipe, context)| recipe.effect_at(context));
    let surface_node = overlay_surface_node(tree, overlay.id);
    let restore_mode = overlay_clear_restore_mode(surface_node);
    let surface_alpha = overlay_surface_alpha(surface_node);
    let mut glass;

    let paint_offset = overlay_paint_offset(tree, overlay);
    let base_rect = tree.node(overlay.id).rect;
    let overlay_rect = paint_offset.apply_to_rect(base_rect);
    let (anim_x, anim_y) = match &tree.node(overlay.id).kind {
        NodeKind::Animated(animated) => animated.visual_position_offset_cells(),
        _ => (0, 0),
    };
    let local_offset = RenderOffset::from_cells(
        -i32::from(base_rect.x) - i32::from(anim_x),
        -i32::from(base_rect.y) - i32::from(anim_y),
    );
    let local_bounds = Rect {
        x: 0,
        y: 0,
        w: overlay_rect.w,
        h: overlay_rect.h,
    };
    let pre_clip = Rect {
        x: anim_x.saturating_neg(),
        y: anim_y.saturating_neg(),
        w: overlay_rect.w,
        h: overlay_rect.h,
    };

    let local_mouse_pos = ctx.mouse_pos.and_then(|(mx, my)| {
        let lx = i32::from(mx) - i32::from(overlay_rect.x);
        let ly = i32::from(my) - i32::from(overlay_rect.y);
        (lx >= 0 && ly >= 0 && lx < i32::from(overlay_rect.w) && ly < i32::from(overlay_rect.h))
            .then_some((lx as u16, ly as u16))
    });
    let local_cursor = StdCell::new(None);
    let local_images = ImageTarget::host(cell_size);
    let local_ctx = RenderContext {
        tree: ctx.tree,
        focused: ctx.focused,
        static_caret_node: ctx.static_caret_node,
        hovered: ctx.hovered,
        mouse_pos: local_mouse_pos,
        suppress_pointer_item_hover_nodes: ctx.suppress_pointer_item_hover_nodes,
        blink_visible: ctx.blink_visible,
        effect_phase: ctx.effect_phase,
        copy_feedback: ctx.copy_feedback,
        copy_feedback_style: ctx.copy_feedback_style,
        images_enabled: ctx.images_enabled,
        contrast_policy: ctx.contrast_policy,
        read_only_selection: ctx.read_only_selection,
        scrollbar_metrics_cache: ctx.scrollbar_metrics_cache,
        overlay_bg_snapshot: ctx.overlay_bg_snapshot,
        join_index: ctx.join_index,
        cursor_position: &local_cursor,
        terminal_bg: ctx.terminal_bg,
        drag_preview_label: None,
        drag_preview_at_mouse: false,
        drag_preview_snapshot_rect: None,
        drag_preview_node: None,
        dnd_snapshot_cells: ctx.dnd_snapshot_cells,
        drag_preview_max_width: None,
        drag_preview_max_height: None,
        drag_preview_grab_offset: None,
        drop_slot_source_preview_rect: None,
        paint_glyph_caches: ctx.paint_glyph_caches.clone(),
        images: local_images.clone(),
    };

    let local_area = BufferRect::new(0, 0, overlay_rect.w, overlay_rect.h);
    let mut cells = Buffer::empty(local_area);
    {
        let _terminal_bg_scope = push_render_terminal_bg(local_ctx.terminal_bg);
        let _caret_origin = push_surface_caret_origin(
            i32::from(base_rect.x) + i32::from(anim_x),
            i32::from(base_rect.y) + i32::from(anim_y),
        );
        let _memo_guard = ActiveMemoGuard::install(local_ctx.paint_glyph_caches.clone());
        let mut frame = Frame::new(&mut cells);
        let mut state = RenderState {
            f: &mut frame,
            ctx: &local_ctx,
            focus_chain,
            content: local_area,
            native_panes: false,
            #[cfg(feature = "image")]
            images: ImagePaintState::begin(&local_ctx.images, None),
        };
        #[cfg(feature = "image")]
        state
            .images
            .set_pending_effects(super::pending_image_effects_with_offset(
                tree,
                overlay.id,
                pre_clip,
                local_area,
                local_ctx.terminal_bg,
                local_offset,
            ));
        render_subtree(&mut state, overlay.id, Some(pre_clip), local_offset);
        apply_overlay_ancestor_effect_scopes(&mut state, overlay.id, local_bounds, local_bounds);
        let reads_below = split_from_below(
            state.f.buffer_mut(),
            restore_mode,
            surface_alpha,
            local_ctx.terminal_bg,
        )?;
        // An effect may turn glass, or a cell it should leave alone, into any color.
        if reads_below.any() && custom_effect.is_some() {
            return None;
        }
        glass = reads_below.glass;
        if overlay.copy_feedback_active {
            let style = local_ctx.copy_feedback_style;
            apply_effect_style_clipped(
                state.f,
                local_bounds,
                style,
                Some(local_bounds),
                local_ctx.terminal_bg,
            );
            glass = glass.and_then(|glass| styled_glass(glass, style, local_ctx.terminal_bg));
        }
        if let Some(effect) = custom_effect {
            apply_visual_effects_over_backdrop(
                state.f,
                local_bounds,
                std::slice::from_ref(&effect),
                local_ctx.effect_phase,
                Some(local_bounds),
                local_ctx.terminal_bg,
                None,
            );
        }
        #[cfg(feature = "image")]
        state.images.finish(&local_ctx.images, state.f.buffer_mut());
        state.f.buffer_mut().normalize(local_area);
    }

    let geom = compute_overlay_geometry(tree, overlay, content_rect, cell_size)?;
    let raw_local_cursor = local_cursor.get();
    let cursor = raw_local_cursor.and_then(|pos| {
        clip_surface_cursor(pos, geom.origin, geom.clip, content_rect, cell_size)
            .map(|screen| (pos, screen))
    });
    let caret_settles_at = raw_local_cursor.and_then(|pos| {
        let (sx, sy) = overlay_slide_fraction(tree, overlay);
        let dx = (sx * cell_size.width.max(1) as f32).round() as i32;
        let dy = (sy * cell_size.height.max(1) as f32).round() as i32;
        let origin = PixelPoint {
            x: geom.origin.x - dx,
            y: geom.origin.y - dy,
        };
        let clip = PixelRect {
            x: geom.clip.x - dx,
            y: geom.clip.y - dy,
            ..geom.clip
        };
        clip_surface_cursor(pos, origin, clip, content_rect, cell_size)
    });

    Some(LocalOverlayResult {
        painted: PaintedOverlay {
            key: overlay_key(overlay),
            origin: geom.origin,
            clip: geom.clip,
            opacity: geom.opacity,
            backdrop: geom.backdrop,
            backdrop_channels: geom.backdrop_channels,
            corner_radius: geom.corner_radius,
            shadow: geom.shadow,
            shadow_clip: geom.shadow_clip,
            chrome_box: geom.chrome_box,
            glass,
            scroll_meta: None,
            local_cursor: raw_local_cursor,
            cells,
            images: local_images,
        },
        cursor,
        caret_settles_at,
    })
}

fn clip_surface_cursor(
    local: Position,
    origin: PixelPoint,
    clip: PixelRect,
    content_rect: Rect,
    cell_size: PixelSize,
) -> Option<Position> {
    let cw = i64::from(cell_size.width.max(1));
    let ch = i64::from(cell_size.height.max(1));
    let px = i64::from(origin.x) + i64::from(local.x) * cw + cw / 2;
    let py = i64::from(origin.y) + i64::from(local.y) * ch + ch / 2;
    let clip_l = i64::from(clip.x);
    let clip_t = i64::from(clip.y);
    let clip_r = clip_l + i64::from(clip.width);
    let clip_b = clip_t + i64::from(clip.height);
    let inside = px >= clip_l && px < clip_r && py >= clip_t && py < clip_b;
    if !inside {
        return None;
    }
    let sx = (px.div_euclid(cw) + i64::from(content_rect.x)).clamp(0, i64::from(u16::MAX)) as u16;
    let sy = (py.div_euclid(ch) + i64::from(content_rect.y)).clamp(0, i64::from(u16::MAX)) as u16;
    Some(Position::new(sx, sy))
}

fn compute_overlay_geometry(
    tree: &NodeTree,
    overlay: &OverlayRoot,
    content_rect: Rect,
    cell_size: PixelSize,
) -> Option<SurfaceGeometry> {
    if !tree.is_valid(overlay.id) {
        return None;
    }
    let (backdrop, backdrop_channels) = compositable_backdrop(tree, overlay)?;
    let base_rect = tree.node(overlay.id).rect;
    let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
    let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
    let (fx, fy) = overlay_fractional_offset(tree, overlay);
    let ox_px = (i32::from(base_rect.x) - i32::from(content_rect.x))
        .saturating_mul(cw)
        .saturating_add((fx * cw as f32).round() as i32);
    let oy_px = (i32::from(base_rect.y) - i32::from(content_rect.y))
        .saturating_mul(ch)
        .saturating_add((fy * ch as f32).round() as i32);
    let origin = PixelPoint { x: ox_px, y: oy_px };

    let vp_w = i64::from(content_rect.w) * i64::from(cell_size.width.max(1));
    let vp_h = i64::from(content_rect.h) * i64::from(cell_size.height.max(1));
    let surf_l = i64::from(ox_px);
    let surf_t = i64::from(oy_px);
    let surf_r = surf_l + i64::from(base_rect.w) * i64::from(cell_size.width.max(1));
    let surf_b = surf_t + i64::from(base_rect.h) * i64::from(cell_size.height.max(1));
    let clip_l = surf_l.clamp(0, vp_w);
    let clip_t = surf_t.clamp(0, vp_h);
    let clip_r = surf_r.clamp(0, vp_w);
    let clip_b = surf_b.clamp(0, vp_h);
    let clip = PixelRect {
        x: clip_l as i32,
        y: clip_t as i32,
        width: (clip_r - clip_l).max(0) as u32,
        height: (clip_b - clip_t).max(0) as u32,
    };

    let (corner_radius, shadow) = resolve_overlay_chrome(tree, overlay, cell_size);

    Some(SurfaceGeometry {
        origin,
        clip,
        opacity: overlay_content_opacity(tree, overlay),
        backdrop,
        backdrop_channels,
        corner_radius,
        shadow,
        shadow_clip: None,
        chrome_box: None,
    })
}

fn scale_overlay_chrome(
    chrome: Option<crate::style::OverlayChrome>,
    cell_size: PixelSize,
) -> (f32, Option<SurfaceShadow>) {
    let Some(chrome) = chrome else {
        return (0.0, None);
    };
    let scale = cell_size.width.max(1) as f32;
    let corner_radius = (chrome.corner_radius.max(0.0) * scale).max(0.0);
    let shadow = chrome
        .shadow
        .filter(|s| s.opacity > 0.0)
        .map(|s| SurfaceShadow {
            offset_x: s.offset_x * scale,
            offset_y: s.offset_y * scale,
            blur: s.blur.max(0.0) * scale,
            spread: s.spread * scale,
            color: s.color,
            opacity: s.opacity.clamp(0.0, 1.0),
        });
    (corner_radius, shadow)
}

fn resolve_overlay_chrome(
    tree: &NodeTree,
    overlay: &OverlayRoot,
    cell_size: PixelSize,
) -> (f32, Option<SurfaceShadow>) {
    // A transparent root has no panel to round. Its shadow would darken what shows through it.
    let restore_mode = overlay_clear_restore_mode(overlay_surface_node(tree, overlay.id));
    if restore_mode == OverlayClearRestoreMode::PreserveForeground {
        return (0.0, None);
    }
    let chrome = overlay.chrome.or_else(|| {
        let theme = tree.node(overlay.id).active_theme();
        match overlay.layer {
            OverlayLayer::Modal => theme.overlay_chrome.modal,
            OverlayLayer::Popover => theme.overlay_chrome.popover,
            OverlayLayer::Toast => theme.overlay_chrome.toast,
        }
    });
    scale_overlay_chrome(chrome, cell_size)
}

/// Whether the surfaces below show through cells of `painted`. A viewport scrolling on a surface of
/// its own over it would be opaque.
fn shows_below(painted: &PaintedOverlay) -> bool {
    painted.glass.is_some() || painted.cells.as_slice().iter().any(|cell| cell.transparent)
}

/// Decide where an active pixel-scroll surface sits in `overlays_out` (and which root owns it),
/// or `None` when it must stay merged into surface 0 (e.g. a merged overlay sits above it, or its
/// owning split overlay is currently animating).
fn scroll_surface_insert_pos(
    tree: &NodeTree,
    overlays: &[OverlayRoot],
    can_promote_base: bool,
    split_indices: &[usize],
    node_id: NodeId,
) -> Option<(usize, NodeId)> {
    if !tree.is_valid(node_id) {
        return None;
    }
    if ancestor_effect_scope_blocks_split(tree, node_id, OverlayClearRestoreMode::Opaque) {
        return None;
    }
    let mut owner_overlay = None;
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        if !tree.is_valid(id) {
            break;
        }
        if let Some(oi) = overlays.iter().position(|o| o.id == id) {
            owner_overlay = Some(oi);
            break;
        }
        cur = tree.node(id).parent;
    }
    match owner_overlay {
        None => can_promote_base.then_some((0, tree.root)),
        Some(oi) => {
            let overlay = &overlays[oi];
            if !overlay_is_at_rest(tree, overlay) {
                return None;
            }
            split_indices
                .iter()
                .position(|&idx| idx == oi)
                .map(|pos| (pos + 1, overlay.id))
        }
    }
}

fn overlay_is_at_rest(tree: &NodeTree, overlay: &OverlayRoot) -> bool {
    if overlay_animation_frame(tree, overlay).is_some_and(|(recipe, _)| recipe.paints_effect()) {
        return false;
    }
    if (overlay_content_opacity(tree, overlay) - 1.0).abs() > f32::EPSILON {
        return false;
    }
    let (fx, fy) = overlay_fractional_offset(tree, overlay);
    if fx.abs() > f32::EPSILON || fy.abs() > f32::EPSILON {
        return false;
    }
    overlay_paint_offset(tree, overlay) == RenderOffset::ZERO
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    let ar = i32::from(a.x) + i32::from(a.w);
    let ab = i32::from(a.y) + i32::from(a.h);
    let br = i32::from(b.x) + i32::from(b.w);
    let bb = i32::from(b.y) + i32::from(b.h);
    a.w > 0
        && a.h > 0
        && b.w > 0
        && b.h > 0
        && i32::from(a.x) < br
        && ar > i32::from(b.x)
        && i32::from(a.y) < bb
        && ab > i32::from(b.y)
}

/// Returns `true` if any node painted *after* `target` within `owner_root` (excluding separate
/// overlay roots and `skip_nodes`) has a layout rectangle overlapping `viewport`, which would
/// invert Z-order if `target` were promoted to a surface above `owner_root`.
fn has_later_overlapping_node(
    tree: &NodeTree,
    owner_root: NodeId,
    target: NodeId,
    viewport: Rect,
) -> bool {
    has_later_overlapping_node_skipping(tree, owner_root, target, viewport, &[])
}

fn canvas_paints_cells(style: Style) -> bool {
    use crate::render::common::{style_paints_bg, style_uses_backdrop_bg};

    style_paints_bg(style)
        || style_uses_backdrop_bg(style)
        || style.fg_transform.is_some()
        || style.bg_transform.is_some()
        || style.dim_amount.is_some()
        || style.tint.is_some()
        || style.contrast_policy.is_some()
}

fn has_later_overlapping_node_skipping(
    tree: &NodeTree,
    owner_root: NodeId,
    target: NodeId,
    viewport: Rect,
    skip_nodes: &[NodeId],
) -> bool {
    let overlay_nodes = collect_overlay_nodes(tree);
    let mut after_target = false;
    #[allow(clippy::too_many_arguments)]
    fn visit(
        tree: &NodeTree,
        id: NodeId,
        owner_root: NodeId,
        target: NodeId,
        viewport: Rect,
        overlay_nodes: &std::collections::HashSet<NodeId>,
        skip_nodes: &[NodeId],
        after_target: &mut bool,
    ) -> bool {
        if !tree.is_valid(id) {
            return false;
        }
        if id != owner_root && overlay_nodes.contains(&id) {
            return false;
        }
        if id == target {
            *after_target = true;
            return false;
        }
        // A skipped node draws on a surface of its own, which composites in its own order. One that
        // holds the target is the surface the target's would sit on: what it paints after the
        // target still counts.
        if skip_nodes.contains(&id) && !subtree_contains_node(tree, id, target) {
            return false;
        }
        let node = tree.node(id);
        if *after_target {
            let paints_cells = match &node.kind {
                // A scale animation can leave its border frame mounted above the
                // pane even when its border is turned off. An empty frame with only
                // foreground color has no fill. Visit its children as usual.
                NodeKind::Frame(frame)
                    if !frame.border
                        && frame.decorations.is_empty()
                        && !frame.header.has_labels()
                        && !frame.footer.has_labels()
                        && frame.tab_titles.is_empty()
                        && frame.style.bg.is_none()
                        && frame.style_overrides.is_none()
                        && !node.is_focusable()
                        && node.children.iter().all(|&child| {
                            let child = tree.node(child);
                            matches!(child.kind, NodeKind::Text(_)) && !child.is_focusable()
                        }) =>
                {
                    false
                }
                NodeKind::Canvas(canvas) => {
                    canvas_paints_cells(resolve_base_style(node.active_theme(), canvas.style))
                }
                NodeKind::ZStack(zstack) => {
                    canvas_paints_cells(resolve_base_style(node.active_theme(), zstack.style))
                }
                NodeKind::Center(center) => {
                    canvas_paints_cells(resolve_base_style(node.active_theme(), center.style))
                }
                NodeKind::Text(text) => {
                    text.source.is_some()
                        || text.spans.iter().any(|span| !span.content.is_empty())
                        || canvas_paints_cells(resolve_base_style(node.active_theme(), text.style))
                }
                NodeKind::MouseRegion(region) => {
                    region.hover_style.explicit_style().is_some()
                        || !region.hover_effects.is_empty()
                }
                NodeKind::EffectScope(scope) => !scope.effects.is_empty(),
                NodeKind::Animated(animated) => {
                    animated.current_bg.is_some() || animated.current_fg.is_some()
                }
                NodeKind::Popover(_)
                | NodeKind::Portal(_)
                | NodeKind::Group(_)
                | NodeKind::Spacer(_)
                | NodeKind::KeyCapture(_)
                | NodeKind::PanView(_)
                | NodeKind::CenterPin(_) => false,
                _ => true,
            };
            if paints_cells {
                let rect = render_offset_for_node(tree, id).apply_to_rect(node.rect);
                if rects_intersect(rect, viewport) {
                    return true;
                }
            }
        }
        for &child in &node.children {
            if visit(
                tree,
                child,
                owner_root,
                target,
                viewport,
                overlay_nodes,
                skip_nodes,
                after_target,
            ) {
                return true;
            }
        }
        false
    }
    visit(
        tree,
        owner_root,
        owner_root,
        target,
        viewport,
        &overlay_nodes,
        skip_nodes,
        &mut after_target,
    )
}

fn subtree_contains_node(tree: &NodeTree, root: NodeId, needle: NodeId) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if id == needle {
            return true;
        }
        if !tree.is_valid(id) {
            continue;
        }
        stack.extend(tree.node(id).children.iter().copied());
    }
    false
}

fn subtree_contains_terminal(
    #[cfg_attr(not(feature = "terminal"), allow(unused_variables))] tree: &NodeTree,
    #[cfg_attr(not(feature = "terminal"), allow(unused_variables))] root: NodeId,
) -> bool {
    #[cfg(feature = "terminal")]
    {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if !tree.is_valid(id) {
                continue;
            }
            let node = tree.node(id);
            if matches!(node.kind, NodeKind::Terminal(_)) {
                return true;
            }
            stack.extend(node.children.iter().copied());
        }
    }
    false
}

pub(super) fn is_moving_pane(tree: &NodeTree, id: NodeId) -> bool {
    matches!(&tree.node(id).kind, NodeKind::Animated(animated) if animated.motion_is_animating())
        && subtree_contains_terminal(tree, id)
}

pub(super) fn native_pane_paint_rect(
    tree: &NodeTree,
    node: &crate::core::node::Node,
    rect: Rect,
) -> Rect {
    if let NodeKind::Animated(animated) = &node.kind
        && animated.size_is_animating()
        && is_moving_pane(tree, node.id)
    {
        let (w, h) = animated.visual_size_cells((rect.w, rect.h));
        return Rect { w, h, ..rect };
    }
    if let NodeKind::Frame(frame) = &node.kind
        && frame.border
    {
        return pane_chrome::merged_frame_rect(tree, node, rect);
    }
    rect
}

fn pane_animated_eligible(tree: &NodeTree, id: NodeId, pixel_scroll_node: Option<NodeId>) -> bool {
    let node = tree.node(id);
    let NodeKind::Animated(animated) = &node.kind else {
        return false;
    };
    let explicit = animated.has_explicit_surface();
    if !explicit && !animated.motion_is_animating() {
        return false;
    }
    if animated.opacity_fg_only
        || animated.opacity_target.is_some()
        || animated.current_fg.is_some()
        || animated.current_bg.is_some()
        || animated.fg_anim.is_some()
        || animated.bg_anim.is_some()
        || animated.inherited_fg_exit.is_some()
        || animated.inherited_bg_exit.is_some()
        || animated
            .visibility
            .as_ref()
            .is_some_and(|state| state.recipe.paints_effect())
    {
        return false;
    }
    if ancestor_effect_scope_blocks_split(tree, id, OverlayClearRestoreMode::Opaque) {
        return false;
    }
    if pixel_scroll_node.is_some_and(|ps| subtree_contains_node(tree, id, ps)) {
        return false;
    }
    let (paint_w, paint_h) = pane_backing_size(animated, node.rect);
    if paint_w == 0 || paint_h == 0 {
        return false;
    }
    explicit || subtree_contains_terminal(tree, id)
}

fn collect_animating_pane_candidates(
    tree: &NodeTree,
    pixel_scroll_node: Option<NodeId>,
) -> Vec<NodeId> {
    if !tree.is_valid(tree.root) {
        return Vec::new();
    }
    let overlay_nodes = collect_overlay_nodes(tree);
    let mut out = Vec::new();
    fn visit(
        tree: &NodeTree,
        id: NodeId,
        overlay_nodes: &std::collections::HashSet<NodeId>,
        pixel_scroll_node: Option<NodeId>,
        out: &mut Vec<NodeId>,
    ) {
        if !tree.is_valid(id) || overlay_nodes.contains(&id) {
            return;
        }
        // A promoted pane can hold another, such as a floating pane on a sliding workspace: the
        // inner one keeps its own surface, chrome and all, instead of flattening into the outer.
        if pane_animated_eligible(tree, id, pixel_scroll_node) {
            out.push(id);
        }
        for &child in &tree.node(id).children {
            visit(tree, child, overlay_nodes, pixel_scroll_node, out);
        }
    }
    visit(tree, tree.root, &overlay_nodes, pixel_scroll_node, &mut out);
    out
}

fn pane_visual_cell_rect(tree: &NodeTree, id: NodeId, content_rect: Rect) -> Rect {
    let node = tree.node(id);
    let offset = render_offset_for_node(tree, id);
    let mut rect = offset.apply_to_rect(node.rect);
    if let NodeKind::Animated(animated) = &node.kind {
        let sx = animated.surface_offset.0.round() as i32;
        let sy = animated.surface_offset.1.round() as i32;
        rect.x = (i32::from(rect.x) + sx).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        rect.y = (i32::from(rect.y) + sy).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        if animated.size_is_animating()
            || animated.surface_size_delta.0.abs() > 1e-4
            || animated.surface_size_delta.1.abs() > 1e-4
        {
            let (vw, vh) = animated.surface_visual_size((rect.w, rect.h));
            rect.w = vw.ceil().clamp(0.0, f32::from(u16::MAX)) as u16;
            rect.h = vh.ceil().clamp(0.0, f32::from(u16::MAX)) as u16;
        }
    }
    rect.intersection(&clip_pane_to_ancestors(tree, id, content_rect))
}

fn paint_pane_surface(
    pane_id: NodeId,
    ctx: &RenderContext<'_>,
    focus_chain: &[NodeId],
    content_rect: Rect,
    cell_size: PixelSize,
    inner_panes: &[NodeId],
) -> Option<Vec<LocalOverlayResult>> {
    let tree = ctx.tree;
    if !tree.is_valid(pane_id) {
        return None;
    }
    let node = tree.node(pane_id);
    let NodeKind::Animated(animated) = &node.kind else {
        return None;
    };
    let base_rect = node.rect;
    let (paint_w, paint_h) = pane_backing_size(animated, base_rect);
    if paint_w == 0 || paint_h == 0 {
        return None;
    }

    let local_bounds = Rect {
        x: 0,
        y: 0,
        w: paint_w,
        h: paint_h,
    };
    let local_area = BufferRect::new(0, 0, paint_w, paint_h);
    let local_offset = RenderOffset::from_cells(-i32::from(base_rect.x), -i32::from(base_rect.y));
    let local_mouse_pos = ctx.mouse_pos.and_then(|(mx, my)| {
        let lx = i32::from(mx) - i32::from(base_rect.x);
        let ly = i32::from(my) - i32::from(base_rect.y);
        (lx >= 0 && ly >= 0 && lx < i32::from(paint_w) && ly < i32::from(paint_h))
            .then_some((lx as u16, ly as u16))
    });
    let local_cursor = StdCell::new(None);
    let local_images = ImageTarget::host(cell_size);
    let local_ctx = RenderContext {
        tree: ctx.tree,
        focused: ctx.focused,
        static_caret_node: ctx.static_caret_node,
        hovered: ctx.hovered,
        mouse_pos: local_mouse_pos,
        suppress_pointer_item_hover_nodes: ctx.suppress_pointer_item_hover_nodes,
        blink_visible: ctx.blink_visible,
        effect_phase: ctx.effect_phase,
        copy_feedback: ctx.copy_feedback,
        copy_feedback_style: ctx.copy_feedback_style,
        images_enabled: ctx.images_enabled,
        contrast_policy: ctx.contrast_policy,
        read_only_selection: ctx.read_only_selection,
        scrollbar_metrics_cache: ctx.scrollbar_metrics_cache,
        overlay_bg_snapshot: ctx.overlay_bg_snapshot,
        join_index: ctx.join_index,
        cursor_position: &local_cursor,
        terminal_bg: ctx.terminal_bg,
        drag_preview_label: None,
        drag_preview_at_mouse: false,
        drag_preview_snapshot_rect: None,
        drag_preview_node: None,
        dnd_snapshot_cells: ctx.dnd_snapshot_cells,
        drag_preview_max_width: None,
        drag_preview_max_height: None,
        drag_preview_grab_offset: None,
        drop_slot_source_preview_rect: None,
        paint_glyph_caches: ctx.paint_glyph_caches.clone(),
        images: local_images.clone(),
    };

    let seed_bg = inherited_surface_bg(tree, pane_id, ctx.terminal_bg);
    let see_through = animated.surface_see_through;
    let mut cells = Buffer::empty(local_area);
    {
        let _terminal_bg_scope = push_render_terminal_bg(local_ctx.terminal_bg);
        let _caret_origin =
            push_surface_caret_origin(i32::from(base_rect.x), i32::from(base_rect.y));
        let _memo_guard = ActiveMemoGuard::install(local_ctx.paint_glyph_caches.clone());
        let mut frame = Frame::new(&mut cells);
        if see_through {
            for cell in frame.buffer_mut().as_mut_slice() {
                cell.transparent = true;
            }
        } else if seed_bg != RColor::Reset {
            for cell in frame.buffer_mut().as_mut_slice() {
                cell.set_bg(seed_bg);
            }
        }
        let mut state = RenderState {
            f: &mut frame,
            ctx: &local_ctx,
            focus_chain,
            content: local_area,
            native_panes: false,
            #[cfg(feature = "image")]
            images: ImagePaintState::begin(&local_ctx.images, None),
        };
        for &child_id in &node.children {
            if tree.is_valid(child_id) {
                render_subtree_skipping(
                    &mut state,
                    child_id,
                    Some(local_bounds),
                    local_offset,
                    inner_panes,
                );
            }
        }
        #[cfg(feature = "image")]
        state.images.finish(&local_ctx.images, state.f.buffer_mut());
        state.f.buffer_mut().normalize(local_area);
    }

    // A see-through surface leaves every cell nothing painted transparent, and gives a cell
    // painted without a background of its own the inherited one.
    if see_through {
        for cell in cells.as_mut_slice() {
            if !cell.transparent && cell.bg == RColor::Reset {
                cell.set_bg(seed_bg);
            }
        }
    }

    let whole = compute_pane_geometry(tree, pane_id, content_rect, cell_size)?;
    let chrome = Chrome::for_pane(tree, pane_id);
    let visual_size = animated.surface_visual_size((base_rect.w, base_rect.h));
    let geom = chrome.geometry(whole, visual_size, cell_size, None);
    let raw_local_cursor = local_cursor.get();
    let cursor = raw_local_cursor.and_then(|pos| {
        clip_surface_cursor(pos, geom.origin, geom.clip, content_rect, cell_size)
            .map(|screen| (pos, screen))
    });

    let body = LocalOverlayResult {
        painted: PaintedOverlay {
            key: OverlaySurfaceKey::Pane(pane_id),
            origin: geom.origin,
            clip: geom.clip,
            opacity: geom.opacity,
            backdrop: geom.backdrop,
            backdrop_channels: geom.backdrop_channels,
            corner_radius: geom.corner_radius,
            shadow: geom.shadow,
            shadow_clip: geom.shadow_clip,
            chrome_box: geom.chrome_box,
            glass: None,
            scroll_meta: None,
            local_cursor: raw_local_cursor,
            cells,
            images: local_images,
        },
        cursor,
        caret_settles_at: None,
    };
    let mut surfaces = Vec::with_capacity(1 + chrome.edges().count());
    surfaces.push(body);
    for edge in chrome.edges() {
        let geometry = chrome.geometry(whole, visual_size, cell_size, Some(edge));
        let painted = Chrome::paint_edge(&surfaces[0].painted, pane_id, edge, geometry, cell_size);
        surfaces.push(LocalOverlayResult {
            painted,
            cursor: None,
            caret_settles_at: None,
        });
    }
    Some(surfaces)
}

fn compute_pane_geometry(
    tree: &NodeTree,
    pane_id: NodeId,
    content_rect: Rect,
    cell_size: PixelSize,
) -> Option<SurfaceGeometry> {
    if !tree.is_valid(pane_id) {
        return None;
    }
    let node = tree.node(pane_id);
    let NodeKind::Animated(animated) = &node.kind else {
        return None;
    };
    let base_rect = node.rect;
    let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
    let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
    let (anc_dx, anc_dy) = node
        .parent
        .map_or(RenderOffset::ZERO, |parent| {
            render_offset_for_node(tree, parent)
        })
        .cells();
    let (mut fx, mut fy) = animated.surface_visual_position_offset();
    // A pane inside another promoted pane moves with that pane's surface too.
    let (sx, sy) = node
        .parent
        .map_or((0.0, 0.0), |parent| promoted_surface_shift(tree, parent));
    fx += sx;
    fy += sy;
    let origin_x_cells = (i32::from(base_rect.x) + anc_dx - i32::from(content_rect.x)) as f32 + fx;
    let origin_y_cells = (i32::from(base_rect.y) + anc_dy - i32::from(content_rect.y)) as f32 + fy;
    let ox_px = (origin_x_cells * cw as f32).round() as i32;
    let oy_px = (origin_y_cells * ch as f32).round() as i32;
    let origin = PixelPoint { x: ox_px, y: oy_px };

    let (vis_w, vis_h) = animated.surface_visual_size((base_rect.w, base_rect.h));
    let pane_l = i64::from(ox_px);
    let pane_t = i64::from(oy_px);
    // Compute trailing edges from the exact end coordinate rather than `round(origin) + round(size)`
    // so dragging the top or left edge keeps the opposite edge rock-solid to the pixel.
    let pane_r = ((origin_x_cells + vis_w) * cw as f32).round() as i64;
    let pane_b = ((origin_y_cells + vis_h) * ch as f32).round() as i64;
    let pane_r = pane_r.max(pane_l);
    let pane_b = pane_b.max(pane_t);

    let [anc_l, anc_t, anc_r, anc_b] =
        pane_ancestor_clip_px(tree, pane_id, content_rect, [cw as f32, ch as f32]);

    let clip_l = pane_l.clamp(anc_l, anc_r);
    let clip_t = pane_t.clamp(anc_t, anc_b);
    let clip_r = pane_r.clamp(anc_l, anc_r);
    let clip_b = pane_b.clamp(anc_t, anc_b);
    let clip = PixelRect {
        x: clip_l as i32,
        y: clip_t as i32,
        width: (clip_r - clip_l).max(0) as u32,
        height: (clip_b - clip_t).max(0) as u32,
    };

    let (corner_radius, shadow) = scale_overlay_chrome(animated.surface_chrome, cell_size);
    // While the pane's size animates, its cells keep their old extent and the clip follows the
    // visual size. Its corners and shadow must follow the visual size too.
    let chrome_box = (corner_radius > 0.0 || shadow.is_some()).then(|| PixelRect {
        x: ox_px,
        y: oy_px,
        width: (pane_r - pane_l).max(0) as u32,
        height: (pane_b - pane_t).max(0) as u32,
    });
    let shadow_clip = shadow.map(|_| PixelRect {
        x: anc_l as i32,
        y: anc_t as i32,
        width: (anc_r - anc_l).max(0) as u32,
        height: (anc_b - anc_t).max(0) as u32,
    });

    Some(SurfaceGeometry {
        origin,
        clip,
        opacity: animated.effective_opacity().clamp(0.0, 1.0),
        backdrop: None,
        backdrop_channels: BackdropChannels::Background,
        corner_radius,
        shadow,
        shadow_clip,
        chrome_box,
    })
}

/// How far, in cells, the promoted surfaces that `id` and its ancestors draw on carry it beyond
/// the whole-cell offsets the layout already holds.
fn promoted_surface_shift(tree: &NodeTree, id: NodeId) -> (f32, f32) {
    let (mut fx, mut fy) = (0.0, 0.0);
    let mut ancestor = Some(id);
    while let Some(id) = ancestor {
        let node = tree.node(id);
        if let NodeKind::Animated(outer) = &node.kind
            && outer.has_explicit_surface()
        {
            let (dx, dy) = outer.surface_visual_position_offset();
            let (cells_x, cells_y) = outer.visual_position_offset_cells();
            fx += dx - f32::from(cells_x);
            fy += dy - f32::from(cells_y);
        }
        ancestor = node.parent;
    }
    (fx, fy)
}

/// The clipping containers around pane `pane_id` as `[left, top, right, bottom]` pixels from
/// `content_rect`'s corner. A container inside a promoted surface moves with it, by part of a
/// cell too, as the pane does.
fn pane_ancestor_clip_px(
    tree: &NodeTree,
    pane_id: NodeId,
    content_rect: Rect,
    cell: [f32; 2],
) -> [i64; 4] {
    let mut clip = [
        0,
        0,
        i64::from(content_rect.w) * cell[0] as i64,
        i64::from(content_rect.h) * cell[1] as i64,
    ];
    let mut parent = tree.node(pane_id).parent;
    while let Some(id) = parent {
        let node = tree.node(id);
        if let Some(bounds) = clip_bounds(node) {
            let bounds = render_offset_for_node(tree, id).apply_to_rect(bounds);
            let (sx, sy) = promoted_surface_shift(tree, id);
            let px = |cells: i32, shift: f32, size: f32| -> i64 {
                ((cells as f32 + shift) * size).round() as i64
            };
            let left = i32::from(bounds.x) - i32::from(content_rect.x);
            let top = i32::from(bounds.y) - i32::from(content_rect.y);
            clip[0] = clip[0].max(px(left, sx, cell[0]));
            clip[1] = clip[1].max(px(top, sy, cell[1]));
            clip[2] = clip[2].min(px(left + i32::from(bounds.w), sx, cell[0]));
            clip[3] = clip[3].min(px(top + i32::from(bounds.h), sy, cell[1]));
        }
        parent = node.parent;
    }
    clip[2] = clip[2].max(clip[0]);
    clip[3] = clip[3].max(clip[1]);
    clip
}

/// The cells a clipping container keeps its children within, in layout coordinates.
pub(super) fn clip_bounds(node: &crate::core::node::Node) -> Option<Rect> {
    match &node.kind {
        NodeKind::Canvas(_) | NodeKind::PanView(_) => Some(node.rect),
        NodeKind::Frame(frame) => Some(node.rect.inner(frame.border, frame.padding)),
        NodeKind::ScrollView(scroll) => {
            Some(node.rect.inner(scroll.props.border, scroll.props.padding))
        }
        _ => None,
    }
}

/// A child presentation must occupy the same visible area as its PTY input target.
/// Leave merged effects, moving panes and overlapping controls to the terminal painter.
#[cfg(all(feature = "native-pane", feature = "terminal"))]
pub(crate) fn native_pane_rect(
    tree: &NodeTree,
    id: NodeId,
    viewport: Rect,
) -> Option<(Rect, Rect, Vec<ColorTransform>)> {
    let rect = crate::widgets::internal::terminal_mouse_content_rect(tree, id)?;
    let rect = render_offset_for_node(tree, id).apply_to_rect(rect);
    let clip = clip_pane_to_ancestors(tree, id, rect.intersection(&viewport));
    if clip.w == 0 || clip.h == 0 || has_later_overlapping_node(tree, tree.root, id, clip) {
        return None;
    }
    let mut transforms = Vec::new();
    let mut parent = tree.node(id).parent;
    while let Some(ancestor) = parent {
        let node = tree.node(ancestor);
        match &node.kind {
            NodeKind::EffectScope(scope) => {
                for effect in &scope.effects {
                    let crate::style::VisualEffect::ColorTransform { fg, bg } = effect else {
                        return None;
                    };
                    // A host can retain an idle dimming scope after a focus change.
                    if [fg, bg].into_iter().flatten().all(|transform| {
                        matches!(transform, ColorTransform::OpacityToward { factor, .. }
                            if factor.resolved() == 1.0)
                    }) {
                        continue;
                    }
                    // Host attention pulses tint the text and controls, leaving
                    // image pixels alone. Keep the app interactive throughout.
                    if !scope.cells_only || fg != bg {
                        return None;
                    }
                    transforms.push((*fg)?.resolved());
                }
            }
            NodeKind::Animated(animated) if animated.motion_is_animating() => return None,
            _ => {}
        }
        parent = node.parent;
    }
    Some((rect, clip, transforms))
}

fn clip_pane_to_ancestors(tree: &NodeTree, pane_id: NodeId, mut clip: Rect) -> Rect {
    let mut parent = tree.node(pane_id).parent;
    while let Some(id) = parent {
        let node = tree.node(id);
        if let Some(bounds) = clip_bounds(node) {
            let bounds = render_offset_for_node(tree, id).apply_to_rect(bounds);
            clip = clip.intersection(&bounds);
        }
        parent = node.parent;
    }
    clip
}

/// Find the background color inherited from `node_id` or its ancestors for seeding a scroll surface.
pub(super) fn inherited_surface_bg(
    tree: &NodeTree,
    node_id: NodeId,
    terminal_bg: Option<RColor>,
) -> RColor {
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        if !tree.is_valid(id) {
            break;
        }
        let node = tree.node(id);
        let style = match &node.kind {
            NodeKind::ScrollView(sv) => Some(sv.props.style),
            NodeKind::List(l) => Some(l.style),
            NodeKind::DocumentView(dv) => Some(dv.style),
            NodeKind::TextArea(ta) => Some(ta.style),
            #[cfg(feature = "terminal")]
            NodeKind::Terminal(term) => Some(term.style),
            NodeKind::Frame(fr) => Some(fr.style),
            NodeKind::VStack(st) | NodeKind::HStack(st) => Some(st.props.style),
            NodeKind::ZStack(zs) => Some(zs.style),
            _ => None,
        };
        if let Some(style) = style {
            let resolved = resolve_base_style(node.active_theme(), style);
            if let Some(bg) = resolved.bg
                && let Some(rbg) = paint_to_cell_bg(bg, terminal_bg.map(from_cell_color))
                && rbg != RColor::Reset
            {
                return rbg;
            }
        }
        cur = node.parent;
    }
    current_render_screen_background()
        .and_then(|s| s.bg)
        .unwrap_or(RColor::Reset)
}

/// Intersect `rect` with any ancestor clipping containers (`ScrollView`, `PanView`, `Frame`, etc.)
/// and `content_rect`.
fn clip_to_ancestors(tree: &NodeTree, node_id: NodeId, mut rect: Rect, content_rect: Rect) -> Rect {
    let mut cur = tree.node(node_id).parent;
    while let Some(id) = cur {
        if !tree.is_valid(id) {
            break;
        }
        let anc = tree.node(id);
        match &anc.kind {
            NodeKind::ScrollView(sv) => {
                rect = rect.intersection(&anc.rect.inner(sv.props.border, sv.props.padding));
            }
            NodeKind::PanView(_) => {
                rect = rect.intersection(&anc.rect);
            }
            NodeKind::Frame(fr) => {
                rect = rect.intersection(&anc.rect.inner(fr.border, fr.padding));
            }
            _ => {}
        }
        cur = anc.parent;
    }
    rect.intersection(&content_rect)
}

fn plan_scroll_viewport(
    tree: &NodeTree,
    node_id: NodeId,
    focused: Option<NodeId>,
    content_rect: Rect,
    px_x: i32,
    px_y: i32,
) -> Option<ScrollSurfaceMeta> {
    let node = tree.node(node_id);
    let mut skip_gutter = false;
    let mut extra_top = u16::from(px_y > 0);
    let extra_bottom = u16::from(px_y < 0);
    let mut extra_left = u16::from(px_x > 0);
    let mut extra_right = u16::from(px_x < 0);

    let mut inner = match &node.kind {
        NodeKind::ScrollView(sv) => {
            let mut inner = node.rect.inner(sv.props.border, sv.props.padding);
            if sv.show_scroll_indicators {
                if sv.top_indicator {
                    inner.y = inner.y.saturating_add(1);
                    inner.h = inner.h.saturating_sub(1);
                }
                if sv.bottom_indicator {
                    inner.h = inner.h.saturating_sub(1);
                }
            }
            let use_integrated = (sv.props.border || sv.parent_integrated_v)
                && matches!(sv.scrollbar_variant, ScrollbarVariant::Integrated);
            if sv.scrollbar && !use_integrated && inner.w > 0 {
                inner.w = inner
                    .w
                    .saturating_sub(1u16.saturating_add(sv.scrollbar_gap));
            }
            let h_integrated = sv.props.border
                && sv.h_scrollbar
                && matches!(sv.h_scrollbar_variant, ScrollbarVariant::Integrated);
            if sv.h_scrollbar && sv.h_max_offset > 0 && !h_integrated && inner.h > 0 {
                inner.h = inner
                    .h
                    .saturating_sub(1u16.saturating_add(sv.h_scrollbar_gap));
            }
            inner
        }
        NodeKind::List(list) => {
            extra_left = 0;
            extra_right = 0;
            let mut inner = node.rect.inner(list.border, list.padding);
            let parent_integrated_v = !list.border
                && list.scrollbar
                && matches!(list.scrollbar_variant, ScrollbarVariant::Integrated)
                && tree
                    .ancestor_frame_integrated_vscrollbar_x(node.parent)
                    .is_some();
            inner = crate::utils::scrollbar::vertical_scrollbar_content_rect(
                inner,
                list.scrollbar,
                list.border,
                list.scrollbar_variant,
                list.scrollbar_gap,
                parent_integrated_v,
            );
            if list.show_scroll_indicators {
                if list.top_indicator {
                    inner.y = inner.y.saturating_add(1);
                    inner.h = inner.h.saturating_sub(1);
                }
                if list.bottom_indicator {
                    inner.h = inner.h.saturating_sub(1);
                }
            }
            if px_y > 0 {
                let prev_idx = list.offset.checked_sub(1)?;
                let prev_h = list
                    .items
                    .get(prev_idx)
                    .map_or(1, |item| item.line_count())
                    .max(1);
                extra_top = u16::try_from(prev_h).unwrap_or(1);
            }
            inner
        }
        NodeKind::DocumentView(dv) => {
            let mut inner = node.rect.inner(dv.border, dv.padding);
            let parent_integrated_v = !dv.border
                && dv.scrollbar
                && matches!(dv.scrollbar_variant, ScrollbarVariant::Integrated)
                && tree
                    .ancestor_frame_integrated_vscrollbar_x(node.parent)
                    .is_some();
            let is_v_integrated = matches!(dv.scrollbar_variant, ScrollbarVariant::Integrated)
                && (dv.border || parent_integrated_v);
            let scrollbar_cols = if dv.scrollbar && !is_v_integrated {
                1u16.saturating_add(dv.scrollbar_gap)
            } else {
                0
            };
            let gutter = dv.gutter_width();
            let content_w = inner
                .w
                .saturating_sub(gutter)
                .saturating_sub(scrollbar_cols);
            inner.w = inner.w.saturating_sub(scrollbar_cols);
            let h_scrollbar_visible = dv.h_scrollbar
                && !dv.wrap
                && usize::from(dv.max_line_width) > usize::from(content_w);
            let parent_integrated_h = !dv.border
                && dv.h_scrollbar
                && matches!(dv.h_scrollbar_variant, ScrollbarVariant::Integrated)
                && tree
                    .ancestor_frame_integrated_hscrollbar_y(node.parent)
                    .is_some();
            let is_h_integrated = matches!(dv.h_scrollbar_variant, ScrollbarVariant::Integrated)
                && (dv.border || parent_integrated_h);
            if h_scrollbar_visible && !is_h_integrated {
                inner.h = inner.h.saturating_sub(1);
            }
            if px_x != 0 && gutter > 0 {
                inner.x = inner.x.saturating_add(gutter as i16);
                inner.w = inner.w.saturating_sub(gutter);
                skip_gutter = true;
            }
            inner
        }
        NodeKind::TextArea(ta) => {
            let mut inner = node.rect.inner(ta.border, ta.padding);
            let parent_integrated_v = !ta.border
                && ta.scrollbar
                && matches!(ta.scrollbar_variant, ScrollbarVariant::Integrated)
                && tree
                    .ancestor_frame_integrated_vscrollbar_x(node.parent)
                    .is_some();
            let is_v_integrated = matches!(ta.scrollbar_variant, ScrollbarVariant::Integrated)
                && (ta.border || parent_integrated_v);
            if ta.scrollbar && !is_v_integrated {
                inner.w = inner
                    .w
                    .saturating_sub(1u16.saturating_add(ta.scrollbar_gap));
            }
            let parent_integrated_h = !ta.border
                && ta.h_scrollbar
                && matches!(ta.h_scrollbar_variant, ScrollbarVariant::Integrated)
                && tree
                    .ancestor_frame_integrated_hscrollbar_y(node.parent)
                    .is_some();
            let h_scrollbar_over_border = ta.geometry.h_scrollbar_visible
                && matches!(ta.h_scrollbar_variant, ScrollbarVariant::Integrated)
                && (ta.border || parent_integrated_h);
            let is_focused = Some(node_id) == focused && !ta.disabled;
            let search_bar_active = is_focused
                && inner.h > 0
                && ta.vim_search_feedback.as_ref().is_some_and(|fb| fb.pending);
            let content_h = if search_bar_active && !h_scrollbar_over_border {
                inner.h.saturating_sub(1)
            } else if search_bar_active {
                ta.geometry
                    .content_viewport_h(h_scrollbar_over_border)
                    .saturating_sub(1)
            } else {
                ta.geometry.content_viewport_h(h_scrollbar_over_border)
            };
            inner.h = inner.h.min(content_h);
            let gutter = u16::try_from(ta.geometry.gutter_width).unwrap_or(0);
            if px_x != 0 && gutter > 0 {
                inner.x = inner.x.saturating_add(gutter as i16);
                inner.w = inner.w.saturating_sub(gutter);
                skip_gutter = true;
            }
            inner
        }
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(term) => {
            if term.scale < 1.0 {
                return None;
            }
            extra_left = 0;
            extra_right = 0;
            let inner = node.rect.inner(term.border, term.padding);
            if inner.w == 0 || inner.h == 0 {
                return None;
            }
            let parent_integrated_v = !term.border
                && term.scrollbar
                && matches!(term.scrollbar_variant, ScrollbarVariant::Integrated)
                && tree
                    .ancestor_frame_integrated_vscrollbar_x(node.parent)
                    .is_some();
            crate::widgets::internal::terminal_content_layout(
                inner,
                term.border,
                term.scrollbar,
                term.scrollbar_variant,
                term.scrollbar_gap,
                term.total_scrollback_rows,
                parent_integrated_v,
            )
            .content_rect
        }
        _ => return None,
    };

    inner = clip_to_ancestors(tree, node_id, inner, content_rect);
    if inner.w == 0 || inner.h == 0 {
        return None;
    }
    Some(ScrollSurfaceMeta {
        viewport: inner,
        extra_top,
        extra_bottom,
        extra_left,
        extra_right,
        skip_gutter,
    })
}

fn resolve_scroll_pixel_offsets(
    tree: &NodeTree,
    ps: ActivePixelScroll,
    cell_size: PixelSize,
) -> Option<(i32, i32)> {
    if !tree.is_valid(ps.node) {
        return None;
    }
    let bounds = scroll_bounds_for_node(tree, ps.node)?;
    let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
    let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
    let mut px_x = (ps.offset_x * cw as f32).round() as i32;
    let mut px_y = (ps.offset_y * ch as f32).round() as i32;
    if (px_x > 0 && !bounds.can_left) || (px_x < 0 && !bounds.can_right) {
        px_x = 0;
    }
    if (px_y > 0 && !bounds.can_up) || (px_y < 0 && !bounds.can_down) {
        px_y = 0;
    }
    // Keep line-number gutters vertically aligned on diagonal trackpad gestures.
    if px_x != 0 && px_y != 0 {
        let has_gutter = match &tree.node(ps.node).kind {
            NodeKind::DocumentView(dv) => dv.gutter_width() > 0,
            NodeKind::TextArea(ta) => ta.geometry.gutter_width > 0,
            _ => false,
        };
        if has_gutter {
            if px_y.abs() >= px_x.abs() {
                px_x = 0;
            } else {
                px_y = 0;
            }
        }
    }
    if px_x == 0 && px_y == 0 {
        return None;
    }
    Some((px_x, px_y))
}

fn compute_scroll_geometry_from_plan(
    plan: ScrollSurfaceMeta,
    px_x: i32,
    px_y: i32,
    content_rect: Rect,
    cell_size: PixelSize,
) -> SurfaceGeometry {
    let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
    let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
    let vp = plan.viewport;
    let clip_x = (i32::from(vp.x) - i32::from(content_rect.x)).saturating_mul(cw);
    let clip_y = (i32::from(vp.y) - i32::from(content_rect.y)).saturating_mul(ch);
    let clip_w = u32::from(vp.w).saturating_mul(cell_size.width.max(1));
    let clip_h = u32::from(vp.h).saturating_mul(cell_size.height.max(1));
    let ox_px = clip_x
        .saturating_add(px_x)
        .saturating_sub(i32::from(plan.extra_left).saturating_mul(cw));
    let oy_px = clip_y
        .saturating_add(px_y)
        .saturating_sub(i32::from(plan.extra_top).saturating_mul(ch));
    SurfaceGeometry {
        origin: PixelPoint { x: ox_px, y: oy_px },
        clip: PixelRect {
            x: clip_x,
            y: clip_y,
            width: clip_w,
            height: clip_h,
        },
        opacity: 1.0,
        backdrop: None,
        backdrop_channels: BackdropChannels::Background,
        corner_radius: 0.0,
        shadow: None,
        shadow_clip: None,
        chrome_box: None,
    }
}

fn paint_scroll_surface(
    ps: ActivePixelScroll,
    owner_root: NodeId,
    ctx: &RenderContext<'_>,
    focus_chain: &[NodeId],
    content_rect: Rect,
    cell_size: PixelSize,
) -> Option<LocalOverlayResult> {
    let tree = ctx.tree;
    let (px_x, px_y) = resolve_scroll_pixel_offsets(tree, ps, cell_size)?;
    let plan = plan_scroll_viewport(tree, ps.node, ctx.focused, content_rect, px_x, px_y)?;
    let vp = plan.viewport;
    if has_later_overlapping_node(tree, owner_root, ps.node, vp) {
        return None;
    }
    let buf_w =
        vp.w.saturating_add(plan.extra_left)
            .saturating_add(plan.extra_right);
    let buf_h =
        vp.h.saturating_add(plan.extra_top)
            .saturating_add(plan.extra_bottom);
    if buf_w == 0 || buf_h == 0 {
        return None;
    }

    let local_bounds = Rect {
        x: 0,
        y: 0,
        w: buf_w,
        h: buf_h,
    };
    let local_area = BufferRect::new(0, 0, buf_w, buf_h);
    let local_mouse_pos = ctx.mouse_pos.and_then(|(mx, my)| {
        let lx = i32::from(mx) - i32::from(vp.x) + i32::from(plan.extra_left);
        let ly = i32::from(my) - i32::from(vp.y) + i32::from(plan.extra_top);
        (lx >= 0 && ly >= 0 && lx < i32::from(buf_w) && ly < i32::from(buf_h))
            .then_some((lx as u16, ly as u16))
    });
    let local_cursor = StdCell::new(None);
    let local_images = ImageTarget::host(cell_size);
    let local_ctx = RenderContext {
        tree: ctx.tree,
        focused: ctx.focused,
        static_caret_node: ctx.static_caret_node,
        hovered: ctx.hovered,
        mouse_pos: local_mouse_pos,
        suppress_pointer_item_hover_nodes: ctx.suppress_pointer_item_hover_nodes,
        blink_visible: ctx.blink_visible,
        effect_phase: ctx.effect_phase,
        copy_feedback: ctx.copy_feedback,
        copy_feedback_style: ctx.copy_feedback_style,
        images_enabled: ctx.images_enabled,
        contrast_policy: ctx.contrast_policy,
        read_only_selection: ctx.read_only_selection,
        scrollbar_metrics_cache: ctx.scrollbar_metrics_cache,
        overlay_bg_snapshot: ctx.overlay_bg_snapshot,
        join_index: ctx.join_index,
        cursor_position: &local_cursor,
        terminal_bg: ctx.terminal_bg,
        drag_preview_label: None,
        drag_preview_at_mouse: false,
        drag_preview_snapshot_rect: None,
        drag_preview_node: None,
        dnd_snapshot_cells: ctx.dnd_snapshot_cells,
        drag_preview_max_width: None,
        drag_preview_max_height: None,
        drag_preview_grab_offset: None,
        drop_slot_source_preview_rect: None,
        paint_glyph_caches: ctx.paint_glyph_caches.clone(),
        images: local_images.clone(),
    };

    let seed_bg = inherited_surface_bg(tree, ps.node, ctx.terminal_bg);
    let node = tree.node(ps.node);
    let mut cells = Buffer::empty(local_area);
    {
        let _terminal_bg_scope = push_render_terminal_bg(local_ctx.terminal_bg);
        let _caret_origin = push_surface_caret_origin(
            i32::from(vp.x) - i32::from(plan.extra_left),
            i32::from(vp.y) - i32::from(plan.extra_top),
        );
        let _memo_guard = ActiveMemoGuard::install(local_ctx.paint_glyph_caches.clone());
        let mut frame = Frame::new(&mut cells);
        if seed_bg != RColor::Reset {
            for cell in frame.buffer_mut().as_mut_slice() {
                cell.set_bg(seed_bg);
            }
        }
        let mut state = RenderState {
            f: &mut frame,
            ctx: &local_ctx,
            focus_chain,
            content: local_area,
            native_panes: false,
            #[cfg(feature = "image")]
            images: ImagePaintState::begin(&local_ctx.images, None),
        };
        match &node.kind {
            NodeKind::ScrollView(_) => {
                let local_offset = RenderOffset::from_cells(
                    -i32::from(vp.x) + i32::from(plan.extra_left),
                    -i32::from(vp.y) + i32::from(plan.extra_top),
                );
                for &child_id in &node.children {
                    if tree.is_valid(child_id) {
                        render_subtree(&mut state, child_id, Some(local_bounds), local_offset);
                    }
                }
            }
            NodeKind::List(list) => {
                let offset_override = list.offset.saturating_sub(usize::from(px_y > 0));
                (list.dispatch.paint_content_only)(
                    &mut state,
                    ps.node,
                    node,
                    list,
                    local_bounds,
                    local_area,
                    offset_override,
                );
            }
            NodeKind::DocumentView(dv) => {
                let is_focused = focus_chain.contains(&ps.node);
                let is_hovered = Some(ps.node) == local_ctx.hovered;
                let copy_feedback_style = super::copy_feedback_style_for(&local_ctx, ps.node);
                (dv.dispatch.paint)(
                    state.f,
                    dv,
                    DocumentViewRenderCtx {
                        #[cfg(feature = "image")]
                        images: local_ctx
                            .images_enabled
                            .then_some((ps.node, &mut state.images)),
                        rect: local_bounds,
                        clip_bounds: Some(local_bounds),
                        is_focused,
                        is_hovered,
                        scrollbar_focus_override: false,
                        parent_integrated_v: None,
                        parent_integrated_h: None,
                        theme: node.active_theme(),
                        copy_feedback_style,
                        #[cfg(feature = "diff-view")]
                        hover_mouse_pos: is_hovered.then_some(()).and(local_ctx.mouse_pos),
                        content_override: Some(DocumentViewContentOverride {
                            scroll_offset: dv
                                .scroll_offset
                                .saturating_sub(usize::from(plan.extra_top)),
                            h_scroll_offset: dv
                                .h_scroll_offset
                                .saturating_sub(usize::from(plan.extra_left)),
                            skip_gutter: plan.skip_gutter,
                        }),
                    },
                );
            }
            NodeKind::TextArea(ta) => {
                (ta.dispatch.paint_content_only)(
                    &mut state,
                    node,
                    ta,
                    local_bounds,
                    local_area,
                    TextAreaContentOverride {
                        scroll_offset: ta.scroll_offset.saturating_sub(usize::from(plan.extra_top)),
                        h_scroll_offset: ta
                            .h_scroll_offset
                            .saturating_sub(usize::from(plan.extra_left)),
                        skip_gutter: plan.skip_gutter,
                    },
                );
            }
            #[cfg(feature = "terminal")]
            NodeKind::Terminal(term) => {
                render_terminal_content_only(
                    &mut state,
                    ps.node,
                    node,
                    term,
                    local_bounds,
                    local_area,
                    plan.extra_top,
                    plan.extra_bottom,
                );
            }
            _ => return None,
        }

        #[cfg(feature = "image")]
        state.images.finish(&local_ctx.images, state.f.buffer_mut());
        state.f.buffer_mut().normalize(local_area);
    }

    let geom = compute_scroll_geometry_from_plan(plan, px_x, px_y, content_rect, cell_size);
    let raw_local_cursor = local_cursor.get();
    let cursor = raw_local_cursor.and_then(|pos| {
        clip_surface_cursor(pos, geom.origin, geom.clip, content_rect, cell_size)
            .map(|screen| (pos, screen))
    });

    Some(LocalOverlayResult {
        painted: PaintedOverlay {
            key: OverlaySurfaceKey::Scroll(ps.node),
            origin: geom.origin,
            clip: geom.clip,
            opacity: geom.opacity,
            backdrop: geom.backdrop,
            backdrop_channels: geom.backdrop_channels,
            corner_radius: geom.corner_radius,
            shadow: geom.shadow,
            shadow_clip: geom.shadow_clip,
            chrome_box: geom.chrome_box,
            glass: None,
            scroll_meta: Some(plan),
            local_cursor: raw_local_cursor,
            cells,
            images: local_images,
        },
        cursor,
        caret_settles_at: None,
    })
}

/// Inputs for validating and computing a pure surface-motion update (no cell repaint).
pub(crate) struct SurfaceMotionInput<'a> {
    pub(crate) tree: &'a NodeTree,
    pub(crate) focused: Option<NodeId>,
    pub(crate) content_rect: Rect,
    pub(crate) cell_size: PixelSize,
    pub(crate) existing: &'a [RetainedOverlayInfo],
    pub(crate) pixel_scroll: Option<ActivePixelScroll>,
    pub(crate) motion_only_nodes: &'a [NodeId],
    pub(crate) motion_only_overlays: &'a [OverlayId],
    pub(crate) presented_cursor: Option<Cursor>,
}

/// Result of a pure surface-motion update.
pub(crate) struct SurfaceMotionUpdates {
    pub(crate) updates: Vec<(OverlaySurfaceKey, SurfaceGeometry)>,
    /// Updated screen-cell `recorded_caret` when the presented cursor lives on an updated surface.
    pub(crate) recorded_caret: Option<Option<Position>>,
}

/// Recompute split-surface geometries without repainting any cells, returning `None` whenever a
/// full paint is required (unpromoted animating node, structural/eligibility change, scroll
/// overscan direction change, or cursor crossing a surface clip boundary).
pub(crate) fn compute_surface_motion_updates(
    input: &SurfaceMotionInput<'_>,
) -> Option<SurfaceMotionUpdates> {
    let tree = input.tree;
    if input.existing.is_empty() {
        return None;
    }
    if has_render_highlight() || preedit::showing() {
        return None;
    }
    if let Some((_base, extra)) = extra_root_wrapper_children(tree)
        && tree.is_valid(extra)
        && !collect_overlay_nodes(tree).contains(&extra)
    {
        return None;
    }

    let has_key = |target: OverlaySurfaceKey| input.existing.iter().any(|info| info.key == target);

    match input.pixel_scroll {
        Some(ps) => {
            if !has_key(OverlaySurfaceKey::Scroll(ps.node)) {
                return None;
            }
        }
        None => {
            if input
                .existing
                .iter()
                .any(|info| matches!(info.key, OverlaySurfaceKey::Scroll(_)))
            {
                return None;
            }
        }
    }

    let overlays = tree.overlay_roots();
    // Visibility changes also change the spotlight dim baked into surface 0.
    for &oid in input.motion_only_overlays {
        if !has_key(OverlaySurfaceKey::Managed(oid))
            || overlays
                .iter()
                .any(|o| o.overlay_id == Some(oid) && spotlight_backdrop(o))
        {
            return None;
        }
    }

    for &nid in input.motion_only_nodes {
        if !tree.is_valid(nid) {
            return None;
        }
        let covered = match &tree.node(nid).kind {
            NodeKind::Animated(anim) => {
                let is_pane = has_key(OverlaySurfaceKey::Pane(nid));
                is_pane
                    || (!anim.size_is_animating()
                        && overlays
                            .iter()
                            .any(|o| o.id == nid && has_key(overlay_key(o))))
            }
            NodeKind::Popover(_) | NodeKind::Portal(_) => overlays.iter().any(|o| {
                matches!(o.animation, Some(OverlayAnimationSource::Node(src)) if src == nid)
                    && !spotlight_backdrop(o)
                    && has_key(overlay_key(o))
            }),
            _ => false,
        };
        if !covered {
            return None;
        }
    }

    let pane_ids: Vec<NodeId> = input
        .existing
        .iter()
        .filter_map(|info| match info.key {
            OverlaySurfaceKey::Pane(pid) => Some(pid),
            _ => None,
        })
        .collect();

    let mut updates = Vec::with_capacity(input.existing.len());
    let mut recorded_caret = None;
    let mut pane_motion = None;

    for info in input.existing {
        let geom = match info.key {
            OverlaySurfaceKey::Managed(oid) => {
                let overlay = overlays.iter().find(|o| o.overlay_id == Some(oid))?;
                if overlay_is_invisible_noop(tree, overlay)
                    || !overlay_pre_eligible(tree, overlay, input.content_rect)
                {
                    return None;
                }
                compute_overlay_geometry(tree, overlay, input.content_rect, input.cell_size)?
            }
            OverlaySurfaceKey::Node(nid) => {
                let overlay = overlays
                    .iter()
                    .find(|o| o.overlay_id.is_none() && o.id == nid)?;
                if overlay_is_invisible_noop(tree, overlay)
                    || !overlay_pre_eligible(tree, overlay, input.content_rect)
                {
                    return None;
                }
                compute_overlay_geometry(tree, overlay, input.content_rect, input.cell_size)?
            }
            OverlaySurfaceKey::Pane(pid) => {
                if !tree.is_valid(pid)
                    || !pane_animated_eligible(tree, pid, input.pixel_scroll.map(|p| p.node))
                {
                    return None;
                }
                let node = tree.node(pid);
                let NodeKind::Animated(animated) = &node.kind else {
                    return None;
                };
                let chrome = Chrome::for_pane(tree, pid);
                let (width, height) = pane_backing_size(animated, node.rect);
                if width != info.width
                    || height != info.height
                    || chrome
                        .edges()
                        .any(|edge| !has_key(OverlaySurfaceKey::PaneEdge(pid, edge)))
                    || has_later_overlapping_node_skipping(
                        tree,
                        tree.root,
                        pid,
                        pane_visual_cell_rect(tree, pid, input.content_rect),
                        &pane_ids,
                    )
                {
                    return None;
                }
                let whole = compute_pane_geometry(tree, pid, input.content_rect, input.cell_size)?;
                let size = animated.surface_visual_size((node.rect.w, node.rect.h));
                pane_motion = Some((pid, chrome, whole, size));
                chrome.geometry(whole, size, input.cell_size, None)
            }
            OverlaySurfaceKey::PaneEdge(pid, edge) => {
                // A pane body is immediately followed by its moving edges.
                let (_, chrome, whole, size) = pane_motion.filter(|(id, chrome, _, _)| {
                    *id == pid && chrome.edges().any(|available| available == edge)
                })?;
                chrome.geometry(whole, size, input.cell_size, Some(edge))
            }
            OverlaySurfaceKey::CursorTrail => return None,
            OverlaySurfaceKey::Scroll(sid) => {
                let ps = input.pixel_scroll.filter(|p| p.node == sid)?;
                if scroll_owner_overlay_is_moving(tree, overlays, sid) {
                    return None;
                }
                let (px_x, px_y) = resolve_scroll_pixel_offsets(tree, ps, input.cell_size)?;
                let plan = plan_scroll_viewport(
                    tree,
                    ps.node,
                    input.focused,
                    input.content_rect,
                    px_x,
                    px_y,
                )?;
                if info.scroll_meta != Some(plan) {
                    return None;
                }
                compute_scroll_geometry_from_plan(
                    plan,
                    px_x,
                    px_y,
                    input.content_rect,
                    input.cell_size,
                )
            }
        };

        if let Some(local) = info.local_cursor {
            let was_inside = clip_surface_cursor(
                local,
                info.origin,
                info.clip,
                input.content_rect,
                input.cell_size,
            );
            let now_inside = clip_surface_cursor(
                local,
                geom.origin,
                geom.clip,
                input.content_rect,
                input.cell_size,
            );
            if was_inside.is_some() != now_inside.is_some() {
                return None;
            }
            if input
                .presented_cursor
                .is_some_and(|cursor| cursor.surface == info.id)
            {
                recorded_caret = Some(now_inside);
            }
        }

        updates.push((info.key, geom));
    }

    Some(SurfaceMotionUpdates {
        updates,
        recorded_caret,
    })
}

fn scroll_owner_overlay_is_moving(
    tree: &NodeTree,
    overlays: &[OverlayRoot],
    node_id: NodeId,
) -> bool {
    let mut cur = Some(node_id);
    while let Some(id) = cur {
        if !tree.is_valid(id) {
            break;
        }
        if let Some(overlay) = overlays.iter().find(|o| o.id == id) {
            return !overlay_is_at_rest(tree, overlay);
        }
        cur = tree.node(id).parent;
    }
    false
}
