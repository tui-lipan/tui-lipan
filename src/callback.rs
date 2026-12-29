use std::any::Any;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};

use crate::core::component::RuntimeId;
use crate::core::event::KeyEvent;

/// A cheap-to-clone event handler.
#[derive(Clone)]
pub struct Callback<E>(Rc<dyn Fn(E)>);

impl<E> Callback<E> {
    /// Create a new callback.
    pub fn new(f: impl Fn(E) + 'static) -> Self {
        Self(Rc::new(f))
    }

    /// Invoke the callback.
    pub fn emit(&self, event: E) {
        (self.0)(event)
    }
}

impl<E> PartialEq for Callback<E> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl<E> Eq for Callback<E> {}

/// A cheap-to-clone key handler that reports handled status.
///
/// A handler made with [`KeyHandler::new`] sees presses and repeats of the keys focus and
/// shortcuts see ([`KeyEvent::is_dispatched`]). One made with [`KeyHandler::every_key_event`]
/// also sees releases, modifiers and lock keys on their own, where its widget takes them; a
/// terminal pane does, to pass them to a program that asked for them.
#[derive(Clone)]
pub struct KeyHandler {
    handler: Rc<dyn Fn(KeyEvent) -> bool>,
    every_key_event: bool,
}

impl KeyHandler {
    /// Create a new key handler for presses and repeats.
    pub fn new(f: impl Fn(KeyEvent) -> bool + 'static) -> Self {
        Self {
            handler: Rc::new(f),
            every_key_event: false,
        }
    }

    /// Create a key handler that also sees releases, modifiers and lock keys on their own.
    pub fn every_key_event(f: impl Fn(KeyEvent) -> bool + 'static) -> Self {
        Self {
            handler: Rc::new(f),
            every_key_event: true,
        }
    }

    /// Whether the handler asked for every key event.
    pub fn wants_every_key_event(&self) -> bool {
        self.every_key_event
    }

    /// Invoke the handler and return whether it handled the key.
    pub fn handle(&self, event: KeyEvent) -> bool {
        (self.handler)(event)
    }
}

impl PartialEq for KeyHandler {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.handler, &other.handler) && self.every_key_event == other.every_key_event
    }
}

/// Identifies a mounted component instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScopeId(pub u32);

/// Message dispatcher used by `Link`.
#[derive(Clone)]
pub struct Dispatcher(Rc<dyn Fn(ScopeId, Box<dyn Any>)>);

impl Dispatcher {
    /// Create a new dispatcher.
    pub fn new(f: impl Fn(ScopeId, Box<dyn Any>) + 'static) -> Self {
        Self(Rc::new(f))
    }

    /// Dispatch a boxed message to a component scope.
    pub fn dispatch(&self, scope: ScopeId, msg: Box<dyn Any>) {
        (self.0)(scope, msg)
    }
}

#[derive(Clone)]
pub(crate) struct CommandTx {
    inner: mpsc::Sender<CommandMessage>,
    wake: CommandWake,
}

impl CommandTx {
    pub(crate) fn channel() -> (Self, CommandRx, CommandWake) {
        let (inner, rx) = mpsc::channel();
        let wake = CommandWake::default();
        (
            Self {
                inner,
                wake: wake.clone(),
            },
            rx,
            wake,
        )
    }

    pub(crate) fn send(
        &self,
        message: CommandMessage,
    ) -> Result<(), mpsc::SendError<CommandMessage>> {
        let result = self.inner.send(message);
        if result.is_ok() {
            self.wake.notify();
        }
        result
    }
}

type WakeHook = Arc<dyn Fn() + Send + Sync>;

/// Coalesced signal that background work queued a message or finished.
///
/// Repeated notifications before a wait collapse into one, so a runtime that never waits on it
/// accumulates nothing. The event loop installs a hook to be woken from other threads; headless
/// drivers block in [`Self::wait`].
#[derive(Clone, Default)]
pub(crate) struct CommandWake(Arc<CommandWakeInner>);

#[derive(Default)]
struct CommandWakeInner {
    signaled: Mutex<bool>,
    ready: Condvar,
    hook: Mutex<Option<WakeHook>>,
}

impl CommandWake {
    pub(crate) fn notify(&self) {
        if let Ok(mut signaled) = self.0.signaled.lock() {
            *signaled = true;
        }
        self.0.ready.notify_all();
        let hook = self.0.hook.lock().ok().and_then(|hook| hook.clone());
        if let Some(hook) = hook {
            hook();
        }
    }

    /// Wait up to `timeout` for a notification, consuming it. Returns whether one arrived.
    pub(crate) fn wait(&self, timeout: std::time::Duration) -> bool {
        let Ok(signaled) = self.0.signaled.lock() else {
            return false;
        };
        let Ok((mut signaled, _)) =
            self.0
                .ready
                .wait_timeout_while(signaled, timeout, |signaled| !*signaled)
        else {
            return false;
        };
        std::mem::take(&mut *signaled)
    }

    /// Run `hook` on every notification, from whichever thread notifies, until replaced.
    pub(crate) fn set_hook(&self, hook: Option<WakeHook>) {
        if let Ok(mut slot) = self.0.hook.lock() {
            *slot = hook;
        }
    }
}

type CommandMessage = (ScopeId, Box<dyn Any + Send>);
pub(crate) type CommandRx = mpsc::Receiver<CommandMessage>;

/// Cooperative cancellation state for a background command.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl CancellationToken {
    /// Returns `true` when the owning command has been cancelled by the runtime.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled)
    }
}

/// Keeps the runtime busy until dropped.
#[must_use = "keep this guard alive while background work is pending"]
pub struct BusyGuard {
    _activity: crate::core::runtime_env::RuntimeActivityGuard,
}

/// Type-safe handle used by background tasks to send messages back to the UI thread.
///
/// The handle can be cloned and shared across threads without requiring the message type to
/// implement [`Clone`] or [`Sync`].
pub struct CommandLink<Msg: Send + 'static> {
    scope: ScopeId,
    tx: CommandTx,
    cancellation_token: CancellationToken,
    clock: crate::core::runtime_env::SessionClock,
    runtime_id: RuntimeId,
    activity: Arc<crate::core::runtime_env::RuntimeActivity>,
    /// The input the inspector is tracing this command back to.
    #[cfg(feature = "devtools")]
    origin: Option<crate::devtools::trace::CommandOrigin>,
    _marker: PhantomData<fn(Msg)>,
}

/// Hand-written so cloning does not require `Msg: Clone`. `#[derive(Clone)]` would bound the impl
/// on the message type, and `link.clone()` would then silently resolve to cloning the `&` instead —
/// borrowing the link rather than sharing it, which fails to escape into a task.
impl<Msg: Send + 'static> Clone for CommandLink<Msg> {
    fn clone(&self) -> Self {
        Self {
            scope: self.scope,
            tx: self.tx.clone(),
            cancellation_token: self.cancellation_token.clone(),
            clock: self.clock.clone(),
            runtime_id: self.runtime_id,
            activity: self.activity.clone(),
            #[cfg(feature = "devtools")]
            origin: self.origin.clone(),
            _marker: PhantomData,
        }
    }
}

impl<Msg: Send + 'static> CommandLink<Msg> {
    pub(crate) fn new(
        scope: ScopeId,
        tx: CommandTx,
        cancellation_token: CancellationToken,
        clock: crate::core::runtime_env::SessionClock,
        runtime_id: RuntimeId,
        activity: Arc<crate::core::runtime_env::RuntimeActivity>,
    ) -> Self {
        Self {
            scope,
            tx,
            cancellation_token,
            clock,
            runtime_id,
            activity,
            #[cfg(feature = "devtools")]
            origin: crate::devtools::trace::CommandOrigin::current(),
            _marker: PhantomData,
        }
    }

    fn message(&self, msg: Msg) -> Box<dyn Any + Send> {
        let msg: Box<dyn Any + Send> = Box::new(msg);
        #[cfg(feature = "devtools")]
        if let Some(origin) = &self.origin {
            return origin.tag(msg);
        }
        msg
    }

    /// Track work that will outlive the command closure.
    ///
    /// Create the guard before starting a detached thread or future, then move it into that
    /// work. Automation considers the runtime busy until the guard is dropped.
    pub fn busy(&self) -> BusyGuard {
        BusyGuard {
            _activity: self.activity.track(),
        }
    }

    /// Return the cooperative cancellation token for this command.
    pub fn cancellation_token(&self) -> CancellationToken {
        self.cancellation_token.clone()
    }

    /// Returns `true` when this command has been cancelled by the runtime.
    pub fn is_cancelled(&self) -> bool {
        self.cancellation_token.is_cancelled()
    }

    /// Send a message back to this component instance.
    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send((self.scope, self.message(msg)));
    }

    /// Send a message unless this command has already been cancelled.
    pub fn send_if_not_cancelled(&self, msg: Msg) -> bool {
        if self.is_cancelled() {
            return false;
        }
        self.tx.send((self.scope, self.message(msg))).is_ok()
    }

    /// Send a message after `delay`, without holding a thread while it waits.
    ///
    /// The shared timer thread does the waiting, so this is the right way to arm a debounce or a
    /// recurring tick from code that already holds a link — spawning a thread per delay, or
    /// sleeping inside a task, both cost far more than the message being delivered.
    ///
    /// The message is dropped if the command is cancelled before the delay elapses.
    pub fn send_after(&self, delay: std::time::Duration, msg: Msg) {
        let link = self.clone();
        let token = self.cancellation_token();
        let activity = self.activity.clone();
        crate::core::component::schedule_after_for_session(
            delay,
            self.clock.clone(),
            self.runtime_id,
            token,
            move || {
                let _guard = activity.track();
                link.send_if_not_cancelled(msg);
            },
        );
    }
}

/// Type-safe handle used to send messages to a specific component instance.
pub struct Link<Msg: 'static> {
    pub(crate) scope: ScopeId,
    pub(crate) runtime_id: RuntimeId,
    dispatcher: Dispatcher,
    _marker: PhantomData<fn(Msg)>,
}

impl<Msg: 'static> Clone for Link<Msg> {
    fn clone(&self) -> Self {
        Self {
            scope: self.scope,
            runtime_id: self.runtime_id,
            dispatcher: self.dispatcher.clone(),
            _marker: PhantomData,
        }
    }
}

impl<Msg: 'static> Link<Msg> {
    pub(crate) fn new(scope: ScopeId, runtime_id: RuntimeId, dispatcher: Dispatcher) -> Self {
        Self {
            scope,
            runtime_id,
            dispatcher,
            _marker: PhantomData,
        }
    }

    /// Send a message to the component.
    pub fn send(&self, msg: Msg) {
        self.dispatcher.dispatch(self.scope, Box::new(msg));
    }

    /// Convert an event into a message.
    pub fn callback<E: 'static>(&self, f: impl Fn(E) -> Msg + 'static) -> Callback<E> {
        let link = (*self).clone();
        Callback::new(move |e| link.send(f(e)))
    }

    /// Convert an event into an optional message.
    ///
    /// If the closure returns `None`, no message is sent.
    pub fn callback_opt<E: 'static>(&self, f: impl Fn(E) -> Option<Msg> + 'static) -> Callback<E> {
        let link = (*self).clone();
        Callback::new(move |e| {
            if let Some(msg) = f(e) {
                link.send(msg);
            }
        })
    }

    /// Convert a key event into an optional message, **consuming** every key it maps.
    ///
    /// Returning `Some` marks the key handled: it stops there and never reaches focus
    /// traversal, app commands, or framework bindings. Map only the keys the widget really
    /// owns, and return `None` for the rest:
    ///
    /// ```ignore
    /// // Consumes Enter; Tab, Ctrl-Q and everything else keep working.
    /// .on_key(ctx.link().key_handler(|key| {
    ///     matches!(key.code, KeyCode::Enter).then(|| Msg::Submit)
    /// }))
    /// ```
    ///
    /// A catch-all such as `|key| Some(Msg::Key(key))` swallows *all* keys, which locks the
    /// keyboard out of the rest of the app. Use [`Self::key_observer`] when the intent is to
    /// watch keys rather than consume them; reach for a catch-all here only for widgets that
    /// genuinely own every key, such as terminal passthrough.
    pub fn key_handler(&self, f: impl Fn(KeyEvent) -> Option<Msg> + 'static) -> KeyHandler {
        let link = (*self).clone();
        KeyHandler::new(move |e| {
            if let Some(msg) = f(e) {
                link.send(msg);
                true
            } else {
                false
            }
        })
    }

    /// Observe key events **without consuming** them.
    ///
    /// The message is delivered exactly like [`Self::key_handler`], but the key is always
    /// reported unhandled, so it continues to the widget's own behavior, focus traversal, app
    /// commands, and framework bindings:
    ///
    /// ```ignore
    /// // Sees every key, steals none.
    /// .on_key(ctx.link().key_observer(|key| Some(Msg::Key(key))))
    /// ```
    ///
    /// This is the right choice for logging, status lines, activity tracking, and any other
    /// passive read of the key stream.
    pub fn key_observer(&self, f: impl Fn(KeyEvent) -> Option<Msg> + 'static) -> KeyHandler {
        let link = (*self).clone();
        KeyHandler::new(move |e| {
            if let Some(msg) = f(e) {
                link.send(msg);
            }
            false
        })
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{CommandLink, Dispatcher, KeyHandler, Link, RuntimeId, ScopeId};
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};

    type TestQueue = Rc<RefCell<Vec<(ScopeId, Box<dyn Any>)>>>;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Msg {
        Ping,
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyMods::default())
    }

    #[test]
    fn key_handler_respects_explicit_handled_flag() {
        let queue: TestQueue = Rc::new(RefCell::new(Vec::new()));
        let dispatcher = {
            let queue = queue.clone();
            Dispatcher::new(move |scope, msg| queue.borrow_mut().push((scope, msg)))
        };
        let link: Link<Msg> = Link::new(ScopeId(1), RuntimeId::next(), dispatcher);
        let handler = KeyHandler::new({
            let link = link.clone();
            move |_key| {
                link.send(Msg::Ping);
                false
            }
        });

        let handled = handler.handle(key(KeyCode::Enter));

        assert!(!handled);
        assert_eq!(queue.borrow().len(), 1);
    }

    #[test]
    fn key_observer_sends_without_consuming_the_key() {
        let queue: TestQueue = Rc::new(RefCell::new(Vec::new()));
        let dispatcher = {
            let queue = queue.clone();
            Dispatcher::new(move |scope, msg| queue.borrow_mut().push((scope, msg)))
        };
        let link: Link<Msg> = Link::new(ScopeId(1), RuntimeId::next(), dispatcher);
        let handler = link.key_observer(|_key| Some(Msg::Ping));

        // A catch-all observer must never report the key as handled, or it would swallow
        // Tab traversal and every framework binding.
        assert!(!handler.handle(key(KeyCode::Enter)));
        assert!(!handler.handle(key(KeyCode::Tab)));
        assert_eq!(queue.borrow().len(), 2);
    }

    #[test]
    fn key_observer_skips_the_message_when_the_closure_returns_none() {
        let queue: TestQueue = Rc::new(RefCell::new(Vec::new()));
        let dispatcher = {
            let queue = queue.clone();
            Dispatcher::new(move |scope, msg| queue.borrow_mut().push((scope, msg)))
        };
        let link: Link<Msg> = Link::new(ScopeId(1), RuntimeId::next(), dispatcher);
        let handler =
            link.key_observer(|key| matches!(key.code, KeyCode::Enter).then_some(Msg::Ping));

        assert!(!handler.handle(key(KeyCode::Tab)));
        assert!(queue.borrow().is_empty());
        assert!(!handler.handle(key(KeyCode::Enter)));
        assert_eq!(queue.borrow().len(), 1);
    }

    #[test]
    fn key_handler_returns_true_when_message_emitted() {
        let queue: TestQueue = Rc::new(RefCell::new(Vec::new()));
        let dispatcher = {
            let queue = queue.clone();
            Dispatcher::new(move |scope, msg| queue.borrow_mut().push((scope, msg)))
        };
        let link: Link<Msg> = Link::new(ScopeId(1), RuntimeId::next(), dispatcher);
        let handler = link.key_handler(|key| match key.code {
            KeyCode::Enter => Some(Msg::Ping),
            _ => None,
        });

        assert!(handler.handle(key(KeyCode::Enter)));
        assert_eq!(queue.borrow().len(), 1);
        assert!(!handler.handle(key(KeyCode::Tab)));
        assert_eq!(queue.borrow().len(), 1);
    }

    #[test]
    fn command_wake_coalesces_and_is_consumed_by_wait() {
        let wake = super::CommandWake::default();
        assert!(!wake.wait(std::time::Duration::ZERO));
        wake.notify();
        wake.notify();
        assert!(wake.wait(std::time::Duration::ZERO));
        assert!(!wake.wait(std::time::Duration::ZERO));

        let notifier = wake.clone();
        let thread = std::thread::spawn(move || notifier.notify());
        assert!(wake.wait(std::time::Duration::from_secs(1)));
        thread.join().unwrap();
    }

    #[test]
    fn command_link_can_be_shared_with_async_runtimes() {
        fn assert_traits<T: Send + Sync + Clone + 'static>() {}

        assert_traits::<CommandLink<std::sync::mpsc::Receiver<()>>>();
    }
}
