use web_time::Instant;

/// What an app waits for, besides events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    /// Nothing: there is a frame to take, or more to do.
    Now,
    /// A point in time, by which it has something to do on its own. It is on the app's clock, which
    /// is the system's unless the host drives it.
    Until(Instant),
    /// Only events and the waker.
    Idle,
    /// The app has ended.
    Exit,
}

impl Wait {
    /// The earliest of `deadlines`.
    pub(crate) fn for_first(deadlines: impl IntoIterator<Item = Option<Instant>>) -> Self {
        deadlines
            .into_iter()
            .flatten()
            .min()
            .map_or(Self::Idle, Self::Until)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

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
}
