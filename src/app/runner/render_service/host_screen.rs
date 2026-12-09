//! Drawing for a host outside a terminal: into the retained frame, which the host is handed.

use std::cell::Cell as StdCell;
use std::convert::Infallible;
use std::time::Duration;

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect as RatatuiRect, Size};
use ratatui::{Terminal as RatatuiTerminal, TerminalOptions, Viewport};
#[cfg(any(feature = "devtools", feature = "profiling-tracing"))]
use web_time::Instant;

use super::row_damage::{self, RowDamagePlan};
use super::{DrawMode, Screen};
use crate::Result;
use crate::app::AppRunner;
use crate::app::cursor_trail::CursorTrailFrame;
use crate::app::interaction_state::ActiveDrag;
use crate::app::presentation::{OverlaySurfaceKey, PaintedOverlay};
use crate::app::runner::pass::Redraw;
use crate::backend::ratatui_backend::cell_extras::CellExtras;
use crate::backend::ratatui_backend::image_target::ImageTarget;
use crate::backend::ratatui_backend::render::{
    SurfaceMotionInput, compute_surface_motion_updates, render_host_surfaces,
};
use crate::core::component::Component;
#[cfg(feature = "terminal")]
use crate::core::node::LiveTerminalRefresh;
#[cfg(any(feature = "terminal", feature = "image"))]
use crate::core::node::NodeKind;
use crate::host::{HostSize, PixelPoint, PixelRect, PixelSize, SurfaceId};
use crate::style::{HostTerminalColors, Rect};

/// The frame of a host that presents it itself.
pub(crate) struct HostScreen {
    terminal: RatatuiTerminal<Nowhere>,
    cell: PixelSize,
    images: ImageTarget,
    max_surfaces: usize,
    #[cfg(test)]
    pub(crate) surface_motion_draws: u64,
}

impl HostScreen {
    pub(crate) fn new(columns: u16, rows: u16, cell: PixelSize, max_surfaces: usize) -> Self {
        Self {
            terminal: frame_of(columns, rows),
            cell,
            images: ImageTarget::host(cell),
            max_surfaces: max_surfaces.max(1),
            #[cfg(test)]
            surface_motion_draws: 0,
        }
    }
}

/// A frame to paint into.
fn frame_of(columns: u16, rows: u16) -> RatatuiTerminal<Nowhere> {
    let area = RatatuiRect::new(0, 0, columns.max(1), rows.max(1));
    let options = TerminalOptions {
        viewport: Viewport::Fixed(area),
    };
    match RatatuiTerminal::with_options(Nowhere(area.as_size()), options) {
        Ok(terminal) => terminal,
        Err(never) => match never {},
    }
}

impl Screen for HostScreen {
    fn size(&self) -> Result<Size> {
        Ok(self.terminal.backend().0)
    }

    fn fit(&mut self) -> Result<()> {
        Ok(())
    }

    fn resized(&mut self, size: HostSize) {
        let known = self.terminal.backend().0;
        if (known.width, known.height) != (size.columns.max(1), size.rows.max(1)) {
            self.terminal = frame_of(size.columns, size.rows);
        }
        if let Some(cell) = size.cell_size.filter(|cell| *cell != self.cell) {
            self.cell = cell;
            self.images = ImageTarget::host(cell);
        }
    }

    fn forget(&mut self, _cause: Redraw) {}

    fn area(&mut self) -> RatatuiRect {
        self.terminal.get_frame().area()
    }

    fn draw_tree<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        _mode: DrawMode,
    ) -> Result<Duration> {
        runner.draw_tree_to_host(self)
    }

    fn draw_rows<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        plan: &RowDamagePlan,
    ) -> Result<()> {
        runner.draw_rows_to_host(self, plan)
    }

    #[cfg(feature = "terminal")]
    fn draw_graphics<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        refresh: &LiveTerminalRefresh,
    ) -> Result<bool> {
        #[cfg(feature = "terminal-images")]
        if runner.refresh_host_graphics(refresh, self.cell) {
            return Ok(true);
        }
        let Some(plan) = runner.plan_host_graphics(refresh, self.area()) else {
            return Ok(false);
        };
        runner.draw_rows_to_host(self, &plan)?;
        Ok(true)
    }

    #[cfg(feature = "image")]
    fn draw_image_frames<C: Component>(&mut self, runner: &mut AppRunner<C>) -> Result<bool> {
        Ok(runner.refresh_host_image_frames(self.cell))
    }

    fn draw_surface_motion<C: Component>(&mut self, runner: &mut AppRunner<C>) -> Result<bool> {
        let updated = runner.draw_surface_motion_to_host(self);
        #[cfg(test)]
        if updated {
            self.surface_motion_draws += 1;
        }
        Ok(updated)
    }

    fn sync_mouse_motion<C: Component>(&mut self, _runner: &mut AppRunner<C>) -> Result<()> {
        // A host reports all of it.
        Ok(())
    }
}

impl<C: Component> AppRunner<C> {
    fn draw_tree_to_host(&mut self, screen: &mut HostScreen) -> Result<Duration> {
        self.animation.paint_damage.clear();
        self.host_patched_rows.clear();
        self.core.clear_pending_transcript_entries();
        self.images = screen.images.clone();
        self.sync_pointer_item_hover_suppression();
        // `init()` and render-time updates run after the pass took requests up; adopt theirs here
        // so this frame carries it instead of the next.
        self.apply_pending_title_request();
        let _animations = crate::animation::registry::set_render_registry(
            std::rc::Rc::clone(&self.core.ctx.env().animations),
            self.core.ctx.env().clock.elapsed(),
            crate::animation::registry::PaintExtent::Partial,
        );
        #[cfg(feature = "terminal")]
        let presentations = crate::widgets::presentation::PresentationScope::begin();
        #[cfg(any(feature = "devtools", feature = "profiling-tracing"))]
        let draw_start = Instant::now();

        let cursor_position = StdCell::new(None);
        self.seed_dnd_snapshot_cells_from_last_frame_if_needed();
        let mut presentation = std::mem::take(&mut self.presentation);
        let mut trail = self.begin_trail_pass();
        let mut frame = screen.terminal.get_frame();
        let area = frame.area();
        frame.buffer_mut().reset();
        let split_surfaces = screen.max_surfaces > 1;
        let pixel_scroll = split_surfaces.then(|| self.active_pixel_scroll()).flatten();
        let mut overlay_cursor = None;
        self.with_render_context(&cursor_position, |ctx| {
            // The whole tree paints: every slot with a reader on screen is read now.
            self.core.ctx.env().animations.begin_paint();
            if split_surfaces {
                crate::backend::ratatui_backend::common::forget_caret_slide();
                let mut painted = render_host_surfaces(
                    &mut frame,
                    ctx,
                    screen.max_surfaces,
                    screen.cell,
                    pixel_scroll,
                );
                // Aim at where the caret comes to rest, not where a sliding picker carries it.
                let screen_caret = painted.caret_settles_at.or_else(|| {
                    cursor_position
                        .get()
                        .map(crate::backend::ratatui_backend::common::caret_settles_at)
                });
                trail.advance_frame(screen_caret);
                if let Some(trail_frame) = trail.painted.as_ref() {
                    if painted.overlays.is_empty()
                        || painted.overlays.len() + 1 >= screen.max_surfaces
                    {
                        trail_frame.paint(frame.buffer_mut(), trail.host);
                    } else if let Some(trail_surface) = paint_cursor_trail_surface(
                        frame.buffer_mut(),
                        &painted.overlays,
                        trail_frame,
                        trail.host,
                        screen.cell,
                    ) {
                        painted.overlays.push(trail_surface);
                    }
                }
                presentation.painted(frame.buffer_mut(), ctx.extras.take());
                presentation.set_overlays(painted.overlays);
                overlay_cursor = painted.overlay_cursor;
            } else {
                trail.draw(&mut frame, ctx, &cursor_position, screen.max_surfaces > 1);
                presentation.painted(frame.buffer_mut(), ctx.extras.take());
                presentation.clear_overlays();
            }
        });
        presentation.take_images(&self.images);
        self.presentation = presentation;

        if let Some((key, local, screen_pos)) = overlay_cursor
            && let Some(surface_id) = self.presentation.overlay_surface_id(key)
        {
            let caret = (!trail.hides_caret()).then_some(local);
            self.recorded_caret = Some(screen_pos);
            self.finish_trail_pass(trail, Some(screen_pos));
            self.set_viewport_metrics(area);
            self.frame_rendered = true;
            self.set_presented_cursor_on(
                surface_id,
                RatatuiRect::new(0, 0, u16::MAX, u16::MAX),
                caret,
            );
        } else {
            self.recorded_caret = cursor_position.get();
            let caret = cursor_position.get().filter(|_| !trail.hides_caret());
            self.finish_trail_pass(trail, cursor_position.get());
            self.set_viewport_metrics(area);
            self.finish_host_paint(area, caret);
        }
        #[cfg(feature = "terminal")]
        self.presentation.hold_tokens(presentations.take());

        #[cfg(any(feature = "devtools", feature = "profiling-tracing"))]
        {
            Ok(draw_start.elapsed())
        }
        #[cfg(not(any(feature = "devtools", feature = "profiling-tracing")))]
        {
            Ok(Duration::ZERO)
        }
    }

    fn draw_rows_to_host(&mut self, screen: &mut HostScreen, plan: &RowDamagePlan) -> Result<()> {
        if self.presentation.has_dynamic_surfaces() {
            return self.draw_tree_to_host(screen).map(|_| ());
        }
        let Some(mut retained) = self.presentation.frame.take() else {
            return self.draw_tree_to_host(screen).map(|_| ());
        };
        self.images = screen.images.clone();
        let _animations = crate::animation::registry::set_render_registry(
            std::rc::Rc::clone(&self.core.ctx.env().animations),
            self.core.ctx.env().clock.elapsed(),
            crate::animation::registry::PaintExtent::Partial,
        );
        #[cfg(feature = "terminal")]
        let presentations = crate::widgets::presentation::PresentationScope::begin();
        let cursor_position = StdCell::new(None);
        let area = screen.area();
        let mut painted = Vec::new();
        let result = self.with_render_context(&cursor_position, |ctx| {
            let frame = &mut screen.terminal;
            row_damage::paint_plan(frame, ctx, &mut retained, area, plan, &mut painted)
        });
        match result {
            Ok(()) => {}
            Err(never) => match never {},
        }
        self.presentation.frame = Some(retained);
        self.presentation.take_images(&self.images);

        if plan.keeps_caret && cursor_position.get().is_none() {
            cursor_position.set(self.recorded_caret);
        }
        self.recorded_caret = cursor_position.get();
        self.observe_cursor_trail(cursor_position.get());
        let caret = cursor_position
            .get()
            .filter(|_| !self.cursor_trail.hides_caret());
        #[cfg(test)]
        self.assert_frame_is_a_full_paint();
        self.finish_host_paint(area, caret);
        #[cfg(feature = "terminal")]
        self.presentation.hold_tokens(presentations.take());
        Ok(())
    }

    fn finish_host_paint(&mut self, area: RatatuiRect, caret: Option<Position>) {
        self.frame_rendered = true;
        self.set_presented_cursor_on(SurfaceId::FRAME, area, caret);
    }

    /// Update split-surface geometries (`origin`, `clip`, `opacity`, `backdrop`) without
    /// repainting cell buffers when every animating/scrolling element already lives on a split
    /// surface and no cells changed.
    fn draw_surface_motion_to_host(&mut self, screen: &mut HostScreen) -> bool {
        if screen.max_surfaces <= 1
            || self.presentation.frame.is_none()
            || !self.presentation.has_overlays()
            || self.cursor_trail_requires_full_draw()
            || !matches!(self.drag.active, ActiveDrag::None)
            || self.focused_preedit().is_some()
            || self.highlight().is_some()
        {
            return false;
        }
        #[cfg(feature = "terminal")]
        {
            let refresh = self.refresh_live_terminals_detailed();
            self.emit_terminal_focus_change();
            if refresh.changed {
                return false;
            }
        }
        #[cfg(not(feature = "terminal"))]
        {
            if !self.core.tree.refresh_live_texts().is_empty() {
                return false;
            }
        }
        let area = screen.area();
        let content_rect = Rect {
            x: area.x as i16,
            y: area.y as i16,
            w: area.width,
            h: area.height,
        };
        let existing = self.presentation.overlay_infos();
        let pixel_scroll = self.active_pixel_scroll();
        let Some(computed) = compute_surface_motion_updates(&SurfaceMotionInput {
            tree: &self.core.tree,
            focused: self.focus.focused,
            content_rect,
            cell_size: screen.cell,
            existing: &existing,
            pixel_scroll,
            motion_only_nodes: &self.animation.motion_only_nodes,
            motion_only_overlays: &self.animation.motion_only_overlays,
            presented_cursor: self.presentation.cursor(),
        }) else {
            return false;
        };
        if !self
            .presentation
            .update_overlay_geometries(&computed.updates)
        {
            return false;
        }
        if let Some(caret) = computed.recorded_caret {
            self.recorded_caret = caret;
        }
        self.frame_rendered = true;
        true
    }

    /// Hand the host new pictures of panes nothing else changed in, without painting, when each
    /// shows where it was painted.
    #[cfg(feature = "terminal-images")]
    fn refresh_host_graphics(&mut self, refresh: &LiveTerminalRefresh, cell: PixelSize) -> bool {
        if self.presentation.has_dynamic_surfaces() {
            return false;
        }
        if !refresh.text_damage.is_empty() || refresh.graphics_only.len() != refresh.damage.len() {
            return false;
        }
        let panes: Option<Vec<_>> = (refresh.graphics_only.iter())
            .map(|id| match &self.core.tree.node(*id).kind {
                NodeKind::Terminal(node) => Some((
                    *id,
                    crate::widgets::unoccluded_terminal_images(&node.images),
                )),
                _ => None,
            })
            .collect();
        let Some(panes) = panes else {
            return false;
        };
        if !self.presentation.refresh_images(&panes, cell) {
            return false;
        }
        let tokens = (refresh.graphics_only.iter())
            .filter_map(|id| match &self.core.tree.node(*id).kind {
                NodeKind::Terminal(node) => node.presentation,
                _ => None,
            })
            .collect();
        self.presentation.hold_tokens(tokens);
        self.frame_rendered = true;
        crate::core::terminal_metrics::update(|metrics| metrics.graphics_direct += 1);
        true
    }

    /// Hand the host the frames animated `Image` widgets moved to, without painting, when each is
    /// the next frame of the picture painted there.
    #[cfg(feature = "image")]
    fn refresh_host_image_frames(&mut self, cell: PixelSize) -> bool {
        let advanced = std::mem::take(&mut self.animation.advanced_images);
        let tree = &self.core.tree;
        let nodes: Option<Vec<_>> = (advanced.iter())
            .map(|id| match &tree.node(*id).kind {
                NodeKind::Image(node) if tree.is_valid(*id) => Some((*id, node)),
                _ => None,
            })
            .collect();
        let Some(nodes) = nodes else {
            return false;
        };
        if !self.presentation.next_image_frames(&nodes, cell) {
            return false;
        }
        self.frame_rendered = true;
        crate::core::terminal_metrics::update(|metrics| metrics.graphics_direct += 1);
        true
    }

    /// The least to paint for new pictures of panes nothing else changed in. A paint of any row of a
    /// pane tells of all its pictures.
    #[cfg(feature = "terminal")]
    fn plan_host_graphics(
        &self,
        refresh: &LiveTerminalRefresh,
        frame_area: RatatuiRect,
    ) -> Option<RowDamagePlan> {
        if !refresh.text_damage.is_empty() || refresh.graphics_only.len() != refresh.damage.len() {
            return None;
        }
        let rows: Option<Vec<u16>> = refresh
            .graphics_only
            .iter()
            .map(|id| {
                let node = self.core.tree.node(*id);
                matches!(node.kind, NodeKind::Terminal(_))
                    .then(|| u16::try_from(node.rect.y).ok())
                    .flatten()
                    .filter(|row| *row < frame_area.height)
            })
            .collect();
        self.plan_graphics_rows(rows?, frame_area)
    }
}

/// Paint an active cursor trail onto its own topmost transparent surface so split overlays and
/// GPU-composited panes stay split while a smear or sparks travel across them.
fn paint_cursor_trail_surface(
    base: &Buffer,
    overlays: &[PaintedOverlay],
    trail_frame: &CursorTrailFrame,
    host: Option<HostTerminalColors>,
    cell_size: PixelSize,
) -> Option<PaintedOverlay> {
    let area = base.area;
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let seeded = seed_under_trail(base, overlays, host, cell_size);

    let mut trail_buf = seeded.clone();
    trail_frame.paint(&mut trail_buf, host);

    let mut any_opaque = false;
    let transparent: Vec<bool> = trail_buf
        .content
        .iter()
        .zip(seeded.content.iter())
        .map(|(after, before)| {
            let unchanged = after == before;
            if !unchanged {
                any_opaque = true;
            }
            unchanged
        })
        .collect();
    if !any_opaque {
        return None;
    }

    Some(PaintedOverlay {
        key: OverlaySurfaceKey::CursorTrail,
        origin: PixelPoint { x: 0, y: 0 },
        clip: PixelRect {
            x: 0,
            y: 0,
            width: u32::from(area.width).saturating_mul(cell_size.width.max(1)),
            height: u32::from(area.height).saturating_mul(cell_size.height.max(1)),
        },
        opacity: 1.0,
        backdrop: None,
        backdrop_channels: crate::host::BackdropChannels::Background,
        corner_radius: 0.0,
        shadow: None,
        shadow_clip: None,
        chrome_box: None,
        scroll_meta: None,
        local_cursor: None,
        cells: trail_buf,
        extras: CellExtras::default(),
        transparent: Some(transparent),
        images: ImageTarget::host(cell_size),
    })
}

/// What the screen shows under a cursor trail: the base cells with every split overlay's cells
/// over them, and each overlay's backdrop applied to what lies beneath it, as the host
/// composites it. The trail blends into these, so it matches a dimmed screen behind a dialog.
fn seed_under_trail(
    base: &Buffer,
    overlays: &[PaintedOverlay],
    host: Option<HostTerminalColors>,
    cell_size: PixelSize,
) -> Buffer {
    let area = base.area;
    let cw = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
    let ch = i32::try_from(cell_size.height.max(1)).unwrap_or(1);

    let mut seeded = base.clone();
    for overlay in overlays {
        if overlay.opacity <= f32::EPSILON {
            continue;
        }
        if let Some(backdrop) = overlay.backdrop {
            apply_backdrop(&mut seeded, backdrop, overlay.backdrop_channels, host);
        }

        let ow = overlay.cells.area.width;
        let oh = overlay.cells.area.height;
        if ow == 0 || oh == 0 {
            continue;
        }
        let ox = (overlay.origin.x as f32 / cw as f32).round() as i32;
        let oy = (overlay.origin.y as f32 / ch as f32).round() as i32;
        let clip_l = overlay.clip.x;
        let clip_t = overlay.clip.y;
        let clip_r = clip_l.saturating_add(i32::try_from(overlay.clip.width).unwrap_or(i32::MAX));
        let clip_b = clip_t.saturating_add(i32::try_from(overlay.clip.height).unwrap_or(i32::MAX));
        for row in 0..oh {
            let dy = oy + i32::from(row);
            if dy < i32::from(area.y) || dy >= i32::from(area.y + area.height) {
                continue;
            }
            let py_mid = overlay.origin.y + i32::from(row) * ch + ch / 2;
            if py_mid < clip_t || py_mid >= clip_b {
                continue;
            }
            for col in 0..ow {
                let dx = ox + i32::from(col);
                if dx < i32::from(area.x) || dx >= i32::from(area.x + area.width) {
                    continue;
                }
                let px_mid = overlay.origin.x + i32::from(col) * cw + cw / 2;
                if px_mid < clip_l || px_mid >= clip_r {
                    continue;
                }
                let src_idx = usize::from(row) * usize::from(ow) + usize::from(col);
                if overlay
                    .transparent
                    .as_ref()
                    .is_some_and(|mask| mask.get(src_idx).copied().unwrap_or(false))
                {
                    continue;
                }
                if let (Some(src), Some(dst)) = (
                    overlay.cells.cell((col, row)),
                    seeded.cell_mut((dx as u16, dy as u16)),
                ) {
                    *dst = src.clone();
                }
            }
        }
    }
    seeded
}

/// Apply `backdrop` to every cell of `buffer`, as the host applies it to the surfaces below one
/// that carries it.
fn apply_backdrop(
    buffer: &mut Buffer,
    backdrop: crate::host::BackdropTransform,
    channels: crate::host::BackdropChannels,
    host: Option<HostTerminalColors>,
) {
    use ratatui::style::Color as RColor;
    let rgb = |color: RColor| match color {
        RColor::Rgb(r, g, b) => Some((r, g, b)),
        _ => None,
    };
    let host_rgb = |pick: fn(&HostTerminalColors) -> crate::style::Color| {
        host.and_then(|host| {
            rgb(crate::backend::ratatui_backend::common::to_ratatui_color(
                pick(&host),
            ))
        })
    };
    let (host_bg, host_fg) = (host_rgb(|host| host.bg), host_rgb(|host| host.fg));
    let transform = |(r, g, b): (u8, u8, u8)| -> Option<RColor> {
        let channel = |c: u8, to: f32, amount: f32| {
            (f32::from(c) + (to - f32::from(c)) * amount.clamp(0.0, 1.0))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Some(match backdrop {
            crate::host::BackdropTransform::Dim(amount) => RColor::Rgb(
                channel(r, 0.0, amount),
                channel(g, 0.0, amount),
                channel(b, 0.0, amount),
            ),
            crate::host::BackdropTransform::Tint { color, amount } => {
                let to = match color {
                    crate::style::Color::Reset | crate::style::Color::Backdrop => host_bg,
                    other => rgb(crate::backend::ratatui_backend::common::to_ratatui_color(
                        other,
                    )),
                }?;
                RColor::Rgb(
                    channel(r, f32::from(to.0), amount),
                    channel(g, f32::from(to.1), amount),
                    channel(b, f32::from(to.2), amount),
                )
            }
        })
    };
    let resolve = |color: RColor, default: Option<(u8, u8, u8)>| match color {
        RColor::Reset => default,
        other => rgb(other),
    };
    for cell in &mut buffer.content {
        if let Some(bg) = resolve(cell.bg, host_bg).and_then(transform) {
            cell.bg = bg;
        }
        if channels == crate::host::BackdropChannels::All
            && let Some(fg) = resolve(cell.fg, host_fg).and_then(transform)
        {
            cell.fg = fg;
        }
    }
}

/// A backend that shows nothing: the frame is read from where it was painted.
struct Nowhere(Size);

impl Backend for Nowhere {
    type Error = Infallible;

    fn draw<'a, I>(&mut self, _content: I) -> std::result::Result<(), Infallible>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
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

#[cfg(test)]
mod trail_seed_tests {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect as RatatuiRect;
    use ratatui::style::Color as RColor;

    use super::seed_under_trail;
    use crate::app::presentation::{OverlaySurfaceKey, PaintedOverlay};
    use crate::backend::ratatui_backend::cell_extras::CellExtras;
    use crate::backend::ratatui_backend::image_target::ImageTarget;
    use crate::host::{BackdropChannels, BackdropTransform, PixelPoint, PixelRect, PixelSize};

    #[test]
    fn a_trail_blends_into_the_screen_a_dialog_backdrop_dims() {
        let cell = PixelSize {
            width: 10,
            height: 20,
        };
        let mut base = Buffer::empty(RatatuiRect::new(0, 0, 4, 1));
        for column in 0..4 {
            base[(column, 0)].set_bg(RColor::Rgb(200, 100, 40));
        }
        let mut dialog_cells = Buffer::empty(RatatuiRect::new(0, 0, 1, 1));
        dialog_cells[(0, 0)].set_bg(RColor::Rgb(10, 20, 30));
        let dialog = PaintedOverlay {
            key: OverlaySurfaceKey::CursorTrail,
            origin: PixelPoint { x: 30, y: 0 },
            clip: PixelRect {
                x: 30,
                y: 0,
                width: 10,
                height: 20,
            },
            opacity: 1.0,
            backdrop: Some(BackdropTransform::Dim(0.5)),
            backdrop_channels: BackdropChannels::All,
            corner_radius: 0.0,
            shadow: None,
            shadow_clip: None,
            chrome_box: None,
            scroll_meta: None,
            local_cursor: None,
            cells: dialog_cells,
            extras: CellExtras::default(),
            transparent: None,
            images: ImageTarget::host(cell),
        };

        let seeded = seed_under_trail(&base, &[dialog], None, cell);
        assert_eq!(
            seeded[(0, 0)].bg,
            RColor::Rgb(100, 50, 20),
            "dimmed like the screen"
        );
        assert_eq!(
            seeded[(3, 0)].bg,
            RColor::Rgb(10, 20, 30),
            "the dialog itself is not"
        );
    }
}
