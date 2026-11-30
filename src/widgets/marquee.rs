//! Paint-time scrolling for single-line labels.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use crate::style::Span;
use crate::utils::spans::{slice_columns, take_prefix_spans, truncate_spans_start};

pub(crate) const INTERVAL: Duration = Duration::from_millis(90);
const START_PAUSE_STEPS: u128 = 5;
const END_PAUSE_STEPS: u128 = 8;

#[derive(Clone)]
pub(crate) struct MarqueeClock<K> {
    active: RefCell<Option<(K, Duration)>>,
    painted: Cell<bool>,
}

#[derive(Clone, Copy)]
pub(crate) enum FullPaint {
    Begin,
    Finish,
}

impl<K> Default for MarqueeClock<K> {
    fn default() -> Self {
        Self {
            active: RefCell::new(None),
            painted: Cell::new(false),
        }
    }
}

impl<K> MarqueeClock<K> {
    pub(crate) fn is_active(&self) -> bool {
        self.active.borrow().is_some()
    }

    pub(crate) fn full_paint(&self, phase: FullPaint) {
        match phase {
            FullPaint::Begin => self.painted.set(false),
            FullPaint::Finish if !self.painted.get() => *self.active.borrow_mut() = None,
            FullPaint::Finish => {}
        }
    }
}

impl<K: PartialEq> MarqueeClock<K> {
    /// A new target starts from the head; an absent target stops the paint ticker.
    pub(crate) fn offset(&self, target: Option<K>, overflow: usize) -> usize {
        let mut active = self.active.borrow_mut();
        let Some(target) = target else {
            *active = None;
            return 0;
        };
        self.painted.set(true);
        let now = crate::animation::registry::render_elapsed();
        let started = match active.as_ref() {
            Some((previous, started)) if *previous == target => *started,
            _ => {
                *active = Some((target, now));
                now
            }
        };
        let step = now.saturating_sub(started).as_millis() / INTERVAL.as_millis();
        let overflow = overflow as u128;
        let cycle = START_PAUSE_STEPS + overflow + END_PAUSE_STEPS;
        (step % cycle)
            .saturating_sub(START_PAUSE_STEPS)
            .min(overflow) as usize
    }
}

/// Clip on grapheme boundaries when a window edge falls inside a wide glyph.
pub(crate) fn window(spans: &[Span], offset: usize, width: usize, full_width: usize) -> Vec<Span> {
    if offset + width == full_width {
        return truncate_spans_start(spans, width);
    }
    take_prefix_spans(&slice_columns(spans, offset, offset + width), width).0
}
