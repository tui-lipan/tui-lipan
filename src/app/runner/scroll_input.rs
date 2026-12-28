//! Scrolling by less or more than a notch, added up until it comes to one.
//!
//! On multi-surface hosts (`max_surfaces > 1`), sub-cell trackpad pixel remainders in
//! `ScrollView`, `List`, `DocumentView`, and `TextArea` also drive a live pixel-scroll offset
//! (rendered as a clipped surface shifting by physical pixels) that smoothly settles onto the
//! nearest cell boundary when trackpad input pauses.

use std::time::Duration;
use web_time::Instant;

use super::input_queue::{EventSource, InputQueue};
use super::pointer_burst::CoalescedPointer;
use super::{AppRunner, DirtyTracker};
use crate::Result;
use crate::app::input::mouse::Wheel;
use crate::core::component::Component;
use crate::core::event::{KeyMods, MouseEvent, MouseKind};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::host::{HostPointer, HostPointerKind, HostScroll, PixelSize, ScrollDelta};

/// Pause after the last pixel scroll event before smoothly settling to a cell boundary.
const PIXEL_SCROLL_SETTLE_DELAY: Duration = Duration::from_millis(90);
/// Duration of the ease-out settle animation onto the nearest cell boundary.
const PIXEL_SCROLL_SETTLE_DURATION: Duration = Duration::from_millis(120);

/// Sub-cell visual pixel-scroll state handed to the multi-surface renderer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActivePixelScroll {
    pub(crate) node: NodeId,
    /// Horizontal sub-cell offset in cell fractions (`-1.0..1.0`).
    /// Negative = scrolled right (content shifts left); positive = scrolled left (content shifts right).
    pub(crate) offset_x: f32,
    /// Vertical sub-cell offset in cell fractions (`-1.0..1.0`).
    /// Negative = scrolled down (content shifts up); positive = scrolled up (content shifts down).
    pub(crate) offset_y: f32,
}

#[derive(Clone, Copy, Debug)]
struct PixelScrollSettle {
    start_x: f32,
    start_y: f32,
    target_x: f32,
    target_y: f32,
    started: Instant,
    duration: Duration,
}

#[derive(Debug, Default)]
pub(crate) struct PixelScrollState {
    active: Option<ActivePixelScroll>,
    pointer: Option<MouseEvent>,
    last_input: Option<Instant>,
    last_tick: Option<Instant>,
    settle: Option<PixelScrollSettle>,
}

impl PixelScrollState {
    pub(crate) fn active(&self) -> Option<ActivePixelScroll> {
        self.active
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScrollBounds {
    pub(crate) can_up: bool,
    pub(crate) can_down: bool,
    pub(crate) can_left: bool,
    pub(crate) can_right: bool,
    pub(crate) remaps_v_to_h: bool,
    pub(crate) no_shift_remap: bool,
}

/// What scrolling has yet to come to a step.
#[derive(Debug, Default)]
pub(crate) struct ScrollLeft {
    of: Option<Scrolled>,
    x: f64,
    y: f64,
}

/// What is scrolled, and by what. What is left of one is nothing to another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scrolled {
    node: Option<NodeId>,
    modifiers: KeyMods,
    by_pixels: bool,
}

impl ScrollLeft {
    /// Add `x` and `y` steps and take the whole ones.
    ///
    /// When `continuous` is true (active multi-surface pixel scroll on the same target), reversing
    /// direction subtracts smoothly from the sub-cell remainder instead of jumping to zero.
    fn add(&mut self, of: Scrolled, x: f64, y: f64, continuous: bool) -> (i32, i32) {
        if self.of != Some(of) {
            *self = Self {
                of: Some(of),
                ..Self::default()
            };
        }
        (
            add(&mut self.x, x, continuous),
            add(&mut self.y, y, continuous),
        )
    }
}

fn add(left: &mut f64, steps: f64, continuous: bool) -> i32 {
    if !steps.is_finite() {
        return 0;
    }
    if !continuous && *left * steps < 0.0 {
        *left = 0.0;
    }
    let sum = *left + steps;
    *left = sum.fract();
    sum as i32
}

pub(crate) fn scroll_bounds_for_node(tree: &NodeTree, id: NodeId) -> Option<ScrollBounds> {
    if !tree.is_valid(id) {
        return None;
    }
    let node = tree.node(id);
    match &node.kind {
        NodeKind::ScrollView(sv) if sv.scroll_wheel => Some(ScrollBounds {
            can_up: sv.offset > 0,
            can_down: sv.offset < sv.max_offset,
            can_left: sv.h_offset > 0,
            can_right: sv.h_offset < sv.h_max_offset,
            remaps_v_to_h: crate::app::input::handlers::scroll_view::wheel_remaps_to_horizontal(
                &node.kind,
            ),
            no_shift_remap: false,
        }),
        NodeKind::List(list) if list.scroll_wheel && !list.disabled => {
            let inner = node.rect.inner(list.border, list.padding);
            let total = list.items.len();
            if inner.h == 0 || total == 0 {
                return Some(ScrollBounds::default());
            }
            let visible_items = crate::widgets::list::utils::visible_items_for_height(
                &list.items,
                list.offset,
                inner.h,
            );
            let visible =
                if list.show_scroll_indicators && total > visible_items && visible_items > 0 {
                    visible_items.saturating_sub(1)
                } else {
                    visible_items
                }
                .min(total);
            let max_offset = total.saturating_sub(visible);
            Some(ScrollBounds {
                can_up: list.offset > 0,
                can_down: list.offset < max_offset,
                can_left: false,
                can_right: false,
                remaps_v_to_h: false,
                no_shift_remap: false,
            })
        }
        NodeKind::DocumentView(dv) if dv.scroll_wheel => {
            let inner = node.rect.inner(dv.border, dv.padding);
            let cl = dv.content_layout(inner);
            let viewport_h = cl.content_height as usize;
            let max_offset = dv.total_visual_lines.saturating_sub(viewport_h);
            let max_h = if dv.wrap {
                0
            } else {
                usize::from(dv.max_line_width).saturating_sub(usize::from(cl.content_width))
            };
            Some(ScrollBounds {
                can_up: dv.scroll_offset > 0,
                can_down: dv.scroll_offset < max_offset,
                can_left: !dv.wrap && dv.h_scroll_offset > 0,
                can_right: !dv.wrap && dv.h_scroll_offset < max_h,
                remaps_v_to_h: false,
                no_shift_remap: false,
            })
        }
        NodeKind::TextArea(ta) if ta.scroll_wheel && !ta.disabled => {
            let h_integrated = ta.h_scrollbar
                && matches!(
                    ta.h_scrollbar_variant,
                    crate::style::ScrollbarVariant::Integrated
                )
                && ta.border;
            let visible = ta.geometry.content_viewport_h(h_integrated) as usize;
            let max_offset = ta.visual_lines_count.saturating_sub(visible);
            let max_h = if ta.wrap {
                0
            } else {
                ta.geometry
                    .max_line_width
                    .saturating_sub(ta.geometry.content_width)
            };
            Some(ScrollBounds {
                can_up: ta.scroll_offset > 0,
                can_down: ta.scroll_offset < max_offset,
                can_left: !ta.wrap && ta.h_scroll_offset > 0,
                can_right: !ta.wrap && ta.h_scroll_offset < max_h,
                remaps_v_to_h: false,
                no_shift_remap: false,
            })
        }
        #[cfg(feature = "terminal")]
        NodeKind::Terminal(term)
            if term.scroll_wheel
                && term.screen.is_some()
                && term.total_scrollback_rows > 0
                && term.viewport_rows > 0 =>
        {
            Some(ScrollBounds {
                can_up: term.scrollback_offset < term.total_scrollback_rows,
                can_down: term.scrollback_offset > 0,
                can_left: false,
                can_right: false,
                remaps_v_to_h: false,
                no_shift_remap: true,
            })
        }
        _ => None,
    }
}

/// Find the innermost scroll-view widget (`ScrollView`, `List`, `DocumentView`, `TextArea`, or
/// live `Terminal`) at or above `hit` that can accept pixel scrolling.
fn resolve_pixel_scroll_target(
    tree: &NodeTree,
    hit: NodeId,
    fx: f32,
    fy: f32,
    shift: bool,
) -> Option<(NodeId, f32, f32)> {
    let target = tree.scrolled_node(hit);
    let horizontal_track = matches!(&tree.node(hit).kind,
        NodeKind::Scrollbar(bar) if bar.axis == crate::core::node::ScrollbarAxis::Horizontal);
    let mut cur = Some(target);
    while let Some(id) = cur {
        if !tree.is_valid(id) {
            break;
        }
        #[cfg(feature = "terminal")]
        if let NodeKind::Terminal(term) = &tree.node(id).kind
            && !shift
            && term.on_mouse_forward.is_some()
            && (term.input_mouse_mode().mode.allows(MouseKind::ScrollUp)
                || term.input_mouse_mode().mode.allows(MouseKind::ScrollDown))
        {
            return None;
        }
        if let Some(bounds) = scroll_bounds_for_node(tree, id) {
            let (raw_x, raw_y) = if (shift && !bounds.no_shift_remap)
                || bounds.remaps_v_to_h
                || (horizontal_track && id == target)
            {
                (if fx != 0.0 { fx } else { fy }, 0.0)
            } else {
                (fx, fy)
            };
            let clamped_x = if (raw_x > 0.0 && bounds.can_left) || (raw_x < 0.0 && bounds.can_right)
            {
                raw_x
            } else {
                0.0
            };
            let clamped_y = if (raw_y > 0.0 && bounds.can_up) || (raw_y < 0.0 && bounds.can_down) {
                raw_y
            } else {
                0.0
            };
            if clamped_x != 0.0 || clamped_y != 0.0 {
                return Some((id, clamped_x, clamped_y));
            }
        }
        cur = tree.node(id).parent;
    }
    None
}

impl<C: Component> AppRunner<C> {
    /// Forget what is left of scrolling.
    pub(super) fn forget_scroll(&mut self, dirty: &mut DirtyTracker) {
        self.scroll_left = ScrollLeft::default();
        if self.pixel_scroll.active.is_some() {
            self.clear_pixel_scroll_overscan(dirty);
            self.pixel_scroll = PixelScrollState::default();
            dirty.mark_paint();
        }
    }

    pub(crate) fn active_pixel_scroll(&self) -> Option<ActivePixelScroll> {
        self.pixel_scroll.active()
    }

    fn clear_pixel_scroll_overscan(&mut self, dirty: &mut DirtyTracker) {
        if let Some(active) = self.pixel_scroll.active
            && self.core.tree.is_valid(active.node)
            && let NodeKind::ScrollView(sv) = &mut self.core.tree.node_mut(active.node).kind
            && sv.pixel_scroll_overscan
        {
            sv.pixel_scroll_overscan = false;
            dirty.mark_full();
        }
    }

    fn set_scroll_view_overscan(&mut self, node: NodeId, dirty: &mut DirtyTracker) {
        if self.core.tree.is_valid(node)
            && let NodeKind::ScrollView(sv) = &mut self.core.tree.node_mut(node).kind
            && !sv.pixel_scroll_overscan
        {
            sv.pixel_scroll_overscan = true;
            dirty.mark_full();
        }
    }

    /// Scroll, together with the scrolling queued behind it that carries on from it. Returns whether
    /// that is all it was.
    pub(super) fn handle_scroll<S: EventSource>(
        &mut self,
        mut scroll: HostScroll,
        input: &mut InputQueue<S>,
        dirty: &mut DirtyTracker,
    ) -> Result<bool> {
        let mut pointer = HostPointer::new(HostPointerKind::ScrollDown, scroll.column, scroll.row);
        pointer.modifiers = scroll.modifiers;
        let mouse = match self.convert_pointer(pointer) {
            CoalescedPointer::Inside(mouse) => mouse,
            CoalescedPointer::OutsideViewport => {
                self.apply_pointer_leave(dirty);
                return Ok(false);
            }
            CoalescedPointer::BoundWheel(..) | CoalescedPointer::Ignored => return Ok(false),
        };
        if self.pick_mouse(mouse) {
            return Ok(false);
        }
        if !self.take_bound_scroll(&mut scroll, mouse, dirty) {
            self.forget_scroll(dirty);
            self.sync_pointer_modifiers(dirty);
            return Ok(false);
        }
        // Preserve both axes and every OS momentum sample before either host
        // quantizes it. Honour the terminal's ordinary modifier/selection rules.
        #[cfg(all(feature = "terminal", feature = "native-pane"))]
        {
            let (x, y) = self.to_content_coords(mouse.x, mouse.y);
            if let Some(plan) = super::events::terminal_mouse_forward_plan(
                &self.core.tree,
                MouseEvent { x, y, ..mouse },
                scroll.sub_cell,
            ) && let Some(route) = &plan.native
            {
                let mut local = scroll;
                (local.column, local.row) = plan.event.cell;
                if route.send(crate::host::HostEvent::Scroll(local)) {
                    self.forget_scroll(dirty);
                    self.discrete_scroll_left.clear();
                    self.mouse.last_mouse.set(Some((x, y)));
                    self.mouse.last_pointer_mods = scroll.modifiers;
                    if self.focus_for_node(plan.hit) {
                        dirty.mark_layout();
                    }
                    self.sync_pointer_modifiers(dirty);
                    return Ok(true);
                }
            }
        }
        let mut raw_x = 0.0_f64;
        let mut raw_y = 0.0_f64;
        let (dx0, dy0) = self.scroll_delta_cells(scroll.delta);
        raw_x += dx0;
        raw_y += dy0;
        let (mut x, mut y) = self.add_scroll(&scroll, mouse);
        let mut last = scroll;
        while let Some(mut next) = input.next_scroll(&last)? {
            self.take_bound_scroll(&mut next, mouse, dirty);
            let (dx, dy) = self.scroll_delta_cells(next.delta);
            raw_x += dx;
            raw_y += dy;
            let (more_x, more_y) = self.add_scroll(&next, mouse);
            x = x.saturating_add(more_x);
            y = y.saturating_add(more_y);
            last = next;
        }
        self.mouse.sub_cell.set(last.sub_cell);
        let mouse = MouseEvent {
            mods: last.modifiers,
            ..mouse
        };
        let by_pixels = matches!(last.delta, ScrollDelta::Pixels { .. });
        if by_pixels {
            self.discrete_scroll_left.clear();
        }
        let y_handled = self.scroll_by(mouse, y, by_pixels, false, dirty);
        let x_handled = self.scroll_by(mouse, x, by_pixels, true, dirty);
        #[cfg(feature = "terminal")]
        if x == 0 && y == 0 {
            let (cx, cy) = self.to_content_coords(mouse.x, mouse.y);
            self.mouse.last_mouse.set(Some((cx, cy)));
            self.mouse.last_pointer_mods = last.modifiers;
            if self.revalidate_terminal_link_hover() {
                dirty.mark_paint();
            }
        }
        if by_pixels && self.max_surfaces > 1 && self.core.tree.motion.full() {
            self.update_pixel_scroll(mouse, last.modifiers, dirty);
        } else if self.pixel_scroll.active.is_some() {
            self.clear_pixel_scroll_overscan(dirty);
            self.pixel_scroll = PixelScrollState::default();
            dirty.mark_paint();
        }
        self.dispatch_unhandled_scroll(
            mouse,
            raw_x as f32,
            raw_y as f32,
            x_handled,
            y_handled,
            by_pixels,
            dirty,
        );
        self.sync_pointer_modifiers(dirty);
        Ok(true)
    }

    fn update_pixel_scroll(
        &mut self,
        mouse: MouseEvent,
        modifiers: KeyMods,
        dirty: &mut DirtyTracker,
    ) {
        let cell = self.core.ctx.env().host_cell.get().unwrap_or(PixelSize {
            width: 8,
            height: 16,
        });
        let cw = f32::from(u16::try_from(cell.width.max(1)).unwrap_or(8));
        let ch = f32::from(u16::try_from(cell.height.max(1)).unwrap_or(16));
        let target = self.scroll_left.of.and_then(|of| of.node).and_then(|hit| {
            resolve_pixel_scroll_target(
                &self.core.tree,
                hit,
                self.scroll_left.x as f32,
                self.scroll_left.y as f32,
                modifiers.shift,
            )
        });
        let next = target.and_then(|(node, ox, oy)| {
            let px_x = (ox * cw).round() as i32;
            let px_y = (oy * ch).round() as i32;
            (px_x != 0 || px_y != 0).then_some(ActivePixelScroll {
                node,
                offset_x: ox,
                offset_y: oy,
            })
        });
        let prev = self.pixel_scroll.active;
        if let Some(active) = next {
            if prev.is_some_and(|p| p.node != active.node) {
                self.clear_pixel_scroll_overscan(dirty);
            }
            self.set_scroll_view_overscan(active.node, dirty);
            let now = self.clock_now();
            self.pixel_scroll = PixelScrollState {
                active: Some(active),
                pointer: Some(mouse),
                last_input: Some(now),
                last_tick: Some(now),
                settle: None,
            };
            if prev != Some(active) {
                if prev.is_some_and(|p| p.node == active.node) {
                    dirty.mark_surface_motion();
                } else {
                    dirty.mark_paint();
                }
            }
        } else if prev.is_some() {
            self.clear_pixel_scroll_overscan(dirty);
            self.pixel_scroll = PixelScrollState::default();
            dirty.mark_paint();
        }
    }

    pub(super) fn pixel_scroll_deadline(&self) -> Option<Instant> {
        self.pixel_scroll.active?;
        if self.pixel_scroll.settle.is_some() {
            self.pixel_scroll
                .last_tick?
                .checked_add(self.frame_interval)
        } else {
            self.pixel_scroll
                .last_input?
                .checked_add(PIXEL_SCROLL_SETTLE_DELAY)
        }
    }

    pub(super) fn tick_pixel_scroll(&mut self, dirty: &mut DirtyTracker) {
        let Some(active) = self.pixel_scroll.active else {
            return;
        };
        if !self.core.tree.is_valid(active.node) {
            self.pixel_scroll = PixelScrollState::default();
            dirty.mark_paint();
            return;
        }
        let now = self.clock_now();
        if self.pixel_scroll.settle.is_none() {
            let Some(last_input) = self.pixel_scroll.last_input else {
                return;
            };
            let Some(settle_start) = last_input.checked_add(PIXEL_SCROLL_SETTLE_DELAY) else {
                return;
            };
            if now < settle_start {
                return;
            }
            let bounds = scroll_bounds_for_node(&self.core.tree, active.node).unwrap_or_default();
            let target_x = if active.offset_x.abs() >= 0.5
                && ((active.offset_x < 0.0 && bounds.can_right)
                    || (active.offset_x > 0.0 && bounds.can_left))
            {
                active.offset_x.signum()
            } else {
                0.0
            };
            let target_y = if active.offset_y.abs() >= 0.5
                && ((active.offset_y < 0.0 && bounds.can_down)
                    || (active.offset_y > 0.0 && bounds.can_up))
            {
                active.offset_y.signum()
            } else {
                0.0
            };
            self.pixel_scroll.settle = Some(PixelScrollSettle {
                start_x: active.offset_x,
                start_y: active.offset_y,
                target_x,
                target_y,
                started: settle_start,
                duration: PIXEL_SCROLL_SETTLE_DURATION,
            });
            self.pixel_scroll.last_tick = Some(settle_start);
        }

        let Some(settle) = self.pixel_scroll.settle else {
            return;
        };
        let elapsed = now.saturating_duration_since(settle.started);
        if elapsed < settle.duration
            && self
                .pixel_scroll
                .last_tick
                .is_some_and(|last| now.saturating_duration_since(last) < self.frame_interval)
        {
            return;
        }
        let t = (elapsed.as_secs_f32() / settle.duration.as_secs_f32()).clamp(0.0, 1.0);
        if t >= 1.0 {
            let mouse = self.pixel_scroll.pointer;
            self.clear_pixel_scroll_overscan(dirty);
            self.pixel_scroll = PixelScrollState::default();
            self.scroll_left = ScrollLeft::default();
            if let Some(mouse) = mouse {
                let step_y = settle.target_y as i32;
                let step_x = settle.target_x as i32;
                self.scroll_by(mouse, step_y, true, false, dirty);
                self.scroll_by(mouse, step_x, true, true, dirty);
            }
            dirty.mark_paint();
        } else {
            let eased = 1.0 - (1.0 - t) * (1.0 - t);
            let next_x = settle.start_x + (settle.target_x - settle.start_x) * eased;
            let next_y = settle.start_y + (settle.target_y - settle.start_y) * eased;
            self.pixel_scroll.active = Some(ActivePixelScroll {
                node: active.node,
                offset_x: next_x,
                offset_y: next_y,
            });
            self.pixel_scroll.last_tick = Some(now);
            dirty.mark_surface_motion();
        }
    }

    fn add_scroll(&mut self, scroll: &HostScroll, mouse: MouseEvent) -> (i32, i32) {
        let (x, y) = self.to_content_coords(mouse.x, mouse.y);
        let tree = &self.core.tree;
        let node = tree
            .wheel_test(x as i16, y as i16)
            .map(|id| tree.scrolled_node(id))
            .or_else(|| tree.hit_test(x as i16, y as i16));
        let of = |by_pixels| Scrolled {
            node,
            modifiers: scroll.modifiers,
            by_pixels,
        };
        match scroll.delta {
            ScrollDelta::Notches { x, y } => self.scroll_left.add(of(false), x, y, false),
            ScrollDelta::Pixels { x, y } => {
                let key = of(true);
                let same_active_pixel_scroll = self.max_surfaces > 1
                    && self.pixel_scroll.active.is_some()
                    && self.scroll_left.of == Some(key);
                if same_active_pixel_scroll
                    && self.pixel_scroll.settle.is_some()
                    && let Some(active) = self.pixel_scroll.active
                {
                    let remapped = scroll_bounds_for_node(&self.core.tree, active.node)
                        .is_some_and(|bounds| {
                            (scroll.modifiers.shift && !bounds.no_shift_remap)
                                || bounds.remaps_v_to_h
                        });
                    if remapped && self.scroll_left.x == 0.0 {
                        self.scroll_left.y = f64::from(active.offset_x);
                    } else {
                        self.scroll_left.x = f64::from(active.offset_x);
                        self.scroll_left.y = f64::from(active.offset_y);
                    }
                    self.pixel_scroll.settle = None;
                }
                let cell = self.core.ctx.env().host_cell.get().unwrap_or(PixelSize {
                    width: 8,
                    height: 16,
                });
                let precision = f64::from(self.core.ctx.env().scroll_multiplier.get().precision);
                self.scroll_left.add(
                    key,
                    (x * precision) / f64::from(cell.width.max(1)),
                    (y * precision) / f64::from(cell.height.max(1)),
                    same_active_pixel_scroll,
                )
            }
        }
    }

    fn scroll_delta_cells(&self, delta: ScrollDelta) -> (f64, f64) {
        match delta {
            ScrollDelta::Notches { x, y } => (
                if x.is_finite() { x } else { 0.0 },
                if y.is_finite() { y } else { 0.0 },
            ),
            ScrollDelta::Pixels { x, y } => {
                let cell = self.core.ctx.env().host_cell.get().unwrap_or(PixelSize {
                    width: 8,
                    height: 16,
                });
                let precision = f64::from(self.core.ctx.env().scroll_multiplier.get().precision);
                (
                    if x.is_finite() {
                        (x * precision) / f64::from(cell.width.max(1))
                    } else {
                        0.0
                    },
                    if y.is_finite() {
                        (y * precision) / f64::from(cell.height.max(1))
                    } else {
                        0.0
                    },
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch_unhandled_scroll(
        &mut self,
        mouse: MouseEvent,
        raw_x: f32,
        raw_y: f32,
        x_handled: bool,
        y_handled: bool,
        by_pixels: bool,
        dirty: &mut DirtyTracker,
    ) {
        let (cx, cy) = self.to_content_coords(mouse.x, mouse.y);
        #[cfg(feature = "terminal")]
        {
            let adjusted = MouseEvent {
                x: cx,
                y: cy,
                ..mouse
            };
            if crate::app::runner::events::terminal_mouse_forward_plan(
                &self.core.tree,
                adjusted,
                None,
            )
            .is_some()
            {
                return;
            }
        }
        let bounds = self
            .scroll_left
            .of
            .and_then(|of| of.node)
            .and_then(|id| scroll_bounds_for_node(&self.core.tree, id));
        let active_ps = self.pixel_scroll.active;
        let x_taken = x_handled
            || active_ps.is_some_and(|ps| ps.offset_x.abs() > 1e-6)
            || bounds.is_some_and(|b| b.can_left || b.can_right || b.remaps_v_to_h);
        let y_taken = y_handled
            || active_ps.is_some_and(|ps| ps.offset_y.abs() > 1e-6)
            || bounds.is_some_and(|b| b.can_up || b.can_down);
        let delta_x = if !x_taken && raw_x.abs() > 1e-6 {
            raw_x
        } else {
            0.0
        };
        let delta_y = if !y_taken && raw_y.abs() > 1e-6 {
            raw_y
        } else {
            0.0
        };
        if delta_x == 0.0 && delta_y == 0.0 {
            return;
        }
        let level = self
            .core
            .on_unhandled_scroll(crate::core::event::UnhandledScrollEvent {
                x: cx,
                y: cy,
                delta_x,
                delta_y,
                by_pixels,
                mods: mouse.mods,
            });
        self.apply_root_update(dirty, level);
    }

    /// Scroll by `steps`, positive towards the start. Returns whether a widget consumed the scroll.
    fn scroll_by(
        &mut self,
        mouse: MouseEvent,
        steps: i32,
        lines: bool,
        horizontal: bool,
        dirty: &mut DirtyTracker,
    ) -> bool {
        if steps == 0 {
            return false;
        }
        let kind = if steps > 0 {
            MouseKind::ScrollUp
        } else {
            MouseKind::ScrollDown
        };
        let wheel = Wheel {
            steps: u16::try_from(steps.unsigned_abs()).unwrap_or(u16::MAX),
            lines,
            horizontal,
        };
        self.scroll_wheel(MouseEvent { kind, ..mouse }, wheel, dirty)
    }
}
