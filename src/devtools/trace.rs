//! Follows one input from its dispatch, through the updates and commands it caused, to the frame
//! that showed them.
//!
//! While the Inspect tab is open, the runner enters a [`TraceScope`] around each input it gives the
//! app. Messages sent in that scope carry its id, and so do the commands started by their updates,
//! on whichever thread they end up. Outside a scope nothing is tagged.

use std::any::Any;
use std::cell::RefCell;
use std::sync::{Arc, Weak};
use std::time::Duration;

use web_time::Instant;

/// How many steps one trace keeps. A command that streams replies would add them forever.
const STEP_CAP: usize = 24;

/// Held by everything one traced input led to that is not over: the scopes handling it, its
/// commands and the messages on their way.
#[derive(Clone, Debug, Default)]
pub(crate) struct TraceId(Arc<()>);

/// The trace's own end of a [`TraceId`], which keeps nothing going.
#[derive(Clone, Debug)]
struct Followed(Weak<()>);

impl PartialEq for Followed {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Eq for Followed {}

thread_local! {
    static CURRENT: RefCell<Option<TraceId>> = const { RefCell::new(None) };
}

/// Attributes messages and commands to a trace until dropped.
pub(crate) struct TraceScope(Option<TraceId>);

impl TraceScope {
    pub(crate) fn enter(id: TraceId) -> Self {
        Self(CURRENT.replace(Some(id)))
    }

    pub(crate) fn is_active() -> bool {
        CURRENT.with_borrow(Option::is_some)
    }
}

impl Drop for TraceScope {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

/// Where a command came from, kept by its link.
#[derive(Clone, Debug)]
pub(crate) struct CommandOrigin {
    id: TraceId,
    started: Instant,
}

impl CommandOrigin {
    pub(crate) fn current() -> Option<Self> {
        let id = CURRENT.with_borrow(Clone::clone)?;
        Some(Self {
            id,
            started: Instant::now(),
        })
    }

    pub(crate) fn tag(&self, msg: Box<dyn Any + Send>) -> Box<dyn Any + Send> {
        Box::new(TracedReply {
            origin: self.clone(),
            msg,
        })
    }
}

struct TracedMessage {
    id: TraceId,
    msg: Box<dyn Any>,
}

struct TracedReply {
    origin: CommandOrigin,
    msg: Box<dyn Any + Send>,
}

/// What a message answers.
#[derive(Clone, Debug)]
pub(crate) struct MessageOrigin {
    pub(crate) id: TraceId,
    /// When the command that sent it started, for a message a command sent.
    pub(crate) command_started: Option<Instant>,
}

/// Tag a message sent on the UI thread with the input being handled.
pub(crate) fn tag_message(msg: Box<dyn Any>) -> Box<dyn Any> {
    match CURRENT.with_borrow(Clone::clone) {
        Some(id) => Box::new(TracedMessage { id, msg }),
        None => msg,
    }
}

/// Take a message apart into what it answers and what was sent.
pub(crate) fn untag(msg: Box<dyn Any>) -> (Option<MessageOrigin>, Box<dyn Any>) {
    let msg = match msg.downcast::<TracedMessage>() {
        Ok(traced) => {
            let origin = MessageOrigin {
                id: traced.id,
                command_started: None,
            };
            return (Some(origin), traced.msg);
        }
        Err(msg) => msg,
    };
    match msg.downcast::<TracedReply>() {
        Ok(traced) => {
            let origin = MessageOrigin {
                id: traced.origin.id,
                command_started: Some(traced.origin.started),
            };
            (Some(origin), traced.msg)
        }
        Err(msg) => (None, msg),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StepKind {
    /// Routing the event and running the handlers it reached.
    Dispatch,
    /// Waiting for a command this component started.
    Command(Arc<str>),
    /// This component's `update`.
    Update(Arc<str>),
    /// Views, measurement and placement.
    Layout,
    /// Drawing the cells and handing them to the host.
    Paint,
}

/// One stretch of a trace. Repeats of a kind in a row are one step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TraceStep {
    pub(crate) kind: StepKind,
    /// How long after the input it began.
    pub(crate) at: Duration,
    pub(crate) took: Duration,
    pub(crate) count: u32,
}

impl TraceStep {
    fn end(&self) -> Duration {
        self.at + self.took
    }
}

/// One input and what came of it. Holds names and times, never what was typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InputTrace {
    id: Followed,
    pub(crate) event: String,
    /// The widget the event was routed to.
    pub(crate) target: Option<String>,
    /// Who acted on it.
    pub(crate) handler: Option<String>,
    pub(crate) steps: Vec<TraceStep>,
    /// Steps past [`STEP_CAP`] were left out.
    pub(crate) truncated: bool,
    started: Instant,
    awaits_frame: bool,
}

impl InputTrace {
    pub(crate) fn start(id: &TraceId, event: String, target: Option<String>) -> Self {
        Self {
            id: Followed(Arc::downgrade(&id.0)),
            event,
            target,
            handler: None,
            steps: Vec::new(),
            truncated: false,
            started: Instant::now(),
            awaits_frame: false,
        }
    }

    pub(crate) fn is_of(&self, id: &TraceId) -> bool {
        self.id.0.as_ptr() == Arc::as_ptr(&id.0)
    }

    /// Whether a command it started, or a message on its way, may still add to it.
    #[cfg(all(feature = "ui-snapshot-json", any(unix, test)))]
    pub(crate) fn goes_on(&self) -> bool {
        self.id.0.strong_count() > 0
    }

    pub(crate) fn dispatched(&mut self, now: Instant, handler: Option<String>, dirty: bool) {
        self.handler = handler;
        self.push(StepKind::Dispatch, self.started, now);
        self.awaits_frame |= dirty;
    }

    /// `component` spent `began..now` on a message this input led to.
    pub(crate) fn updated(
        &mut self,
        component: Arc<str>,
        command_started: Option<Instant>,
        began: Instant,
        now: Instant,
        dirty: bool,
    ) {
        if let Some(started) = command_started {
            self.push(StepKind::Command(Arc::clone(&component)), started, began);
        }
        self.push(StepKind::Update(component), began, now);
        self.awaits_frame |= dirty;
    }

    /// Whether the next app frame shows something this input did.
    pub(crate) fn awaits_frame(&self) -> bool {
        self.awaits_frame
    }

    /// The tree was brought up to date in `took`, just now.
    pub(crate) fn laid_out(&mut self, ended: Instant, took: Duration) {
        if !took.is_zero() {
            self.push_ending(StepKind::Layout, ended, took);
        }
    }

    /// The frame this input waited for was drawn in `took`, just now.
    pub(crate) fn painted(&mut self, ended: Instant, took: Duration) {
        self.push_ending(StepKind::Paint, ended, took);
        self.awaits_frame = false;
    }

    /// The frame this input waited for is ready, on a host that draws when it is asked to.
    pub(crate) fn settled(&mut self) {
        self.awaits_frame = false;
    }

    /// From the input to the end of its last step.
    pub(crate) fn total(&self) -> Duration {
        self.steps
            .iter()
            .map(TraceStep::end)
            .max()
            .unwrap_or_default()
    }

    /// Time during which at least one command ran. Commands can run side by side, and one can
    /// answer more than once.
    pub(crate) fn waited(&self) -> Duration {
        let mut commands: Vec<_> = self
            .steps
            .iter()
            .filter(|step| matches!(step.kind, StepKind::Command(_)))
            .map(|step| (step.at, step.end()))
            .collect();
        commands.sort_unstable();
        let mut counted = Duration::ZERO;
        let mut waited = Duration::ZERO;
        for (start, end) in commands {
            waited += end.saturating_sub(start.max(counted));
            counted = counted.max(end);
        }
        waited
    }

    fn push_ending(&mut self, kind: StepKind, ended: Instant, took: Duration) {
        let began = ended.checked_sub(took).unwrap_or(self.started);
        self.push(kind, began, ended);
    }

    fn push(&mut self, kind: StepKind, began: Instant, ended: Instant) {
        let at = began.saturating_duration_since(self.started);
        let took = ended.saturating_duration_since(began.max(self.started));
        if let Some(last) = self.steps.last_mut()
            && last.kind == kind
            && !matches!(kind, StepKind::Command(_))
        {
            last.took += took;
            last.count += 1;
            return;
        }
        if self.steps.len() >= STEP_CAP {
            self.truncated = true;
            return;
        }
        self.steps.push(TraceStep {
            kind,
            at,
            took,
            count: 1,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_that_overlap_are_not_waited_for_twice() {
        let mut trace = InputTrace::start(&TraceId::default(), "Enter".into(), None);
        let at = |ms| trace.started + Duration::from_millis(ms);
        let (start, replies) = (at(0), [at(20), at(40), at(60)]);
        for reply in replies {
            trace.updated(Arc::from("App"), Some(start), reply, reply, true);
        }
        assert_eq!(trace.waited(), Duration::from_millis(60));
    }
}
