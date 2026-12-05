//! Paint-time scrolling for single-line labels.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use crate::style::Span;
use crate::utils::spans::{slice_columns, take_prefix_spans, truncate_spans_start};

pub(crate) const INTERVAL: Duration = Duration::from_millis(90);
/// Paint frequently enough for the edge fades to transition between character steps.
pub(crate) const FADE_INTERVAL: Duration = Duration::from_millis(30);
const FADE_DURATION: Duration = Duration::from_millis(180);
const START_PAUSE_STEPS: u128 = 5;
const END_PAUSE_STEPS: u128 = 8;
const SEPARATOR: &str = " · ";
const SEPARATOR_WIDTH: usize = 3;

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
    pub(crate) fn offset(&self, target: Option<K>, overflow: usize, width: usize) -> usize {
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
        let period = overflow + width as u128 + SEPARATOR_WIDTH as u128;
        let cycle = START_PAUSE_STEPS + period + END_PAUSE_STEPS;
        let phase = step % cycle;
        let moving = phase.saturating_sub(START_PAUSE_STEPS);
        if moving <= overflow {
            moving as usize
        } else {
            moving.saturating_sub(END_PAUSE_STEPS).max(overflow) as usize
        }
    }

    /// Edge opacity follows the scroll phase, independently of whole-cell movement.
    pub(crate) fn edge_fades(&self, overflow: usize, width: usize, offset: usize) -> (f32, f32) {
        if offset == 0 || overflow == 0 {
            return (0.0, 1.0);
        }
        let active = self.active.borrow();
        let Some((_, started)) = active.as_ref() else {
            return (0.0, 1.0);
        };
        let elapsed = crate::animation::registry::render_elapsed().saturating_sub(*started);
        let period = overflow + width + SEPARATOR_WIDTH;
        let cycle = INTERVAL.mul_f64((START_PAUSE_STEPS + period as u128 + END_PAUSE_STEPS) as f64);
        let phase = elapsed.as_secs_f64() % cycle.as_secs_f64();
        let first = INTERVAL.as_secs_f64() * (START_PAUSE_STEPS + 1) as f64;
        let end = INTERVAL.as_secs_f64() * (START_PAUSE_STEPS + overflow as u128) as f64;
        let duration = FADE_DURATION.as_secs_f64();
        let wrap_start = end + INTERVAL.as_secs_f64() * END_PAUSE_STEPS as f64;
        let wrap_end =
            INTERVAL.as_secs_f64() * (START_PAUSE_STEPS + period as u128 + END_PAUSE_STEPS) as f64;
        let (left, right) = if phase < wrap_start {
            ((phase - first) / duration, (end - phase) / duration)
        } else {
            (
                (wrap_end - phase) / duration,
                (phase - wrap_start) / duration,
            )
        };
        let left = left.clamp(0.0, 1.0) as f32;
        let right = right.clamp(0.0, 1.0) as f32;
        (left, right)
    }
}

/// Clip on grapheme boundaries when a window edge falls inside a wide glyph.
pub(crate) fn window(spans: &[Span], offset: usize, width: usize, full_width: usize) -> Vec<Span> {
    // At the end pause, prefer the complete tail if the left edge bisects a wide glyph.
    if offset + width == full_width {
        return truncate_spans_start(spans, width);
    }
    let mut cycle = Vec::with_capacity(spans.len() * 2 + 1);
    cycle.extend_from_slice(spans);
    cycle.push(Span::new(SEPARATOR));
    cycle.extend_from_slice(spans);
    let start = offset % (full_width + SEPARATOR_WIDTH);
    take_prefix_spans(&slice_columns(&cycle, start, start + width), width).0
}

#[cfg(test)]
mod tests {
    use super::window;
    use crate::style::{Color, Span, Style};
    use crate::utils::spans::{line_text, spans_width};

    #[test]
    fn window_loops_forward_through_separator() {
        let spans = [Span::new("abcdefgh")];
        assert_eq!(line_text(&window(&spans, 4, 4, 8)), "efgh");
        assert_eq!(line_text(&window(&spans, 5, 4, 8)), "fgh ");
        assert_eq!(line_text(&window(&spans, 7, 4, 8)), "h · ");
        assert_eq!(line_text(&window(&spans, 8, 4, 8)), " · a");
        assert_eq!(line_text(&window(&spans, 10, 4, 8)), " abc");
        assert_eq!(line_text(&window(&spans, 11, 4, 8)), "abcd");
    }

    #[test]
    fn window_preserves_styles_and_wide_grapheme_boundaries() {
        let spans = [
            Span::new("ab").style(Style::new().fg(Color::Red)),
            Span::new("界c").style(Style::new().fg(Color::Blue)),
        ];
        let wrapped = window(&spans, 4, 4, 5);
        assert_eq!(line_text(&wrapped), "c · ");
        assert_eq!(wrapped[0].style.fg, spans[1].style.fg);
        for offset in 0..8 {
            assert!(spans_width(&window(&spans, offset, 4, 5)) <= 4);
        }
    }
}
