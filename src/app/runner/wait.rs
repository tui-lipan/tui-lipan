//! How long the event loop waits for something to happen.
use std::time::Duration;
use web_time::Instant;

use crate::host::Wait;

/// How often the loop looks at what cannot wake it.
pub(super) const POLL: Duration = Duration::from_millis(50);

/// How long the loop waits when everything can wake it. Nothing depends on it ending.
pub(super) const UNTIL_WOKEN: Duration = Duration::from_secs(3600);

/// How long to block for a terminal event.
///
/// `wait` is the app's, as of `now` on its clock. `host` holds how long the terminal's own deadlines
/// have left. They run on real time whatever the app's clock does. The wait is never longer than
/// `longest`.
pub(super) fn poll_timeout(
    wait: Wait,
    now: Instant,
    host: impl IntoIterator<Item = Option<Duration>>,
    longest: Duration,
) -> Duration {
    let app = match wait {
        Wait::Now | Wait::Exit => return Duration::ZERO,
        Wait::Until(deadline) => deadline.saturating_duration_since(now),
        Wait::Idle => longest,
    };
    host.into_iter()
        .flatten()
        .fold(app.min(longest), Duration::min)
        // Less than the host's timers resolve would turn the loop without waiting.
        .max(Duration::from_millis(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_terminal_is_looked_at_by_its_own_deadlines_and_at_least_every_poll() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let timeout = |wait, host: &[u64]| {
            poll_timeout(wait, now, host.iter().map(|left| Some(ms(*left))), POLL)
        };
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
