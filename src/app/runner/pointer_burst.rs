//! Runs of pointer reports that are handled as one.
use super::input_queue::{EventSource, InputQueue};
use crate::Result;
use crate::core::event::{MouseEvent, MouseKind};
use crate::host::HostPointer;
use crate::input::MouseTrigger;

/// A host pointer report mapped into app coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CoalescedPointer {
    Inside(MouseEvent),
    OutsideViewport,
    /// A notch of a horizontal wheel that runs an app shortcut.
    BoundWheel(MouseTrigger, MouseEvent),
    Ignored,
}

/// Where in its cell a report was, in pixels, when the host said.
pub(super) type SubCell = Option<(u16, u16)>;

/// A report and those queued behind it that carry on from it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PointerBurst {
    /// The newest of them.
    pub(super) mouse: MouseEvent,
    pub(super) sub_cell: SubCell,
    pub(super) outside: bool,
    /// How many there were.
    pub(super) count: u16,
    pub(super) end: BurstEnd,
}

/// What a burst stopped at.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum BurstEnd {
    /// Nothing else is queued yet, or what is has nothing to do with the pointer.
    Drained,
    /// The pointer left the viewport.
    Left,
    /// A horizontal wheel ran an app shortcut.
    BoundWheel(MouseTrigger, MouseEvent),
    /// The pointer did something else.
    Then(MouseEvent, SubCell, bool),
}

impl PointerBurst {
    /// Take from `input` every report that carries on from `mouse`. `classify` sees each report
    /// taken, so that what it notes follows the newest.
    ///
    /// A pointer reports faster than frames are drawn, one report per pixel of motion where the host
    /// reports pixels.
    pub(super) fn gather<S: EventSource>(
        mouse: MouseEvent,
        sub_cell: SubCell,
        outside: bool,
        input: &mut InputQueue<S>,
        mut classify: impl FnMut(HostPointer) -> CoalescedPointer,
    ) -> Result<Self> {
        let mut burst = Self {
            mouse,
            sub_cell,
            outside,
            count: 1,
            end: BurstEnd::Drained,
        };
        while let Some(pointer) = input.next_pointer()? {
            match classify(pointer) {
                CoalescedPointer::Inside(next) if carries_on(burst.mouse, next) => {
                    burst.mouse = next;
                    burst.sub_cell = pointer.sub_cell;
                    burst.outside = pointer.outside;
                    burst.count = burst.count.saturating_add(1);
                }
                CoalescedPointer::Inside(next) => {
                    burst.end = BurstEnd::Then(next, pointer.sub_cell, pointer.outside);
                    break;
                }
                CoalescedPointer::OutsideViewport => {
                    burst.end = BurstEnd::Left;
                    break;
                }
                CoalescedPointer::BoundWheel(trigger, mouse) => {
                    burst.end = BurstEnd::BoundWheel(trigger, mouse);
                    break;
                }
                CoalescedPointer::Ignored => {}
            }
        }
        Ok(burst)
    }
}

fn carries_on(mouse: MouseEvent, next: MouseEvent) -> bool {
    match mouse.kind {
        MouseKind::Moved => next.kind == mouse.kind,
        // The modifiers decide what the wheel does, so notches with others are not added up.
        MouseKind::ScrollUp | MouseKind::ScrollDown => {
            (next.kind, next.mods) == (mouse.kind, mouse.mods)
        }
        MouseKind::Drag(_) => matches!(next.kind, MouseKind::Drag(_)),
        MouseKind::Down(_) | MouseKind::Up(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::input_queue::tests::queue;
    use super::*;
    use crate::app::input::convert::to_mouse_event;
    use crate::core::event::{KeyMods, MouseButton};
    use crate::host::{HostEvent, HostPointerKind};

    /// Rows from here on are outside the viewport.
    const OUTSIDE: u16 = 10;

    const LEFT: MouseButton = MouseButton::Left;
    const RIGHT: MouseButton = MouseButton::Right;

    fn classify(pointer: HostPointer) -> CoalescedPointer {
        match to_mouse_event(pointer) {
            None => CoalescedPointer::Ignored,
            Some(mouse) if mouse.y >= OUTSIDE => CoalescedPointer::OutsideViewport,
            Some(mouse) => CoalescedPointer::Inside(mouse),
        }
    }

    /// A report at `(column, row)`, as far into its cell as the column says.
    fn report(kind: HostPointerKind, column: u16, row: u16) -> HostPointer {
        HostPointer {
            sub_cell: Some((column, 0)),
            ..HostPointer::new(kind, column, row)
        }
    }

    fn mouse(kind: MouseKind, x: u16) -> MouseEvent {
        MouseEvent {
            x,
            y: 2,
            kind,
            mods: KeyMods::NONE,
        }
    }

    /// Gather behind a report at column 1. Returns the burst and how many events are left.
    fn gather(
        first: MouseKind,
        behind: impl IntoIterator<Item = HostEvent>,
    ) -> (PointerBurst, usize) {
        let mut queue = queue(behind);
        let burst =
            PointerBurst::gather(mouse(first, 1), Some((1, 0)), false, &mut queue, classify)
                .unwrap();
        let mut left = 0;
        while queue.wait(std::time::Duration::ZERO).unwrap().is_some() {
            left += 1;
        }
        (burst, left)
    }

    fn pointers(reports: impl IntoIterator<Item = HostPointer>) -> Vec<HostEvent> {
        reports.into_iter().map(HostEvent::Pointer).collect()
    }

    #[test]
    fn the_newest_of_a_run_is_kept_with_its_place_in_the_cell() {
        for (kind, host) in [
            (MouseKind::Moved, HostPointerKind::Moved),
            (MouseKind::Drag(LEFT), HostPointerKind::Drag(LEFT)),
            (MouseKind::ScrollUp, HostPointerKind::ScrollUp),
            (MouseKind::ScrollDown, HostPointerKind::ScrollDown),
        ] {
            let (burst, left) = gather(kind, pointers([report(host, 2, 2), report(host, 3, 2)]));
            assert_eq!(
                burst,
                PointerBurst {
                    mouse: mouse(kind, 3),
                    sub_cell: Some((3, 0)),
                    outside: false,
                    count: 3,
                    end: BurstEnd::Drained,
                }
            );
            assert_eq!(left, 0);
        }
    }

    #[test]
    fn a_run_stops_at_another_kind_of_report_and_takes_it() {
        for (kind, host, next, next_host) in [
            (
                MouseKind::Moved,
                HostPointerKind::Moved,
                MouseKind::Down(LEFT),
                HostPointerKind::Down(LEFT),
            ),
            (
                MouseKind::Drag(LEFT),
                HostPointerKind::Drag(RIGHT),
                MouseKind::Up(LEFT),
                HostPointerKind::Up(LEFT),
            ),
            (
                MouseKind::ScrollUp,
                HostPointerKind::ScrollUp,
                MouseKind::ScrollDown,
                HostPointerKind::ScrollDown,
            ),
        ] {
            let (burst, left) = gather(
                kind,
                pointers([
                    report(host, 2, 2),
                    report(next_host, 3, 2),
                    report(host, 4, 2),
                ]),
            );
            assert_eq!(burst.count, 2);
            assert_eq!((burst.mouse.x, burst.sub_cell), (2, Some((2, 0))));
            assert_eq!(
                burst.end,
                BurstEnd::Then(mouse(next, 3), Some((3, 0)), false)
            );
            assert_eq!(left, 1);
        }
    }

    #[test]
    fn a_run_that_leaves_the_viewport_says_so() {
        let drag = HostPointerKind::Drag(LEFT);
        let (burst, left) = gather(
            MouseKind::Drag(LEFT),
            pointers([
                report(drag, 2, 2),
                report(drag, 3, OUTSIDE),
                report(drag, 4, 2),
            ]),
        );
        assert_eq!(burst.mouse, mouse(MouseKind::Drag(LEFT), 2));
        assert_eq!(burst.end, BurstEnd::Left);
        assert_eq!(left, 1);
    }

    #[test]
    fn a_run_goes_on_past_a_report_an_app_is_not_told_of() {
        let (burst, left) = gather(
            MouseKind::Moved,
            pointers([
                report(HostPointerKind::ScrollLeft, 2, 2),
                report(HostPointerKind::Moved, 3, 2),
            ]),
        );
        assert_eq!((burst.mouse.x, burst.count), (3, 2));
        assert_eq!(left, 0);
    }

    #[test]
    fn a_run_leaves_other_events_for_the_next_pass() {
        let mut events = pointers([report(HostPointerKind::Moved, 2, 2)]);
        events.push(HostEvent::Focus(false));
        let (burst, left) = gather(MouseKind::Moved, events);
        assert_eq!((burst.mouse.x, burst.end), (2, BurstEnd::Drained));
        assert_eq!(left, 1);
    }

    #[test]
    fn a_press_is_never_gathered_with_what_follows() {
        let (burst, left) = gather(
            MouseKind::Down(LEFT),
            pointers([report(HostPointerKind::Down(LEFT), 2, 2)]),
        );
        assert_eq!(burst.count, 1);
        assert_eq!(left, 0);
        assert_eq!(
            burst.end,
            BurstEnd::Then(mouse(MouseKind::Down(LEFT), 2), Some((2, 0)), false)
        );
    }
}
