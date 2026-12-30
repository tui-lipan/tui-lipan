//! Shared fitting, movement state and overflow metadata for single-line labels.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::time::Duration;

use crate::style::{EdgeFade, LabelOverflow, Span, VisualEffect};
use crate::utils::spans::{
    display_width, slice_columns, spans_width, truncate_spans, truncate_spans_start,
};

use super::marquee::{MarqueePhase, Motion};
use super::{Marquee, Overflow};

/// How a widget presents a single-line label within its allotted columns.
///
/// Overflow selects what is shown at rest, marquee controls movement, and
/// an overflow effect post-processes the resulting cells.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LabelPresentation {
    pub(crate) overflow: Overflow,
    pub(crate) marquee: Marquee,
    pub(crate) effect: Option<Arc<VisualEffect>>,
    pub(crate) preserve_cells: bool,
    transition: Duration,
}

impl Default for LabelPresentation {
    fn default() -> Self {
        Self {
            overflow: Overflow::Auto,
            marquee: Marquee::disabled(),
            effect: None,
            preserve_cells: false,
            transition: Duration::ZERO,
        }
    }
}

impl LabelPresentation {
    /// Start with automatic overflow and no motion or effects.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set how the widget fits the label at rest.
    pub fn overflow(mut self, overflow: Overflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Set the marquee configuration. Booleans select the default motion or disable it.
    pub fn marquee(mut self, marquee: impl Into<Marquee>) -> Self {
        self.marquee = marquee.into();
        self
    }

    /// Apply a visual effect when the label's own bounds hide content.
    ///
    /// Custom cell effects receive [`LabelOverflow`] in their effect contexts.
    pub fn overflow_effect(mut self, effect: impl Into<VisualEffect>) -> Self {
        self.effect = Some(Arc::new(effect.into()));
        self
    }

    /// Fade in edge amounts over this duration when the marquee clips an edge.
    ///
    /// Effects can read the interpolated amounts from [`LabelOverflow`]. The default is
    /// immediate. An edge clears as soon as it stops clipping the title.
    /// Hover entry starts with the current edge amounts, and leaving restores the label at rest.
    pub fn overflow_transition(mut self, duration: Duration) -> Self {
        self.transition = duration;
        self
    }

    /// Clip and fade overflowing edges, with a 180 ms transition during marquee motion.
    pub fn fade_overflow(self, width: u16) -> Self {
        self.overflow(Overflow::Clip)
            .overflow_effect(EdgeFade::new().width(width))
            .overflow_transition(Duration::from_millis(180))
    }

    pub(crate) fn marquee_active(&self, hovered: bool) -> bool {
        self.marquee.enabled() && (!self.marquee.on_hover() || hovered)
    }

    pub(crate) fn tracks_animation(&self) -> bool {
        self.marquee.enabled()
            || self
                .effect
                .as_deref()
                .is_some_and(VisualEffect::is_animated)
    }

    pub(crate) fn same_motion(&self, other: &Self) -> bool {
        self.marquee == other.marquee && self.overflow == other.overflow
    }

    /// Resolve a motion position without fitting spans or recording a paint.
    pub(crate) fn position<K: PartialEq>(
        &self,
        spec: &LabelSpec<'_>,
        clock: &LabelClock<K>,
        target: &K,
        active: bool,
    ) -> LabelPosition {
        let hidden = spec.full_width.saturating_sub(spec.width);
        if hidden == 0
            || spec.width == 0
            || !active
            || !crate::animation::registry::render_motion().full()
        {
            return LabelPosition::REST;
        }
        let elapsed = clock.elapsed(target);
        let wrap = spec.width
            + self
                .marquee
                .loop_separator()
                .map_or(0, |span| display_width(&span.content));
        LabelPosition {
            motion: Some(self.marquee.sample(elapsed, hidden, wrap)),
        }
    }
}

pub(crate) struct LabelSpec<'a> {
    pub spans: &'a [Span],
    pub width: usize,
    pub full_width: usize,
    pub overflow: Overflow,
}

impl<'a> LabelSpec<'a> {
    pub(crate) fn new(spans: &'a [Span], width: usize, overflow: Overflow) -> Self {
        Self {
            spans,
            width,
            full_width: spans_width(spans),
            overflow,
        }
    }

    pub(crate) fn window(
        &self,
        presentation: &LabelPresentation,
        position: &LabelPosition,
    ) -> LabelWindow {
        let hidden = self.full_width.saturating_sub(self.width);
        let (spans, hidden_start, hidden_end) = match position.motion {
            Some(Motion {
                offset,
                phase: MarqueePhase::Scrolling,
                ..
            }) => return self.scrolled(offset, presentation.marquee.loop_separator()),
            _ if self.overflow == Overflow::ClipStart && position.motion.is_none() => {
                let mut spans = truncate_spans_start(self.spans, self.width);
                let padding = self.width.saturating_sub(spans_width(&spans));
                if padding > 0 {
                    spans.insert(0, Span::new(" ".repeat(padding)));
                }
                (spans, hidden, 0)
            }
            _ if matches!(self.overflow, Overflow::Clip | Overflow::ClipStart) => {
                (clipped_columns(self.spans, 0, self.width), 0, hidden)
            }
            _ => (truncate_spans(self.spans, self.width), 0, hidden),
        };
        LabelWindow {
            spans,
            overflow: LabelOverflow::new(hidden_start, hidden_end),
        }
    }

    fn scrolled(&self, start: usize, separator: Option<&Span>) -> LabelWindow {
        let end = start.saturating_add(self.width);
        let mut spans = if end == self.full_width {
            truncate_spans_start(self.spans, self.width)
        } else {
            clipped_columns(self.spans, start, end.min(self.full_width))
        };
        let Some(separator) = separator.filter(|_| end > self.full_width) else {
            return LabelWindow {
                spans,
                overflow: LabelOverflow::new(start, self.full_width.saturating_sub(end)),
            };
        };

        // Each edge belongs to the title copy it cuts. The separator is complete
        // content of its own, so neither copy's fade should cross into it.
        let tail_cols = spans_width(&spans);
        let separator_end = self.full_width + display_width(&separator.content);
        spans.extend(clipped_columns(
            std::slice::from_ref(separator),
            start.saturating_sub(self.full_width),
            end.min(separator_end).saturating_sub(self.full_width),
        ));
        let head_start = spans_width(&spans);
        let head_budget = end.saturating_sub(separator_end);
        let head = clipped_columns(self.spans, 0, head_budget);
        let hidden_end = if spans_width(&head) > 0 {
            self.full_width.saturating_sub(head_budget)
        } else {
            0
        };
        spans.extend(head);

        let hidden_start = if tail_cols > 0 { start } else { 0 };
        let mut overflow = LabelOverflow::new(hidden_start, hidden_end);
        overflow.edge_columns = [
            tail_cols.min(u16::MAX as usize) as u16,
            self.width.saturating_sub(head_start).min(u16::MAX as usize) as u16,
        ];
        LabelWindow { spans, overflow }
    }
}

fn clipped_columns(spans: &[Span], start: usize, end: usize) -> Vec<Span> {
    let width = end.saturating_sub(start);
    let slice = slice_columns(spans, start, end);
    if spans_width(&slice) <= width {
        slice
    } else {
        crate::utils::spans::take_prefix_spans(&slice, width).0
    }
}

pub(crate) struct LabelPosition {
    motion: Option<Motion>,
}

impl LabelPosition {
    pub(crate) const REST: Self = Self { motion: None };

    pub(crate) fn uses_window(&self, overflow: Overflow) -> bool {
        self.motion.as_ref().is_some_and(|motion| {
            motion.phase == MarqueePhase::Scrolling || overflow == Overflow::ClipStart
        })
    }
}

pub(crate) struct LabelWindow {
    pub spans: Vec<Span>,
    pub overflow: LabelOverflow,
}

impl LabelWindow {
    pub(crate) fn overflow_effect<'a>(
        &self,
        presentation: &'a LabelPresentation,
    ) -> Option<&'a VisualEffect> {
        if self.overflow.hidden_start == 0
            && self.overflow.hidden_end == 0
            && self.overflow.start_amount == 0.0
            && self.overflow.end_amount == 0.0
        {
            return None;
        }
        presentation.effect.as_deref()
    }
}

#[derive(Clone)]
pub(crate) struct LabelClock<K> {
    active: RefCell<Option<Box<ActiveLabel<K>>>>,
    interval: Cell<Option<Duration>>,
    painted: Cell<bool>,
}

#[derive(Clone)]
struct ActiveLabel<K> {
    target: K,
    started: Duration,
    edges: [EdgeTransition; 2],
}

#[derive(Clone, Copy)]
struct EdgeTransition {
    start: Duration,
    from: f32,
    to: f32,
}

impl EdgeTransition {
    fn settled(amount: f32) -> Self {
        Self {
            start: Duration::ZERO,
            from: amount,
            to: amount,
        }
    }

    fn sample(self, now: Duration, transition: Duration) -> (f32, bool) {
        let elapsed = now.saturating_sub(self.start);
        if elapsed >= transition || self.from == self.to {
            return (self.to, false);
        }
        let progress = (elapsed.as_secs_f64() / transition.as_secs_f64()) as f32;
        (self.from + (self.to - self.from) * progress, true)
    }

    fn update(&mut self, to: f32, now: Duration, duration: Duration) -> (f32, bool) {
        if to != self.to {
            *self = Self {
                from: self.sample(now, duration).0,
                to,
                start: now,
            };
        }
        self.sample(now, duration)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FullPaint {
    Begin,
    Finish,
}

impl<K> Default for LabelClock<K> {
    fn default() -> Self {
        Self {
            active: RefCell::new(None),
            interval: Cell::new(None),
            painted: Cell::new(false),
        }
    }
}

impl<K> LabelClock<K> {
    pub(crate) fn interval(&self) -> Option<Duration> {
        self.interval.get()
    }

    pub(crate) fn clear(&self) {
        self.active.borrow_mut().take();
        self.interval.set(None);
    }

    pub(crate) fn full_paint(&self, phase: FullPaint) {
        match phase {
            FullPaint::Begin => self.painted.set(false),
            FullPaint::Finish if !self.painted.get() => self.clear(),
            FullPaint::Finish => {}
        }
    }

    pub(crate) fn has_state(&self) -> bool {
        self.interval.get().is_some() || self.active.borrow().is_some()
    }
}

impl<K: PartialEq> LabelClock<K> {
    fn elapsed(&self, target: &K) -> Duration {
        let now = crate::animation::registry::render_elapsed();
        self.active
            .borrow()
            .as_ref()
            .filter(|active| active.target == *target)
            .map_or(Duration::ZERO, |active| now.saturating_sub(active.started))
    }

    pub(crate) fn record(
        &self,
        target: K,
        presentation: &LabelPresentation,
        position: &LabelPosition,
        window: &mut LabelWindow,
    ) {
        self.painted.set(true);
        let effect_interval = window
            .overflow_effect(presentation)
            .and_then(VisualEffect::animation_interval);
        let transition_interval =
            self.advance_edges(target, presentation, position, &mut window.overflow);
        self.interval.set(
            effect_interval
                .into_iter()
                .chain(position.motion.as_ref().and_then(|motion| motion.interval))
                .chain(transition_interval)
                .min(),
        );
    }

    fn advance_edges(
        &self,
        target: K,
        presentation: &LabelPresentation,
        position: &LabelPosition,
        overflow: &mut LabelOverflow,
    ) -> Option<Duration> {
        let mut active = self.active.borrow_mut();
        if position.motion.is_none() {
            *active = None;
            return None;
        }
        let now = crate::animation::registry::render_elapsed();
        let amounts = [overflow.start_amount, overflow.end_amount];
        if active.as_ref().is_none_or(|active| active.target != target) {
            *active = Some(Box::new(ActiveLabel {
                target,
                started: now,
                edges: amounts.map(EdgeTransition::settled),
            }));
        }
        let entry = active.as_mut()?;
        presentation.effect.as_ref()?;
        let [left, right] = std::array::from_fn(|i| {
            if amounts[i] == 0.0 {
                entry.edges[i] = EdgeTransition::settled(0.0);
            }
            entry.edges[i].update(amounts[i], now, presentation.transition)
        });
        overflow.start_amount = left.0;
        overflow.end_amount = right.0;
        (left.1 || right.1).then(|| {
            presentation
                .transition
                .div_f64(6.0)
                .clamp(Duration::from_millis(1), Duration::from_millis(30))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Color;
    use crate::utils::spans::line_text;

    #[test]
    fn wrap_window_preserves_styling_and_keeps_wide_graphemes_whole() {
        let spans = [
            Span::new("ab").fg(Color::Red),
            Span::new("界c").fg(Color::Blue),
        ];
        let spec = LabelSpec::new(&spans, 4, Overflow::Clip);
        let presentation = LabelPresentation::new().marquee(Marquee::looping());
        let position = |offset| LabelPosition {
            motion: Some(Motion {
                offset,
                interval: None,
                phase: MarqueePhase::Scrolling,
            }),
        };
        let wrapped = spec.window(&presentation, &position(4));
        assert_eq!(line_text(&wrapped.spans), "c · ");
        assert_eq!(wrapped.spans[0].style.fg, spans[1].style.fg);
        for offset in 0..8 {
            assert!(spans_width(&spec.window(&presentation, &position(offset)).spans) <= 4);
        }
    }
}
