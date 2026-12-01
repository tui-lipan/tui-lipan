//! Events on their way to the loop.
use std::time::Duration;

use super::RunnerEvent;
use crate::Result;
use crate::host::{HostEvent, HostPointer};

/// Where the loop's events come from.
pub(super) trait EventSource {
    /// The next event, waiting at most `timeout` for it.
    fn wait(&mut self, timeout: Duration) -> Result<Option<RunnerEvent>>;

    /// The next event, if one is already there.
    fn poll(&mut self) -> Result<Option<RunnerEvent>>;
}

/// Events from a source in order, with one that was looked at and not taken.
pub(super) struct InputQueue<S> {
    source: S,
    next: Option<RunnerEvent>,
}

impl<S: EventSource> InputQueue<S> {
    pub(super) fn new(source: S) -> Self {
        Self { source, next: None }
    }

    /// Whether an event was looked at and is still to be taken.
    pub(super) fn has_next(&self) -> bool {
        self.next.is_some()
    }

    /// Take the next event, waiting at most `timeout` for it.
    pub(super) fn wait(&mut self, timeout: Duration) -> Result<Option<RunnerEvent>> {
        match self.next.take() {
            Some(event) => Ok(Some(event)),
            None => self.source.wait(timeout),
        }
    }

    /// Look at the next event if it is already there.
    pub(super) fn peek(&mut self) -> Result<Option<&RunnerEvent>> {
        if self.next.is_none() {
            self.next = self.source.poll()?;
        }
        Ok(self.next.as_ref())
    }

    /// Take the next event if it is already there and a pointer report.
    pub(super) fn next_pointer(&mut self) -> Result<Option<HostPointer>> {
        let Some(RunnerEvent::Host(HostEvent::Pointer(pointer))) = self.peek()? else {
            return Ok(None);
        };
        let pointer = *pointer;
        self.next = None;
        Ok(Some(pointer))
    }

    /// Take the resizes that are next and return the last one's size. Dragging a window's edge
    /// floods the queue with them.
    pub(super) fn last_resize(&mut self) -> Result<Option<(u16, u16)>> {
        let mut last = None;
        while let Some(RunnerEvent::Host(HostEvent::Resize { columns, rows })) = self.peek()? {
            last = Some((*columns, *rows));
            self.next = None;
        }
        Ok(last)
    }

    /// Whether the next event, already there, is a key or a paste: the input a burst is made of,
    /// which acts on the reconciled tree rather than on what was last drawn.
    pub(super) fn keyboard_is_next(&mut self) -> Result<bool> {
        Ok(matches!(
            self.peek()?,
            Some(RunnerEvent::Host(HostEvent::Key(_) | HostEvent::Paste(_)))
        ))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::core::event::{KeyCode, MouseButton};
    use crate::host::{HostKey, HostKeyCode, HostModifiers, HostPointerKind, KeyEventKind};

    /// Everything there will ever be.
    impl EventSource for VecDeque<RunnerEvent> {
        fn wait(&mut self, _timeout: Duration) -> Result<Option<RunnerEvent>> {
            Ok(self.pop_front())
        }

        fn poll(&mut self) -> Result<Option<RunnerEvent>> {
            Ok(self.pop_front())
        }
    }

    pub(in crate::app::runner) fn queue(
        events: impl IntoIterator<Item = HostEvent>,
    ) -> InputQueue<VecDeque<RunnerEvent>> {
        InputQueue::new(events.into_iter().map(RunnerEvent::Host).collect())
    }

    fn key() -> HostEvent {
        HostEvent::Key(HostKey::new(
            HostKeyCode::Key(KeyCode::Char('k')),
            KeyEventKind::Press,
            HostModifiers::NONE,
        ))
    }

    const fn resize(columns: u16) -> HostEvent {
        HostEvent::Resize { columns, rows: 24 }
    }

    fn click() -> HostPointer {
        HostPointer::new(HostPointerKind::Down(MouseButton::Left), 1, 1)
    }

    fn rest(mut queue: InputQueue<VecDeque<RunnerEvent>>) -> Vec<RunnerEvent> {
        std::iter::from_fn(|| queue.wait(Duration::ZERO).expect("event")).collect()
    }

    #[test]
    fn an_event_looked_at_is_still_the_next_one() {
        let mut queue = queue([key(), resize(80)]);
        assert!(!queue.has_next());
        assert_eq!(queue.peek().unwrap(), Some(&RunnerEvent::Host(key())));
        assert!(queue.has_next());
        assert_eq!(queue.next_pointer().unwrap(), None, "not a pointer report");
        assert_eq!(queue.last_resize().unwrap(), None);
        assert_eq!(rest(queue), [key(), resize(80)].map(RunnerEvent::Host));
    }

    #[test]
    fn a_run_of_resizes_comes_to_its_last() {
        let mut queue = queue([resize(81), resize(82), key(), resize(83)]);
        assert_eq!(queue.last_resize().unwrap(), Some((82, 24)));
        assert_eq!(rest(queue), [key(), resize(83)].map(RunnerEvent::Host));
    }

    #[test]
    fn a_pointer_report_is_taken_as_it_is() {
        let pointer = HostPointer {
            sub_cell: Some((3, 7)),
            ..click()
        };
        let mut queue = queue([HostEvent::Pointer(pointer), key()]);
        assert_eq!(queue.next_pointer().unwrap(), Some(pointer));
        assert_eq!(rest(queue), [RunnerEvent::Host(key())]);
    }

    #[test]
    fn only_keyboard_input_holds_back_a_frame() {
        assert!(
            !queue([]).keyboard_is_next().unwrap(),
            "a lone key with nothing behind it draws at once"
        );
        for (event, keyboard) in [
            (key(), true),
            (HostEvent::Paste("text".into()), true),
            (HostEvent::Pointer(click()), false),
            (resize(80), false),
            (HostEvent::Focus(false), false),
        ] {
            let mut queue = queue([event.clone(), key()]);
            assert_eq!(queue.keyboard_is_next().unwrap(), keyboard, "{event:?}");
            assert_eq!(rest(queue)[0], RunnerEvent::Host(event), "it waits");
        }
        let mut commands = InputQueue::new(VecDeque::from([RunnerEvent::Command]));
        assert!(!commands.keyboard_is_next().unwrap());
    }
}
