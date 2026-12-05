//! Timing and movement for overflowing labels.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use crate::animation::Easing;
use crate::style::{Span, Style};

/// Direction in which the viewport travels through the label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarqueeDirection {
    /// Start at the head and move toward the tail.
    #[default]
    Forward,
    /// Start at the tail and move toward the head.
    Backward,
}

/// What happens when the marquee reaches the other end of the label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarqueeRepeat {
    /// Hold at the end, then jump back to the start.
    #[default]
    Restart,
    /// Continue through the separator into the next copy of the label.
    Loop,
    /// Reverse direction at each end.
    PingPong,
    /// Stop at the end.
    Once,
}

/// When an overflowing label scrolls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MarqueeTrigger {
    /// Scroll whenever the label overflows.
    #[default]
    Always,
    /// Scroll while the pointer hovers the label's widget or tab.
    Hover,
}

/// Paint-time scrolling configuration for a single-line label.
///
/// The default scrolls one column every 90 ms, waits 450 ms at the start and
/// 720 ms at the end, then restarts. Use [`Self::disabled`] to turn scrolling off.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Marquee {
    enabled: bool,
    interval: Duration,
    start_delay: Duration,
    end_delay: Duration,
    loop_delay: Duration,
    direction: MarqueeDirection,
    repeat: MarqueeRepeat,
    separator: Option<Arc<Span>>,
    easing: Easing,
    trigger: MarqueeTrigger,
}

impl Default for Marquee {
    fn default() -> Self {
        Self {
            enabled: true,
            interval: Duration::from_millis(90),
            start_delay: Duration::from_millis(450),
            end_delay: Duration::from_millis(720),
            loop_delay: Duration::ZERO,
            direction: MarqueeDirection::Forward,
            repeat: MarqueeRepeat::Restart,
            separator: None,
            easing: Easing::Linear,
            trigger: MarqueeTrigger::Always,
        }
    }
}

impl From<bool> for Marquee {
    fn from(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }
}

impl Marquee {
    /// Disable scrolling.
    pub fn disabled() -> Self {
        false.into()
    }

    /// Wait at the start once, then scroll continuously through a styled separator.
    pub fn looping() -> Self {
        Self::default()
            .repeat(MarqueeRepeat::Loop)
            .end_delay(Duration::ZERO)
    }

    /// Scroll back and forth, pausing at both ends.
    pub fn ping_pong() -> Self {
        Self::default().repeat(MarqueeRepeat::PingPong)
    }

    /// Scroll to the other end and hold there.
    pub fn once() -> Self {
        Self::default().repeat(MarqueeRepeat::Once)
    }

    /// Set the time per column at linear speed. Values below 1 ms are clamped to 1 ms.
    pub fn interval(mut self, interval: Duration) -> Self {
        self.interval = interval.max(Duration::from_millis(1));
        self
    }

    /// Set the pause at the starting end. Continuous loops pause here only on activation.
    pub fn start_delay(mut self, delay: Duration) -> Self {
        self.start_delay = delay;
        self
    }

    /// Set the pause at the far end of each traversal.
    pub fn end_delay(mut self, delay: Duration) -> Self {
        self.end_delay = delay;
        self
    }

    /// Hold the starting window after each lap in [`MarqueeRepeat::Loop`].
    ///
    /// The initial pause is controlled separately by [`Self::start_delay`].
    pub fn loop_delay(mut self, delay: Duration) -> Self {
        self.loop_delay = delay;
        self
    }

    /// Set the initial scroll direction.
    pub fn direction(mut self, direction: MarqueeDirection) -> Self {
        self.direction = direction;
        self
    }

    /// Set the repeat behavior.
    pub fn repeat(mut self, repeat: MarqueeRepeat) -> Self {
        self.repeat = repeat;
        self
    }

    /// Set the styled separator between copies in a continuous loop.
    ///
    /// Line breaks are replaced with spaces.
    pub fn separator(mut self, mut separator: Span) -> Self {
        if separator.content.contains(['\n', '\r']) {
            separator.content = separator.content.replace(['\n', '\r'], " ").into();
        }
        self.separator = Some(Arc::new(separator));
        self
    }

    /// Set the easing applied to each leg of the motion.
    pub fn easing(mut self, easing: Easing) -> Self {
        self.easing = easing;
        self
    }

    /// Set the activation trigger.
    pub fn trigger(mut self, trigger: MarqueeTrigger) -> Self {
        self.trigger = trigger;
        self
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }

    pub(crate) fn on_hover(&self) -> bool {
        self.enabled && self.trigger == MarqueeTrigger::Hover
    }

    pub(crate) fn loop_separator(&self) -> Option<&Span> {
        static SEPARATOR: LazyLock<Span> =
            LazyLock::new(|| Span::new(" · ").style(Style::new().dim()));
        (self.repeat == MarqueeRepeat::Loop)
            .then(|| self.separator.as_deref().unwrap_or(&SEPARATOR))
    }

    pub(crate) fn sample(&self, elapsed: Duration, hidden: usize, wrap_columns: usize) -> Motion {
        let start = self.start_delay.as_nanos();
        let end = self.end_delay.as_nanos();
        let step = self.interval.as_nanos();
        let travel = step.saturating_mul(hidden as u128);
        let one_way = start.saturating_add(travel).saturating_add(end);
        let elapsed = elapsed.as_nanos();
        let (distance, running) = match self.repeat {
            MarqueeRepeat::Once => (
                self.columns(elapsed.saturating_sub(start), hidden),
                elapsed < start.saturating_add(travel),
            ),
            MarqueeRepeat::Restart => {
                let t = elapsed % one_way;
                (self.columns(t.saturating_sub(start), hidden), true)
            }
            MarqueeRepeat::PingPong => {
                let t = elapsed % one_way.saturating_add(travel);
                let distance = if t < one_way {
                    self.columns(t.saturating_sub(start), hidden)
                } else {
                    hidden - self.columns(t - one_way, hidden)
                };
                (distance, true)
            }
            MarqueeRepeat::Loop => {
                let wrap = step.saturating_mul(wrap_columns as u128);
                let wrap_start = travel.saturating_add(end);
                let lap = wrap_start.saturating_add(wrap);
                let period = lap.saturating_add(self.loop_delay.as_nanos());
                let t = elapsed.saturating_sub(start) % period;
                let distance = if t < wrap_start {
                    self.columns(t, hidden)
                } else if t < lap {
                    hidden + self.columns(t - wrap_start, wrap_columns)
                } else {
                    0
                };
                (distance % (hidden + wrap_columns), true)
            }
        };
        let offset = match self.direction {
            MarqueeDirection::Forward => distance,
            MarqueeDirection::Backward if distance <= hidden => hidden - distance,
            MarqueeDirection::Backward => hidden + wrap_columns - (distance - hidden),
        };
        // Nonlinear motion can cross multiple columns within one nominal step.
        let cadence = match self.easing {
            Easing::Linear => self.interval,
            _ => self.interval.min(Duration::from_millis(16)),
        };
        let phase = if offset != 0 || (self.repeat == MarqueeRepeat::Loop && elapsed >= start) {
            MarqueePhase::Scrolling
        } else {
            MarqueePhase::Waiting
        };
        Motion {
            offset,
            interval: running.then_some(cadence),
            phase,
        }
    }

    fn columns(&self, elapsed: u128, columns: usize) -> usize {
        let interval = self.interval.as_nanos();
        if self.easing == Easing::Linear {
            return (elapsed / interval).min(columns as u128) as usize;
        }
        let duration = interval.saturating_mul(columns as u128);
        let progress = elapsed.min(duration) as f64 / duration as f64;
        let eased = self.easing.apply(progress as f32).clamp(0.0, 1.0);
        ((columns as f64 * f64::from(eased)) as usize).min(columns)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarqueePhase {
    Waiting,
    Scrolling,
}

pub(crate) struct Motion {
    pub offset: usize,
    pub interval: Option<Duration>,
    pub phase: MarqueePhase,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(marquee: &Marquee, ms: u64) -> usize {
        marquee.sample(Duration::from_millis(ms), 4, 6).offset
    }

    #[test]
    fn ping_pong_pauses_at_both_ends_with_the_configured_timing() {
        let marquee = Marquee::ping_pong()
            .interval(Duration::from_millis(10))
            .start_delay(Duration::from_millis(20))
            .end_delay(Duration::from_millis(30));
        for (ms, offset) in [
            (0, 0),
            (29, 0),
            (30, 1),
            (60, 4),
            (99, 4),
            (100, 3),
            (130, 0),
            (159, 0),
            (160, 1),
        ] {
            assert_eq!(position(&marquee, ms), offset, "at {ms} ms");
        }
    }

    #[test]
    fn backward_once_starts_at_the_tail_and_stops_at_the_head() {
        let marquee = Marquee::once()
            .interval(Duration::from_millis(20))
            .start_delay(Duration::ZERO)
            .direction(MarqueeDirection::Backward);
        assert_eq!(position(&marquee, 0), 4);
        assert_eq!(position(&marquee, 60), 1);
        assert_eq!(position(&marquee, 80), 0);
        assert_eq!(
            marquee.sample(Duration::from_millis(80), 4, 6).interval,
            None
        );
    }

    #[test]
    fn loop_delay_holds_each_direction_at_its_starting_window() {
        let marquee = Marquee::looping()
            .interval(Duration::from_millis(10))
            .start_delay(Duration::from_millis(20))
            .loop_delay(Duration::from_millis(30));
        let backward = marquee.clone().direction(MarqueeDirection::Backward);
        for (ms, forward_offset, backward_offset) in [
            (30, 1, 3),
            (119, 9, 5),
            (120, 0, 4),
            (149, 0, 4),
            (159, 0, 4),
            (160, 1, 3),
            (250, 0, 4),
        ] {
            assert_eq!(position(&marquee, ms), forward_offset, "at {ms} ms");
            assert_eq!(position(&backward, ms), backward_offset, "at {ms} ms");
        }
    }

    #[test]
    fn backward_loop_continues_through_the_separator() {
        let marquee = Marquee::looping()
            .start_delay(Duration::ZERO)
            .direction(MarqueeDirection::Backward);
        for (ms, offset) in [(0, 4), (360, 0), (450, 9), (810, 5), (900, 4)] {
            assert_eq!(position(&marquee, ms), offset, "at {ms} ms");
        }
    }
}
