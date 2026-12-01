use std::cell::{Cell, RefCell};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Position;

use crate::app::ContrastPolicy;
use crate::app::caret::active_caret;
use crate::capture::{CapturedCell, CapturedFrame, CursorShape, CursorState};
use crate::core::node::{NodeId, NodeTree};
use crate::host::{CellGrid, Cursor};
use crate::style::{CaretShape, Rect, Style};
use crate::widgets::TextAreaVimMode;

use super::cell_extras::CellExtras;
use super::image_target::ImageTarget;
use super::render::{RenderContext, build_join_index, render_then};

/// Focus and pointer state for a headless capture.
#[derive(Clone, Copy, Default)]
pub(crate) struct CaptureInteraction<'a> {
    pub focused: Option<NodeId>,
    pub static_caret_node: Option<NodeId>,
    pub hovered: Option<NodeId>,
    pub mouse_pos: Option<(u16, u16)>,
    /// The focused text area's Vim mode, which decides its caret shape.
    pub vim_mode: Option<TextAreaVimMode>,
    /// Copy highlights in flight, so a capture shows them as the next frame would.
    pub copy_feedback: Option<&'a crate::app::copy_feedback::CopyFeedbackState>,
    /// Active live drag preview subtree, when dragging a `DragPreview::Element` source.
    pub drag_preview_node: Option<NodeId>,
    pub drag_preview_grab_offset: Option<(u16, u16)>,
}

/// A headless render, kept as the renderer left it.
///
/// `CapturedFrame` is a capture format: it owns a `String` per cell and drops backend detail that
/// a capture does not need. Comparing two renders for equality wants the renderer's own state
/// instead, cursor included - a partial repaint that bypasses `Terminal::draw` can match the
/// framebuffer cell for cell and still leave the caret somewhere else.
#[derive(Clone, Debug)]
pub(crate) struct RenderedBuffer {
    pub buffer: ratatui::buffer::Buffer,
    pub extras: CellExtras,
    pub cursor: Option<Position>,
}

impl RenderedBuffer {
    fn grid(&self) -> CellGrid<'_> {
        CellGrid::new(&self.buffer, &self.extras)
    }
}

/// Paint `tree` for a host that draws its images, which the paint leaves with `images`.
pub(crate) fn paint_for_host(
    tree: &NodeTree,
    viewport: Rect,
    interaction: CaptureInteraction,
    screen_background: Option<ratatui::style::Style>,
    images: &ImageTarget,
) -> RenderedBuffer {
    render_headless(
        tree,
        viewport,
        interaction,
        0,
        screen_background,
        HeadlessPaint {
            images: images.clone(),
            ..HeadlessPaint::default()
        },
    )
}

/// Render `tree` headlessly and hand back the raw buffer.
#[cfg(all(test, feature = "terminal"))]
pub(crate) fn render_to_buffer_with_interaction(
    tree: &NodeTree,
    viewport: Rect,
    interaction: CaptureInteraction,
    effect_phase: u64,
    screen_background: Option<ratatui::style::Style>,
) -> RenderedBuffer {
    render_headless(
        tree,
        viewport,
        interaction,
        effect_phase,
        screen_background,
        HeadlessPaint::default(),
    )
}

/// What a headless paint covers, and where its images go.
#[derive(Default)]
struct HeadlessPaint<'a> {
    regions: Option<&'a [Rect]>,
    /// Prepares the destination before rendering, for a caller reproducing the incremental path's
    /// scratch-buffer seeding. `None` everywhere but its tests.
    seed: Option<&'a dyn Fn(&mut ratatui::buffer::Buffer)>,
    images: ImageTarget,
}

fn render_headless(
    tree: &NodeTree,
    viewport: Rect,
    interaction: CaptureInteraction,
    effect_phase: u64,
    screen_background: Option<ratatui::style::Style>,
    paint: HeadlessPaint<'_>,
) -> RenderedBuffer {
    let CaptureInteraction {
        focused,
        static_caret_node,
        hovered,
        mouse_pos,
        copy_feedback,
        drag_preview_node,
        drag_preview_grab_offset,
        ..
    } = interaction;
    let join_index = build_join_index(tree);
    let cursor_position = Cell::new(None::<Position>);
    let scrollbar_metrics_cache = RefCell::new(Default::default());
    let overlay_bg_snapshot = RefCell::new(Vec::new());
    let dnd_snapshot_cells = RefCell::new(None);

    let ctx = RenderContext {
        tree,
        focused,
        static_caret_node,
        hovered,
        mouse_pos,
        suppress_pointer_item_hover_nodes: None,
        blink_visible: true,
        effect_phase,
        images_enabled: paint.images.is_host(),
        contrast_policy: ContrastPolicy::Off,
        read_only_selection: None,
        scrollbar_metrics_cache: &scrollbar_metrics_cache,
        overlay_bg_snapshot: &overlay_bg_snapshot,
        join_index: &join_index,
        cursor_position: &cursor_position,
        terminal_bg: None,
        drag_preview_label: None,
        drag_preview_at_mouse: drag_preview_node.is_some(),
        drag_preview_snapshot_rect: None,
        drag_preview_node,
        dnd_snapshot_cells: &dnd_snapshot_cells,
        drag_preview_max_width: None,
        drag_preview_max_height: None,
        drag_preview_grab_offset,
        drop_slot_source_preview_rect: None,
        paint_glyph_caches: None,
        copy_feedback,
        copy_feedback_style: Style::default(),
        extras: Default::default(),
        images: paint.images.clone(),
    };

    let _screen_bg_scope =
        crate::backend::ratatui_backend::common::push_render_screen_background(screen_background);

    if paint.images.is_host() {
        return draw(viewport, &ctx, paint.regions, paint.seed, |_| {});
    }
    draw_offscreen(viewport, &ctx, paint.regions, paint.seed, |_| {})
}

/// Draw `ctx` into an off-screen buffer of `viewport`'s size.
///
/// Ambient render scopes (screen background, host palette, highlight, animation registry) are the
/// caller's: the live runner installs its own around a draw, and a capture of that draw has to
/// see the same ones. `over` draws on top of a whole frame.
fn draw_offscreen(
    viewport: Rect,
    ctx: &RenderContext<'_>,
    regions: Option<&[Rect]>,
    seed: Option<&dyn Fn(&mut ratatui::buffer::Buffer)>,
    over: impl FnOnce(&mut ratatui::buffer::Buffer),
) -> RenderedBuffer {
    #[cfg(feature = "terminal")]
    let _presentation = crate::widgets::presentation::PresentationScope::suspend();
    draw(viewport, ctx, regions, seed, over)
}

/// [`draw_offscreen`], for a paint that is presented.
fn draw(
    viewport: Rect,
    ctx: &RenderContext<'_>,
    regions: Option<&[Rect]>,
    seed: Option<&dyn Fn(&mut ratatui::buffer::Buffer)>,
    over: impl FnOnce(&mut ratatui::buffer::Buffer),
) -> RenderedBuffer {
    let backend = TestBackend::new(viewport.w.max(1), viewport.h.max(1));
    let mut terminal = Terminal::new(backend).expect("capture terminal should init");

    terminal
        .draw(|frame| {
            if let Some(seed) = seed {
                seed(frame.buffer_mut());
            }
            match regions {
                Some(regions) => super::render::render_regions(frame, ctx, regions),
                None => render_then(frame, ctx, |frame| over(frame.buffer_mut())),
            }
        })
        .expect("capture render should succeed");

    RenderedBuffer {
        buffer: terminal.backend().buffer().clone(),
        extras: ctx.extras.take(),
        cursor: ctx.cursor_position.get(),
    }
}

/// The whole frame `ctx` paints, to hold a partial paint to.
#[cfg(test)]
pub(crate) fn paint_offscreen(
    area: ratatui::layout::Rect,
    ctx: &RenderContext<'_>,
) -> RenderedBuffer {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: area.width,
        h: area.height,
    };
    let ctx = RenderContext {
        paint_glyph_caches: ctx.paint_glyph_caches.clone(),
        extras: Default::default(),
        images: Default::default(),
        ..*ctx
    };
    draw_offscreen(viewport, &ctx, None, None, |_| {})
}

/// Capture what the live runner draws with `ctx`, as a [`CapturedFrame`].
///
/// `ctx` is the runner's own render context, so blink, effect phase, contrast, selection, copy
/// feedback, hover suppression and drag previews match the frame it painted. Only the `Image`
/// widget differs: its live path speaks a terminal image protocol, whose state a second draw must
/// not touch, so the capture takes the half-block fallback every capture uses. Images a terminal
/// program displayed are captured as pixels, as in any capture.
pub(crate) fn capture_live_frame(
    viewport: Rect,
    ctx: &RenderContext<'_>,
    vim_mode: Option<TextAreaVimMode>,
    overlay: impl FnOnce(&mut ratatui::buffer::Buffer) -> bool,
) -> CapturedFrame {
    let images = ImageTarget::capture();
    let ctx = RenderContext {
        images_enabled: false,
        paint_glyph_caches: ctx.paint_glyph_caches.clone(),
        extras: Default::default(),
        images: images.clone(),
        ..*ctx
    };
    captured_frame(
        ctx.tree,
        viewport,
        ctx.focused,
        ctx.static_caret_node,
        vim_mode,
        &images,
        || {
            let mut hides_caret = false;
            let mut rendered = draw_offscreen(viewport, &ctx, None, None, |buffer| {
                hides_caret = overlay(buffer);
            });
            if hides_caret {
                rendered.cursor = None;
            }
            rendered
        },
    )
}

/// As [`render_to_buffer_with_interaction`], but painting only `regions`.
///
/// Exists to answer one question: does clipping a terminal to a single physical row make the
/// terminal renderer paint one row, or does it still walk the whole visible grid? The destination
/// is a full-size buffer either way, so the comparison isolates clipping from any patch mechanics.
#[cfg(all(test, feature = "terminal"))]
pub(crate) fn render_regions_to_buffer_with_interaction(
    tree: &NodeTree,
    viewport: Rect,
    interaction: CaptureInteraction,
    effect_phase: u64,
    screen_background: Option<ratatui::style::Style>,
    regions: &[Rect],
) -> RenderedBuffer {
    render_headless(
        tree,
        viewport,
        interaction,
        effect_phase,
        screen_background,
        HeadlessPaint {
            regions: Some(regions),
            ..HeadlessPaint::default()
        },
    )
}

/// As [`render_regions_to_buffer_with_interaction`], but `seed` prepares the destination buffer
/// first.
///
/// This is the production fast path's shape: the incremental repaint borrows ratatui's current
/// buffer as scratch, having copied the retained frame's row into it, and relies on the region
/// clip to leave everything else alone.
#[cfg(all(test, feature = "terminal"))]
pub(crate) fn render_regions_over_seeded_buffer(
    tree: &NodeTree,
    viewport: Rect,
    interaction: CaptureInteraction,
    regions: &[Rect],
    seed: &dyn Fn(&mut ratatui::buffer::Buffer),
) -> RenderedBuffer {
    render_headless(
        tree,
        viewport,
        interaction,
        0,
        None,
        HeadlessPaint {
            regions: Some(regions),
            seed: Some(seed),
            ..HeadlessPaint::default()
        },
    )
}

pub(crate) fn render_to_captured_frame_with_interaction(
    tree: &NodeTree,
    viewport: Rect,
    interaction: CaptureInteraction,
    effect_phase: u64,
    screen_background: Option<ratatui::style::Style>,
) -> CapturedFrame {
    let images = ImageTarget::capture();
    captured_frame(
        tree,
        viewport,
        interaction.focused,
        interaction.static_caret_node,
        interaction.vim_mode,
        &images,
        || {
            render_headless(
                tree,
                viewport,
                interaction,
                effect_phase,
                screen_background,
                HeadlessPaint {
                    images: images.clone(),
                    ..HeadlessPaint::default()
                },
            )
        },
    )
}

/// Run `render` and convert what it drew, images included, into a [`CapturedFrame`].
fn captured_frame(
    tree: &NodeTree,
    viewport: Rect,
    focused: Option<NodeId>,
    static_caret_node: Option<NodeId>,
    vim_mode: Option<TextAreaVimMode>,
    target: &ImageTarget,
    render: impl FnOnce() -> RenderedBuffer,
) -> CapturedFrame {
    let rendered = render();
    let area = *rendered.buffer.area();
    let mut cells = Vec::with_capacity(usize::from(area.width) * usize::from(area.height));

    for row in rendered.grid().rows() {
        for cell in row {
            let modifiers = cell.modifiers();
            cells.push(CapturedCell {
                // A wide glyph's second cell holds a space, as Ratatui leaves it.
                symbol: if cell.is_continuation() || modifiers.hidden {
                    " ".to_owned()
                } else {
                    cell.symbol().to_owned()
                },
                fg: cell.fg(),
                bg: cell.bg(),
                underline_color: cell.underline_color(),
                modifiers,
            });
        }
    }

    #[cfg(feature = "terminal-images")]
    let images = captured_images(&mut cells, area.width, target.captured());
    #[cfg(not(feature = "terminal-images"))]
    let images = {
        let _ = target;
        Vec::new()
    };

    let cursor = rendered.cursor.map(|position| {
        let cursor = frame_cursor(tree, focused, static_caret_node, vim_mode, position);
        // A shape left to the host is a steady block in a capture, which has no host.
        let state = CursorState::new(cursor.column, cursor.row).color(cursor.color);
        match cursor.shape {
            Some(shape) => state.shape(shape).blinking(cursor.blinking),
            None => state,
        }
    });

    CapturedFrame {
        viewport,
        width: area.width,
        height: area.height,
        cells,
        cursor,
        images,
    }
}

/// The cursor a frame shows at `position`, with the look of the caret that asked for it.
pub(crate) fn frame_cursor(
    tree: &NodeTree,
    focused: Option<NodeId>,
    static_caret_node: Option<NodeId>,
    vim_mode: Option<TextAreaVimMode>,
    position: Position,
) -> Cursor {
    let mut cursor = Cursor::new(position.x, position.y);
    if let Some((caret, is_static)) = active_caret(tree, focused, static_caret_node, vim_mode) {
        cursor.shape = match caret.shape {
            CaretShape::Bar => Some(CursorShape::Bar),
            CaretShape::Underline => Some(CursorShape::Underline),
            CaretShape::Block => Some(CursorShape::Block),
            CaretShape::TerminalDefault => is_static.then_some(CursorShape::Bar),
        };
        cursor.blinking = caret.blinking && !is_static;
        cursor.color = caret.color;
    }
    cursor
}

/// Turn the images drawn during a capture into the frame's image layer.
///
/// A cell still holding an image's marker shows that image and any markers it retained beneath
/// translucent pixels. Later text or surfaces replace the marker and hide the entire stack.
/// Visible layers get half-block approximations in draw order; fully hidden images are dropped.
#[cfg(feature = "terminal-images")]
fn captured_images(
    cells: &mut [CapturedCell],
    width: u16,
    drawn: Vec<super::renderers::image::CaptureImageDraw>,
) -> Vec<crate::capture::CapturedImage> {
    use super::renderers::image::capture_image_mark_index;

    if drawn.is_empty() || width == 0 {
        return Vec::new();
    }
    let restored_symbols: Vec<_> = cells
        .iter()
        .enumerate()
        .map(|(offset, cell)| {
            let index = capture_image_mark_index(&cell.symbol)?;
            let draw = drawn.get(index)?;
            let x = (offset % usize::from(width)) as u16;
            let y = (offset / usize::from(width)) as u16;
            let col = x.checked_sub(draw.area.x)?;
            let row = y.checked_sub(draw.area.y)?;
            if col >= draw.area.width || row >= draw.area.height {
                return None;
            }
            draw.symbols
                .get(usize::from(row) * usize::from(draw.area.width) + usize::from(col))
                .cloned()
        })
        .collect();
    let (mut images, underlays): (Vec<_>, Vec<_>) = drawn
        .into_iter()
        .map(|draw| {
            let rgba = draw.pixels.to_rgba8();
            let (pixel_width, pixel_height) = rgba.dimensions();
            let area = Rect {
                x: draw.area.x as i16,
                y: draw.area.y as i16,
                w: draw.area.width,
                h: draw.area.height,
            };
            let mut image = crate::capture::CapturedImage::new(
                area,
                pixel_width,
                pixel_height,
                rgba.into_raw().into(),
            );
            image.fill_cell_box = true;
            image.z_index = draw.z_index;
            image.visible.fill(false);
            (image, draw.underlays)
        })
        .unzip();

    for (offset, cell) in cells.iter_mut().enumerate() {
        let Some(index) = capture_image_mark_index(&cell.symbol) else {
            continue;
        };
        let x = (offset % usize::from(width)) as u16;
        let y = (offset / usize::from(width)) as u16;
        if images
            .get(index)
            .is_none_or(|image| image.area_offset(x, y).is_none())
        {
            continue;
        }
        if let Some(symbol) = &restored_symbols[offset] {
            cell.symbol.clone_from(symbol);
        }
        show_capture_layers(&mut images, &underlays, index, x, y);
    }

    images.retain(|image| image.visible.contains(&true));
    let font = super::image_support::picker_snapshot().font_size();
    let original_cells = cells.to_vec();
    for image in &mut images {
        image.paint_half_blocks(
            cells,
            width,
            u32::from(font.width),
            u32::from(font.height),
            &original_cells,
        );
    }
    images
}

/// Follow only markers actually covered by this image, so later UI surfaces still occlude panes.
#[cfg(feature = "terminal-images")]
fn show_capture_layers(
    images: &mut [crate::capture::CapturedImage],
    underlays: &[Vec<Option<usize>>],
    mut index: usize,
    x: u16,
    y: u16,
) {
    while let Some(image) = images.get_mut(index) {
        let Some(offset) = image.area_offset(x, y) else {
            break;
        };
        image.visible[offset] = true;
        let Some(previous) = underlays[index].get(offset).copied().flatten() else {
            break;
        };
        index = previous;
    }
}

#[cfg(test)]
mod hscroll_clip_tests {
    use super::{CaptureInteraction, render_to_captured_frame_with_interaction};
    use crate::core::element::IntoElement;
    use crate::core::node::{NodeKind, NodeTree};
    use crate::layout::LayoutEngine;
    use crate::style::{Length, Rect};
    use crate::widgets::{HStack, ScrollAxis, ScrollView, Text};

    #[test]
    fn hscroll_clips_left_edge_not_right() {
        let root = ScrollView::new()
            .axis(ScrollAxis::Both)
            .child(
                HStack::new()
                    .width(Length::Auto)
                    .child(Text::new("AAAA"))
                    .child(Text::new("BBBB"))
                    .child(Text::new("CCCC")),
            )
            .into();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 6,
            h: 3,
        };
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(&mut tree, &root, viewport, None);

        {
            let NodeKind::ScrollView(sv) = &mut tree.node_mut(tree.root).kind else {
                panic!("expected scroll view");
            };
            sv.h_offset = 2;
            sv.h_scroll_override = Some(2);
            sv.h_scroll_handler_dirty = true;
        }
        LayoutEngine::reconcile_with_focus(&mut tree, &root, viewport, None);

        let frame = render_to_captured_frame_with_interaction(
            &tree,
            viewport,
            CaptureInteraction::default(),
            0,
            None,
        );
        let row0 = frame.to_fixed_grid_lines()[0].clone();
        // Content cols: AAAA(0-3) BBBB(4-7) CCCC(8-11). With h_offset=2 the left
        // edge should show from col 2 -> "AABBBB".
        assert_eq!(row0, "AABBBB", "h-scroll should clip the LEFT edge");
    }

    #[test]
    fn hscroll_clips_left_edge_faithful() {
        let rows = (0..24).map(|r| {
            HStack::new()
                .gap(2)
                .width(Length::Auto)
                .height(Length::Px(1))
                .child(Text::new(format!("r{r:02}aaaa")))
                .child(Text::new("bbbbbb"))
                .child(Text::new("cccccc"))
                .key(format!("row-{r}"))
        });
        let root = ScrollView::new()
            .axis(ScrollAxis::Both)
            .scrollbar(true)
            .h_scrollbar(true)
            .children(rows)
            .into();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 14,
            h: 8,
        };
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(&mut tree, &root, viewport, None);
        {
            let NodeKind::ScrollView(sv) = &mut tree.node_mut(tree.root).kind else {
                panic!("expected scroll view");
            };
            sv.h_offset = 3;
            sv.h_scroll_override = Some(3);
            sv.h_scroll_handler_dirty = true;
        }
        LayoutEngine::reconcile_with_focus(&mut tree, &root, viewport, None);
        let frame = render_to_captured_frame_with_interaction(
            &tree,
            viewport,
            CaptureInteraction::default(),
            0,
            None,
        );
        let row0 = frame.to_lines()[0].clone();
        // Row content per line: "rNNaaaa"(0-6) gap(7-8) "bbbbbb"(9-14)...
        // With h_offset=3 the left edge must show from col 3 ("aaaa  bbbbbb"),
        // i.e. the left is clipped. Regression: it previously showed "r00a..."
        // (the start of the cell, clipped on the right) because the Ellipsis
        // overflow path ignored the horizontal clip offset.
        assert!(
            row0.starts_with("aaaa"),
            "h-scroll must clip the left edge, got: {row0:?}"
        );
        assert!(
            !row0.starts_with("r0"),
            "leftmost cell must not show its start when scrolled, got: {row0:?}"
        );
    }

    #[test]
    fn hscroll_clips_left_edge_cell_aware_ellipsis() {
        use crate::style::{Paint, Style};
        use crate::widgets::Overflow;

        // Alpha background forces the cell-aware render path; Ellipsis is the
        // single-line default that previously ignored the horizontal clip offset.
        let root = ScrollView::new()
            .axis(ScrollAxis::Both)
            .child(
                Text::new("0123456789ABCDEF")
                    .overflow(Overflow::Ellipsis)
                    .style(Style::default().bg(Paint::rgba(20, 20, 20, 128))),
            )
            .into();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 6,
            h: 3,
        };
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(&mut tree, &root, viewport, None);
        {
            let NodeKind::ScrollView(sv) = &mut tree.node_mut(tree.root).kind else {
                panic!("expected scroll view");
            };
            sv.h_offset = 3;
            sv.h_scroll_override = Some(3);
            sv.h_scroll_handler_dirty = true;
        }
        LayoutEngine::reconcile_with_focus(&mut tree, &root, viewport, None);
        let frame = render_to_captured_frame_with_interaction(
            &tree,
            viewport,
            CaptureInteraction::default(),
            0,
            None,
        );
        let row0 = frame.to_lines()[0].clone();
        // h_offset=3 -> left edge shows from col 3 ("345678"), not "012...".
        assert!(
            row0.starts_with("345"),
            "cell-aware ellipsis must clip the LEFT edge, got: {row0:?}"
        );
    }
}
