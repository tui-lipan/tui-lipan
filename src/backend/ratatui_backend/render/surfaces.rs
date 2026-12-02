//! Splitting eligible overlay roots into separate presentation surfaces for multi-surface hosts.
//!
//! Follows the merge-first rule: an overlay becomes its own surface only when nothing painted
//! above it reads its cells and nothing in its own paint reads cells beneath it. Overlays that
//! must merge — along with everything below them so Z-order is preserved — paint into surface 0.

use std::cell::Cell as StdCell;
use std::convert::Infallible;

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell as BufferCell};
use ratatui::layout::{Position, Rect as RatatuiRect, Size};
use ratatui::style::Color as RColor;
use ratatui::{Terminal as RatatuiTerminal, TerminalOptions, Viewport};

use crate::app::presentation::{OverlaySurfaceKey, PaintedOverlay};
use crate::backend::ratatui_backend::cell_extras::{CellExtras, PaintExtras};
use crate::backend::ratatui_backend::common::{
    apply_effect_style_clipped, apply_visual_effects_over_backdrop, current_render_highlight,
    push_render_terminal_bg,
};
use crate::backend::ratatui_backend::glyph_paint_cache::ActiveMemoGuard;
use crate::backend::ratatui_backend::image_target::ImageTarget;
#[cfg(feature = "image")]
use crate::backend::ratatui_backend::renderers::image::ImagePaintState;
use crate::core::node::{NodeId, NodeKind, NodeTree, OverlayRoot};
use crate::host::{BackdropTransform, PixelPoint, PixelRect, PixelSize};
use crate::style::{Color, ColorTransform, Rect};

use super::offset::RenderOffset;
use super::overlay::{
    OverlayClearRestoreMode, overlay_clear_restore_mode, overlay_surface_alpha,
    overlay_surface_node, scale_transform_for_opacity,
};
use super::{
    RenderContext, RenderState, apply_overlay_ancestor_effect_scopes, build_focus_chain,
    collect_overlay_nodes, extra_root_wrapper_children, overlay_animation_frame,
    overlay_paint_offset, overlay_slide_offset, overlay_visibility, paint_with_overlay_limit,
    preedit, render_offset_for_node, render_subtree,
};

/// Result of painting one frame for a multi-surface host.
pub(crate) struct HostSurfacePaint {
    /// Split overlays painted into their own local buffers, ordered back to front.
    pub(crate) overlays: Vec<PaintedOverlay>,
    /// Caret placed inside a split overlay: `(overlay key, surface-local position, screen position)`.
    pub(crate) overlay_cursor: Option<(OverlaySurfaceKey, Position, Position)>,
}

/// Paint surface 0 into `f` and any eligible top-suffix overlays into their own local buffers.
pub(crate) fn render_host_surfaces(
    f: &mut ratatui::Frame<'_>,
    ctx: &RenderContext<'_>,
    max_surfaces: usize,
    cell_size: PixelSize,
) -> HostSurfacePaint {
    let tree = ctx.tree;
    let total_overlays = tree.overlay_roots().len();
    if !can_split_frame(ctx, max_surfaces) {
        finish_base_surface(f, ctx, total_overlays);
        return HostSurfacePaint {
            overlays: Vec::new(),
            overlay_cursor: None,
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
    }

    if cand_start >= total_overlays {
        finish_base_surface(f, ctx, total_overlays);
        return HostSurfacePaint {
            overlays: Vec::new(),
            overlay_cursor: None,
        };
    }

    // Paint candidates top-down so the first post-paint rejection cleanly bounds the split suffix.
    #[cfg(feature = "image")]
    let image_backdrops =
        super::overlay_image_backdrops(tree, overlays, content_rect, ctx.terminal_bg);
    let mut painted_rev = Vec::with_capacity(total_overlays - cand_start);
    let mut split_start = cand_start;
    for index in (cand_start..total_overlays).rev() {
        if overlay_is_invisible_noop(tree, &overlays[index]) {
            continue;
        }
        #[cfg(feature = "image")]
        let backdrops_above: Vec<_> = image_backdrops
            .iter()
            .filter(|&&(bi, _)| bi > index)
            .map(|(_, backdrop)| backdrop.clone())
            .collect();
        match paint_overlay_surface(
            &overlays[index],
            ctx,
            &focus_chain,
            content_rect,
            cell_size,
            #[cfg(feature = "image")]
            backdrops_above,
        ) {
            Some(painted) => painted_rev.push(painted),
            None => {
                split_start = index + 1;
                break;
            }
        }
    }
    painted_rev.reverse();

    finish_base_surface(f, ctx, split_start);

    let mut overlay_cursor = None;
    let mut overlays_out = Vec::with_capacity(painted_rev.len());
    for item in painted_rev {
        if let Some((local, screen)) = item.cursor {
            overlay_cursor = Some((item.painted.key, local, screen));
        }
        overlays_out.push(item.painted);
    }

    HostSurfacePaint {
        overlays: overlays_out,
        overlay_cursor,
    }
}

fn finish_base_surface(f: &mut ratatui::Frame<'_>, ctx: &RenderContext<'_>, overlay_limit: usize) {
    #[cfg(feature = "image")]
    let images = paint_with_overlay_limit(f, ctx, overlay_limit);
    #[cfg(not(feature = "image"))]
    paint_with_overlay_limit(f, ctx, overlay_limit);
    preedit::paint(
        f.buffer_mut(),
        ctx.cursor_position,
        super::preedit_selection_style(ctx),
    );
    #[cfg(feature = "image")]
    images.finish(&ctx.images, f.buffer_mut());
    let area = f.area();
    ctx.extras.settle(f.buffer_mut(), [area]);
}

/// Whether the frame as a whole has no post-overlay chrome that must sit above all overlays.
fn can_split_frame(ctx: &RenderContext<'_>, max_surfaces: usize) -> bool {
    if max_surfaces <= 1 || ctx.tree.overlay_roots().is_empty() {
        return false;
    }
    if ctx.drag_preview_label.is_some()
        || ctx.drag_preview_snapshot_rect.is_some()
        || ctx.drag_preview_node.is_some()
        || current_render_highlight().is_some()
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

fn overlay_key(overlay: &OverlayRoot) -> OverlaySurfaceKey {
    match overlay.overlay_id {
        Some(id) => OverlaySurfaceKey::Managed(id),
        None => OverlaySurfaceKey::Node(overlay.id),
    }
}

/// An overlay at zero opacity with no custom effect paints nothing (both backdrop and content
/// restore what was beneath them), so it neither needs a surface nor blocks overlays below it.
fn overlay_is_invisible_noop(tree: &NodeTree, overlay: &OverlayRoot) -> bool {
    if !tree.is_valid(overlay.id) {
        return true;
    }
    let animation = overlay_animation_frame(tree, overlay);
    if animation.is_some_and(|(recipe, _)| recipe.paints_effect()) {
        return false;
    }
    overlay_visibility(tree, overlay) <= f32::EPSILON
}

fn overlay_fractional_offset(tree: &NodeTree, overlay: &OverlayRoot) -> (f32, f32) {
    let (sx, sy) = overlay_animation_frame(tree, overlay)
        .filter(|(recipe, _)| recipe.slides())
        .map(|(recipe, context)| {
            let rect = tree.node(overlay.id).rect;
            recipe.slide_offset_fractional(context.progress, rect.w, rect.h)
        })
        .unwrap_or((0.0, 0.0));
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

/// Returns `Some(transform)` if the overlay's backdrop can be composited by the host (`Some(None)`
/// for an empty backdrop), or `None` if the backdrop requires merging into surface 0.
fn compositable_backdrop(
    tree: &NodeTree,
    overlay: &OverlayRoot,
) -> Option<Option<BackdropTransform>> {
    let Some(style) = overlay.backdrop.filter(|style| !style.is_empty()) else {
        return Some(None);
    };
    if style.fg.is_some()
        || style.bg.is_some()
        || style.fg_transform.is_some()
        || style.contrast_policy.is_some()
        || style.bold.is_some()
        || style.dim.is_some()
        || style.italic.is_some()
        || style.underline.is_some()
        || style.reverse.is_some()
        || style.strikethrough.is_some()
        || style.underline_color.is_some()
        || style.dim_amount.is_some()
        || style.tint.is_some()
    {
        return None;
    }
    let transform = style.bg_transform?.resolved();
    let overlay_opacity = overlay_visibility(tree, overlay).clamp(0.0, 1.0);
    let scaled = scale_transform_for_opacity(transform, overlay_opacity);
    match scaled {
        ColorTransform::Dim(amount) => {
            let amount = amount.resolved().clamp(0.0, 1.0);
            Some((amount > 0.0).then_some(BackdropTransform::Dim(amount)))
        }
        ColorTransform::Tint(color, amount) => {
            if matches!(color, Color::Reset | Color::Backdrop | Color::Transparent) {
                return Some(None);
            }
            let amount = amount.resolved().clamp(0.0, 1.0);
            Some((amount > 0.0).then_some(BackdropTransform::Tint { color, amount }))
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
    let custom_effect = animation.and_then(|(recipe, context)| recipe.effect_at(context));
    if custom_effect
        .as_ref()
        .is_some_and(crate::style::VisualEffect::uses_backdrop)
    {
        return false;
    }

    let surface_node = overlay_surface_node(tree, overlay.id);
    if overlay_surface_alpha(surface_node).is_some() {
        return false;
    }
    let restore_mode = overlay_clear_restore_mode(surface_node);
    if restore_mode == OverlayClearRestoreMode::PreserveForeground {
        return false;
    }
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
}

fn paint_overlay_surface(
    overlay: &OverlayRoot,
    ctx: &RenderContext<'_>,
    focus_chain: &[NodeId],
    content_rect: Rect,
    cell_size: PixelSize,
    #[cfg(feature = "image")] backdrops_above: Vec<
        crate::backend::ratatui_backend::renderers::image::ImageBackdrop,
    >,
) -> Option<LocalOverlayResult> {
    let tree = ctx.tree;
    let animation = overlay_animation_frame(tree, overlay);
    let custom_effect = animation.and_then(|(recipe, context)| recipe.effect_at(context));
    let surface_node = overlay_surface_node(tree, overlay.id);
    let restore_mode = overlay_clear_restore_mode(surface_node);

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
        extras: PaintExtras::default(),
        images: local_images.clone(),
    };

    let local_area = RatatuiRect::new(0, 0, overlay_rect.w, overlay_rect.h);
    let mut terminal = scratch_terminal(local_area);
    let (cells, extras) = {
        let _terminal_bg_scope = push_render_terminal_bg(local_ctx.terminal_bg);
        let _memo_guard = ActiveMemoGuard::install(local_ctx.paint_glyph_caches.clone());
        let mut frame = terminal.get_frame();
        frame.buffer_mut().reset();
        let mut state = RenderState {
            f: &mut frame,
            ctx: &local_ctx,
            focus_chain,
            content: local_area,
            #[cfg(feature = "image")]
            images: ImagePaintState::begin(&local_ctx.images, None),
        };
        #[cfg(feature = "image")]
        state.images.set_backdrops(backdrops_above);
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
        if overlay.copy_feedback_active {
            apply_effect_style_clipped(
                state.f,
                local_bounds,
                local_ctx.copy_feedback_style,
                Some(local_bounds),
                local_ctx.terminal_bg,
            );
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
        local_ctx.extras.settle(state.f.buffer_mut(), [local_area]);
        let buf: Buffer = state.f.buffer_mut().clone();
        let extras: CellExtras = local_ctx.extras.take();
        (buf, extras)
    };

    // Under PreserveBackgroundOnly, any cell with bg == Reset would inherit the cell beneath it
    // in one-surface mode; reject so this overlay merges cleanly into surface 0.
    if restore_mode == OverlayClearRestoreMode::PreserveBackgroundOnly
        && cells.content.iter().any(|cell| cell.bg == RColor::Reset)
    {
        return None;
    }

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
    let surf_r = surf_l + i64::from(overlay_rect.w) * i64::from(cell_size.width.max(1));
    let surf_b = surf_t + i64::from(overlay_rect.h) * i64::from(cell_size.height.max(1));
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

    let opacity = overlay_content_opacity(tree, overlay);
    let backdrop = compositable_backdrop(tree, overlay).flatten();
    let cursor = local_cursor.get().and_then(|pos| {
        let px = i64::from(ox_px) + i64::from(pos.x) * i64::from(cw) + i64::from(cw / 2);
        let py = i64::from(oy_px) + i64::from(pos.y) * i64::from(ch) + i64::from(ch / 2);
        let inside = px >= clip_l && px < clip_r && py >= clip_t && py < clip_b;
        let sx = (px.div_euclid(i64::from(cw)) + i64::from(content_rect.x))
            .clamp(0, i64::from(u16::MAX)) as u16;
        let sy = (py.div_euclid(i64::from(ch)) + i64::from(content_rect.y))
            .clamp(0, i64::from(u16::MAX)) as u16;
        inside
            .then_some(Position::new(sx, sy))
            .map(|screen| (pos, screen))
    });

    Some(LocalOverlayResult {
        painted: PaintedOverlay {
            key: overlay_key(overlay),
            origin,
            clip,
            opacity,
            backdrop,
            cells,
            extras,
            transparent: None,
            images: local_images,
        },
        cursor,
    })
}

fn scratch_terminal(area: RatatuiRect) -> RatatuiTerminal<ScratchBackend> {
    let options = TerminalOptions {
        viewport: Viewport::Fixed(area),
    };
    match RatatuiTerminal::with_options(ScratchBackend(area.as_size()), options) {
        Ok(terminal) => terminal,
        Err(never) => match never {},
    }
}

struct ScratchBackend(Size);

impl Backend for ScratchBackend {
    type Error = Infallible;

    fn draw<'a, I>(&mut self, _content: I) -> std::result::Result<(), Infallible>
    where
        I: Iterator<Item = (u16, u16, &'a BufferCell)>,
    {
        Ok(())
    }

    fn hide_cursor(&mut self) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    fn show_cursor(&mut self) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    fn get_cursor_position(&mut self) -> std::result::Result<Position, Infallible> {
        Ok(Position::ORIGIN)
    }

    fn set_cursor_position<P: Into<Position>>(
        &mut self,
        _position: P,
    ) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    fn clear(&mut self) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    fn clear_region(&mut self, _clear_type: ClearType) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    fn size(&self) -> std::result::Result<Size, Infallible> {
        Ok(self.0)
    }

    fn window_size(&mut self) -> std::result::Result<WindowSize, Infallible> {
        Ok(WindowSize {
            columns_rows: self.0,
            pixels: Size::ZERO,
        })
    }

    fn flush(&mut self) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn scroll_region_up(
        &mut self,
        _region: std::ops::Range<u16>,
        _line_count: u16,
    ) -> std::result::Result<(), Infallible> {
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn scroll_region_down(
        &mut self,
        _region: std::ops::Range<u16>,
        _line_count: u16,
    ) -> std::result::Result<(), Infallible> {
        Ok(())
    }
}
