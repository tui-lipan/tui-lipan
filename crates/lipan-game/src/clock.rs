use std::time::Duration;

/// An accumulator for fixed-duration updates. Owns no clock or thread.
///
/// A stalled host can produce a large delta. The catch-up limit bounds
/// the work for one call, discarding excess whole steps while preserving
/// the fractional phase for the next update.
#[derive(Clone, Debug)]
pub struct FixedStep {
    step: Duration,
    max_steps: u32,
    remainder: Duration,
}

impl FixedStep {
    /// Returns `None` if either the interval or the catch-up limit is zero.
    pub fn new(step: Duration, max_steps: u32) -> Option<Self> {
        (!step.is_zero() && max_steps > 0).then_some(Self {
            step,
            max_steps,
            remainder: Duration::ZERO,
        })
    }

    /// Consume a time delta and return how many updates to run.
    ///
    /// ```
    /// use lipan_game::FixedStep;
    /// use std::time::Duration;
    ///
    /// let mut timer = FixedStep::new(Duration::from_millis(20), 4).unwrap();
    /// assert_eq!(timer.advance(Duration::from_millis(55)), 2);
    /// assert_eq!(timer.until_next(), Duration::from_millis(5));
    /// ```
    pub fn advance(&mut self, delta: Duration) -> u32 {
        // Two Durations fit in a u128 nanosecond count even at Duration::MAX.
        let total = self.remainder.as_nanos() + delta.as_nanos();
        let step = self.step.as_nanos();
        let rest = total % step;
        self.remainder =
            Duration::new((rest / 1_000_000_000) as u64, (rest % 1_000_000_000) as u32);
        (total / step).min(u128::from(self.max_steps)) as u32
    }

    /// Time left until the next update. Use this to re-arm a session timer.
    pub fn until_next(&self) -> Duration {
        self.step - self.remainder
    }

    /// Fraction of a step accumulated, for interpolating display positions.
    pub fn fraction(&self) -> f64 {
        self.remainder.div_duration_f64(self.step)
    }

    /// Forget a partial step, for example when starting a new level.
    pub fn reset(&mut self) {
        self.remainder = Duration::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalls_drop_whole_steps_without_losing_phase_or_building_debt() {
        let mut clock = FixedStep::new(Duration::from_millis(20), 3).unwrap();
        assert_eq!(clock.advance(Duration::from_millis(10)), 0);
        assert_eq!(clock.advance(Duration::from_secs(10)), 3);
        assert_eq!(clock.fraction(), 0.5);
        assert_eq!(clock.advance(Duration::from_millis(9)), 0);
        assert_eq!(clock.advance(Duration::from_millis(1)), 1);
        assert_eq!(clock.until_next(), Duration::from_millis(20));
    }

    #[test]
    fn supports_long_intervals_and_rejects_stopped_clocks() {
        assert!(FixedStep::new(Duration::ZERO, 1).is_none());
        assert!(FixedStep::new(Duration::MAX, 0).is_none());
        let mut clock = FixedStep::new(Duration::MAX, 2).unwrap();
        assert_eq!(clock.advance(Duration::from_secs(7)), 0);
        assert_eq!(clock.advance(Duration::MAX), 1);
        assert_eq!(clock.until_next(), Duration::MAX - Duration::from_secs(7));
        clock.reset();
        assert_eq!(clock.until_next(), Duration::MAX);
    }
}
