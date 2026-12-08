use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use ratatui::buffer::Cell as BufferCell;
#[cfg(feature = "terminal-images")]
use ratatui::buffer::CellDiffOption;
use ratatui::layout::Position;
use ratatui::style::Color as RColor;
use ratatui::widgets::{Block, Clear};

use crate::app::ContrastPolicy;
use crate::app::copy_feedback::CopyFeedbackState;
use crate::backend::ratatui_backend::cell_extras::{PaintExtras, inherit_underline_color};
use crate::backend::ratatui_backend::common::{
    BufferSnapshot, apply_effect_style_clipped, apply_visual_effects_clipped,
    apply_visual_effects_over_backdrop, current_render_screen_background, finalize_style,
    from_ratatui_color, push_render_terminal_bg, render_placeholder_frame, snapshot_buffer_rect,
    to_ratatui_rect, to_ratatui_style,
};
use crate::backend::ratatui_backend::glyph_paint_cache::{ActiveMemoGuard, PaintGlyphCaches};
use crate::backend::ratatui_backend::image_target::ImageTarget;
#[cfg(feature = "big-text")]
use crate::backend::ratatui_backend::renderers::big_text::render_big_text;
#[cfg(feature = "image")]
use crate::backend::ratatui_backend::renderers::image::{
    ImagePaintState, render_image, render_image_inline_fallback,
};
#[cfg(feature = "terminal")]
use crate::backend::ratatui_backend::renderers::terminal::render_terminal_node;
use crate::backend::ratatui_backend::renderers::{
    animated::render_animated,
    ascii_canvas::render_ascii_canvas,
    button::render_button_node,
    chart::render_chart,
    checkbox::render_checkbox_node,
    class_diagram::render_class_diagram,
    divider::render_divider_node,
    document_view::{DocumentViewRenderCtx, render_document_view},
    draggable_tab_bar::render_draggable_tab_bar_node,
    er_diagram::render_er_diagram,
    flowchart::render_flowchart,
    frame::{FrameRenderCtx, render_frame},
    gantt_diagram::render_gantt_diagram,
    graph::render_graph,
    heatmap::render_heatmap,
    hex_area::render_hex_area_node,
    input::render_input_node,
    list::render_list_node,
    mouse_region::render_mouse_region,
    progress::render_progress_bar_node,
    scroll_view::render_scroll_view_node,
    sequence_diagram::render_sequence_diagram,
    slider::render_slider_node,
    sparkline::render_sparkline,
    spinner::{SpinnerRenderCtx, render_spinner},
    splitter::render_splitter_node,
    stack::{
        GridRenderCtx, VStackRenderCtx, render_grid, render_hstack, render_vstack,
        render_zstack_center,
    },
    state_diagram::render_state_diagram,
    table::render_table_node,
    tabs::render_tabs_node,
    text::render_text,
    text_area::render_text_area_node,
};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::style::VisualEffect;
use crate::style::resolve::{resolve_base_style, resolve_force_accent_style};
use crate::style::{Rect, ScrollbarVariant, Style, StyleSlot, ThemeRole, resolve_slot};
use crate::utils::scrollbar::ScrollbarMetricsCache;
use crate::widgets::internal::{FrameGeometry, StackProps, compute_frame_geometry};
use crate::widgets::{DragSlot, DropHighlight};

pub(crate) type EffectPhase = u64;

/// Bundles render state that needs to be passed through the render tree.
pub(crate) struct RenderContext<'a> {
    pub tree: &'a NodeTree,
    pub focused: Option<NodeId>,
    /// Underlying text widget that keeps a static (non-blinking) insertion caret while a
    /// selection-preserving popover (such as a `ContextMenu`) holds focus.
    pub static_caret_node: Option<NodeId>,
    pub hovered: Option<NodeId>,
    pub mouse_pos: Option<(u16, u16)>,
    /// When set, List/Table skip pointer-derived `item_hover_style` for these node ids.
    pub suppress_pointer_item_hover_nodes: Option<&'a std::collections::HashSet<NodeId>>,
    pub blink_visible: bool,
    pub effect_phase: EffectPhase,
    pub copy_feedback: Option<&'a CopyFeedbackState>,
    pub copy_feedback_style: Style,
    #[cfg_attr(not(feature = "image"), allow(dead_code))]
    pub images_enabled: bool,
    pub contrast_policy: ContrastPolicy,
    pub read_only_selection: Option<&'a std::collections::HashMap<NodeId, (usize, Option<usize>)>>,
    /// Cache for scrollbar metrics to avoid recomputation.
    /// Wrapped in RefCell to allow mutation through immutable reference.
    /// Borrowed from a persistent field on `AppRunner` so entries survive
    /// across paint-only frames.
    pub scrollbar_metrics_cache: &'a RefCell<ScrollbarMetricsCache>,
    /// Reusable flat buffer for overlay cell snapshots.
    pub overlay_bg_snapshot: &'a RefCell<Vec<BufferCell>>,
    /// Pre-built index for O(log N) frame-join overlap lookups.
    pub join_index: &'a JoinIndex,
    /// Cursor position requested by renderers during the current pass.
    pub cursor_position: &'a Cell<Option<Position>>,
    /// Resolved terminal background for opacity blending through Reset.
    pub terminal_bg: Option<ratatui::style::Color>,
    /// Active drag preview label, if generic drag-and-drop is in progress.
    pub drag_preview_label: Option<&'a str>,
    /// Render the active drag preview with its top-left cell at the mouse position.
    pub drag_preview_at_mouse: bool,
    /// Source widget rect for a `DragPreview::SourceSnapshot` drag preview.
    /// When set, the cells at this rect are copied near the cursor after rendering.
    pub drag_preview_snapshot_rect: Option<ratatui::layout::Rect>,
    /// Live preview subtree for a `DragPreview::Element` drag preview, rendered at the cursor.
    pub drag_preview_node: Option<NodeId>,
    /// Filled on the first paint after the drag source is fully rendered; used when the
    /// source subtree is collapsed while the float preview still shows the card.
    pub dnd_snapshot_cells: &'a RefCell<Option<(u16, u16, Vec<ratatui::buffer::Cell>)>>,
    /// Optional caps for the floating `SourceSnapshot` preview (`None` = full source size).
    pub drag_preview_max_width: Option<u16>,
    pub drag_preview_max_height: Option<u16>,
    /// Grab point inside the source snapshot (`(0, 0)` = top-left). Anchors the float so the
    /// grabbed cell stays under the cursor; the preview may leave the viewport.
    pub drag_preview_grab_offset: Option<(u16, u16)>,
    /// When `Some`, a `DropTarget` with `DropSlot::SourcePreview` is hovered: render the snapshot
    /// at this rect instead of near the cursor, and suppress the cursor float.
    pub drop_slot_source_preview_rect: Option<ratatui::layout::Rect>,
    /// Slab reused each draw: glyphs + readable-fg memo for WCAG/APCA contrast (`None` disables).
    pub paint_glyph_caches: Option<Rc<RefCell<PaintGlyphCaches>>>,
    /// What painted cells hold beyond Ratatui's, and, once [`render`] or [`render_regions`]
    /// returns, what the paint left there.
    pub extras: PaintExtras,
    /// Where the images go.
    #[cfg_attr(not(feature = "image"), allow(dead_code))]
    pub images: ImageTarget,
}

/// The copy-feedback style `node_id` merges onto its whole selection this frame.
///
/// Widgets that cannot place a cell within the selection get positional effects as a fade.
pub(crate) fn copy_feedback_style_for(ctx: &RenderContext<'_>, node_id: NodeId) -> Option<Style> {
    ctx.copy_feedback
        .and_then(|feedback| feedback.frame(node_id))
        .and_then(|frame| frame.style_at(None))
}

pub(crate) fn apply_copy_feedback_to_selection_style(
    ctx: &RenderContext<'_>,
    node_id: NodeId,
    selection_style: Style,
) -> Style {
    match copy_feedback_style_for(ctx, node_id) {
        Some(feedback) => selection_style.patch(feedback),
        None => selection_style,
    }
}

/// Helper struct to pass common render parameters.
pub(crate) struct RenderState<'a, 'b, 'c> {
    pub(crate) f: &'a mut ratatui::Frame<'b>,
    pub(crate) ctx: &'c RenderContext<'c>,
    pub(crate) focus_chain: &'c [NodeId],
    pub(crate) content: ratatui::layout::Rect,
    pub(crate) native_panes: bool,
    #[cfg(feature = "image")]
    pub(crate) images: ImagePaintState,
}

impl RenderState<'_, '_, '_> {
    fn layer_draws_images(&self) -> bool {
        #[cfg(feature = "image")]
        {
            self.images.layer_draws_images()
        }
        #[cfg(not(feature = "image"))]
        {
            false
        }
    }
}

fn build_focus_chain(tree: &NodeTree, focused: Option<NodeId>) -> Vec<NodeId> {
    let mut focus_chain: Vec<NodeId> = Vec::with_capacity(16);
    if let Some(mut id) = focused {
        while tree.is_valid(id) {
            focus_chain.push(id);
            let Some(parent) = tree.node(id).parent else {
                break;
            };
            id = parent;
        }
    }
    focus_chain
}

pub(crate) fn render(f: &mut ratatui::Frame<'_>, ctx: &RenderContext<'_>) {
    render_then(f, ctx, |_| {});
}

/// [`render`], with `over` drawing on top of the tree before the frame's cells are settled.
pub(crate) fn render_then(
    f: &mut ratatui::Frame<'_>,
    ctx: &RenderContext<'_>,
    over: impl FnOnce(&mut ratatui::Frame<'_>),
) {
    render_whole_then(f, ctx, false, over);
}

/// [`render_then`] into the single surface of a frame that could have been split. With
/// `native_panes`, a moving pane paints at its visual rectangle, as it does when it cannot be
/// promoted to its own surface.
pub(crate) fn render_whole_then(
    f: &mut ratatui::Frame<'_>,
    ctx: &RenderContext<'_>,
    native_panes: bool,
    over: impl FnOnce(&mut ratatui::Frame<'_>),
) {
    let overlays = ctx.tree.overlay_roots().len();
    #[cfg(feature = "image")]
    let images = paint_with_overlay_limit_and_skips(f, ctx, overlays, &[], native_panes);
    #[cfg(not(feature = "image"))]
    paint_with_overlay_limit_and_skips(f, ctx, overlays, &[], native_panes);
    preedit::paint(
        f.buffer_mut(),
        ctx.cursor_position,
        preedit_selection_style(ctx),
    );
    over(f);
    #[cfg(feature = "image")]
    images.finish(&ctx.images, f.buffer_mut());
    let area = f.area();
    ctx.extras.settle(f.buffer_mut(), [area]);
}

/// What a paint leaves to finish once nothing more is drawn: its images.
#[cfg(feature = "image")]
type Painted = ImagePaintState;
#[cfg(not(feature = "image"))]
type Painted = ();

fn paint_with_overlay_limit_and_skips(
    f: &mut ratatui::Frame<'_>,
    ctx: &RenderContext<'_>,
    overlay_limit: usize,
    skip_subtrees: &[NodeId],
    native_panes: bool,
) -> Painted {
    let _terminal_bg_scope = push_render_terminal_bg(ctx.terminal_bg);
    if let Some(caches_cell) = ctx.paint_glyph_caches.as_ref() {
        caches_cell.borrow_mut().clear();
    }
    let _memo_guard = ActiveMemoGuard::install(ctx.paint_glyph_caches.clone());
    let tree = ctx.tree;
    tree.marquee_full_paint(crate::widgets::label::FullPaint::Begin);
    let focused = ctx.focused;
    let size = f.area();

    // Paint the opt-in root viewport background first, so every cell the UI tree
    // does not explicitly style still reads as the configured surface instead of
    // the host terminal color.
    if let Some(bg) = current_render_screen_background() {
        f.render_widget(Block::default().style(bg), size);
    }

    let content = size;

    // Use Vec instead of HashSet - focus chains are typically < 16 nodes deep,
    // so linear .contains() is faster than hashing overhead.
    let focus_chain = build_focus_chain(tree, focused);

    let overlay_nodes = collect_overlay_nodes(tree);
    let overlay_roots = &tree.overlay_roots()[..overlay_limit.min(tree.overlay_roots().len())];
    let paint_post_overlays = overlay_roots.len() == tree.overlay_roots().len();
    let content_rect = crate::style::Rect {
        x: content.x as i16,
        y: content.y as i16,
        w: content.width,
        h: content.height,
    };

    let mut state = RenderState {
        f,
        ctx,
        focus_chain: &focus_chain,
        content,
        native_panes,
        #[cfg(feature = "image")]
        images: ImagePaintState::begin(&ctx.images, None),
    };

    let extra_root = extra_root_wrapper_children(tree);
    let initial_root = extra_root.map_or(tree.root, |(base, _extra)| base);
    let overlay_spotlights: Vec<Vec<Rect>> = (0..overlay_roots.len())
        .map(|index| {
            resolve_overlay_spotlight_rects(
                tree,
                overlay_roots,
                index,
                &overlay_nodes,
                initial_root,
                content_rect,
            )
        })
        .collect();

    #[cfg(feature = "terminal-images")]
    let image_occlusions = image_occlusion_rects(
        tree,
        overlay_roots,
        &overlay_spotlights,
        content_rect,
        extra_root,
    );
    #[cfg(feature = "terminal-images")]
    state
        .images
        .set_occlusions(image_occlusions_above(&image_occlusions, None));
    #[cfg(feature = "image")]
    let image_backdrops = overlay_image_backdrops(
        tree,
        overlay_roots,
        &overlay_spotlights,
        content_rect,
        ctx.terminal_bg,
    );
    #[cfg(feature = "image")]
    state.images.set_backdrops(
        image_backdrops
            .iter()
            .map(|(_, backdrop)| backdrop.clone())
            .collect(),
    );

    if tree.is_valid(initial_root) && !overlay_nodes.contains(&initial_root) {
        #[cfg(feature = "image")]
        state.images.set_pending_effects(pending_image_effects(
            tree,
            initial_root,
            content_rect,
            state.content,
            ctx.terminal_bg,
        ));
        render_subtree_skipping(
            &mut state,
            initial_root,
            Some(content_rect),
            RenderOffset::ZERO,
            skip_subtrees,
        );
    }

    for (overlay_index, overlay) in overlay_roots.iter().enumerate() {
        if !tree.is_valid(overlay.id) {
            continue;
        }
        #[cfg(feature = "image")]
        state.images.set_backdrops(
            image_backdrops
                .iter()
                .filter(|&&(index, _)| index > overlay_index)
                .map(|(_, backdrop)| backdrop.clone())
                .collect(),
        );
        #[cfg(feature = "terminal-images")]
        state.images.replace_occlusions(image_occlusions_above(
            &image_occlusions,
            Some(overlay_index),
        ));
        #[cfg(feature = "image")]
        state.images.set_pending_effects(pending_image_effects(
            tree,
            overlay.id,
            content_rect,
            state.content,
            ctx.terminal_bg,
        ));
        #[cfg(not(feature = "image"))]
        let _ = overlay_index;
        let animation = overlay_animation_frame(tree, overlay);
        let overlay_opacity = overlay_visibility(tree, overlay);
        let custom_effect = animation.and_then(|(recipe, context)| recipe.effect_at(context));
        let content_opacity =
            overlay_content_opacity(overlay_opacity, animation.map(|(recipe, _)| recipe));
        let surface_node = overlay_surface_node(tree, overlay.id);
        let restore_mode = overlay_clear_restore_mode(surface_node);
        let surface_alpha = overlay_surface_alpha(surface_node);
        if let Some(style) = overlay.backdrop {
            render_overlay_backdrop(
                &mut state,
                content_rect,
                style,
                overlay_opacity,
                &overlay_spotlights[overlay_index],
            );
        }
        let slide_offset = overlay_slide_offset(tree, overlay);
        let overlay_rect =
            overlay_paint_offset(tree, overlay).apply_to_rect(tree.node(overlay.id).rect);
        let absolute_overlay_rect = Rect {
            x: content_rect.x.saturating_add(overlay_rect.x),
            y: content_rect.y.saturating_add(overlay_rect.y),
            w: overlay_rect.w,
            h: overlay_rect.h,
        };
        let clear_rect = clip_overlay_clear_rect(content_rect, overlay_rect);
        let effect_backdrop = custom_effect
            .as_ref()
            .and_then(|_| snapshot_buffer_rect(state.f, absolute_overlay_rect, Some(content_rect)));

        // Snapshot all cells in the overlay area before clearing. After drawing
        // the overlay content, any untouched cells are restored so transparent
        // overlay regions keep the underlying glyphs and colors.
        if clear_rect.width > 0 && clear_rect.height > 0 {
            {
                let mut bg_snapshot = state.ctx.overlay_bg_snapshot.borrow_mut();
                let area_len = clear_rect.width as usize * clear_rect.height as usize;
                bg_snapshot.clear();
                bg_snapshot.resize(area_len, BufferCell::EMPTY);

                let buf = state.f.buffer_mut();
                for dy in 0..clear_rect.height {
                    for dx in 0..clear_rect.width {
                        let index = dy as usize * clear_rect.width as usize + dx as usize;
                        bg_snapshot[index] = buf
                            .cell((clear_rect.x + dx, clear_rect.y + dy))
                            .cloned()
                            .unwrap_or(BufferCell::EMPTY);
                    }
                }
            }

            state.f.render_widget(Clear, clear_rect);
        }
        // The subtree applies a wrapping `Animated` root's own move; only the slide comes from here.
        render_subtree(&mut state, overlay.id, Some(content_rect), slide_offset);
        apply_overlay_ancestor_effect_scopes(&mut state, overlay.id, overlay_rect, content_rect);

        // A translucent surface blended against the cleared region, not against what the overlay
        // covers, so redo that blend per cell now that the subtree has drawn. Runs before the
        // restore pass: cells the overlay never painted still hold the clear and are skipped here,
        // then restored below.
        if let Some(surface) = surface_alpha
            && clear_rect.width > 0
            && clear_rect.height > 0
        {
            let bg_snapshot = state.ctx.overlay_bg_snapshot.borrow();
            composite_overlay_surface_alpha(
                state.f,
                clear_rect,
                &bg_snapshot,
                state.ctx.terminal_bg,
                surface,
            );
        }

        // Restore any cell left untouched after the clear so transparent
        // overlays inherit the content already rendered beneath them.
        if restore_mode != OverlayClearRestoreMode::Opaque
            && clear_rect.width > 0
            && clear_rect.height > 0
        {
            {
                let bg_snapshot = state.ctx.overlay_bg_snapshot.borrow();
                let buf = state.f.buffer_mut();
                for dy in 0..clear_rect.height {
                    for dx in 0..clear_rect.width {
                        let saved_bg =
                            &bg_snapshot[dy as usize * clear_rect.width as usize + dx as usize];
                        let cx = clear_rect.x + dx;
                        let cy = clear_rect.y + dy;
                        if let Some(cell) = buf.cell_mut((cx, cy)) {
                            if is_clear_equivalent(cell) {
                                match restore_mode {
                                    OverlayClearRestoreMode::PreserveForeground => {
                                        *cell = saved_bg.clone();
                                    }
                                    OverlayClearRestoreMode::PreserveBackgroundOnly => {
                                        cell.bg = saved_bg.bg;
                                    }
                                    OverlayClearRestoreMode::Opaque => {}
                                }
                                continue;
                            }

                            if cell.bg == RColor::Reset {
                                cell.bg = saved_bg.bg;
                            }
                            if restore_mode == OverlayClearRestoreMode::PreserveForeground {
                                if cell.fg == RColor::Reset {
                                    cell.fg = saved_bg.fg;
                                }
                                inherit_underline_color(cell, saved_bg);
                            }
                        }
                    }
                }
            }
        }

        if overlay.copy_feedback_active {
            let feedback_rect = Rect {
                x: clear_rect.x as i16,
                y: clear_rect.y as i16,
                w: clear_rect.width,
                h: clear_rect.height,
            };
            apply_effect_style_clipped(
                state.f,
                feedback_rect,
                state.ctx.copy_feedback_style,
                Some(content_rect),
                state.ctx.terminal_bg,
            );
        }

        if let Some(effect) = custom_effect {
            apply_visual_effects_over_backdrop(
                state.f,
                absolute_overlay_rect,
                std::slice::from_ref(&effect),
                state.ctx.effect_phase,
                Some(content_rect),
                state.ctx.terminal_bg,
                effect_backdrop.as_ref(),
            );
        }
        if content_opacity < 1.0 {
            let bg_snapshot = state.ctx.overlay_bg_snapshot.borrow();
            composite_overlay_opacity(
                state.f,
                clear_rect,
                &bg_snapshot,
                state.ctx.terminal_bg,
                content_opacity,
            );
        }
    }

    if paint_post_overlays {
        if let (Some(label), Some((mx, my))) = (ctx.drag_preview_label, ctx.mouse_pos) {
            render_drag_preview(&mut state, ctx, label, mx, my);
        }

        if let Some(src_rect) = ctx.drag_preview_snapshot_rect {
            if let Some(target_rect) = ctx.drop_slot_source_preview_rect {
                render_drag_snapshot_at_target(&mut state, ctx, src_rect, target_rect);
            } else if let Some((mx, my)) = ctx.mouse_pos {
                render_drag_snapshot_preview(&mut state, ctx, src_rect, mx, my);
            }
        }

        if let (Some(preview_node), Some((mx, my))) = (ctx.drag_preview_node, ctx.mouse_pos)
            && tree.is_valid(preview_node)
        {
            let (anchor, source_rect) = tree
                .node(preview_node)
                .parent
                .filter(|&pid| tree.is_valid(pid))
                .and_then(|pid| {
                    let parent = tree.node(pid);
                    match &parent.kind {
                        NodeKind::DragSource(source) => Some((source.preview_anchor, parent.rect)),
                        _ => None,
                    }
                })
                .unwrap_or((
                    crate::widgets::DragPreviewAnchor::Free,
                    crate::style::Rect::default(),
                ));
            let (gx, gy) = ctx.drag_preview_grab_offset.unwrap_or((0, 0));
            let (ox, oy) = match anchor {
                crate::widgets::DragPreviewAnchor::Free => {
                    drag_snapshot_preview_origin(mx, my, (gx, gy), ctx.drag_preview_at_mouse)
                }
                crate::widgets::DragPreviewAnchor::VerticalRail => (
                    i32::from(source_rect.x),
                    i32::from(my).saturating_sub(i32::from(gy)),
                ),
                crate::widgets::DragPreviewAnchor::HorizontalRail => (
                    i32::from(mx).saturating_sub(i32::from(gx)),
                    i32::from(source_rect.y),
                ),
                crate::widgets::DragPreviewAnchor::CursorOffset(dx, dy) => (
                    i32::from(mx).saturating_add(i32::from(dx)),
                    i32::from(my).saturating_add(i32::from(dy)),
                ),
            };
            let offset = RenderOffset::from_cells(
                ox.saturating_sub(i32::from(state.content.x)),
                oy.saturating_sub(i32::from(state.content.y)),
            );
            // Clear the preview's screen rectangle before painting its subtree so underlying
            // glyphs, modifiers, and box-drawing seams (e.g. markdown tables) cannot bleed through
            // or trigger border-merge title preservation on the floating preview.
            let mut preview_screen_rect = offset.apply_to_rect(tree.node(preview_node).rect);
            preview_screen_rect.x = preview_screen_rect.x.saturating_add(state.content.x as i16);
            preview_screen_rect.y = preview_screen_rect.y.saturating_add(state.content.y as i16);
            let clear_rect = clip_overlay_clear_rect(content_rect, preview_screen_rect);
            if clear_rect.width > 0 && clear_rect.height > 0 {
                state.f.render_widget(Clear, clear_rect);
            }
            render_subtree(&mut state, preview_node, Some(content_rect), offset);
        }

        // The synthetic extra root hosts framework chrome such as DevTools. Render it
        // after app overlays/backdrops/effect scopes so app-level visual treatments
        // cannot dim or cover the DevTools panel. Input hit-testing still uses the
        // reconciled tree order and the wrapper remains passthrough.
        if let Some((_base, extra)) = extra_root
            && tree.is_valid(extra)
            && !overlay_nodes.contains(&extra)
        {
            #[cfg(feature = "image")]
            state.images.clear_pending_effects();
            render_subtree(&mut state, extra, Some(content_rect), RenderOffset::ZERO);
        }
    }

    #[cfg(feature = "terminal-images")]
    flush_occluded_image_cells(state.f, &state.images);

    // Last, so the inspector outline sits above overlays and chrome alike. It is
    // a debugging marker, not part of any widget's appearance.
    if paint_post_overlays
        && let Some(rect) = crate::backend::ratatui_backend::common::current_render_highlight()
    {
        draw_inspector_highlight(state.f, rect);
    }
    tree.marquee_full_paint(crate::widgets::label::FullPaint::Finish);
    #[cfg(feature = "image")]
    state.images
}

/// Colour of the inspector highlight outline.
///
/// Deliberately loud and unlike any theme accent, so it reads as an annotation
/// rather than as UI a widget drew for itself.
const INSPECTOR_HIGHLIGHT: ratatui::style::Color = ratatui::style::Color::Rgb(255, 0, 128);

/// Outline `rect` on top of the finished frame.
///
/// Draws on the border cells of the rect rather than filling it, so the widget
/// underneath stays readable while being marked. A one-cell-tall or -wide rect
/// is marked in full, since it has no interior to preserve.
fn draw_inspector_highlight(f: &mut ratatui::Frame<'_>, rect: crate::style::Rect) {
    let area = f.area();
    let style = ratatui::style::Style::default()
        .fg(INSPECTOR_HIGHLIGHT)
        .add_modifier(ratatui::style::Modifier::REVERSED);

    let x0 = rect.x.max(0) as u16;
    let y0 = rect.y.max(0) as u16;
    let x1 = x0.saturating_add(rect.w).min(area.x + area.width);
    let y1 = y0.saturating_add(rect.h).min(area.y + area.height);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let buf = f.buffer_mut();
    let thin = (y1 - y0) <= 2 || (x1 - x0) <= 2;
    for y in y0..y1 {
        for x in x0..x1 {
            let edge = thin || y == y0 || y == y1 - 1 || x == x0 || x == x1 - 1;
            if edge && let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_style(style);
            }
        }
    }
}

fn extra_root_wrapper_children(tree: &NodeTree) -> Option<(NodeId, NodeId)> {
    if !tree.is_valid(tree.root) {
        return None;
    }
    let root = tree.node(tree.root);
    if root
        .key
        .as_ref()
        .is_none_or(|key| key.as_ref() != crate::runtime::EXTRA_ROOT_WRAPPER_KEY)
    {
        return None;
    }
    if !matches!(root.kind, NodeKind::ZStack(_)) || root.children.len() != 2 {
        return None;
    }
    Some((root.children[0], root.children[1]))
}

pub(crate) fn render_regions(
    f: &mut ratatui::Frame<'_>,
    ctx: &RenderContext<'_>,
    regions: &[Rect],
) {
    let tree = ctx.tree;
    let content = f.area();
    let focus_chain = build_focus_chain(tree, ctx.focused);

    // A region no overlay reaches is the base tree alone. One an overlay paints into needs the
    // whole composite, which only the ordinary render produces.
    let under_overlay = !tree.overlay_roots().is_empty()
        && overlay_row_spans(tree).is_none_or(|spans| {
            regions.iter().any(|region| {
                let top = i32::from(region.y) - i32::from(content.y);
                let rows = top..top + i32::from(region.h);
                spans
                    .iter()
                    .any(|span| span.start < rows.end && rows.start < span.end)
            })
        });
    if !tree.is_valid(tree.root) || under_overlay || preedit::showing() {
        render(f, ctx);
        return;
    }

    let mut state = RenderState {
        f,
        ctx,
        focus_chain: &focus_chain,
        content,
        native_panes: false,
        #[cfg(feature = "image")]
        images: ImagePaintState::begin(&ctx.images, Some(regions)),
    };

    #[cfg(feature = "terminal-images")]
    {
        let content_rect = Rect {
            x: content.x as i16,
            y: content.y as i16,
            w: content.width,
            h: content.height,
        };
        let extra_root = extra_root_wrapper_children(tree);
        let initial_root = extra_root.map_or(tree.root, |(base, _)| base);
        let overlay_nodes = collect_overlay_nodes(tree);
        let overlays = tree.overlay_roots();
        let overlay_spotlights: Vec<Vec<Rect>> = (0..overlays.len())
            .map(|index| {
                resolve_overlay_spotlight_rects(
                    tree,
                    overlays,
                    index,
                    &overlay_nodes,
                    initial_root,
                    content_rect,
                )
            })
            .collect();
        state.images.set_occlusions(image_occlusions_above(
            &image_occlusion_rects(
                tree,
                overlays,
                &overlay_spotlights,
                content_rect,
                extra_root,
            ),
            None,
        ));
    }

    for &region in regions {
        if region.is_empty() {
            continue;
        }
        #[cfg(feature = "image")]
        state.images.set_pending_effects(pending_image_effects(
            tree,
            tree.root,
            region,
            state.content,
            ctx.terminal_bg,
        ));
        render_subtree(&mut state, tree.root, Some(region), RenderOffset::ZERO);
    }

    #[cfg(feature = "terminal-images")]
    flush_occluded_image_cells(state.f, &state.images);
    #[cfg(feature = "image")]
    state.images.finish(&ctx.images, state.f.buffer_mut());
    let areas = regions.iter().map(|region| to_ratatui_rect(*region));
    ctx.extras.settle(state.f.buffer_mut(), areas);
}

fn overlay_animation_frame<'a>(
    tree: &'a NodeTree,
    overlay: &'a crate::core::node::OverlayRoot,
) -> Option<(
    &'a crate::animation::VisibilityAnimation,
    crate::animation::VisibilityAnimationContext,
)> {
    use crate::core::node::OverlayAnimationSource;
    match overlay.animation.as_ref()? {
        OverlayAnimationSource::Snapshot(recipe, context) => Some((
            recipe,
            crate::animation::VisibilityAnimationContext::new(overlay.opacity, context.phase),
        )),
        OverlayAnimationSource::Node(id) => {
            if !tree.is_valid(*id) {
                return None;
            }
            let state = match &tree.node(*id).kind {
                NodeKind::Portal(portal) => portal.animation.as_ref(),
                NodeKind::Popover(popover) => popover.animation.as_ref(),
                _ => None,
            }?;
            Some((&state.recipe, state.context()))
        }
    }
}

/// Where an overlay's visibility slide currently paints it, relative to its resting rectangle.
fn overlay_slide_offset(tree: &NodeTree, overlay: &crate::core::node::OverlayRoot) -> RenderOffset {
    let Some((recipe, context)) = overlay_animation_frame(tree, overlay) else {
        return RenderOffset::ZERO;
    };
    if !recipe.slides() || !tree.is_valid(overlay.id) {
        return RenderOffset::ZERO;
    }
    let rect = tree.node(overlay.id).rect;
    RenderOffset::ZERO.add_cells(recipe.slide_offset_cells(context.progress, rect.w, rect.h))
}

/// The rows every overlay paints this frame, as half-open spans in tree coordinates, or `None`
/// when some overlay reaches beyond its own nodes.
///
/// An overlay paints over the base tree only where its subtree's nodes sit, after any slide or
/// `Animated` move, so a row outside every span looks exactly as the base tree paints it. A
/// backdrop dims the whole screen and a fading overlay blends with what it covers, so those cannot
/// be bounded that way.
pub(crate) fn overlay_row_spans(tree: &NodeTree) -> Option<Vec<std::ops::Range<i32>>> {
    let mut spans = Vec::new();
    for overlay in tree.overlay_roots() {
        if !tree.is_valid(overlay.id)
            || overlay.backdrop.is_some()
            || overlay_visibility(tree, overlay) < 1.0
        {
            return None;
        }
        let (_, slide) = overlay_slide_offset(tree, overlay).cells();
        let mut stack = vec![overlay.id];
        while let Some(id) = stack.pop() {
            if !tree.is_valid(id) {
                continue;
            }
            let rect = render_offset_for_node(tree, id).apply_to_rect(tree.node(id).rect);
            if rect.w > 0 && rect.h > 0 {
                let top = i32::from(rect.y) + slide;
                spans.push(top..top + i32::from(rect.h));
            }
            stack.extend(tree.node(id).children.iter().copied());
        }
    }
    Some(spans)
}

/// Everything that moves an overlay away from its resting rectangle while it paints: a wrapping
/// `Animated` root's move (a toast stack closing a gap) plus its visibility slide.
pub(crate) fn overlay_paint_offset(
    tree: &NodeTree,
    overlay: &crate::core::node::OverlayRoot,
) -> RenderOffset {
    let offset = overlay_slide_offset(tree, overlay);
    match &tree.node(overlay.id).kind {
        NodeKind::Animated(animated) => offset.add_cells(animated.visual_position_offset_cells()),
        _ => offset,
    }
}

/// How far from its layout rectangle a node paints: the moves of the `Animated` wrappers above it
/// and, inside an overlay, that overlay's visibility slide. These are the offsets the paint
/// applies, so anything placed by the paint, such as the caret, moves by exactly this much.
pub(crate) fn node_paint_offset(tree: &NodeTree, id: NodeId) -> RenderOffset {
    // `render_offset_for_node` already includes an `Animated` overlay root's own move, so only
    // the slide is added here.
    let offset = render_offset_for_node(tree, id);
    let mut current = Some(id);
    while let Some(node_id) = current.filter(|&node_id| tree.is_valid(node_id)) {
        if let Some(overlay) = tree.overlay_roots().iter().find(|root| root.id == node_id) {
            return offset.add(overlay_slide_offset(tree, overlay));
        }
        if node_id == tree.root {
            break;
        }
        current = tree.node(node_id).parent;
    }
    offset
}

fn overlay_visibility(tree: &NodeTree, overlay: &crate::core::node::OverlayRoot) -> f32 {
    overlay_animation_frame(tree, overlay)
        .map_or(overlay.opacity, |(_, context)| context.progress)
        .clamp(0.0, 1.0)
}

fn overlay_content_opacity(
    visibility: f32,
    recipe: Option<&crate::animation::VisibilityAnimation>,
) -> f32 {
    if recipe.is_some_and(|recipe| recipe.paints_effect()) {
        1.0
    } else {
        visibility
    }
}

fn collect_overlay_nodes(tree: &NodeTree) -> HashSet<NodeId> {
    let mut overlay_nodes = HashSet::new();
    for overlay in tree.overlay_roots() {
        collect_overlay_subtree(tree, overlay.id, &mut overlay_nodes);
    }
    overlay_nodes
}

fn collect_overlay_subtree(tree: &NodeTree, root: NodeId, out: &mut HashSet<NodeId>) {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !tree.is_valid(id) {
            continue;
        }
        if !out.insert(id) {
            continue;
        }
        let node = tree.node(id);
        for &child in node.children.iter().rev() {
            if tree.is_valid(child) {
                stack.push(child);
            }
        }
    }
}

fn apply_overlay_ancestor_effect_scopes(
    state: &mut RenderState<'_, '_, '_>,
    overlay_root: NodeId,
    overlay_rect: Rect,
    content_rect: Rect,
) {
    let tree = state.ctx.tree;
    let mut parent = tree.node(overlay_root).parent;
    let mut rect = overlay_rect;
    rect.x = rect.x.saturating_add(state.content.x as i16);
    rect.y = rect.y.saturating_add(state.content.y as i16);

    while let Some(id) = parent {
        if !tree.is_valid(id) {
            break;
        }

        let node = tree.node(id);
        if let NodeKind::EffectScope(scope) = &node.kind
            && !scope.effects.is_empty()
        {
            apply_visual_effects_clipped(
                state.f,
                rect,
                &scope.effects,
                state.ctx.effect_phase,
                Some(content_rect),
                state.ctx.terminal_bg,
            );
        }

        parent = node.parent;
    }
}

fn render_subtree(
    state: &mut RenderState<'_, '_, '_>,
    root: NodeId,
    clip_rect: Option<crate::style::Rect>,
    offset: RenderOffset,
) {
    render_subtree_skipping(state, root, clip_rect, offset, &[]);
}

fn clip_during_animated_move(
    state: &RenderState<'_, '_, '_>,
    id: NodeId,
    clip: Option<Rect>,
    delta: (i16, i16),
) -> Option<Rect> {
    if state.native_panes && surfaces::is_moving_pane(state.ctx.tree, id) {
        clip
    } else {
        translate_clip(clip, delta)
    }
}

fn render_subtree_skipping(
    state: &mut RenderState<'_, '_, '_>,
    root: NodeId,
    clip_rect: Option<crate::style::Rect>,
    offset: RenderOffset,
    skip_nodes: &[NodeId],
) {
    let tree = state.ctx.tree;
    let mut divider_junctions =
        crate::backend::ratatui_backend::renderers::divider::DividerJunctionState::default();
    enum RenderStackItem {
        Node(NodeId, Option<crate::style::Rect>, RenderOffset),
        EffectScopePost(
            NodeId,
            Option<crate::style::Rect>,
            RenderOffset,
            EffectPhase,
            Option<BufferSnapshot>,
            EffectImageScope,
        ),
        AnimatedPost(
            NodeId,
            Option<crate::style::Rect>,
            RenderOffset,
            Option<BufferSnapshot>,
        ),
        SplitterPost(NodeId, Option<crate::style::Rect>, RenderOffset),
        DropTargetPost(NodeId, Option<crate::style::Rect>, RenderOffset),
        MouseRegionPost(NodeId, Option<crate::style::Rect>, RenderOffset),
    }

    let mut stack: Vec<RenderStackItem> = Vec::new();
    if tree.is_valid(root) {
        stack.push(RenderStackItem::Node(root, clip_rect, offset));
    }

    while let Some(item) = stack.pop() {
        // Everything painted for this item lands inside its node's paint area, so a late-bound
        // value resolved while painting it is recorded against that area. See
        // `crate::animation::registry::paint_area_scope`.
        let _paint_area = {
            let (id, clip, offset) = match &item {
                RenderStackItem::Node(id, clip, offset)
                | RenderStackItem::EffectScopePost(id, clip, offset, ..)
                | RenderStackItem::AnimatedPost(id, clip, offset, _)
                | RenderStackItem::SplitterPost(id, clip, offset)
                | RenderStackItem::DropTargetPost(id, clip, offset)
                | RenderStackItem::MouseRegionPost(id, clip, offset) => (*id, *clip, *offset),
            };
            let (offset, clip) = match (&item, tree.is_valid(id).then(|| &tree.node(id).kind)) {
                // A node item is painted at its own `Animated` move, which it applies below.
                (RenderStackItem::Node(..), Some(NodeKind::Animated(animated))) => {
                    let delta = animated.visual_position_offset_cells();
                    (
                        offset.add_cells(delta),
                        clip_during_animated_move(state, id, clip, delta),
                    )
                }
                _ => (offset, clip),
            };
            tree.is_valid(id).then(|| {
                crate::animation::registry::paint_area_scope(node_paint_area(
                    state, id, clip, offset,
                ))
            })
        };
        match item {
            RenderStackItem::Node(id, current_clip, inherited_offset) => {
                if !tree.is_valid(id) || skip_nodes.contains(&id) {
                    continue;
                }
                let node = tree.node(id);
                let (node_offset, node_clip) = if let NodeKind::Animated(animated) = &node.kind {
                    let delta = animated.visual_position_offset_cells();
                    (
                        inherited_offset.add_cells(delta),
                        clip_during_animated_move(state, id, current_clip, delta),
                    )
                } else {
                    (inherited_offset, current_clip)
                };
                let prepared_divider = if let NodeKind::Divider(divider) = &node.kind {
                    let mut rect = node_offset.apply_to_rect(node.rect);
                    rect.x = rect.x.saturating_add(state.content.x as i16);
                    rect.y = rect.y.saturating_add(state.content.y as i16);
                    node_clip
                        .is_none_or(|clip| !rect.intersection(&clip).is_empty())
                        .then(|| {
                            let rendered = crate::backend::ratatui_backend::renderers::divider::rendered_divider(
                                state, node, divider, rect, node_clip,
                            );
                            divider_junctions.prepare(state.f, rendered)
                        })
                } else {
                    None
                };
                let (
                    child_clip,
                    defer_effect_scope_render,
                    defer_animated_render,
                    defer_splitter_render,
                    defer_drop_overlay,
                    defer_mouse_region_post,
                ) = render_node(state, node, node_clip, node_offset);
                #[cfg(feature = "image")]
                if !defer_effect_scope_render && !defer_animated_render {
                    state.images.image_effects_applied(id);
                }
                if let Some(prepared) = prepared_divider {
                    divider_junctions.finish(state.f, prepared);
                }
                if defer_effect_scope_render {
                    // Taken before any child paints: this is what lies beneath the scope, for
                    // effects that composite over it rather than post-process its content.
                    let backdrop = match &node.kind {
                        NodeKind::EffectScope(scope)
                            if scope.effects.iter().any(VisualEffect::uses_backdrop) =>
                        {
                            let mut rect = node_offset.apply_to_rect(node.rect);
                            rect.x = rect.x.saturating_add(state.content.x as i16);
                            rect.y = rect.y.saturating_add(state.content.y as i16);
                            snapshot_buffer_rect(state.f, rect, node_clip)
                        }
                        _ => None,
                    };
                    stack.push(RenderStackItem::EffectScopePost(
                        id,
                        node_clip,
                        node_offset,
                        state.ctx.effect_phase,
                        backdrop,
                        effect_scope_image_mask(state, node, node_offset),
                    ));
                }
                let animated_restore_snapshot = if let NodeKind::Animated(animated) = &node.kind {
                    if animated
                        .visibility
                        .as_ref()
                        .is_some_and(|state| state.recipe.paints_effect() && state.progress() < 1.0)
                        || animated_snapshots_opacity_underlay(animated)
                    {
                        let mut rect =
                            animated_effect_rect(animated, node_offset.apply_to_rect(node.rect));
                        if rect.h == 0 {
                            None
                        } else {
                            rect.x = rect.x.saturating_add(state.content.x as i16);
                            rect.y = rect.y.saturating_add(state.content.y as i16);
                            snapshot_buffer_rect(state.f, rect, node_clip)
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if defer_animated_render {
                    stack.push(RenderStackItem::AnimatedPost(
                        id,
                        node_clip,
                        node_offset,
                        animated_restore_snapshot,
                    ));
                }
                if defer_splitter_render {
                    stack.push(RenderStackItem::SplitterPost(id, node_clip, node_offset));
                }
                if defer_drop_overlay {
                    stack.push(RenderStackItem::DropTargetPost(id, node_clip, node_offset));
                }
                if defer_mouse_region_post {
                    stack.push(RenderStackItem::MouseRegionPost(id, node_clip, node_offset));
                }
                for &child in node.children.iter().rev() {
                    if tree.is_valid(child)
                        && node.kind.root_portal_content() != Some(child)
                        && node.kind.drag_preview_child() != Some(child)
                    {
                        stack.push(RenderStackItem::Node(child, child_clip, node_offset));
                    }
                }
            }
            RenderStackItem::EffectScopePost(
                id,
                current_clip,
                node_offset,
                effect_phase,
                backdrop,
                image_mask,
            ) => {
                #[cfg(feature = "terminal-images")]
                if let Some(mark) = image_mask {
                    state.images.truncate_occlusions(mark);
                }
                #[cfg(not(feature = "terminal-images"))]
                let _ = image_mask;
                #[cfg(feature = "image")]
                state.images.image_effects_applied(id);
                if !tree.is_valid(id) {
                    continue;
                }
                let node = tree.node(id);
                let NodeKind::EffectScope(scope) = &node.kind else {
                    continue;
                };
                let mut rect = node_offset.apply_to_rect(node.rect);
                rect.x = rect.x.saturating_add(state.content.x as i16);
                rect.y = rect.y.saturating_add(state.content.y as i16);
                let terminal_bg = state.ctx.terminal_bg;
                let draws_images = state.layer_draws_images();
                keeping_kitty_placeholders(state.f, rect, current_clip, draws_images, |f| {
                    apply_visual_effects_over_backdrop(
                        f,
                        rect,
                        &scope.effects,
                        effect_phase,
                        current_clip,
                        terminal_bg,
                        backdrop.as_ref(),
                    );
                });
            }
            RenderStackItem::AnimatedPost(id, current_clip, node_offset, restore_snapshot) => {
                #[cfg(feature = "image")]
                state.images.image_effects_applied(id);
                if !tree.is_valid(id) {
                    continue;
                }
                let node = tree.node(id);
                let NodeKind::Animated(animated) = &node.kind else {
                    continue;
                };
                let mut rect = animated_effect_rect(animated, node_offset.apply_to_rect(node.rect));
                if rect.h == 0 {
                    continue;
                }
                rect.x = rect.x.saturating_add(state.content.x as i16);
                rect.y = rect.y.saturating_add(state.content.y as i16);
                let terminal_bg = state.ctx.terminal_bg;
                let draws_images = state.layer_draws_images();
                keeping_kitty_placeholders(state.f, rect, current_clip, draws_images, |f| {
                    render_animated(
                        f,
                        animated,
                        rect,
                        current_clip,
                        restore_snapshot.as_ref(),
                        terminal_bg,
                    );
                });
                if let Some(effect) = animated
                    .visibility
                    .as_ref()
                    .and_then(|state| state.recipe.effect_at(state.context()))
                {
                    apply_visual_effects_over_backdrop(
                        state.f,
                        rect,
                        std::slice::from_ref(&effect),
                        state.ctx.effect_phase,
                        current_clip,
                        terminal_bg,
                        restore_snapshot.as_ref(),
                    );
                }
                if animated.effective_opacity() <= f32::EPSILON
                    && let Some(snapshot) = restore_snapshot
                {
                    restore_fully_transparent_animated(state.f, snapshot, animated.opacity_fg_only);
                }
            }
            RenderStackItem::SplitterPost(id, current_clip, node_offset) => {
                if !tree.is_valid(id) {
                    continue;
                }
                let node = tree.node(id);
                let NodeKind::Splitter(splitter) = &node.kind else {
                    continue;
                };
                let mut rect = node_offset.apply_to_rect(node.rect);
                rect.x = rect.x.saturating_add(state.content.x as i16);
                rect.y = rect.y.saturating_add(state.content.y as i16);
                render_splitter_node(state, id, splitter, rect, current_clip);
            }
            RenderStackItem::DropTargetPost(id, current_clip, node_offset) => {
                if !tree.is_valid(id) {
                    continue;
                }
                let node = tree.node(id);
                let NodeKind::DropTarget(target) = &node.kind else {
                    continue;
                };
                if !target.dnd_highlighted || target.highlight != DropHighlight::Overlay {
                    continue;
                }
                let mut rect = node_offset.apply_to_rect(node.rect);
                rect.x = rect.x.saturating_add(state.content.x as i16);
                rect.y = rect.y.saturating_add(state.content.y as i16);
                let (_clipped, rrect) = if let Some(clip) = current_clip {
                    let clipped = rect.intersection(&clip);
                    if clipped.is_empty() {
                        continue;
                    }
                    (clipped, to_ratatui_rect(clipped))
                } else {
                    (rect, to_ratatui_rect(rect))
                };
                let highlight_style = resolve_slot(
                    node.active_theme(),
                    ThemeRole::DropTargetActive,
                    &target.highlight_style,
                );
                if !highlight_style.is_empty() {
                    state.f.render_widget(
                        Block::default().style(to_ratatui_style(highlight_style)),
                        rrect,
                    );
                }
            }
            RenderStackItem::MouseRegionPost(id, current_clip, node_offset) => {
                if !tree.is_valid(id) {
                    continue;
                }
                let node = tree.node(id);
                let NodeKind::MouseRegion(region) = &node.kind else {
                    continue;
                };
                let mut rect = node_offset.apply_to_rect(node.rect);
                rect.x = rect.x.saturating_add(state.content.x as i16);
                rect.y = rect.y.saturating_add(state.content.y as i16);
                apply_visual_effects_clipped(
                    state.f,
                    rect,
                    &region.hover_effects,
                    state.ctx.effect_phase,
                    current_clip,
                    state.ctx.terminal_bg,
                );
            }
        }
    }
}

#[cfg(feature = "terminal-images")]
type EffectImageScope = Option<usize>;
/// Without terminal images an effect scope never has image holes: the mask is always `None`.
#[cfg(not(feature = "terminal-images"))]
type EffectImageScope = Option<std::convert::Infallible>;

#[cfg(not(feature = "terminal-images"))]
fn effect_scope_image_mask(
    _state: &mut RenderState<'_, '_, '_>,
    _node: &crate::core::node::Node,
    _offset: RenderOffset,
) -> EffectImageScope {
    None
}

/// The scope's image holes, over its whole rect: the same bounds its cell effects get. Not cut to
/// the clip, which on a partial paint is only the damaged region: an image elsewhere in the scope
/// keeps its own committed plan, and that plan still has to leave the effect's holes.
#[cfg(feature = "terminal-images")]
fn effect_scope_image_mask(
    state: &mut RenderState<'_, '_, '_>,
    node: &crate::core::node::Node,
    offset: RenderOffset,
) -> EffectImageScope {
    let NodeKind::EffectScope(scope) = &node.kind else {
        return None;
    };
    if scope.cells_only {
        return None;
    }
    let mut rect = offset.apply_to_rect(node.rect);
    rect.x = rect.x.saturating_add(state.content.x as i16);
    rect.y = rect.y.saturating_add(state.content.y as i16);
    let ctx = crate::style::EffectPrepareContext::new(rect)
        .with_phase(state.ctx.effect_phase)
        .with_elapsed(crate::animation::registry::render_elapsed())
        .with_terminal_bg(state.ctx.terminal_bg);
    let holes = crate::backend::ratatui_backend::renderers::image_effects::image_mask_holes(
        &scope.effects,
        ctx,
    );
    Some(state.images.push_occlusions(holes))
}

#[cfg(feature = "diff-view")]
fn patch_diff_line_range_preview_row(
    f: &mut ratatui::Frame<'_>,
    row: Rect,
    clip_rect: Option<Rect>,
    style: Style,
) {
    let row = clip_rect.map_or(row, |clip| row.intersection(&clip));
    if row.w == 0 || row.h == 0 {
        return;
    }
    let area = to_ratatui_rect(row);
    let buffer = f.buffer_mut();
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let Some(cell) = buffer.cell_mut((x, y)) else {
                continue;
            };
            let backdrop = (cell.bg != RColor::Reset).then(|| from_ratatui_color(cell.bg));
            let overlay = finalize_style(style, backdrop, ContrastPolicy::Off);
            cell.set_style(to_ratatui_style(overlay));
        }
    }
}

#[cfg(feature = "diff-view")]
fn render_diff_line_range_preview(
    f: &mut ratatui::Frame<'_>,
    tree: &NodeTree,
    node: &crate::core::node::Node,
    rect: Rect,
    clip_rect: Option<Rect>,
) {
    match &node.kind {
        NodeKind::DocumentView(doc) => {
            let Some(config) = doc.diff_line_click.as_ref() else {
                return;
            };
            let inner = rect.inner(doc.border, doc.padding);
            let content = doc.content_layout(inner);
            let row_width = u16::try_from(content.content_x.saturating_sub(inner.x))
                .unwrap_or(0)
                .saturating_add(content.content_width);
            for visible_row in 0..usize::from(content.content_height) {
                let visual_idx = doc.scroll_offset.saturating_add(visible_row);
                let Some(source_line) = doc.visual_cache.source_line_map.get(visual_idx).copied()
                else {
                    continue;
                };
                let Some(style) = tree.diff_line_range_preview_style(node.id, config, source_line)
                else {
                    continue;
                };
                patch_diff_line_range_preview_row(
                    f,
                    Rect {
                        x: inner.x,
                        y: inner.y.saturating_add(visible_row as i16),
                        w: row_width,
                        h: 1,
                    },
                    clip_rect,
                    style,
                );
            }
        }
        NodeKind::TextArea(area) => {
            let Some(config) = area.diff_line_click.as_ref() else {
                return;
            };
            let metrics = area.metrics(rect);
            let row_width =
                u16::try_from(metrics.content_rect.x.saturating_sub(metrics.inner_rect.x))
                    .unwrap_or(0)
                    .saturating_add(metrics.content_rect.w);
            let Some(lines) = area.visual_cache.latest_lines() else {
                return;
            };
            for visible_row in 0..usize::from(metrics.content_rect.h) {
                let visual_idx = area.scroll_offset.saturating_add(visible_row);
                let Some(source_line) = lines
                    .get(visual_idx)
                    .map(|line| line.line_num.saturating_sub(1))
                else {
                    continue;
                };
                let Some(style) = tree.diff_line_range_preview_style(node.id, config, source_line)
                else {
                    continue;
                };
                patch_diff_line_range_preview_row(
                    f,
                    Rect {
                        x: metrics.inner_rect.x,
                        y: metrics.inner_rect.y.saturating_add(visible_row as i16),
                        w: row_width,
                        h: 1,
                    },
                    clip_rect,
                    style,
                );
            }
        }
        _ => {}
    }
}

/// Every cell a node's paint can reach: its own rectangle where it sits on screen, clipped to
/// what its ancestors let it paint, plus the cells a few kinds deliberately paint beyond it.
///
/// A joined frame draws its shared border one cell above and to the left of its rectangle. A
/// divider runs to the edges of its parent frame and drops junction glyphs onto that frame's
/// border. A scrolling widget can hang an integrated scrollbar on an ancestor frame's edge,
/// outside its own rectangle and its clip; those tracks come from the same lookup its renderer
/// uses, so the area names exactly the strips it can draw on.
fn node_paint_area(
    state: &RenderState<'_, '_, '_>,
    id: NodeId,
    clip: Option<crate::style::Rect>,
    offset: RenderOffset,
) -> crate::animation::registry::PaintArea {
    let node = state.ctx.tree.node(id);
    let area =
        crate::animation::registry::PaintArea::new(node_own_paint_area(state, id, clip, offset));
    let hosts_integrated_scrollbar = matches!(
        node.kind,
        NodeKind::List(_)
            | NodeKind::Table(_)
            | NodeKind::ScrollView(_)
            | NodeKind::TextArea(_)
            | NodeKind::DocumentView(_)
    );
    #[cfg(feature = "terminal")]
    let hosts_integrated_scrollbar =
        hosts_integrated_scrollbar || matches!(node.kind, NodeKind::Terminal(_));
    if !hosts_integrated_scrollbar {
        return area;
    }
    match ancestor_frame_integrated_tracks(state, node.parent) {
        Some(tracks) => area
            .with(tracks.v.map_or_else(Default::default, |track| track.strip))
            .with(tracks.h.map_or_else(Default::default, |track| track.strip)),
        None => area,
    }
}

/// The part of [`node_paint_area`] inside the node's own rectangle and the cells next to it.
fn node_own_paint_area(
    state: &RenderState<'_, '_, '_>,
    id: NodeId,
    clip: Option<crate::style::Rect>,
    offset: RenderOffset,
) -> crate::style::Rect {
    let tree = state.ctx.tree;
    let node = tree.node(id);
    let place = |rect: crate::style::Rect| {
        let mut rect = offset.apply_to_rect(rect);
        rect.x = rect.x.saturating_add(state.content.x as i16);
        rect.y = rect.y.saturating_add(state.content.y as i16);
        rect
    };
    let grow = |rect: crate::style::Rect, left: u16, top: u16, right: u16, bottom: u16| {
        crate::style::Rect {
            x: rect.x.saturating_sub(left as i16),
            y: rect.y.saturating_sub(top as i16),
            w: rect.w.saturating_add(left).saturating_add(right),
            h: rect.h.saturating_add(top).saturating_add(bottom),
        }
    };
    let area = match &node.kind {
        NodeKind::Frame(props) if props.join_frame => grow(place(node.rect), 1, 1, 0, 0),
        NodeKind::Divider(_) => {
            let parent = node
                .parent
                .filter(|&parent| tree.is_valid(parent))
                .map_or(node.rect, |parent| tree.node(parent).rect);
            grow(place(parent.bounding(&node.rect)), 1, 1, 1, 1)
        }
        _ => place(node.rect),
    };
    clip.map_or(area, |clip| area.intersection(&clip))
}

fn render_node(
    state: &mut RenderState<'_, '_, '_>,
    node: &crate::core::node::Node,
    clip_rect: Option<crate::style::Rect>,
    offset: RenderOffset,
) -> (Option<crate::style::Rect>, bool, bool, bool, bool, bool) {
    let mut rect = offset.apply_to_rect(node.rect);
    rect.x = rect.x.saturating_add(state.content.x as i16);
    rect.y = rect.y.saturating_add(state.content.y as i16);

    // A native pane keeps its backing allocation while the frame border follows the
    // visual size. Use those same bounds for the early visibility check when merged.
    if state.native_panes {
        rect = surfaces::native_pane_paint_rect(state.ctx.tree, node, rect);
    }

    let (_clipped_rect, rrect) = if let Some(clip) = clip_rect {
        let clipped = rect.intersection(&clip);
        if clipped.is_empty() {
            return (Some(clipped), false, false, false, false, false);
        }
        (clipped, to_ratatui_rect(clipped))
    } else {
        if rect.is_empty() {
            return (Some(rect), false, false, false, false, false);
        }
        (rect, to_ratatui_rect(rect))
    };

    let clip_bounds = clip_rect;
    let mut child_clip = clip_rect;
    let mut defer_effect_scope_render = false;
    let mut defer_animated_render = false;
    let mut defer_splitter_render = false;
    let mut defer_drop_target_overlay = false;
    let mut defer_mouse_region_post = false;
    let intersect_clip =
        |target: crate::style::Rect| clip_rect.map(|c| c.intersection(&target)).unwrap_or(target);

    let node_id = node.id;
    let active_theme = node.active_theme();
    match &node.kind {
        NodeKind::Frame(props) => {
            let join_overlap =
                frame_join_overlap_indexed(state.ctx.join_index, node.id, props, node.rect);
            let geometry = compute_frame_geometry(props, rect, join_overlap, true);
            render_frame_node(state, node, props, &geometry, clip_bounds);
            let mut inner_clip = geometry.content_rect;
            if let Some(header_rect) = geometry.header_rect {
                let x1 = inner_clip.x.min(header_rect.x);
                let y1 = inner_clip.y.min(header_rect.y);
                let x2 = (inner_clip.x.saturating_add(inner_clip.w as i16))
                    .max(header_rect.x.saturating_add(header_rect.w as i16));
                let y2 = (inner_clip.y.saturating_add(inner_clip.h as i16))
                    .max(header_rect.y.saturating_add(header_rect.h as i16));
                inner_clip = Rect {
                    x: x1,
                    y: y1,
                    w: x2.saturating_sub(x1).max(0) as u16,
                    h: y2.saturating_sub(y1).max(0) as u16,
                };
            }
            child_clip = Some(intersect_clip(inner_clip));
        }
        NodeKind::VStack(node) => {
            render_vstack_node(
                state.f,
                node,
                active_theme,
                rect,
                rrect,
                clip_bounds,
                state.ctx.terminal_bg.map(from_ratatui_color),
            );
            let inner = rect.inner(node.props.border, node.props.padding);
            child_clip = Some(intersect_clip(inner));
        }
        NodeKind::HStack(node) => {
            render_hstack_node(
                state.f,
                node,
                active_theme,
                rect,
                rrect,
                clip_bounds,
                state.ctx.terminal_bg.map(from_ratatui_color),
            );
            let inner = rect.inner(node.props.border, node.props.padding);
            child_clip = Some(intersect_clip(inner));
        }
        NodeKind::Grid(node) => {
            let mut props = node.props.clone();
            props.style = resolve_base_style(active_theme, props.style);
            render_grid(
                state.f,
                &props,
                rect,
                rrect,
                GridRenderCtx {
                    clip_rect: clip_bounds,
                    terminal_bg: state.ctx.terminal_bg.map(from_ratatui_color),
                },
            );
            let inner = rect.inner(node.props.border, node.props.padding);
            child_clip = Some(intersect_clip(inner));
        }
        NodeKind::Flow(node) => {
            render_hstack(
                state.f,
                &StackProps {
                    style: resolve_base_style(active_theme, node.style),
                    padding: node.padding,
                    border: node.border,
                    border_style: node.border_style,
                    ..StackProps::default()
                },
                rect,
                rrect,
                clip_bounds,
                state.ctx.terminal_bg.map(from_ratatui_color),
            );
            let inner = rect.inner(node.border, node.padding);
            child_clip = Some(intersect_clip(inner));
        }
        NodeKind::Canvas(node) => {
            let style = resolve_base_style(active_theme, node.style);
            let terminal_bg = state.ctx.terminal_bg;
            let draws_images = state.layer_draws_images();
            keeping_kitty_placeholders(state.f, rect, clip_bounds, draws_images, |f| {
                render_zstack_center(f, &style, rect, rrect, clip_bounds, terminal_bg);
            });
            child_clip = Some(intersect_clip(rect));
        }
        NodeKind::Center(node) => {
            let style = resolve_base_style(active_theme, node.style);
            let terminal_bg = state.ctx.terminal_bg;
            let draws_images = state.layer_draws_images();
            keeping_kitty_placeholders(state.f, rect, clip_bounds, draws_images, |f| {
                render_zstack_center(f, &style, rect, rrect, clip_bounds, terminal_bg);
            });
            child_clip = Some(intersect_clip(rect));
        }
        NodeKind::EffectScope(scope) => {
            child_clip = Some(intersect_clip(rect));
            defer_effect_scope_render = !scope.effects.is_empty();
        }
        NodeKind::Animated(animated) => {
            let clip_rect = if animated.size_is_animating() {
                let (vw, vh) = animated.visual_size_cells((rect.w, rect.h));
                crate::style::Rect {
                    w: vw,
                    h: vh,
                    ..rect
                }
            } else {
                rect
            };
            child_clip = Some(intersect_clip(clip_rect));
            defer_animated_render = animated_paints_cells(animated);
        }
        NodeKind::CenterPin(node) => {
            let style = resolve_base_style(active_theme, node.style);
            let terminal_bg = state.ctx.terminal_bg;
            let draws_images = state.layer_draws_images();
            keeping_kitty_placeholders(state.f, rect, clip_bounds, draws_images, |f| {
                render_zstack_center(f, &style, rect, rrect, clip_bounds, terminal_bg);
            });
            child_clip = Some(intersect_clip(rect));
        }
        NodeKind::StatusBarLayout(node) => {
            let style = resolve_base_style(active_theme, node.style);
            let terminal_bg = state.ctx.terminal_bg;
            let draws_images = state.layer_draws_images();
            keeping_kitty_placeholders(state.f, rect, clip_bounds, draws_images, |f| {
                render_zstack_center(f, &style, rect, rrect, clip_bounds, terminal_bg);
            });
            let inner = rect.inner(false, node.padding);
            child_clip = Some(intersect_clip(inner));
        }
        NodeKind::ScrollView(scroll_view) => {
            child_clip = Some(render_scroll_view_node(
                state,
                node,
                scroll_view,
                rect,
                rrect,
                clip_bounds,
            ));
        }
        NodeKind::PanView(_) => {
            child_clip = Some(intersect_clip(rect));
        }
        NodeKind::Text(text) => {
            let window = text.label_window(
                rect.w as usize,
                rect.h,
                state.ctx.hovered == Some(node_id),
                true,
            );
            let effect = window.as_ref().and_then(|window| {
                window
                    .overflow_effect(&text.presentation)
                    .map(|effect| (effect, window.overflow))
            });
            let backdrop = effect
                .filter(|(effect, _)| effect.uses_backdrop())
                .and_then(|_| snapshot_buffer_rect(state.f, rect, clip_bounds));
            render_text(
                state.f,
                window
                    .as_ref()
                    .map_or(text.spans.as_slice(), |window| window.spans.as_slice()),
                resolve_base_style(active_theme, text.style),
                window
                    .as_ref()
                    .map_or(text.presentation.overflow, |_| crate::Overflow::Clip),
                crate::backend::ratatui_backend::renderers::text::TextRenderCtx {
                    rect,
                    rrect,
                    clip_rect: clip_bounds,
                    terminal_bg: state.ctx.terminal_bg.map(from_ratatui_color),
                },
            );
            if let Some((effect, overflow)) = effect {
                crate::backend::ratatui_backend::common::apply_label_effect(
                    state.f,
                    rect,
                    effect,
                    state.ctx.effect_phase,
                    clip_bounds,
                    state.ctx.terminal_bg,
                    (backdrop.as_ref(), overflow),
                );
            }
        }
        #[cfg(feature = "big-text")]
        NodeKind::BigText(node) => {
            render_big_text(
                state.f,
                &node.output.lines,
                node.output.width,
                rect,
                crate::backend::ratatui_backend::renderers::big_text::BigTextRenderCtx {
                    rrect,
                    clip_rect: clip_bounds,
                    base_style: resolve_base_style(active_theme, node.style),
                    gradient: node.gradient,
                    shadow: node.shadow,
                },
            );
        }
        NodeKind::AsciiCanvas(node) => {
            render_ascii_canvas(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds,
                state.ctx.terminal_bg.map(from_ratatui_color),
            );
        }
        NodeKind::Input(node) => {
            render_input_node(state, node_id, node, rect, rrect, clip_bounds);
        }
        NodeKind::HexArea(hex_area) => {
            render_hex_area_node(state, node_id, hex_area, rect, rrect, clip_bounds);
        }
        #[cfg(feature = "image")]
        NodeKind::Image(node) => {
            if state.ctx.images_enabled {
                render_image(
                    state.f,
                    node_id,
                    node,
                    state.ctx.tree.node(node_id).active_theme(),
                    rect,
                    clip_bounds,
                    &mut state.images,
                );
            } else {
                render_image_inline_fallback(
                    state.f,
                    node,
                    state.ctx.tree.node(node_id).active_theme(),
                    rect,
                    clip_bounds,
                );
            }
        }
        NodeKind::TextArea(ta) => {
            render_text_area_node(state, node, ta, rect, rrect, clip_bounds);
            #[cfg(feature = "diff-view")]
            render_diff_line_range_preview(state.f, state.ctx.tree, node, rect, clip_bounds);
        }
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(terminal) => {
            render_terminal_node(state, node_id, node, terminal, rect, rrect, clip_bounds);
        }
        NodeKind::List(list_node) => {
            render_list_node(state, node_id, node, list_node, rect, rrect, clip_bounds);
        }
        NodeKind::Table(table_node) => {
            render_table_node(state, node_id, node, table_node, rect, rrect, clip_bounds);
        }
        NodeKind::Tabs(node) => {
            render_tabs_node(state, node_id, node, rect, rrect, clip_bounds);
        }
        NodeKind::DraggableTabBar(node) => {
            render_draggable_tab_bar_node(state, node_id, node, rect, rrect, clip_bounds);
        }
        NodeKind::Sparkline(node) => {
            render_sparkline(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                rrect,
                clip_bounds,
            );
        }
        NodeKind::Chart(node) => {
            render_chart(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
            );
        }
        NodeKind::Graph(node) => {
            render_graph(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
                state.focus_chain.contains(&node_id),
                (state.ctx.hovered == Some(node_id))
                    .then_some(())
                    .and(state.ctx.mouse_pos),
            );
        }
        NodeKind::SequenceDiagram(node) => {
            render_sequence_diagram(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
                (state.ctx.hovered == Some(node_id))
                    .then_some(())
                    .and(state.ctx.mouse_pos),
            );
        }
        NodeKind::Flowchart(node) => {
            render_flowchart(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
                (state.ctx.hovered == Some(node_id))
                    .then_some(())
                    .and(state.ctx.mouse_pos),
            );
        }
        NodeKind::ClassDiagram(node) => {
            render_class_diagram(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
            );
        }
        NodeKind::StateDiagram(node) => {
            render_state_diagram(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
            );
        }
        NodeKind::ErDiagram(node) => {
            render_er_diagram(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
            );
        }
        NodeKind::GanttDiagram(node) => {
            render_gantt_diagram(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
            );
        }
        NodeKind::Heatmap(node) => {
            render_heatmap(
                state.f,
                node,
                state.ctx.tree.node(node_id).active_theme(),
                rect,
                clip_bounds.unwrap_or(rect),
            );
        }
        NodeKind::Divider(divider_node) => {
            render_divider_node(state, node, divider_node, rect, clip_bounds);
        }
        NodeKind::Scrollbar(scrollbar) => {
            crate::backend::ratatui_backend::renderers::scrollbar::render_scrollbar_node(
                state,
                node,
                scrollbar,
                rect,
                clip_bounds,
            );
        }
        NodeKind::Button(node) => {
            render_button_node(state, node_id, node, rect, rrect, clip_bounds);
        }
        NodeKind::ZStack(node) => {
            render_zstack_center(
                state.f,
                &resolve_base_style(active_theme, node.style),
                rect,
                rrect,
                clip_bounds,
                state.ctx.terminal_bg,
            );
        }
        NodeKind::Checkbox(node) => {
            render_checkbox_node(state, node_id, node, rect, rrect, clip_bounds);
        }
        NodeKind::ProgressBar(node) => {
            render_progress_bar_node(state, node_id, node, rect, rrect, clip_bounds);
        }
        NodeKind::Spinner(node) => {
            render_spinner(
                state.f,
                node.spinner_style,
                rect,
                rrect,
                SpinnerRenderCtx {
                    frame: node.frame,
                    label: node.label.as_deref(),
                    gap: node.gap,
                    style: resolve_force_accent_style(active_theme, node.style),
                    label_style: crate::style::resolve::resolve_muted_style(
                        active_theme,
                        node.label_style,
                    ),
                    clip_rect: clip_bounds,
                    paint_glyph_caches: state.ctx.paint_glyph_caches.clone(),
                },
            );
        }
        NodeKind::Slider(node) => {
            render_slider_node(state, node_id, node, rect, rrect, clip_bounds);
        }
        NodeKind::Splitter(splitter) => {
            defer_splitter_render = true;
            let mut splitter_clip = rect;
            if splitter.rides_border() {
                splitter_clip.x = splitter_clip.x.saturating_sub(1);
                splitter_clip.w = splitter_clip.w.saturating_add(1);
                splitter_clip.y = splitter_clip.y.saturating_sub(1);
                splitter_clip.h = splitter_clip.h.saturating_add(1);
            }
            child_clip = Some(intersect_clip(splitter_clip));
        }
        NodeKind::MouseRegion(region) => {
            let is_hovered = state.ctx.hovered.is_some_and(|hovered| {
                (hovered == node_id || state.ctx.tree.is_descendant(node_id, hovered))
                    && state.ctx.mouse_pos.is_some_and(|(x, y)| {
                        crate::app::input::mouse::mouse_region_accepts_point(
                            region, node.rect, x, y,
                        )
                    })
            });
            render_mouse_region(
                state.f,
                region,
                rect,
                clip_bounds,
                is_hovered,
                active_theme,
                state.ctx.contrast_policy,
            );
            defer_mouse_region_post = is_hovered && !region.hover_effects.is_empty();
        }
        NodeKind::DragSource(source) => {
            let dragging_style = resolve_slot(
                state.ctx.tree.node(node_id).active_theme(),
                ThemeRole::DragSource,
                &source.dragging_style,
            );
            if source.is_dragging && source.preview.uses_source_slot() {
                let reserve_strip = !matches!(source.drag_slot, DragSlot::Collapse);
                let hide_source = source.hide_source_while_dragging
                    && (matches!(source.preview, crate::widgets::DragPreview::Element)
                        || state.ctx.dnd_snapshot_cells.borrow().is_some());
                if hide_source {
                    if reserve_strip
                        && !dragging_style.is_empty()
                        && rrect.width > 0
                        && rrect.height > 0
                    {
                        state.f.render_widget(
                            Block::default().style(to_ratatui_style(dragging_style)),
                            rrect,
                        );
                    }
                    child_clip = Some(crate::style::Rect::default());
                } else if !dragging_style.is_empty() {
                    state.f.render_widget(
                        Block::default().style(to_ratatui_style(dragging_style)),
                        rrect,
                    );
                    child_clip = Some(intersect_clip(rect));
                } else {
                    child_clip = Some(intersect_clip(rect));
                }
            } else if source.is_dragging && !dragging_style.is_empty() {
                state.f.render_widget(
                    Block::default().style(to_ratatui_style(dragging_style)),
                    rrect,
                );
                child_clip = Some(intersect_clip(rect));
            } else {
                child_clip = Some(intersect_clip(rect));
            }
        }
        NodeKind::DropTarget(target) => {
            let highlight_style = resolve_slot(
                state.ctx.tree.node(node_id).active_theme(),
                ThemeRole::DropTargetActive,
                &target.highlight_style,
            );
            if target.dnd_highlighted {
                match target.highlight {
                    DropHighlight::None => {}
                    DropHighlight::Fill if !highlight_style.is_empty() => {
                        state.f.render_widget(
                            Block::default().style(to_ratatui_style(highlight_style)),
                            rrect,
                        );
                    }
                    DropHighlight::Placeholder => {
                        render_placeholder_frame(
                            state.f,
                            rect,
                            to_ratatui_style(highlight_style),
                            None,
                        );
                    }
                    DropHighlight::Overlay if !highlight_style.is_empty() => {
                        defer_drop_target_overlay = true;
                    }
                    _ => {}
                }
            }
            child_clip = Some(intersect_clip(rect));
        }
        NodeKind::Popover(_)
        | NodeKind::Portal(_)
        | NodeKind::Group(_)
        | NodeKind::Spacer(_)
        | NodeKind::KeyCapture(_) => {}
        NodeKind::DocumentView(dv) => {
            let is_focused = state.focus_chain.contains(&node_id);
            let is_hovered = Some(node_id) == state.ctx.hovered;
            // When pin_scrollbar_focus is set (single-scrollbar DiffView), check
            // if the parent container has a focused descendant so the scrollbar
            // appears active regardless of which split pane holds focus.
            #[cfg(feature = "diff-view")]
            let scrollbar_focus_override = !is_focused
                && dv.pin_scrollbar_focus
                && node
                    .parent
                    .and_then(|frame_id| state.ctx.tree.node(frame_id).parent)
                    .is_some_and(|hstack_id| state.focus_chain.contains(&hstack_id));
            #[cfg(not(feature = "diff-view"))]
            let scrollbar_focus_override = false;
            let copy_feedback_style = copy_feedback_style_for(state.ctx, node_id);
            // A borderless DocumentView hangs its integrated scrollbars on the
            // first ancestor `Frame` that exposes an edge, same as List/Table/
            // TextArea.
            let parent_tracks = if !dv.border
                && ((dv.scrollbar && matches!(dv.scrollbar_variant, ScrollbarVariant::Integrated))
                    || (dv.h_scrollbar
                        && matches!(dv.h_scrollbar_variant, ScrollbarVariant::Integrated)))
            {
                ancestor_frame_integrated_tracks(state, node.parent)
            } else {
                None
            };
            render_document_view(
                state.f,
                dv,
                DocumentViewRenderCtx {
                    rect,
                    clip_bounds,
                    is_focused,
                    is_hovered,
                    scrollbar_focus_override,
                    parent_integrated_v: parent_tracks.and_then(|t| t.v),
                    parent_integrated_h: parent_tracks.and_then(|t| t.h),
                    theme: active_theme,
                    copy_feedback_style,
                    #[cfg(feature = "diff-view")]
                    hover_mouse_pos: is_hovered.then_some(()).and(state.ctx.mouse_pos),
                    content_override: None,
                },
            );
            #[cfg(feature = "diff-view")]
            render_diff_line_range_preview(state.f, state.ctx.tree, node, rect, clip_bounds);
        }
    }

    (
        child_clip,
        defer_effect_scope_render,
        defer_animated_render,
        defer_splitter_render,
        defer_drop_target_overlay,
        defer_mouse_region_post,
    )
}

fn render_frame_node(
    state: &mut RenderState<'_, '_, '_>,
    node: &crate::core::node::Node,
    props: &crate::widgets::internal::FrameNode,
    geometry: &FrameGeometry,
    clip_bounds: Option<Rect>,
) {
    let mut themed_props = props.clone();
    let theme = node.active_theme();
    themed_props.style = crate::style::resolve::resolve_border_style(theme, themed_props.style);
    themed_props.header.style = resolve_base_style(theme, themed_props.header.style);
    themed_props.footer.style =
        crate::style::resolve::resolve_muted_style(theme, themed_props.footer.style);
    for label in [
        &mut themed_props.header.left,
        &mut themed_props.header.center,
        &mut themed_props.header.right,
        &mut themed_props.footer.left,
        &mut themed_props.footer.center,
        &mut themed_props.footer.right,
    ]
    .into_iter()
    .flatten()
    {
        label.style = label.style.map(|style| resolve_base_style(theme, style));
        label.focus_style = label
            .focus_style
            .map(|style| resolve_base_style(theme, style));
        label.hover_style = label
            .hover_style
            .map(|style| resolve_base_style(theme, style));
        for segment in &mut label.segments {
            segment.style = segment.style.map(|style| resolve_base_style(theme, style));
            segment.focus_style = segment
                .focus_style
                .map(|style| resolve_base_style(theme, style));
            segment.hover_style = segment
                .hover_style
                .map(|style| resolve_base_style(theme, style));
        }
    }
    themed_props.header.focus_style = themed_props
        .header
        .focus_style
        .map(|style| resolve_base_style(theme, style));
    themed_props.footer.focus_style = themed_props
        .footer
        .focus_style
        .map(|style| resolve_base_style(theme, style));
    themed_props.active_tab_style =
        crate::style::resolve::resolve_accent_style(theme, themed_props.active_tab_style);
    themed_props.inactive_tab_style =
        crate::style::resolve::resolve_muted_style(theme, themed_props.inactive_tab_style);
    if themed_props
        .style_overrides
        .as_ref()
        .is_none_or(|overrides| overrides.focus_style.is_none())
        && theme.focus_decoration
        && !theme.focus.is_empty()
    {
        themed_props.overrides_mut().focus_style = Some(StyleSlot::Inherit);
    }
    if let Some(overrides) = themed_props.style_overrides.as_mut() {
        overrides.inner_style = overrides
            .inner_style
            .map(|style| resolve_base_style(theme, style));
        overrides.focus_style = overrides
            .focus_style
            .map(|slot| StyleSlot::Replace(resolve_slot(theme, ThemeRole::Focus, &slot)));
        overrides.hover_style = overrides
            .hover_style
            .map(|slot| StyleSlot::Replace(resolve_slot(theme, ThemeRole::Hover, &slot)));
        overrides.focus_active_tab_style = overrides
            .focus_active_tab_style
            .map(|style| resolve_base_style(theme, style));
        overrides.focus_inactive_tab_style = overrides
            .focus_inactive_tab_style
            .map(|style| resolve_base_style(theme, style));
    }
    for decoration in &mut themed_props.decorations {
        decoration.style = resolve_base_style(theme, decoration.style);
        decoration.focus_style = decoration
            .focus_style
            .map(|style| resolve_base_style(theme, style));
        decoration.hover_style = decoration
            .hover_style
            .map(|style| resolve_base_style(theme, style));
    }
    let active = state.focus_chain.contains(&node.id);
    let is_hovered = if themed_props.hover_style().is_some_and(|s| !s.is_empty()) {
        frame_contains_hovered_node(state, node.id)
    } else {
        Some(node.id) == state.ctx.hovered
    };
    let hovered_label = (Some(node.id) == state.ctx.hovered)
        .then_some(())
        .and(state.ctx.mouse_pos)
        .and_then(|(mx, my)| {
            crate::widgets::internal::frame_label_hover_target_in_geometry(
                &themed_props,
                geometry,
                mx as i16,
                my as i16,
            )
        });
    let terminal_bg = state.ctx.terminal_bg.map(from_ratatui_color);
    render_frame(
        state.f,
        &themed_props,
        geometry,
        FrameRenderCtx {
            active,
            is_hovered,
            hovered_label,
            clip_rect: clip_bounds,
            terminal_bg,
        },
    );
}

fn render_vstack_node(
    f: &mut ratatui::Frame<'_>,
    node: &crate::widgets::internal::StackNode,
    theme: &crate::style::Theme,
    rect: Rect,
    rrect: ratatui::layout::Rect,
    clip_bounds: Option<Rect>,
    terminal_bg: Option<crate::style::Color>,
) {
    let mut props = node.props.clone();
    props.style = resolve_base_style(theme, props.style);
    render_vstack(
        f,
        &props,
        &node.tab_titles,
        node.active_tab,
        rect,
        rrect,
        VStackRenderCtx {
            active_tab_style: &resolve_slot(theme, ThemeRole::Selection, &node.active_tab_style),
            inactive_tab_style: &crate::style::resolve::resolve_muted_style(
                theme,
                node.inactive_tab_style,
            ),
            tab_variant: &node.tab_variant,
            title_prefix: &node.title_prefix,
            clip_rect: clip_bounds,
            terminal_bg,
        },
    );
}

fn render_hstack_node(
    f: &mut ratatui::Frame<'_>,
    node: &crate::widgets::internal::StackNode,
    theme: &crate::style::Theme,
    rect: Rect,
    rrect: ratatui::layout::Rect,
    clip_bounds: Option<Rect>,
    terminal_bg: Option<crate::style::Color>,
) {
    let mut props = node.props.clone();
    props.style = resolve_base_style(theme, props.style);
    render_hstack(f, &props, rect, rrect, clip_bounds, terminal_bg);
}

fn animated_effect_rect(animated: &crate::widgets::internal::AnimatedNode, mut rect: Rect) -> Rect {
    rect.h = animated
        .prev_height
        .or(animated.target_height)
        .unwrap_or(rect.h)
        .min(rect.h);
    rect
}

fn animated_snapshots_opacity_underlay(animated: &crate::widgets::internal::AnimatedNode) -> bool {
    let opacity = animated.effective_opacity();
    opacity <= f32::EPSILON || (opacity < 1.0 && animated.opacity_target.is_none())
}

// Keep native eligibility aligned with the actual deferred painting of an Animated wrapper.
fn animated_paints_cells(animated: &crate::widgets::internal::AnimatedNode) -> bool {
    let color_animated = [
        animated.current_fg,
        animated.target_fg,
        animated.current_bg,
        animated.target_bg,
    ]
    .iter()
    .any(Option::is_some)
        || animated.fg_anim.is_some()
        || animated.bg_anim.is_some();
    animated.effective_opacity() < 1.0
        || color_animated
        || animated
            .visibility
            .as_ref()
            .is_some_and(|state| state.recipe.paints_effect() && state.progress() < 1.0)
}

/// Where later layers may paint over `owner`'s images without exposing exact coverage.
///
/// Ordinary widgets can erase composed image placeholders, but cannot cover a positive host
/// placement. Plain frame borders expose exact occlusions, and a layer inside the active image
/// occlusions paints only where no image shows. Any other overlapping painted branch still requires
/// retained composition over its own cells. Read with `owner`'s occlusions installed.
#[cfg(feature = "terminal-images")]
pub(crate) fn terminal_uncertain_layers(
    tree: &NodeTree,
    owner: NodeId,
    content: ratatui::layout::Rect,
    paint: &ImagePaintState,
) -> Vec<ratatui::layout::Rect> {
    let Some(layers) = terminal_uncertain_layer_nodes(tree, owner, content, paint) else {
        return vec![content];
    };
    let mut uncertain = Vec::new();
    for (_, rect) in layers {
        if !uncertain.contains(&rect) {
            uncertain.push(rect);
        }
    }
    uncertain
}

/// The layers [`terminal_uncertain_layers`] finds, each with the cells of `content` it may cover.
/// `None` when `owner` is not painted.
#[cfg(feature = "terminal-images")]
pub(crate) fn terminal_uncertain_layer_nodes(
    tree: &NodeTree,
    owner: NodeId,
    content: ratatui::layout::Rect,
    paint: &ImagePaintState,
) -> Option<Vec<(NodeId, ratatui::layout::Rect)>> {
    let content = Rect {
        x: content.x as i16,
        y: content.y as i16,
        w: content.width,
        h: content.height,
    };
    let mut layers = terminal_layer_paint_order(tree);
    if !layers.any(|node| node.id == owner) {
        return None;
    }
    let mut uncertain = Vec::new();
    for node in layers {
        let in_owner =
            std::iter::successors(node.parent, |id| tree.node(*id).parent).any(|id| id == owner);
        if in_owner || native_layer_supported(tree, node, content) {
            continue;
        }
        let rect = clipped_layer_rect(tree, node.id).intersection(&content);
        if rect.is_empty() {
            continue;
        }
        let rect = to_ratatui_rect(rect);
        if !paint.area_fully_occluded(rect) {
            uncertain.push((node.id, rect));
        }
    }
    Some(uncertain)
}

/// Match the renderer: main tree first, then overlay roots, skipping hoisted portal content in
/// each enclosing pass. A declarative portal's subtree remains attached for reconciliation but
/// paints only in the overlay pass.
#[cfg(feature = "terminal-images")]
fn terminal_layer_paint_order(tree: &NodeTree) -> impl Iterator<Item = &crate::core::node::Node> {
    let mut stack: Vec<_> = tree
        .overlay_roots()
        .iter()
        .rev()
        .map(|root| root.id)
        .collect();
    stack.push(tree.root);
    std::iter::from_fn(move || {
        while let Some(id) = stack.pop() {
            if !tree.is_valid(id) {
                continue;
            }
            let node = tree.node(id);
            let portal_content = node.kind.root_portal_content();
            let drag_preview = node.kind.drag_preview_child();
            stack.extend(
                node.children
                    .iter()
                    .rev()
                    .copied()
                    .filter(|child| Some(*child) != portal_content && Some(*child) != drag_preview),
            );
            return Some(node);
        }
        None
    })
}

#[cfg(feature = "terminal-images")]
fn native_layer_supported(tree: &NodeTree, node: &crate::core::node::Node, content: Rect) -> bool {
    match &node.kind {
        NodeKind::Animated(animated) => {
            !animated_paints_cells(animated)
                || animated_crossfade_misses_content(tree, node, animated, content)
        }
        NodeKind::Canvas(canvas) => {
            native_layer_style_is_transparent(resolve_base_style(node.active_theme(), canvas.style))
        }
        NodeKind::Text(text) => {
            text.spans.iter().all(|span| span.content.is_empty())
                && native_layer_style_is_transparent(resolve_base_style(
                    node.active_theme(),
                    text.style,
                ))
        }
        NodeKind::Frame(frame) => native_frame_occlusions(tree, node, frame, content).is_some(),
        // Paints nothing, as `render_subtree` shows.
        NodeKind::Spacer(_) => true,
        _ => false,
    }
}

/// A crossfade over an unchanged underlay is an identity operation. A border-only sibling can
/// fade without making the terminal inside its ring fall back to per-cell image placements.
#[cfg(feature = "terminal-images")]
fn animated_crossfade_misses_content(
    tree: &NodeTree,
    node: &crate::core::node::Node,
    animated: &crate::widgets::internal::AnimatedNode,
    content: Rect,
) -> bool {
    if !animated_crossfade_preserves_underlay(animated) {
        return false;
    }
    let mut stack = node.children.clone();
    while let Some(id) = stack.pop() {
        if !tree.is_valid(id) {
            continue;
        }
        let child = tree.node(id);
        if clipped_layer_rect(tree, id)
            .intersection(&content)
            .is_empty()
        {
            continue;
        }
        if !native_layer_supported(tree, child, content) {
            return false;
        }
        stack.extend(child.children.iter().copied());
    }
    true
}

#[cfg(feature = "terminal-images")]
fn animated_crossfade_preserves_underlay(
    animated: &crate::widgets::internal::AnimatedNode,
) -> bool {
    let overrides_color = [
        animated.current_fg,
        animated.target_fg,
        animated.current_bg,
        animated.target_bg,
    ]
    .iter()
    .any(Option::is_some);
    let overrides_exit_color =
        animated.inherited_fg_exit.is_some() || animated.inherited_bg_exit.is_some();
    let paints_visibility_effect = animated
        .visibility
        .as_ref()
        .is_some_and(|state| state.recipe.paints_effect());
    animated.opacity_target.is_none()
        && !overrides_color
        && !overrides_exit_color
        && !paints_visibility_effect
}

#[cfg(feature = "terminal-images")]
fn native_layer_style_is_transparent(style: Style) -> bool {
    style.bg.is_none()
        && style.fg_transform.is_none()
        && style.bg_transform.is_none()
        && style.dim_amount.is_none()
        && style.tint.is_none()
        && style.contrast_policy.is_none()
}

#[cfg(feature = "terminal-images")]
fn native_frame_occlusions(
    tree: &NodeTree,
    node: &crate::core::node::Node,
    frame: &crate::widgets::internal::FrameNode,
    content: Rect,
) -> Option<Vec<ratatui::layout::Rect>> {
    // Complete border rings have known coverage. Borderless frames are transparent only
    // without header/footer labels; joined and decorated borders can extend beyond their ring.
    if !native_frame_geometry_is_plain(frame, node.rect.h)
        || !frame.decorations.is_empty()
        || frame.inner_style().is_some()
    {
        return None;
    }
    let theme = node.active_theme();
    let fills = [
        Some(frame.style),
        frame.focus_style(),
        frame.hover_style(),
        Some(theme.focus),
        Some(theme.hover),
    ]
    .into_iter()
    .flatten()
    .any(|style| style.bg.is_some());
    if fills {
        return None;
    }
    if !frame.border {
        return Some(Vec::new());
    }
    let holes = frame_border_occlusions(
        visually_offset_node_rect(tree, node.id),
        clipped_layer_rect(tree, node.id).intersection(&content),
    );
    if holes.is_empty() {
        return Some(holes);
    }
    match frame_crossfade_coverage(tree, node.id) {
        FrameCrossfadeCoverage::Hidden => Some(Vec::new()),
        FrameCrossfadeCoverage::Ambiguous => None,
        FrameCrossfadeCoverage::Visible => Some(holes),
    }
}

#[cfg(feature = "terminal-images")]
#[derive(Clone, Copy)]
enum FrameCrossfadeCoverage {
    Visible,
    Hidden,
    Ambiguous,
}

/// Partial crossfades can select an underlay glyph instead of the border. The tree cannot tell
/// which cells do so; keep those cases composed. At zero, restoration removes the entire ring.
#[cfg(feature = "terminal-images")]
fn frame_crossfade_coverage(tree: &NodeTree, frame: NodeId) -> FrameCrossfadeCoverage {
    let mut coverage = FrameCrossfadeCoverage::Visible;
    let mut current = Some(frame);
    while let Some(id) = current {
        let node = tree.node(id);
        if let NodeKind::Animated(animated) = &node.kind {
            if !animated.opacity_fg_only && animated.effective_opacity() <= f32::EPSILON {
                return FrameCrossfadeCoverage::Hidden;
            }
            if crossfade_can_restore_underlay_glyphs(animated) {
                coverage = FrameCrossfadeCoverage::Ambiguous;
            }
        }
        // Ancestors outside a hoisted overlay are not painted around that overlay's cells.
        if tree.overlay_roots().iter().any(|overlay| overlay.id == id) {
            break;
        }
        current = node.parent;
    }
    coverage
}

#[cfg(feature = "terminal-images")]
fn crossfade_can_restore_underlay_glyphs(
    animated: &crate::widgets::internal::AnimatedNode,
) -> bool {
    let opacity = animated.effective_opacity();
    !animated.opacity_fg_only && opacity > f32::EPSILON && opacity < 0.5
}

/// Build edges at their signed positions before clipping. Clamping the outer rectangle first
/// invents a top or left border when the actual border has already moved off screen.
#[cfg(feature = "terminal-images")]
fn frame_border_occlusions(outer: Rect, visible: Rect) -> Vec<ratatui::layout::Rect> {
    let middle_height = outer.h.saturating_sub(2);
    let ring = [
        Rect { h: 1, ..outer },
        Rect {
            y: outer.y.saturating_add(outer.h.saturating_sub(1) as i16),
            h: 1,
            ..outer
        },
        Rect {
            y: outer.y.saturating_add(1),
            w: 1,
            h: middle_height,
            ..outer
        },
        Rect {
            x: outer.x.saturating_add(outer.w.saturating_sub(1) as i16),
            y: outer.y.saturating_add(1),
            w: 1,
            h: middle_height,
        },
    ];
    ring.into_iter()
        .map(|edge| edge.intersection(&visible))
        .filter(|edge| !edge.is_empty())
        .map(to_ratatui_rect)
        .collect()
}

#[cfg(feature = "terminal-images")]
fn native_frame_geometry_is_plain(
    frame: &crate::widgets::internal::FrameNode,
    height: u16,
) -> bool {
    !frame.compact && (!frame.collapsible || height >= 3) && native_frame_rows_are_unfilled(frame)
}

#[cfg(feature = "terminal-images")]
fn native_frame_rows_are_unfilled(frame: &crate::widgets::internal::FrameNode) -> bool {
    if frame.border {
        return frame.border_edges == crate::style::BorderEdges::All && !frame.join_frame;
    }
    !frame.header.has_labels() && !frame.footer.has_labels() && frame.tab_titles.is_empty()
}

/// Rectangles of later Canvas terminal layers that paint above `owner`.
///
/// A Canvas child is the framework's absolute-positioned layer boundary. Terminal hosts use it for
/// floating panes, popup terminals, and similar windows. Native Kitty pictures are not ordinary
/// buffer cells, so a lower terminal's placeholder walk has to leave holes for those later layers
/// instead of relying on their normal paint to cover it.
#[cfg(feature = "terminal-images")]
pub(crate) fn terminal_image_layer_occlusions(
    tree: &NodeTree,
    owner: NodeId,
    content: ratatui::layout::Rect,
) -> Vec<ratatui::layout::Rect> {
    let Some(owner_rank) = terminal_layer_paint_order(tree).position(|node| node.id == owner)
    else {
        return Vec::new();
    };
    let owner_ancestors: HashSet<NodeId> = std::iter::successors(Some(owner), |id| {
        tree.is_valid(*id).then(|| tree.node(*id).parent).flatten()
    })
    .collect();
    let content_rect = Rect {
        x: content.x as i16,
        y: content.y as i16,
        w: content.width,
        h: content.height,
    };

    terminal_layer_paint_order(tree)
        .enumerate()
        .filter(|(rank, _)| *rank > owner_rank)
        .flat_map(|(_, node)| {
            let mut occlusions = if let NodeKind::Frame(frame) = &node.kind {
                native_frame_occlusions(tree, node, frame, content_rect).unwrap_or_default()
            } else {
                Vec::new()
            };
            occlusions.extend(later_image_layer_rect(
                tree,
                node.id,
                &owner_ancestors,
                &content_rect,
            ));
            occlusions
        })
        .collect()
}

#[cfg(feature = "terminal-images")]
fn later_image_layer_rect(
    tree: &NodeTree,
    id: NodeId,
    owner_ancestors: &HashSet<NodeId>,
    content_rect: &Rect,
) -> Option<ratatui::layout::Rect> {
    let node = tree.node(id);
    // Paragraph backgrounds also cover blank cells inside their area.
    if matches!(&node.kind, NodeKind::Text(text) if resolve_base_style(node.active_theme(), text.style).bg.is_some())
        && terminal_layer_branch_is_opaque(tree, id, owner_ancestors)
    {
        let rect = clipped_layer_rect(tree, id).intersection(content_rect);
        return (!rect.is_empty()).then(|| to_ratatui_rect(rect));
    }
    let parent_rect = opaque_terminal_layer_parent(tree, id, owner_ancestors)?;
    let rect = visually_offset_node_rect(tree, id)
        .intersection(&parent_rect)
        .intersection(content_rect);
    (!rect.is_empty()).then(|| to_ratatui_rect(rect))
}

#[cfg(feature = "terminal-images")]
fn opaque_terminal_layer_parent(
    tree: &NodeTree,
    id: NodeId,
    owner_ancestors: &HashSet<NodeId>,
) -> Option<Rect> {
    let node = tree.node(id);
    let parent_id = node.parent?;
    let parent = tree.is_valid(parent_id).then(|| tree.node(parent_id))?;
    if !matches!(parent.kind, NodeKind::Canvas(_))
        || !terminal_layer_branch_is_opaque(tree, id, owner_ancestors)
        || !subtree_has_opaque_terminal(tree, id)
    {
        return None;
    }

    Some(visually_offset_node_rect(tree, parent_id))
}

/// The cells `id` may paint: its rect clipped as [`render_subtree`] clips it.
#[cfg(feature = "terminal-images")]
fn clipped_layer_rect(tree: &NodeTree, id: NodeId) -> Rect {
    let (rect, clip) = layer_paint_geometry(tree, id);
    clip.map_or(rect, |clip| rect.intersection(&clip))
}

/// Where [`render_subtree`] puts `id`, and the clip it paints under, walking down from the root of
/// the layer that paints it.
///
/// An `Animated` move carries the clip it inherits along with it, and some nodes do not clip what
/// they hold, so a descendant can paint outside its ancestors' own rects. A clip here is never
/// smaller than the renderer's; paddings inside a clipping node are left in.
#[cfg(feature = "terminal-images")]
fn layer_paint_geometry(tree: &NodeTree, id: NodeId) -> (Rect, Option<Rect>) {
    let mut path = vec![id];
    let mut offset = RenderOffset::ZERO;
    // Portal content is painted separately. Its zero-sized placeholder and ancestors in the
    // normal tree neither move nor clip it; only ancestors within the overlay subtree do.
    while let Some(&current) = path.last() {
        if let Some(overlay) = tree
            .overlay_roots()
            .iter()
            .find(|overlay| overlay.id == current)
        {
            offset = overlay_slide_offset(tree, overlay);
            break;
        }
        match tree.node(current).parent {
            Some(parent) if tree.is_valid(parent) => path.push(parent),
            _ => break,
        }
    }
    let mut clip: Option<Rect> = None;
    let mut rect = Rect::default();
    for &current in path.iter().rev() {
        let node = tree.node(current);
        if let NodeKind::Animated(animated) = &node.kind {
            let delta = animated.visual_position_offset_cells();
            offset = offset.add_cells(delta);
            clip = translate_clip(clip, delta);
        }
        rect = offset.apply_to_rect(node.rect);
        if current == id {
            break;
        }
        if let Some(bounds) = child_clip_bounds(&node.kind, rect) {
            clip = Some(clip.map_or(bounds, |clip| clip.intersection(&bounds)));
        }
    }
    (rect, clip)
}

/// The bounds [`render_node`] holds a node's children to, or `None` for one that does not clip them.
#[cfg(feature = "terminal-images")]
fn child_clip_bounds(kind: &NodeKind, rect: Rect) -> Option<Rect> {
    match kind {
        NodeKind::Frame(_)
        | NodeKind::VStack(_)
        | NodeKind::HStack(_)
        | NodeKind::Grid(_)
        | NodeKind::Flow(_)
        | NodeKind::Canvas(_)
        | NodeKind::Center(_)
        | NodeKind::CenterPin(_)
        | NodeKind::EffectScope(_)
        | NodeKind::Animated(_)
        | NodeKind::StatusBarLayout(_)
        | NodeKind::ScrollView(_)
        | NodeKind::PanView(_)
        | NodeKind::DragSource(_)
        | NodeKind::DropTarget(_) => Some(rect),
        // A splitter that rides its border paints one cell outside its rect.
        NodeKind::Splitter(_) => Some(Rect {
            x: rect.x.saturating_sub(1),
            y: rect.y.saturating_sub(1),
            w: rect.w.saturating_add(2),
            h: rect.h.saturating_add(2),
        }),
        _ => None,
    }
}

/// Whether wrappers unique to this later layer leave it fully opaque.
#[cfg(feature = "terminal-images")]
fn terminal_layer_branch_is_opaque(
    tree: &NodeTree,
    root: NodeId,
    owner_ancestors: &HashSet<NodeId>,
) -> bool {
    let mut current = Some(root);
    while let Some(id) = current {
        if owner_ancestors.contains(&id) {
            break;
        }
        if !tree.is_valid(id) {
            return false;
        }
        let node = tree.node(id);
        if layer_exposes_underlay(node) {
            return false;
        }
        current = node.parent;
    }
    true
}

/// A terminal under a partial-opacity wrapper shows the layer below it, so it cannot punch a hole.
///
/// Only a terminal of this layer's own counts. One inside a nested `Canvas` layer belongs to that
/// layer, which is visited on its own: a full-screen host whose one small window holds a terminal
/// would otherwise hide every image beneath the whole host.
#[cfg(feature = "terminal-images")]
fn subtree_has_opaque_terminal(tree: &NodeTree, root: NodeId) -> bool {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !tree.is_valid(id) {
            continue;
        }
        let node = tree.node(id);
        if layer_exposes_underlay(node) || (id != root && is_canvas_layer(tree, node)) {
            continue;
        }
        if matches!(node.kind, NodeKind::Terminal(_)) {
            return true;
        }
        stack.extend(node.children.iter().rev().copied());
    }
    false
}

/// Whether `node` is positioned by a `Canvas` parent, the boundary of an absolute layer.
#[cfg(feature = "terminal-images")]
fn is_canvas_layer(tree: &NodeTree, node: &crate::core::node::Node) -> bool {
    node.parent.is_some_and(|parent| {
        tree.is_valid(parent) && matches!(tree.node(parent).kind, NodeKind::Canvas(_))
    })
}

/// A node that lets the layer below show through what it holds, so a terminal inside it cannot
/// punch a hole in an image beneath it.
///
/// An `EffectScope` whose effect reads its backdrop composites over that layer: a pane opening or
/// closing through such an effect shows what lies beneath wherever its own cells have not arrived
/// yet. A hole there would keep the image beneath out of the backdrop, and the effect would copy
/// back the blank cells instead of the picture.
#[cfg(feature = "terminal-images")]
fn layer_exposes_underlay(node: &crate::core::node::Node) -> bool {
    match &node.kind {
        NodeKind::Animated(animated) => animated_exposes_underlay(animated),
        NodeKind::EffectScope(scope) => scope.effects.iter().any(VisualEffect::uses_backdrop),
        _ => false,
    }
}

#[cfg(feature = "terminal-images")]
fn animated_exposes_underlay(animated: &crate::widgets::internal::AnimatedNode) -> bool {
    animated.effective_opacity() < 1.0
        && animated.opacity_target.is_none()
        && !animated.opacity_fg_only
}

/// Apply render-only moves within this node's paint layer.
#[cfg(feature = "terminal-images")]
fn visually_offset_node_rect(tree: &NodeTree, id: NodeId) -> Rect {
    layer_paint_geometry(tree, id).0
}

/// The passes in the layer rooted at `root` that recolor cells an image may already cover, in the
/// order the layer applies them, or none when the layer draws no image.
///
/// Walks the layer as [`render_subtree`] does, approximating its clips by the rects of the nodes
/// that clip what they hold. An `Animated` opacity counts at its final value, so a fade re-encodes
/// the images under it once instead of on every frame.
#[cfg(feature = "image")]
fn pending_image_effects(
    tree: &NodeTree,
    root: NodeId,
    clip: Rect,
    content: ratatui::layout::Rect,
    terminal_bg: Option<RColor>,
) -> crate::backend::ratatui_backend::renderers::image_effects::PendingImageLayer {
    pending_image_effects_with_offset(tree, root, clip, content, terminal_bg, RenderOffset::ZERO)
}

#[cfg(feature = "image")]
fn pending_image_effects_with_offset(
    tree: &NodeTree,
    root: NodeId,
    clip: Rect,
    content: ratatui::layout::Rect,
    terminal_bg: Option<RColor>,
    initial_offset: RenderOffset,
) -> crate::backend::ratatui_backend::renderers::image_effects::PendingImageLayer {
    use crate::backend::ratatui_backend::renderers::image::{ImageBackdrop, PixelEffect};
    use crate::backend::ratatui_backend::renderers::image_effects::{
        CellPass, PendingImageEffect, PendingImageLayer, ReplayedEffect, pixel_visual_effect,
    };

    enum Visit {
        Node(NodeId, Rect, RenderOffset),
        Post(NodeId, Rect, Rect),
    }

    let mut passes: Vec<(NodeId, Rect, CellPass)> = Vec::new();
    let mut occlusions = Vec::new();
    let mut draws_image = false;
    let mut stack = Vec::new();
    if tree.is_valid(root) {
        stack.push(Visit::Node(root, clip, initial_offset));
    }
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Node(id, clip, offset) => {
                if !tree.is_valid(id) {
                    continue;
                }
                let node = tree.node(id);
                let (offset, clip) = if let NodeKind::Animated(animated) = &node.kind {
                    let delta = animated.visual_position_offset_cells();
                    (
                        offset.add_cells(delta),
                        translate_clip(Some(clip), delta).unwrap_or(clip),
                    )
                } else {
                    (offset, clip)
                };
                let mut rect = offset.apply_to_rect(node.rect);
                rect.x = rect.x.saturating_add(content.x as i16);
                rect.y = rect.y.saturating_add(content.y as i16);
                let visible = rect.intersection(&clip);
                if visible.is_empty() {
                    continue;
                }
                let mut child_clip = clip;
                if let Some(occlusion) = local_modal_occlusion(tree, node, offset, content, clip) {
                    occlusions.push(occlusion);
                }
                match &node.kind {
                    NodeKind::Image(_) => draws_image = true,
                    #[cfg(feature = "terminal-images")]
                    NodeKind::Terminal(_) => draws_image = true,
                    NodeKind::Canvas(canvas) => {
                        passes.extend(surface_pass(node, canvas.style, id, visible));
                        child_clip = visible;
                    }
                    NodeKind::Center(center) => {
                        passes.extend(surface_pass(node, center.style, id, visible));
                        child_clip = visible;
                    }
                    NodeKind::CenterPin(pin) => {
                        passes.extend(surface_pass(node, pin.style, id, visible));
                        child_clip = visible;
                    }
                    NodeKind::StatusBarLayout(layout) => {
                        passes.extend(surface_pass(node, layout.style, id, visible));
                        child_clip = visible.intersection(&rect.inner(false, layout.padding));
                    }
                    NodeKind::EffectScope(scope) => {
                        if !scope.effects.is_empty() && !scope.cells_only {
                            stack.push(Visit::Post(id, rect, clip));
                        }
                        child_clip = visible;
                    }
                    NodeKind::Animated(animated) => {
                        if animated_image_style(animated).is_some() {
                            let mut rect = rect;
                            rect.h = animated
                                .prev_height
                                .or(animated.target_height)
                                .unwrap_or(rect.h)
                                .min(rect.h);
                            stack.push(Visit::Post(id, rect, clip));
                        }
                        child_clip = visible;
                    }
                    _ => {}
                }
                for &child in node.children.iter().rev() {
                    if tree.is_valid(child)
                        && node.kind.root_portal_content() != Some(child)
                        && node.kind.drag_preview_child() != Some(child)
                    {
                        stack.push(Visit::Node(child, child_clip, offset));
                    }
                }
            }
            Visit::Post(id, rect, clip) => match &tree.node(id).kind {
                NodeKind::EffectScope(scope) => {
                    for effect in &scope.effects {
                        let Some((effect, bounds)) = pixel_visual_effect(effect) else {
                            continue;
                        };
                        let mut area = rect.intersection(&clip);
                        if let Some(bounds) = bounds {
                            area = area.intersection(&Rect {
                                x: rect.x.saturating_add(bounds.x),
                                y: rect.y.saturating_add(bounds.y),
                                w: bounds.w,
                                h: bounds.h,
                            });
                        }
                        passes.push((id, area, CellPass::Visual(effect)));
                    }
                }
                NodeKind::Animated(animated) => {
                    if let Some(style) = animated_image_style(animated) {
                        passes.push((id, rect.intersection(&clip), CellPass::Effect(style)));
                    }
                }
                _ => {}
            },
        }
    }
    if !draws_image {
        return PendingImageLayer::default();
    }
    let effects = passes
        .into_iter()
        .filter(|(_, area, _)| !area.is_empty())
        .filter_map(|(node, area, pass)| {
            let effect = ReplayedEffect::new(pass, terminal_bg)?;
            Some(PendingImageEffect {
                node,
                backdrop: ImageBackdrop {
                    rect: to_ratatui_rect(area),
                    exclusions: Vec::new(),
                    effect: PixelEffect::Replayed(effect),
                },
            })
        })
        .collect();
    PendingImageLayer {
        effects,
        occlusions,
        draws_images: true,
    }
}

/// The dialog of a `Local` modal rooted at `node`, as the node that draws it and the cells it
/// covers. A `Local` modal is a `ZStack` of its backdrop and then the dialog; only the dialog hides
/// what is under it.
#[cfg(feature = "image")]
fn local_modal_occlusion(
    tree: &NodeTree,
    node: &crate::core::node::Node,
    offset: RenderOffset,
    content: ratatui::layout::Rect,
    clip: Rect,
) -> Option<(NodeId, ratatui::layout::Rect)> {
    if node.semantic_role != Some(crate::automation::SemanticRole::Dialog)
        || !matches!(node.kind, NodeKind::ZStack(_))
    {
        return None;
    }
    let dialog = *node.children.last().filter(|&&id| tree.is_valid(id))?;
    let surface = tree
        .node(dialog)
        .children
        .first()
        .copied()
        .filter(|&id| tree.is_valid(id))
        .unwrap_or(dialog);
    let mut rect = offset.apply_to_rect(tree.node(surface).rect);
    rect.x = rect.x.saturating_add(content.x as i16);
    rect.y = rect.y.saturating_add(content.y as i16);
    let rect = rect.intersection(&clip);
    (!rect.is_empty()).then(|| (dialog, to_ratatui_rect(rect)))
}

/// Run a pass over `rect` that recolors what is drawn, keeping the foregrounds of the Kitty
/// placeholders under it: a placeholder's foreground is the image id the host reads, not a color.
fn keeping_kitty_placeholders(
    f: &mut ratatui::Frame<'_>,
    rect: Rect,
    clip: Option<Rect>,
    layer_draws_images: bool,
    pass: impl FnOnce(&mut ratatui::Frame<'_>),
) {
    #[cfg(feature = "image")]
    if layer_draws_images {
        let area = clip.map_or(rect, |clip| rect.intersection(&clip));
        let placeholders = kitty_placeholder_foregrounds(f, area);
        pass(f);
        restore_kitty_placeholder_foregrounds(f, placeholders);
        return;
    }
    let _ = (rect, clip, layer_draws_images);
    pass(f);
}

/// A `Canvas` or `Center` surface as a pass over what it covers, when its style recolors cell
/// backgrounds without painting its own: a painted surface replaces the cells, image and all.
#[cfg(feature = "image")]
fn surface_pass(
    node: &crate::core::node::Node,
    style: Style,
    id: NodeId,
    visible: Rect,
) -> Option<(
    NodeId,
    Rect,
    crate::backend::ratatui_backend::renderers::image_effects::CellPass,
)> {
    let style = resolve_base_style(node.active_theme(), style);
    (!crate::backend::ratatui_backend::common::style_paints_bg(style)
        && (style.dim_amount.is_some() || style.bg_transform.is_some() || style.tint.is_some()))
    .then_some((
        id,
        visible,
        crate::backend::ratatui_backend::renderers::image_effects::CellPass::Effect(style),
    ))
}

/// The pass an `Animated` runs over cell backgrounds once its opacity settles, when that pass is a
/// fade toward a color. A fade without a target composites over what lay beneath, cell by cell.
#[cfg(feature = "image")]
fn animated_image_style(animated: &crate::widgets::internal::AnimatedNode) -> Option<Style> {
    let target = animated.opacity_target?;
    let opacity = animated.target_opacity.clamp(0.0, 1.0);
    (!animated.opacity_fg_only
        && animated.current_bg.is_none()
        && animated.inherited_bg_exit.is_none()
        && opacity > f32::EPSILON
        && opacity < 1.0)
        .then(|| {
            Style::new().transform_bg(crate::style::ColorTransform::OpacityToward {
                factor: opacity.into(),
                target,
            })
        })
}

/// Resolve `overlays[overlay_index].backdrop_spotlight` keys to screen-space rects beneath that
/// overlay (base tree + earlier overlays), clipped to `content_rect` and enclosing scroll viewports.
fn resolve_overlay_spotlight_rects(
    tree: &NodeTree,
    overlays: &[crate::core::node::OverlayRoot],
    overlay_index: usize,
    overlay_nodes: &HashSet<NodeId>,
    initial_root: NodeId,
    content_rect: Rect,
) -> Vec<Rect> {
    let spotlight_keys = &overlays[overlay_index].backdrop_spotlight;
    if spotlight_keys.is_empty() || content_rect.is_empty() {
        return Vec::new();
    }

    let is_overlay_root = |child: NodeId| tree.overlay_roots().iter().any(|o| o.id == child);

    let mut stack: Vec<(NodeId, Rect, RenderOffset, bool)> = Vec::new();
    for earlier in &overlays[..overlay_index] {
        if tree.is_valid(earlier.id) {
            stack.push((
                earlier.id,
                content_rect,
                overlay_slide_offset(tree, earlier),
                true,
            ));
        }
    }
    if tree.is_valid(initial_root) && !overlay_nodes.contains(&initial_root) {
        stack.push((initial_root, content_rect, RenderOffset::ZERO, false));
    }

    let mut rects = Vec::new();
    while let Some((id, clip, offset, in_overlay)) = stack.pop() {
        if !tree.is_valid(id) || clip.is_empty() {
            continue;
        }
        let node = tree.node(id);
        if node.inert || node.portal_suppressed {
            continue;
        }
        let (offset, clip) = if let NodeKind::Animated(animated) = &node.kind {
            let delta = animated.visual_position_offset_cells();
            (
                offset.add_cells(delta),
                translate_clip(Some(clip), delta).unwrap_or(clip),
            )
        } else {
            (offset, clip)
        };
        let mut rect = offset.apply_to_rect(node.rect);
        rect.x = rect.x.saturating_add(content_rect.x);
        rect.y = rect.y.saturating_add(content_rect.y);
        let visible = rect.intersection(&clip);

        if let Some(key) = node.key.as_ref()
            && spotlight_keys.contains(key)
            && !visible.is_empty()
        {
            rects.push(visible);
        }

        let child_clip = match &node.kind {
            NodeKind::ScrollView(scroll) => {
                let mut viewport = offset.apply_to_rect(scroll.content_viewport_rect(node.rect));
                viewport.x = viewport.x.saturating_add(content_rect.x);
                viewport.y = viewport.y.saturating_add(content_rect.y);
                clip.intersection(&viewport)
            }
            NodeKind::PanView(_) => visible,
            _ => clip,
        };
        if child_clip.is_empty() {
            continue;
        }
        for &child in node.children.iter().rev() {
            if !tree.is_valid(child)
                || node.kind.root_portal_content() == Some(child)
                || node.kind.drag_preview_child() == Some(child)
            {
                continue;
            }
            if in_overlay {
                if is_overlay_root(child) {
                    continue;
                }
            } else if overlay_nodes.contains(&child) {
                continue;
            }
            stack.push((child, child_clip, offset, in_overlay));
        }
    }
    rects
}

/// The backdrop each overlay will paint, tagged with the overlay's index in draw order.
///
/// Recorded at the backdrop's full strength even while the overlay fades in or out. Following the
/// fade would re-encode every image under it on every frame of it, where the full strength costs
/// one encode on open and a cache hit on close.
#[cfg(feature = "image")]
fn overlay_image_backdrops(
    tree: &NodeTree,
    overlays: &[crate::core::node::OverlayRoot],
    overlay_spotlights: &[Vec<Rect>],
    content_rect: Rect,
    terminal_bg: Option<RColor>,
) -> Vec<(
    usize,
    crate::backend::ratatui_backend::renderers::image::ImageBackdrop,
)> {
    let rect = to_ratatui_rect(content_rect);
    if rect.width == 0 || rect.height == 0 {
        return Vec::new();
    }
    overlays
        .iter()
        .enumerate()
        .filter(|(_, overlay)| tree.is_valid(overlay.id) && overlay_visibility(tree, overlay) > 0.0)
        .filter_map(|(index, overlay)| {
            let style = overlay.backdrop.filter(|style| !style.is_empty())?;
            let effect =
                crate::backend::ratatui_backend::common::BackdropBackgroundEffect::from_style(
                    style,
                    terminal_bg,
                )?;
            let exclusions = overlay_spotlights
                .get(index)
                .map(|rects| rects.iter().map(|&r| to_ratatui_rect(r)).collect())
                .unwrap_or_default();
            Some((
                index,
                crate::backend::ratatui_backend::renderers::image::ImageBackdrop {
                    rect,
                    exclusions,
                    effect: effect.into(),
                },
            ))
        })
        .collect()
}

/// Opaque overlay and DevTools rects a Kitty placeholder row must walk around, each with the index
/// of the overlay it belongs to. DevTools (`None`) covers every overlay.
#[cfg(feature = "terminal-images")]
fn image_occlusion_rects(
    tree: &NodeTree,
    overlays: &[crate::core::node::OverlayRoot],
    overlay_spotlights: &[Vec<Rect>],
    content_rect: Rect,
    extra_root: Option<(NodeId, NodeId)>,
) -> Vec<(Option<usize>, ratatui::layout::Rect)> {
    let mut rects = Vec::new();
    for (index, overlay) in overlays.iter().enumerate() {
        if !tree.is_valid(overlay.id) {
            continue;
        }
        if overlay_clear_restore_mode(overlay_surface_node(tree, overlay.id))
            == OverlayClearRestoreMode::PreserveForeground
        {
            continue;
        }
        // Only a backdrop that paints a solid background over the whole screen hides what is under
        // it, and only at full opacity - which is exactly the condition `render_overlay_backdrop`
        // fills a block on. A dim or a fade leaves the pane readable through it, so punching the
        // image out there would replace a dimmed picture with no picture at all, and forcing every
        // cell through the diff would repaint the whole grid on every frame to do it.
        if overlay
            .backdrop
            .as_ref()
            .is_some_and(|style| style.bg.is_some())
            && overlay_visibility(tree, overlay) >= 1.0
        {
            let spotlight = overlay_spotlights
                .get(index)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            for piece in subtract_rects(content_rect, spotlight) {
                let rect = to_ratatui_rect(piece);
                if rect.width > 0 && rect.height > 0 {
                    rects.push((Some(index), rect));
                }
            }
        }
        let clear_rect = clip_overlay_clear_rect(
            content_rect,
            overlay_paint_offset(tree, overlay).apply_to_rect(tree.node(overlay.id).rect),
        );
        if clear_rect.width > 0 && clear_rect.height > 0 {
            rects.push((Some(index), clear_rect));
        }
    }
    if let Some((_base, extra)) = extra_root {
        #[cfg(feature = "devtools")]
        if let Some(rect) = keyed_descendant_rect(tree, extra, crate::devtools::DEVTOOLS_KEY) {
            let panel = clip_overlay_clear_rect(content_rect, rect);
            if panel.width > 0 && panel.height > 0 {
                rects.push((None, panel));
            }
        }
        #[cfg(not(feature = "devtools"))]
        let _ = extra;
    }
    rects
}

/// The occlusions that sit above content drawn in `layer`: everything for the base tree (`None`),
/// only later overlays and DevTools for overlay `Some(index)`. An overlay never hides its own images.
#[cfg(feature = "terminal-images")]
fn image_occlusions_above(
    rects: &[(Option<usize>, ratatui::layout::Rect)],
    layer: Option<usize>,
) -> Vec<ratatui::layout::Rect> {
    rects
        .iter()
        .filter(|(owner, _)| match (layer, owner) {
            (None, _) | (_, None) => true,
            (Some(layer), Some(owner)) => owner > &layer,
        })
        .map(|&(_, rect)| rect)
        .collect()
}

#[cfg(all(feature = "terminal-images", feature = "devtools"))]
fn keyed_descendant_rect(tree: &NodeTree, root: NodeId, key: &str) -> Option<Rect> {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !tree.is_valid(id) {
            continue;
        }
        let node = tree.node(id);
        if node
            .key
            .as_ref()
            .is_some_and(|node_key| node_key.as_ref() == key)
        {
            return Some(node.rect);
        }
        stack.extend(node.children.iter().copied());
    }
    None
}

/// Covered cells that did not change still have to be re-emitted: a new image frame updates the
/// native resource behind old placeholders, and without this the covered cells reveal that frame.
#[cfg(feature = "terminal-images")]
fn flush_occluded_image_cells(
    f: &mut ratatui::Frame<'_>,
    images: &crate::backend::ratatui_backend::renderers::image::ImagePaintState,
) {
    if !images.placeholders_painted() {
        return;
    }
    let buf = f.buffer_mut();
    for &rect in images.painted_occlusions() {
        for y in rect.y..rect.y.saturating_add(rect.height) {
            for x in rect.x..rect.x.saturating_add(rect.width) {
                if let Some(cell) = buf.cell_mut((x, y))
                    && !matches!(
                        cell.diff_option,
                        CellDiffOption::Skip | CellDiffOption::ForcedWidth(_)
                    )
                {
                    cell.set_diff_option(CellDiffOption::AlwaysUpdate);
                }
            }
        }
    }
}

/// Screen cells whose `host_bg` background must remain a concrete RGB rather than SGR 49
/// (`Color::Reset`), because a visible pulsing background `EffectScope` moves `host_bg` off itself
/// across its cycle. Without this, the trough frame (where the pulse returns to `host_bg`) snaps
/// back to a translucent terminal background and flashes opaque again on the next frame.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn solid_background_mask(
    tree: &NodeTree,
    pointer: (Option<NodeId>, Option<(u16, u16)>),
    content: ratatui::layout::Rect,
    host_bg: crate::style::Color,
    host_colors: Option<crate::style::HostTerminalColors>,
    terminal_bg: Option<RColor>,
    animations: &crate::animation::registry::AnimationRegistry,
) -> crate::backend::ratatui_backend::SolidBackgroundMask {
    use crate::backend::ratatui_backend::SolidBackgroundMask;

    let mut mask = SolidBackgroundMask::default();
    if content.width == 0 || content.height == 0 {
        return mask;
    }

    let content_rect = Rect {
        x: content.x as i16,
        y: content.y as i16,
        w: content.width,
        h: content.height,
    };
    let overlay_nodes = collect_overlay_nodes(tree);
    let extra_root = extra_root_wrapper_children(tree);
    let initial_root = extra_root.map_or(tree.root, |(base, _)| base);

    if tree.is_valid(initial_root) && !overlay_nodes.contains(&initial_root) {
        collect_solid_background_subtree(
            tree,
            pointer,
            initial_root,
            content_rect,
            RenderOffset::ZERO,
            content,
            host_bg,
            host_colors,
            animations,
            &mut mask,
        );
    }

    let overlays = tree.overlay_roots();
    for (overlay_index, overlay) in overlays.iter().enumerate() {
        if !tree.is_valid(overlay.id) {
            continue;
        }
        let surface_node = overlay_surface_node(tree, overlay.id);
        let restore_mode = overlay_clear_restore_mode(surface_node);
        let overlay_opacity = overlay_visibility(tree, overlay);
        if overlay_opacity >= 1.0
            && overlay
                .backdrop
                .and_then(|style| overlay_backdrop_background(style, terminal_bg))
                .is_some()
        {
            let spotlight = resolve_overlay_spotlight_rects(
                tree,
                overlays,
                overlay_index,
                &overlay_nodes,
                initial_root,
                content_rect,
            );
            for piece in subtract_rects(content_rect, &spotlight) {
                let rect = to_ratatui_rect(piece).intersection(content);
                if !rect.is_empty() {
                    mask.clear_rect(rect);
                }
            }
        }
        let recipe = overlay_animation_frame(tree, overlay).map(|(recipe, _)| recipe);
        let content_opacity = overlay_content_opacity(overlay_opacity, recipe);
        let overlay_rect =
            overlay_paint_offset(tree, overlay).apply_to_rect(tree.node(overlay.id).rect);
        let clear_rect = clip_overlay_clear_rect(content_rect, overlay_rect);
        let underlay = (content_opacity < 1.0 && !clear_rect.is_empty()).then(|| mask.clone());
        if restore_mode == OverlayClearRestoreMode::Opaque {
            mask.clear_rect(clear_rect);
        }
        let slide_offset = overlay_slide_offset(tree, overlay);
        collect_solid_background_subtree(
            tree,
            pointer,
            overlay.id,
            content_rect,
            slide_offset,
            content,
            host_bg,
            host_colors,
            animations,
            &mut mask,
        );
        // Mirror `apply_overlay_ancestor_effect_scopes`.
        let mut parent = tree.node(overlay.id).parent;
        let mut abs_rect = overlay_rect;
        abs_rect.x = abs_rect.x.saturating_add(content.x as i16);
        abs_rect.y = abs_rect.y.saturating_add(content.y as i16);
        while let Some(id) = parent {
            if !tree.is_valid(id) {
                break;
            }
            let node = tree.node(id);
            if let NodeKind::EffectScope(scope) = &node.kind {
                apply_pulsing_effects_to_mask(
                    &scope.effects,
                    abs_rect,
                    content_rect,
                    content,
                    host_bg,
                    host_colors,
                    animations,
                    &mut mask,
                );
            }
            parent = node.parent;
        }

        // The opacity pass blends with the post-backdrop underlay inside this rectangle.
        if let Some(underlay) = underlay {
            if content_opacity <= f32::EPSILON {
                mask.clear_rect(clear_rect);
            }
            mask.include_rect_from(&underlay, clear_rect);
        }
    }

    if let Some((_base, extra)) = extra_root
        && tree.is_valid(extra)
        && !overlay_nodes.contains(&extra)
    {
        collect_solid_background_subtree(
            tree,
            pointer,
            extra,
            content_rect,
            RenderOffset::ZERO,
            content,
            host_bg,
            host_colors,
            animations,
            &mut mask,
        );
    }

    mask.canonicalize();
    mask
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn collect_solid_background_subtree(
    tree: &NodeTree,
    pointer: (Option<NodeId>, Option<(u16, u16)>),
    root: NodeId,
    clip_rect: Rect,
    offset: RenderOffset,
    content: ratatui::layout::Rect,
    host_bg: crate::style::Color,
    host_colors: Option<crate::style::HostTerminalColors>,
    animations: &crate::animation::registry::AnimationRegistry,
    mask: &mut crate::backend::ratatui_backend::SolidBackgroundMask,
) {
    use crate::backend::ratatui_backend::SolidBackgroundMask;

    enum Visit {
        Node(NodeId, Rect, RenderOffset),
        EffectScopePost(NodeId, Rect, Rect),
        AnimatedPost(NodeId, ratatui::layout::Rect, Option<SolidBackgroundMask>),
    }

    let mut stack = vec![Visit::Node(root, clip_rect, offset)];
    while let Some(visit) = stack.pop() {
        match visit {
            Visit::Node(id, clip, offset) => {
                if !tree.is_valid(id) {
                    continue;
                }
                let node = tree.node(id);
                let (offset, clip) = if let NodeKind::Animated(animated) = &node.kind {
                    let delta = animated.visual_position_offset_cells();
                    (
                        offset.add_cells(delta),
                        translate_clip(Some(clip), delta).unwrap_or(clip),
                    )
                } else {
                    (offset, clip)
                };
                let mut rect = offset.apply_to_rect(node.rect);
                rect.x = rect.x.saturating_add(content.x as i16);
                rect.y = rect.y.saturating_add(content.y as i16);
                let visible = rect.intersection(&clip);
                if visible.is_empty() {
                    continue;
                }

                // Later siblings painting an opaque surface over an earlier breathing scope
                // (e.g. a floating pane over a marked tiled pane) stay on their own background.
                let visible_area = to_ratatui_rect(visible);
                if !mask.is_empty() && node_paints_solid_background(node) {
                    mask.clear_rect(visible_area);
                }
                let (hovered, mouse_pos) = pointer;
                match &node.kind {
                    NodeKind::Text(text) => {
                        use crate::backend::ratatui_backend::common::visual_effect_channels;
                        use crate::backend::ratatui_backend::renderers::text::{
                            TextRenderCtx, clear_opaque_text_background,
                        };

                        let covers_pulse = mask.intersects(visible_area);
                        let pulse = text.presentation.effect.as_deref().and_then(|effect| {
                            pulsing_background_bounds(effect, host_bg, host_colors, animations)
                        });
                        if covers_pulse || pulse.is_some() {
                            let window = text.label_window(
                                rect.w as usize,
                                rect.h,
                                hovered == Some(id),
                                false,
                            );
                            let effect = window
                                .as_ref()
                                .and_then(|window| window.overflow_effect(&text.presentation));
                            if covers_pulse {
                                let backdrop_effect = effect.filter(|effect| {
                                    effect.uses_backdrop() && visual_effect_channels(effect).1
                                });
                                clear_opaque_text_background(
                                    mask,
                                    window.as_ref().map_or(text.spans.as_slice(), |window| {
                                        window.spans.as_slice()
                                    }),
                                    resolve_base_style(node.active_theme(), text.style),
                                    window.as_ref().map_or(text.presentation.overflow, |_| {
                                        crate::Overflow::Clip
                                    }),
                                    TextRenderCtx {
                                        rect,
                                        rrect: visible_area,
                                        clip_rect: Some(clip),
                                        terminal_bg: None,
                                    },
                                    backdrop_effect,
                                );
                            }
                            if effect.is_some()
                                && let Some(bounds) = pulse
                            {
                                mark_pulsing_background(mask, content, rect, clip, bounds);
                            }
                        }
                    }
                    NodeKind::DraggableTabBar(bar) => {
                        let pulse = bar.label_presentation.effect.as_deref().and_then(|effect| {
                            pulsing_background_bounds(effect, host_bg, host_colors, animations)
                        });
                        if let Some(bounds) = pulse {
                            let mouse = mouse_pos.filter(|_| hovered == Some(id));
                            crate::backend::ratatui_backend::renderers::draggable_tab_bar::for_each_overflowing_tab_label(
                                bar, node.active_theme(), rect, clip, mouse,
                                |label, clip| mark_pulsing_background(mask, content, label, clip, bounds),
                            );
                        }
                    }
                    _ => {}
                }

                let child_clip = match &node.kind {
                    NodeKind::VStack(n) => {
                        visible.intersection(&rect.inner(n.props.border, n.props.padding))
                    }
                    NodeKind::HStack(n) => {
                        visible.intersection(&rect.inner(n.props.border, n.props.padding))
                    }
                    NodeKind::Grid(n) => {
                        visible.intersection(&rect.inner(n.props.border, n.props.padding))
                    }
                    NodeKind::Flow(n) => visible.intersection(&rect.inner(n.border, n.padding)),
                    NodeKind::ScrollView(n) => {
                        visible.intersection(&rect.inner(n.props.border, n.props.padding))
                    }
                    NodeKind::StatusBarLayout(n) => {
                        visible.intersection(&rect.inner(false, n.padding))
                    }
                    NodeKind::Animated(animated) if animated_paints_cells(animated) => {
                        let area = to_ratatui_rect(
                            animated_effect_rect(animated, rect).intersection(&clip),
                        )
                        .intersection(content);
                        if !area.is_empty() {
                            let restores_reset_bg = animated.effective_opacity() <= f32::EPSILON
                                && animated.current_bg == Some(crate::style::Color::Reset);
                            let underlay = (animated_snapshots_opacity_underlay(animated)
                                && (!animated.opacity_fg_only || restores_reset_bg))
                                .then(|| mask.clone());
                            stack.push(Visit::AnimatedPost(id, area, underlay));
                        }
                        visible
                    }
                    NodeKind::EffectScope(scope) => {
                        if !scope.effects.is_empty() {
                            stack.push(Visit::EffectScopePost(id, rect, clip));
                        }
                        visible
                    }
                    _ => visible,
                };

                for &child in node.children.iter().rev() {
                    if tree.is_valid(child)
                        && node.kind.root_portal_content() != Some(child)
                        && node.kind.drag_preview_child() != Some(child)
                    {
                        stack.push(Visit::Node(child, child_clip, offset));
                    }
                }
            }
            Visit::AnimatedPost(id, area, underlay) => {
                let NodeKind::Animated(animated) = &tree.node(id).kind else {
                    continue;
                };
                let fully_transparent =
                    animated.effective_opacity() <= f32::EPSILON && underlay.is_some();
                let replaces_background = animated.current_bg.is_some()
                    || animated
                        .inherited_bg_exit
                        .as_ref()
                        .is_some_and(|exit| exit.progress.current() >= 1.0);
                if fully_transparent || replaces_background {
                    mask.clear_rect(area);
                }
                if let Some(underlay) = underlay {
                    mask.include_rect_from(&underlay, area);
                }
            }
            Visit::EffectScopePost(id, rect, clip) => {
                if !tree.is_valid(id) {
                    continue;
                }
                if let NodeKind::EffectScope(scope) = &tree.node(id).kind {
                    apply_pulsing_effects_to_mask(
                        &scope.effects,
                        rect,
                        clip,
                        content,
                        host_bg,
                        host_colors,
                        animations,
                        mask,
                    );
                }
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn node_paints_solid_background(node: &crate::core::node::Node) -> bool {
    let style = match &node.kind {
        NodeKind::Frame(props) => props.style,
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(_) => return true,
        NodeKind::VStack(n) => n.props.style,
        NodeKind::HStack(n) => n.props.style,
        NodeKind::Grid(n) => n.props.style,
        NodeKind::Flow(n) => n.style,
        NodeKind::Canvas(n) => n.style,
        NodeKind::Center(n) => n.style,
        NodeKind::CenterPin(n) => n.style,
        NodeKind::ZStack(n) => n.style,
        NodeKind::StatusBarLayout(n) => n.style,
        NodeKind::ScrollView(n) => n.props.style,
        _ => return false,
    };
    resolve_base_style(node.active_theme(), style)
        .resolve_color_transforms()
        .bg
        .is_some_and(crate::backend::ratatui_backend::common::paint_replaces_background)
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn apply_pulsing_effects_to_mask<'a>(
    effects: impl IntoIterator<Item = &'a VisualEffect>,
    rect: Rect,
    clip: Rect,
    content: ratatui::layout::Rect,
    host_bg: crate::style::Color,
    host_colors: Option<crate::style::HostTerminalColors>,
    animations: &crate::animation::registry::AnimationRegistry,
    mask: &mut crate::backend::ratatui_backend::SolidBackgroundMask,
) {
    for effect in effects {
        if let Some(bounds) = pulsing_background_bounds(effect, host_bg, host_colors, animations) {
            mark_pulsing_background(mask, content, rect, clip, bounds);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn mark_pulsing_background(
    mask: &mut crate::backend::ratatui_backend::SolidBackgroundMask,
    content: ratatui::layout::Rect,
    rect: Rect,
    clip: Rect,
    bounds: Option<Rect>,
) {
    let mut area = rect.intersection(&clip);
    if let Some(bounds) = bounds {
        area = area.intersection(&Rect {
            x: rect.x.saturating_add(bounds.x),
            y: rect.y.saturating_add(bounds.y),
            w: bounds.w,
            h: bounds.h,
        });
    }
    if !area.is_empty() {
        mask.set_rect(content, to_ratatui_rect(area));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn pulsing_background_bounds(
    effect: &VisualEffect,
    host_bg: crate::style::Color,
    host_colors: Option<crate::style::HostTerminalColors>,
    animations: &crate::animation::registry::AnimationRegistry,
) -> Option<Option<Rect>> {
    match effect {
        VisualEffect::ColorTransform { bg: Some(t), .. } => {
            color_transform_pulses_background(*t, host_bg, host_colors, animations).then_some(None)
        }
        VisualEffect::Channels {
            channels: crate::style::EffectChannels::Both | crate::style::EffectChannels::Background,
            inner,
        } => pulsing_background_bounds(inner, host_bg, host_colors, animations),
        VisualEffect::Clipped { bounds, inner, .. } => {
            let inner_bounds = pulsing_background_bounds(inner, host_bg, host_colors, animations)?;
            let combined = match (inner_bounds, *bounds) {
                (Some(a), Some(b)) => Some(a.intersection(&b)),
                (Some(a), None) => Some(a),
                (None, b) => b,
            };
            Some(combined)
        }
        _ => None,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn color_transform_pulses_background(
    transform: crate::style::ColorTransform,
    host_bg: crate::style::Color,
    host_colors: Option<crate::style::HostTerminalColors>,
    animations: &crate::animation::registry::AnimationRegistry,
) -> bool {
    let amount = transform.amount();
    if !amount.is_pulse() {
        return false;
    }
    let Some((from, to)) = amount.handle().and_then(|h| animations.pulse_range(h)) else {
        return false;
    };
    if from == to {
        return false;
    }
    let map_color = |color: crate::style::Color| {
        host_colors
            .and_then(|colors| {
                color
                    .ansi_slot()
                    .and_then(|slot| colors.reported_ansi(slot))
            })
            .unwrap_or(color)
    };
    let transform = transform.map_colors(map_color);
    let at = |value: f32| {
        transform
            .with_amount(value)
            .apply_with_backdrop(host_bg, Some(host_bg))
    };
    at(from) != host_bg || at(to) != host_bg
}

mod drag_preview;
mod frame_integration;
mod offset;
mod overlay;
mod surfaces;

pub(crate) use surfaces::{
    SurfaceMotionInput, compute_surface_motion_updates, render_host_surfaces,
};
pub(crate) mod preedit;

/// How an input method's converting clause shows: as the focused widget's theme selects text.
fn preedit_selection_style(ctx: &RenderContext<'_>) -> ratatui::style::Style {
    let id = ctx
        .focused
        .filter(|&id| ctx.tree.is_valid(id))
        .unwrap_or(ctx.tree.root);
    let theme = ctx.tree.node(id).active_theme();
    let style = crate::style::resolve_slot(
        theme,
        crate::style::ThemeRole::TextSelection,
        &crate::style::StyleSlot::Inherit,
    );
    to_ratatui_style(finalize_style(style, None, ctx.contrast_policy))
}

pub(crate) use drag_preview::*;
pub(crate) use frame_integration::*;
pub(crate) use offset::*;
pub(crate) use overlay::*;

#[cfg(test)]
mod render_tests;

#[cfg(all(test, feature = "terminal-images"))]
mod terminal_image_layer_tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::terminal_image_layer_occlusions;
    use crate::app::context::SurfaceMode;
    use crate::core::component::{Component, Context, Update};
    use crate::core::element::Element;
    use crate::runtime::RuntimeCore;
    use crate::style::{CellEffect, Color, EffectCell, EffectContext, Rect, Theme};
    use crate::widgets::{Animated, Canvas, EffectScope, Frame, Terminal};

    struct LayeredTerminals {
        top_opacity: f32,
        top_opacity_target: Option<Color>,
        top_effect: Option<Reveal>,
        top_frame: bool,
        top_host: bool,
    }

    /// A reveal in progress: every cell shows what lay beneath the scope, or only its own content.
    #[derive(Clone, Copy, Debug)]
    struct Reveal {
        compositing: bool,
    }

    impl CellEffect for Reveal {
        fn apply(&self, _cell: &mut EffectCell, _ctx: &EffectContext) {}

        fn uses_backdrop(&self) -> bool {
            self.compositing
        }

        fn apply_with_backdrop(
            &self,
            cell: &mut EffectCell,
            backdrop: &EffectCell,
            _ctx: &EffectContext,
        ) {
            *cell = backdrop.clone();
        }
    }

    impl Component for LayeredTerminals {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let bottom: Element = Terminal::new().scrollbar(false).into();
            let top: Element = Terminal::new().scrollbar(false).into();
            let mut top_layer = Animated::new(top.key("top-terminal")).opacity(self.top_opacity);
            if let Some(target) = self.top_opacity_target {
                top_layer = top_layer.opacity_target(target);
            }
            let top_layer: Element = match self.top_effect {
                Some(reveal) => EffectScope::new()
                    .child(top_layer)
                    .custom_effect(reveal)
                    .into(),
                None => top_layer.into(),
            };
            let top_layer = if self.top_frame {
                Frame::new()
                    .border(false)
                    .padding(0)
                    .style(crate::style::Style::default().bg(Color::Blue))
                    .child(top_layer)
                    .into()
            } else {
                top_layer
            };
            let full = Rect {
                x: 0,
                y: 0,
                w: 10,
                h: 5,
            };
            let window = Rect {
                x: 2,
                y: 1,
                w: 4,
                h: 3,
            };
            let canvas = Canvas::new().child_at(full, bottom.key("bottom-terminal"));
            if self.top_host {
                // A full-screen host layer, such as a dropdown's, whose one window holds the
                // terminal.
                let host = Canvas::new().child_at(window, top_layer.key("top-layer"));
                canvas
                    .child_at(full, Element::from(host).key("top-host"))
                    .into()
            } else {
                canvas.child_at(window, top_layer.key("top-layer")).into()
            }
        }
    }

    fn runtime(
        top_opacity: f32,
        top_opacity_target: Option<Color>,
    ) -> RuntimeCore<LayeredTerminals> {
        runtime_with_effect(top_opacity, top_opacity_target, None)
    }

    fn runtime_with_effect(
        top_opacity: f32,
        top_opacity_target: Option<Color>,
        top_effect: Option<Reveal>,
    ) -> RuntimeCore<LayeredTerminals> {
        runtime_with_layers(top_opacity, top_opacity_target, top_effect, false, false)
    }

    fn runtime_with_frame(
        top_opacity: f32,
        top_opacity_target: Option<Color>,
        top_effect: Option<Reveal>,
        top_frame: bool,
    ) -> RuntimeCore<LayeredTerminals> {
        runtime_with_layers(
            top_opacity,
            top_opacity_target,
            top_effect,
            top_frame,
            false,
        )
    }

    fn runtime_with_layers(
        top_opacity: f32,
        top_opacity_target: Option<Color>,
        top_effect: Option<Reveal>,
        top_frame: bool,
        top_host: bool,
    ) -> RuntimeCore<LayeredTerminals> {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 5,
        };
        let mut runtime = RuntimeCore::new_test(
            LayeredTerminals {
                top_opacity,
                top_opacity_target,
                top_effect,
                top_frame,
                top_host,
            },
            (),
            viewport,
            Theme::default(),
            SurfaceMode::Fullscreen,
            Rc::new(Cell::new(false)),
        );
        runtime.init();
        runtime.render_element(viewport, None, None, None);
        runtime
    }

    fn node_with_key(
        runtime: &RuntimeCore<LayeredTerminals>,
        key: &str,
    ) -> crate::core::node::NodeId {
        runtime
            .tree
            .iter()
            .find(|node| {
                node.key
                    .as_ref()
                    .is_some_and(|node_key| node_key.as_ref() == key)
            })
            .map(|node| node.id)
            .expect("keyed terminal node")
    }

    #[test]
    fn offscreen_frame_edges_do_not_invent_a_border_at_the_viewport_edge() {
        use super::frame_border_occlusions;
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 5,
        };
        for (outer, expected) in [
            (
                Rect {
                    x: 2,
                    y: -2,
                    w: 6,
                    h: 5,
                },
                vec![
                    ratatui::layout::Rect::new(2, 2, 6, 1),
                    ratatui::layout::Rect::new(2, 0, 1, 2),
                    ratatui::layout::Rect::new(7, 0, 1, 2),
                ],
            ),
            (
                Rect {
                    x: -2,
                    y: 1,
                    w: 5,
                    h: 3,
                },
                vec![
                    ratatui::layout::Rect::new(0, 1, 3, 1),
                    ratatui::layout::Rect::new(0, 3, 3, 1),
                    ratatui::layout::Rect::new(2, 2, 1, 1),
                ],
            ),
        ] {
            assert_eq!(
                frame_border_occlusions(outer, outer.intersection(&viewport)),
                expected,
                "only the real visible sides may cut holes in image pixels"
            );
        }
    }

    #[test]
    fn a_filled_terminal_frame_keeps_its_full_layer_occlusion() {
        let runtime = runtime_with_frame(1.0, None, None, true);
        let bottom = node_with_key(&runtime, "bottom-terminal");
        assert_eq!(
            terminal_image_layer_occlusions(
                &runtime.tree,
                bottom,
                ratatui::layout::Rect::new(0, 0, 10, 5),
            ),
            vec![ratatui::layout::Rect::new(2, 1, 4, 3)],
            "border holes must not replace the full coverage of a framed terminal"
        );
    }

    #[test]
    fn lower_terminal_walks_around_later_canvas_terminal_layer() {
        let runtime = runtime(1.0, None);
        let bottom = node_with_key(&runtime, "bottom-terminal");
        let top = node_with_key(&runtime, "top-terminal");
        let content = ratatui::layout::Rect::new(0, 0, 10, 5);

        assert_eq!(
            terminal_image_layer_occlusions(&runtime.tree, bottom, content),
            vec![ratatui::layout::Rect::new(2, 1, 4, 3)]
        );
        assert!(
            terminal_image_layer_occlusions(&runtime.tree, top, content).is_empty(),
            "the upper terminal must still paint inside its own layer"
        );
    }

    /// A scratchpad-style host spans the screen to position one window. Taking the host's rect as
    /// the window's hid every picture beneath the whole host while it was open.
    #[test]
    fn host_layer_occludes_only_the_window_holding_its_terminal() {
        let runtime = runtime_with_layers(1.0, None, None, false, true);
        let bottom = node_with_key(&runtime, "bottom-terminal");

        assert_eq!(
            terminal_image_layer_occlusions(
                &runtime.tree,
                bottom,
                ratatui::layout::Rect::new(0, 0, 10, 5),
            ),
            vec![ratatui::layout::Rect::new(2, 1, 4, 3)]
        );
    }

    #[test]
    fn translucent_canvas_terminal_layer_does_not_hide_lower_image() {
        let runtime = runtime(0.5, None);
        let bottom = node_with_key(&runtime, "bottom-terminal");

        assert!(
            terminal_image_layer_occlusions(
                &runtime.tree,
                bottom,
                ratatui::layout::Rect::new(0, 0, 10, 5),
            )
            .is_empty()
        );
    }

    /// A pane opening through a reveal shows the layer beneath wherever it has not arrived yet.
    /// A hole there kept the image beneath out of the reveal's backdrop, so the reveal copied back
    /// blank cells and the picture went black under the whole animated area.
    #[test]
    fn compositing_effect_scope_does_not_hide_lower_image() {
        let runtime = runtime_with_effect(1.0, None, Some(Reveal { compositing: true }));
        let bottom = node_with_key(&runtime, "bottom-terminal");

        assert!(
            terminal_image_layer_occlusions(
                &runtime.tree,
                bottom,
                ratatui::layout::Rect::new(0, 0, 10, 5),
            )
            .is_empty()
        );
    }

    #[test]
    fn settled_effect_scope_keeps_canvas_terminal_layer_opaque() {
        let runtime = runtime_with_effect(1.0, None, Some(Reveal { compositing: false }));
        let bottom = node_with_key(&runtime, "bottom-terminal");

        assert_eq!(
            terminal_image_layer_occlusions(
                &runtime.tree,
                bottom,
                ratatui::layout::Rect::new(0, 0, 10, 5),
            ),
            vec![ratatui::layout::Rect::new(2, 1, 4, 3)]
        );
    }

    #[test]
    fn fixed_target_dim_keeps_canvas_terminal_layer_opaque() {
        let runtime = runtime(0.5, Some(Color::Black));
        let bottom = node_with_key(&runtime, "bottom-terminal");

        assert_eq!(
            terminal_image_layer_occlusions(
                &runtime.tree,
                bottom,
                ratatui::layout::Rect::new(0, 0, 10, 5),
            ),
            vec![ratatui::layout::Rect::new(2, 1, 4, 3)]
        );
    }
}
