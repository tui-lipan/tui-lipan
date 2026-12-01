//! How long the event loop waits for something to happen.
use std::time::Duration;
use web_time::Instant;

/// What an app waits for before its next pass, besides events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Wait {
    /// Nothing: there is work to do.
    Now,
    /// A point in time on the runtime clock.
    Until(Instant),
    /// Only events.
    Idle,
}

impl Wait {
    /// The earliest of `deadlines`.
    pub(super) fn for_first(deadlines: impl IntoIterator<Item = Option<Instant>>) -> Self {
        deadlines
            .into_iter()
            .flatten()
            .min()
            .map_or(Self::Idle, Self::Until)
    }
}

/// How often the loop looks at what cannot wake it: inline input and app commands on an inline
/// surface, the window size where no reader watches it, pictures encoded in the background.
const POLL: Duration = Duration::from_millis(50);

/// How long to block for a terminal event.
///
/// `wait` is the app's, as of `now` on its clock. `host` holds how long the terminal's own deadlines
/// have left. They run on real time whatever the app's clock does.
pub(super) fn poll_timeout(
    wait: Wait,
    now: Instant,
    host: impl IntoIterator<Item = Option<Duration>>,
) -> Duration {
    let app = match wait {
        Wait::Now => return Duration::ZERO,
        Wait::Until(deadline) => deadline.saturating_duration_since(now),
        Wait::Idle => POLL,
    };
    host.into_iter()
        .flatten()
        .fold(app.min(POLL), Duration::min)
        // Less than the host's timers resolve would turn the loop without waiting.
        .max(Duration::from_millis(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_earliest_deadline_is_waited_for() {
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        assert_eq!(Wait::for_first([None, None]), Wait::Idle);
        assert_eq!(
            Wait::for_first([Some(at(9)), None, Some(at(4))]),
            Wait::Until(at(4))
        );
    }

    #[test]
    fn the_terminal_is_looked_at_by_its_own_deadlines_and_at_least_every_poll() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let timeout =
            |wait, host: &[u64]| poll_timeout(wait, now, host.iter().map(|left| Some(ms(*left))));
        assert_eq!(timeout(Wait::Now, &[]), Duration::ZERO);
        assert_eq!(timeout(Wait::Idle, &[]), POLL);
        assert_eq!(timeout(Wait::Until(now + ms(300)), &[]), POLL);
        assert_eq!(timeout(Wait::Until(now + ms(20)), &[]), ms(20));
        assert_eq!(timeout(Wait::Until(now + ms(20)), &[7]), ms(7));
        assert_eq!(timeout(Wait::Idle, &[7, 300]), ms(7));
        assert_eq!(timeout(Wait::Until(now), &[]), ms(1), "never a spin");
        assert_eq!(timeout(Wait::Idle, &[0]), ms(1));
    }
}
