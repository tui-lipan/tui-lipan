//! Scrolling by less or more than a notch, added up until it comes to one.

use super::input_queue::{EventSource, InputQueue};
use super::pointer_burst::CoalescedPointer;
use super::{AppRunner, DirtyTracker};
use crate::Result;
use crate::app::input::mouse::Wheel;
use crate::core::component::Component;
use crate::core::event::{MouseEvent, MouseKind};
use crate::core::node::NodeId;
use crate::host::{
    HostModifiers, HostPointer, HostPointerKind, HostScroll, PixelSize, ScrollDelta,
};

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
    modifiers: HostModifiers,
    by_pixels: bool,
}

impl ScrollLeft {
    /// Add `x` and `y` steps and take the whole ones.
    fn add(&mut self, of: Scrolled, x: f64, y: f64) -> (i32, i32) {
        if self.of != Some(of) {
            *self = Self {
                of: Some(of),
                ..Self::default()
            };
        }
        (add(&mut self.x, x), add(&mut self.y, y))
    }
}

fn add(left: &mut f64, steps: f64) -> i32 {
    if !steps.is_finite() {
        return 0;
    }
    if *left * steps < 0.0 {
        *left = 0.0;
    }
    let sum = *left + steps;
    *left = sum.fract();
    sum as i32
}

impl<C: Component> AppRunner<C> {
    /// Forget what is left of scrolling.
    pub(super) fn forget_scroll(&mut self) {
        self.scroll_left = ScrollLeft::default();
    }

    /// Scroll, together with the scrolling queued behind it that carries on from it. Returns whether
    /// that is all it was.
    pub(super) fn handle_scroll<S: EventSource>(
        &mut self,
        scroll: HostScroll,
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
            CoalescedPointer::Ignored => return Ok(false),
        };
        let (mut x, mut y) = self.add_scroll(&scroll, mouse);
        let mut last = scroll;
        while let Some(next) = input.next_scroll(&last)? {
            let (more_x, more_y) = self.add_scroll(&next, mouse);
            x = x.saturating_add(more_x);
            y = y.saturating_add(more_y);
            last = next;
        }
        self.mouse.sub_cell.set(last.sub_cell);
        let by_pixels = matches!(last.delta, ScrollDelta::Pixels { .. });
        self.scroll_by(mouse, y, by_pixels, false, dirty);
        self.scroll_by(mouse, x, by_pixels, true, dirty);
        self.sync_pointer_modifiers(dirty);
        Ok(true)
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
            ScrollDelta::Notches { x, y } => self.scroll_left.add(of(false), x, y),
            ScrollDelta::Pixels { x, y } => {
                let cell = self.core.ctx.env().host_cell.get().unwrap_or(PixelSize {
                    width: 8,
                    height: 16,
                });
                self.scroll_left.add(
                    of(true),
                    x / f64::from(cell.width.max(1)),
                    y / f64::from(cell.height.max(1)),
                )
            }
        }
    }

    /// Scroll by `steps`, positive towards the start.
    fn scroll_by(
        &mut self,
        mouse: MouseEvent,
        steps: i32,
        lines: bool,
        horizontal: bool,
        dirty: &mut DirtyTracker,
    ) {
        if steps == 0 {
            return;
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
        self.scroll_wheel(MouseEvent { kind, ..mouse }, wheel, dirty);
    }
}
