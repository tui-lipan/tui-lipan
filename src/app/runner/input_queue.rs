//! Events on their way to the loop.
use std::time::Duration;

use super::RunnerEvent;
use crate::Result;
use crate::host::{HostEvent, HostPointer, HostScroll, HostSize};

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
    #[cfg(all(feature = "ui-snapshot-json", not(target_arch = "wasm32")))]
    pub(super) recording: Option<Box<super::input_recording::Recording>>,
}

impl<S: EventSource> InputQueue<S> {
    pub(super) fn new(source: S) -> Self {
        Self {
            source,
            next: None,
            #[cfg(all(feature = "ui-snapshot-json", not(target_arch = "wasm32")))]
            recording: None,
        }
    }

    pub(super) fn source(&mut self) -> &mut S {
        &mut self.source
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
        // A burst can consume the release that completes a click or drag.
        #[cfg(all(feature = "ui-snapshot-json", not(target_arch = "wasm32")))]
        if let Some(recording) = &mut self.recording {
            recording.pointer(pointer)?;
        }
        Ok(Some(pointer))
    }

    /// Take the next event if it is already there and scrolls on from `scroll`.
    pub(super) fn next_scroll(&mut self, scroll: &HostScroll) -> Result<Option<HostScroll>> {
        let Some(RunnerEvent::Host(HostEvent::Scroll(next))) = self.peek()? else {
            return Ok(None);
        };
        let next = *next;
        let carries_on = (next.column, next.row, next.modifiers)
            == (scroll.column, scroll.row, scroll.modifiers)
            && std::mem::discriminant(&next.delta) == std::mem::discriminant(&scroll.delta);
        if carries_on {
            self.next = None;
        }
        Ok(carries_on.then_some(next))
    }

    /// Take the resizes behind one to `first` and return the size they come to. Dragging a window's
    /// edge floods the queue with them.
    pub(super) fn last_resize(&mut self, first: HostSize) -> Result<HostSize> {
        let mut last = first;
        while let Some(RunnerEvent::Host(HostEvent::Resize(size))) = self.peek()? {
            last = HostSize {
                cell_size: size.cell_size.or(last.cell_size),
                ..*size
            };
            self.next = None;
        }
        #[cfg(all(feature = "ui-snapshot-json", not(target_arch = "wasm32")))]
        if let Some(recording) = &mut self.recording {
            recording.resize(last)?;
        }
        Ok(last)
    }

    /// Whether the next event, already there, is a key, text or a paste: the input a burst is made of,
    /// which acts on the reconciled tree rather than on what was last drawn.
    pub(super) fn keyboard_is_next(&mut self) -> Result<bool> {
        Ok(matches!(
            self.peek()?,
            Some(RunnerEvent::Host(
                HostEvent::Key(_)
                    | HostEvent::Text(_)
                    | HostEvent::Preedit(_)
                    | HostEvent::Paste(_)
            ))
        ))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::VecDeque;

    use super::*;
    use crate::core::event::{KeyCode, MouseButton};
    use crate::core::event::{KeyEvent, KeyMods};
    use crate::host::HostPointerKind;

    pub(in crate::app::runner) fn queue(
        events: impl IntoIterator<Item = HostEvent>,
    ) -> InputQueue<VecDeque<RunnerEvent>> {
        InputQueue::new(events.into_iter().map(RunnerEvent::Host).collect())
    }

    fn key() -> HostEvent {
        HostEvent::Key(KeyEvent::new(KeyCode::Char('k'), KeyMods::NONE))
    }

    const fn size(columns: u16) -> HostSize {
        HostSize::new(columns, 24)
    }

    const fn resize(columns: u16) -> HostEvent {
        HostEvent::Resize(size(columns))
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
        assert_eq!(queue.last_resize(size(7)).unwrap(), size(7));
        assert_eq!(rest(queue), [key(), resize(80)].map(RunnerEvent::Host));
    }

    #[test]
    fn a_run_of_resizes_comes_to_its_last() {
        let mut queue = queue([resize(81), resize(82), key(), resize(83)]);
        assert_eq!(queue.last_resize(size(80)).unwrap(), size(82));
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
