//! When a frame that is due is drawn.
use std::time::Duration;
use web_time::Instant;

use super::DirtyLevel;
use super::frame_clock::FrameClock;
use super::messages::Intake;
use crate::app::interaction_state::DirtyTracker;
use crate::core::node::NodeId;

/// How long queued keyboard input may hold back a frame. A burst (an unbracketed paste, key repeat,
/// scripted input) shows once at its end; a stream that never empties the queue still presents at
/// least this often.
const INPUT_BATCH_BUDGET: Duration = Duration::from_millis(8);

/// How long after input its answer is shown at once: an app may answer from another thread.
const ANSWER_WINDOW: Duration = Duration::from_millis(50);

/// How long an app that is behind goes between frames that answer nothing. What drawing them more
/// often took would leave it further behind.
const BEHIND_INTERVAL: Duration = Duration::from_millis(33);

/// The pane that has the focus, and how often it has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PaneOutput {
    pub(super) pane: NodeId,
    pub(super) changes: u64,
}

/// A frame still to be drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct HeldFrame {
    pub(super) level: DirtyLevel,
    /// It is for continuous work, such as an animation, and not the answer to anything.
    pub(super) continuous: bool,
    /// Only input aimed at the DevTools panel dirtied it.
    pub(super) devtools_only: bool,
}

impl HeldFrame {
    fn join(self, dirty: &mut DirtyTracker) {
        dirty.merge_held_frame(self.level, self.continuous, self.devtools_only);
    }
}

/// Decides when frames are drawn. Continuous work shares one cadence, and a burst of keyboard input
/// is drawn once.
pub(super) struct FramePacer {
    clock: FrameClock,
    /// The frame the last pass reconciled and left for this one to draw.
    batched: Option<HeldFrame>,
    /// When the burst being batched began.
    batch_started: Option<Instant>,
    /// A frame held for the frame clock, and when it is due.
    paced: Option<(HeldFrame, Instant)>,
    answer_until: Option<Instant>,
    /// Input came, or the messages it sent were taken, since the last frame.
    unanswered: bool,
    /// Input came, or the messages it sent were taken, since a frame was last drawn.
    undrawn: bool,
    /// The input sent messages: how many will have been taken once the last of them has been.
    answer_queued: Option<u64>,
    /// The pane that input went to as it was then, until a frame shows what it wrote since.
    echo_of: Option<PaneOutput>,
    /// It has written something since.
    echoed: bool,
    /// When the last frame was shown.
    shown: Option<Instant>,
}

impl FramePacer {
    pub(super) fn new(frame_interval: Duration) -> Self {
        Self {
            clock: FrameClock::new(frame_interval),
            batched: None,
            batch_started: None,
            paced: None,
            answer_until: None,
            unanswered: false,
            undrawn: false,
            answer_queued: None,
            echo_of: None,
            echoed: false,
            shown: None,
        }
    }

    /// Input came that the user waits to see answered, for `pane` if that has the focus.
    pub(super) fn input_arrived(&mut self, pane: Option<PaneOutput>, now: Instant) {
        self.answer_until = Some(now + ANSWER_WINDOW);
        self.unanswered = true;
        self.undrawn = true;
        self.answer_queued = None;
        self.echo_of = pane;
        self.echoed = false;
    }

    /// The input that arrived last sent messages, which are answered once `taken` have been.
    pub(super) fn answer_queued(&mut self, taken: u64) {
        self.answer_queued = Some(taken);
    }

    /// `taken` messages have been taken from the queue. Once those the input sent are, the next
    /// frame answers it: what was drawn while they waited behind others did not.
    pub(super) fn messages_taken(&mut self, taken: u64) {
        if self
            .answer_queued
            .take_if(|answer| taken >= *answer)
            .is_some()
        {
            self.unanswered = true;
            self.undrawn = true;
        }
    }

    /// Which messages a pass takes up after `taken` have been. Input waits for no more than its
    /// answer: for the messages its own are queued behind, and once those are taken, for none in
    /// the pass that handled input and draws.
    pub(super) fn intake(&self, taken: u64, handled_input_and_draws: bool) -> Intake {
        match self.answer_queued {
            Some(answer) => Intake::Through(answer),
            None if self.undrawn && handled_input_and_draws => Intake::Through(taken),
            None => Intake::InTime,
        }
    }

    /// The messages input that came last sent and that are yet to be taken: what comes next acts on
    /// what they did.
    pub(super) fn answer(&self) -> Option<u64> {
        self.answer_queued
    }

    /// A frame was drawn. It shows what input did as far as its messages were taken.
    pub(super) fn drawn(&mut self) {
        self.undrawn = false;
    }

    /// What `pane`, which has the focus, has come to. Its answer to input is worth a frame of its
    /// own: the one that answered the input itself was drawn before.
    pub(super) fn pane_came_to(&mut self, pane: Option<PaneOutput>) {
        self.echoed = self
            .echo_of
            .zip(pane)
            .is_some_and(|(before, now)| before.pane == now.pane && before != now);
    }

    /// When the frame held for the frame clock is due.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.paced.map(|(_, due)| due)
    }

    /// Have this pass draw what the last one left of a burst.
    pub(super) fn join_batched(&mut self, dirty: &mut DirtyTracker) {
        if let Some(frame) = self.batched.take() {
            frame.join(dirty);
        }
    }

    /// Have this pass draw the frame held for the frame clock, if it draws anyway or that is due.
    pub(super) fn join_paced(&mut self, dirty: &mut DirtyTracker, now: Instant) {
        if let Some((frame, _)) = self
            .paced
            .take_if(|(_, due)| dirty.is_dirty() || now >= *due)
        {
            frame.join(dirty);
        }
    }

    /// Whether the burst may go on without a frame. One that never drains must not starve them.
    pub(super) fn may_batch(&self, now: Instant) -> bool {
        self.batch_started
            .is_none_or(|started| now.duration_since(started) < INPUT_BATCH_BUDGET)
    }

    /// Leave `frame` for the next pass, which has more of the burst to handle.
    pub(super) fn batch(&mut self, frame: HeldFrame, now: Instant) {
        self.batch_started.get_or_insert(now);
        self.batched = Some(frame);
    }

    /// Whether `frame` waits for the frame clock, which then owes it. Ends the burst.
    ///
    /// The answer to input never waits: the host presents it at its next display refresh, and a
    /// second wait for this clock, whose phase is the last present's and not the display's, would
    /// make it miss that refresh. While the app is `behind`, what follows the answer in the window
    /// waits like any other continuous frame: drawing is not the only thing to do.
    pub(super) fn hold(&mut self, frame: HeldFrame, behind: bool, now: Instant) -> bool {
        self.batch_started = None;
        if !frame.level.is_dirty() {
            return false;
        }
        let answering = self.answer_until.is_some_and(|until| now < until);
        let answers = self.unanswered || (self.echoed && answering);
        let paced = frame.continuous && if behind { !answers } else { !answering };
        let due = self.clock.due(paced, now);
        let spared = self
            .shown
            .filter(|_| behind && frame.continuous && !answers)
            .map(|shown| shown + BEHIND_INTERVAL)
            .filter(|due| now < *due);
        let Some(due) = due.max(spared) else {
            return false;
        };
        self.paced = Some((
            HeldFrame {
                continuous: true,
                ..frame
            },
            due,
        ));
        true
    }

    /// The host was shown a frame.
    pub(super) fn presented(&mut self, now: Instant) {
        self.clock.presented(now);
        self.unanswered = false;
        if std::mem::take(&mut self.echoed) {
            self.echo_of = None;
        }
        self.shown = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERVAL: Duration = Duration::from_millis(16);

    const PAINT: HeldFrame = HeldFrame {
        level: DirtyLevel::PaintOnly,
        continuous: true,
        devtools_only: false,
    };

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    /// A pacer whose frame clock last showed a frame at the time returned with it.
    fn pacer() -> (FramePacer, Instant) {
        let mut pacer = FramePacer::new(INTERVAL);
        let start = Instant::now();
        pacer.presented(start);
        (pacer, start)
    }

    #[test]
    fn continuous_frames_wait_for_the_clock_and_join_the_next_that_is_drawn() {
        let (mut pacer, start) = pacer();
        assert!(pacer.hold(PAINT, false, start + ms(1)));
        assert_eq!(pacer.deadline(), Some(start + INTERVAL));

        let mut dirty = DirtyTracker::default();
        pacer.join_paced(&mut dirty, start + ms(2));
        assert!(!dirty.is_dirty(), "not due, and nothing else to draw");
        assert_eq!(pacer.deadline(), Some(start + INTERVAL));

        pacer.join_paced(&mut dirty, start + INTERVAL);
        assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
        assert!(dirty.continuous_frame(), "it stays continuous work");
        assert_eq!(pacer.deadline(), None);
        assert!(
            !pacer.hold(PAINT, false, start + INTERVAL),
            "its slot has come"
        );

        assert!(pacer.hold(PAINT, false, start + ms(3)));
        let mut dirty = DirtyTracker::default();
        dirty.mark_full();
        pacer.join_paced(&mut dirty, start + ms(4));
        assert_eq!(dirty.level(), DirtyLevel::Full);
        assert_eq!(pacer.deadline(), None, "drawn with the full frame");
    }

    #[test]
    fn a_pass_with_nothing_to_draw_leaves_the_held_frame_alone() {
        let (mut pacer, start) = pacer();
        assert!(pacer.hold(PAINT, false, start + ms(1)));
        // Pointer motion over nothing that shows it.
        let nothing = HeldFrame {
            level: DirtyLevel::None,
            ..PAINT
        };
        pacer.hold(nothing, false, start + ms(2));

        let mut dirty = DirtyTracker::default();
        pacer.join_paced(&mut dirty, start + INTERVAL);
        assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
    }

    #[test]
    fn an_answer_to_input_is_shown_at_once() {
        let (mut pacer, start) = pacer();
        let answer = HeldFrame {
            continuous: false,
            ..PAINT
        };
        assert!(!pacer.hold(answer, false, start + ms(1)));

        pacer.input_arrived(None, start + ms(1));
        assert!(
            !pacer.hold(PAINT, false, start + ms(2)),
            "from another thread"
        );
        let after = start + ms(1) + ANSWER_WINDOW;
        pacer.presented(after);
        assert!(pacer.hold(PAINT, false, after), "the window has passed");
    }

    #[test]
    fn a_burst_is_drawn_once_unless_it_goes_on_too_long() {
        let (mut pacer, start) = pacer();
        let key = HeldFrame {
            continuous: false,
            ..PAINT
        };
        assert!(pacer.may_batch(start));
        pacer.batch(key, start);
        let mut dirty = DirtyTracker::default();
        pacer.join_batched(&mut dirty);
        assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
        assert!(!dirty.continuous_frame());

        assert!(pacer.may_batch(start + INPUT_BATCH_BUDGET - ms(1)));
        pacer.batch(key, start + ms(5));
        assert!(
            !pacer.may_batch(start + INPUT_BATCH_BUDGET),
            "counted from where the burst began"
        );
        assert!(!pacer.hold(key, false, start + INPUT_BATCH_BUDGET));
        assert!(
            pacer.may_batch(start + INPUT_BATCH_BUDGET),
            "a frame ends the burst"
        );
    }

    #[test]
    fn an_app_that_is_behind_keeps_to_the_frame_clock_and_draws_less_for_itself() {
        let start = Instant::now();
        let mut pacer = FramePacer::new(INTERVAL);
        pacer.presented(start);
        assert!(!pacer.hold(PAINT, true, start + BEHIND_INTERVAL));
        assert!(pacer.hold(PAINT, true, start + INTERVAL));
        assert_eq!(pacer.deadline(), Some(start + BEHIND_INTERVAL));
        assert!(!pacer.hold(PAINT, false, start + INTERVAL));

        pacer.input_arrived(None, start + ms(20));
        assert!(
            !pacer.hold(PAINT, true, start + ms(21)),
            "the answer waits for neither"
        );
        pacer.presented(start + ms(21));
        assert!(pacer.hold(PAINT, true, start + ms(22)), "it was answered");
        assert_eq!(pacer.deadline(), Some(start + ms(21) + BEHIND_INTERVAL));
    }

    #[test]
    fn an_answer_queued_behind_other_messages_is_shown_once_they_are_taken() {
        let (mut pacer, start) = pacer();
        pacer.input_arrived(None, start + ms(1));
        pacer.answer_queued(10);
        pacer.messages_taken(4);
        assert!(!pacer.hold(PAINT, true, start + ms(2)), "the input's own");
        pacer.presented(start + ms(2));

        pacer.messages_taken(9);
        assert!(
            pacer.hold(PAINT, true, start + ms(5)),
            "it does not show the answer"
        );
        assert_eq!(pacer.deadline(), Some(start + ms(2) + BEHIND_INTERVAL));
        pacer.messages_taken(10);
        assert!(!pacer.hold(PAINT, true, start + ms(6)), "this one does");
        pacer.presented(start + ms(6));
        pacer.messages_taken(11);
        assert!(pacer.hold(PAINT, true, start + ms(7)), "it was answered");
    }

    #[test]
    fn a_pane_that_echoes_input_gets_one_frame_more_for_it() {
        let pane = |index, changes| {
            let pane = NodeId {
                index,
                generation: 0,
            };
            Some(PaneOutput { pane, changes })
        };
        let start = Instant::now();
        let after = |frames: u32| start + INTERVAL * frames;
        let mut pacer = FramePacer::new(INTERVAL);
        pacer.presented(start);
        pacer.input_arrived(pane(0, 7), start);
        pacer.pane_came_to(pane(0, 7));
        assert!(!pacer.hold(PAINT, true, after(1)), "the input's own frame");
        pacer.presented(after(1));

        pacer.pane_came_to(pane(0, 7));
        assert!(pacer.hold(PAINT, true, after(2)), "others wrote");
        pacer.pane_came_to(pane(1, 8));
        assert!(pacer.hold(PAINT, true, after(2)), "another has the focus");
        pacer.pane_came_to(pane(0, 8));
        assert!(!pacer.hold(PAINT, true, after(2)));
        pacer.presented(after(2));

        pacer.pane_came_to(pane(0, 9));
        assert!(pacer.hold(PAINT, true, after(3)), "it had its frame");
        pacer.input_arrived(pane(0, 9), after(3));
        pacer.presented(after(3));
        let late = after(3) + ANSWER_WINDOW;
        pacer.presented(late);
        pacer.pane_came_to(pane(0, 10));
        assert!(
            pacer.hold(PAINT, true, late + INTERVAL),
            "too late to be one"
        );
    }
}
