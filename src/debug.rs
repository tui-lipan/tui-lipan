//! Debug and diagnostic utilities.
//!
//! This module provides counters and metrics for debugging rendering behavior.
//! These are intended for diagnostic purposes and should not be used in production.

#[cfg(feature = "devtools")]
use std::cell::{Cell, RefCell};
#[cfg(feature = "devtools")]
use std::collections::VecDeque;
use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::fs::OpenOptions;
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
#[cfg(feature = "devtools")]
use std::sync::{Arc, OnceLock, Weak};

/// Global counter for mouse events processed by the framework.
///
/// This counter is incremented every time a mouse event is received and processed,
/// regardless of whether it triggers a render.
///
/// # Example
///
/// ```rust,ignore
/// use tui_lipan::debug;
///
/// let count = debug::mouse_events_processed();
/// ```
static MOUSE_EVENTS_PROCESSED: AtomicUsize = AtomicUsize::new(0);

const DEBUG_ENV: &str = "TUI_LIPAN_DEBUG";
const DEBUG_FILE_ENV: &str = "TUI_LIPAN_DEBUG_FILE";

static DEBUG_ENABLED: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "devtools")]
thread_local! {
    static DEVTOOLS_LOG_SUPPRESSED: Cell<bool> = const { Cell::new(false) };
    static LOG_CONTEXT: RefCell<LogContext> = const { RefCell::new(LogContext::Terminal) };
}

/// RAII guard that suppresses `debug_log!` → devtools-panel routing for the
/// current thread until dropped. File/stderr logging is unaffected.
///
/// Obtain via [`suppress_devtools_log`].
#[cfg(feature = "devtools")]
pub(crate) struct DevtoolsLogGuard(bool);

#[cfg(feature = "devtools")]
impl Drop for DevtoolsLogGuard {
    fn drop(&mut self) {
        DEVTOOLS_LOG_SUPPRESSED.set(self.0);
    }
}

/// Suppress routing of `debug_log!` entries to the devtools panel for the
/// current thread until the returned guard is dropped.
///
/// Use this around framework-internal hot paths (animation ticker, cursor
/// blink) so their logs don't appear in the user-facing devtools log view.
#[cfg(feature = "devtools")]
pub(crate) fn suppress_devtools_log() -> DevtoolsLogGuard {
    DevtoolsLogGuard(DEVTOOLS_LOG_SUPPRESSED.replace(true))
}

/// Origin of a `debug_log!` line, used by devtools to optionally hide noisy
/// framework-internal logging from the user-facing log view.
///
/// Framework-internal call sites use `internal_log!` (→ [`LogSource::Framework`]);
/// application code uses the public [`debug_log!`](crate::debug_log) macro (→ [`LogSource::App`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogSource {
    /// Emitted by tui-lipan itself (input plumbing, dirty tracking, etc.).
    Framework,
    /// Emitted by the host application via `debug_log!`.
    App,
}

#[cfg(feature = "devtools")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DevLogEntry {
    pub(crate) message: String,
    pub(crate) source: LogSource,
}

#[cfg(feature = "devtools")]
impl DevLogEntry {
    fn new(message: String, source: LogSource) -> Self {
        Self { message, source }
    }
}

#[cfg(feature = "devtools")]
type TerminalLogSink = Arc<dyn Fn(DevLogEntry) + Send + Sync>;

#[cfg(feature = "devtools")]
static TERMINAL_LOG_SINK: Mutex<Option<TerminalLogSink>> = Mutex::new(None);
#[cfg(feature = "devtools")]
static HAS_TERMINAL_LOG_SINK: AtomicBool = AtomicBool::new(false);

/// An independently owned log subscription for a hosted runtime.
#[cfg(feature = "devtools")]
pub(crate) struct HostedLogs {
    pub(crate) queue: Arc<Mutex<VecDeque<DevLogEntry>>>,
    pub(crate) wake: OnceLock<crate::callback::CommandWake>,
    ui_thread: std::thread::ThreadId,
}

#[cfg(feature = "devtools")]
impl HostedLogs {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Arc::default(),
            wake: OnceLock::new(),
            ui_thread: std::thread::current().id(),
        })
    }

    fn push(&self, entry: DevLogEntry) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push_back(entry);
        }
        if std::thread::current().id() != self.ui_thread
            && let Some(wake) = self.wake.get()
        {
            wake.notify();
        }
    }
}

#[cfg(feature = "devtools")]
#[derive(Clone)]
pub(crate) enum LogContext {
    Terminal,
    // Empty for a host with logs disabled. Weak so a command cannot keep a window subscribed.
    Hosted(Weak<HostedLogs>),
}

#[cfg(feature = "devtools")]
impl LogContext {
    pub(crate) fn hosted(logs: Option<&Arc<HostedLogs>>) -> Self {
        Self::Hosted(logs.map_or_else(Weak::new, Arc::downgrade))
    }

    pub(crate) fn current() -> Self {
        LOG_CONTEXT.with(|context| context.borrow().clone())
    }

    pub(crate) fn enter(self) -> LogContextGuard {
        LogContextGuard {
            previous: LOG_CONTEXT.replace(self),
            suppressed: DEVTOOLS_LOG_SUPPRESSED.replace(false),
        }
    }
}

#[cfg(feature = "devtools")]
pub(crate) struct LogContextGuard {
    previous: LogContext,
    suppressed: bool,
}

#[cfg(feature = "devtools")]
impl Drop for LogContextGuard {
    fn drop(&mut self) {
        LOG_CONTEXT.replace(std::mem::replace(&mut self.previous, LogContext::Terminal));
        DEVTOOLS_LOG_SUPPRESSED.set(self.suppressed);
    }
}

#[cfg(feature = "devtools")]
pub(crate) struct TerminalLogSubscription(TerminalLogSink);

#[cfg(feature = "devtools")]
impl Drop for TerminalLogSubscription {
    fn drop(&mut self) {
        if let Ok(mut slot) = TERMINAL_LOG_SINK.lock()
            && slot.as_ref().is_some_and(|sink| Arc::ptr_eq(sink, &self.0))
        {
            *slot = None;
            HAS_TERMINAL_LOG_SINK.store(false, Ordering::Relaxed);
        }
    }
}

#[cfg(feature = "devtools")]
pub(crate) fn subscribe_terminal_logs(
    sink: impl Fn(DevLogEntry) + Send + Sync + 'static,
) -> TerminalLogSubscription {
    let sink: TerminalLogSink = Arc::new(sink);
    if let Ok(mut slot) = TERMINAL_LOG_SINK.lock() {
        *slot = Some(sink.clone());
        HAS_TERMINAL_LOG_SINK.store(true, Ordering::Relaxed);
    }
    TerminalLogSubscription(sink)
}

struct DebugLogger {
    enabled: bool,
    #[cfg(not(target_arch = "wasm32"))]
    file: Option<std::fs::File>,
}

impl DebugLogger {
    fn from_env() -> Self {
        let enabled = std::env::var(DEBUG_ENV).as_deref() == Ok("1");
        #[cfg(not(target_arch = "wasm32"))]
        let file = if enabled {
            match std::env::var(DEBUG_FILE_ENV) {
                Ok(path) => {
                    let path = path.trim();
                    if path.is_empty() {
                        None
                    } else {
                        OpenOptions::new().create(true).append(true).open(path).ok()
                    }
                }
                Err(_) => None,
            }
        } else {
            None
        };

        cfg_select! {
            target_arch = "wasm32" => Self { enabled },
            _ => Self { enabled, file },
        }
    }

    fn log(&mut self, args: fmt::Arguments<'_>) {
        if !self.enabled {
            return;
        }

        let line = format!("{args}");
        eprintln!("{line}");
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(file) = self.file.as_mut() {
            let _ = writeln!(file, "{line}");
        }
        #[cfg(all(target_arch = "wasm32", feature = "web"))]
        {
            use wasm_bindgen::JsValue;
            web_sys::console::log_1(&JsValue::from_str(&line));
        }
    }
}

static DEBUG_LOGGER: LazyLock<Mutex<DebugLogger>> = LazyLock::new(|| {
    let logger = DebugLogger::from_env();
    DEBUG_ENABLED.store(logger.enabled, Ordering::Relaxed);
    Mutex::new(logger)
});

/// Initialize debug logging (reads env and opens file once).
pub(crate) fn init_logging() {
    let _ = LazyLock::force(&DEBUG_LOGGER);
}

/// Returns whether debug logging is enabled.
pub(crate) fn enabled() -> bool {
    DEBUG_ENABLED.load(Ordering::Relaxed)
}

#[cfg(feature = "devtools")]
fn log_to_devtools(source: LogSource, message: impl FnOnce() -> String) {
    if DEVTOOLS_LOG_SUPPRESSED.get() {
        return;
    }
    match LogContext::current() {
        LogContext::Hosted(logs) => {
            if let Some(logs) = logs.upgrade() {
                logs.push(DevLogEntry::new(message(), source));
            }
        }
        LogContext::Terminal if HAS_TERMINAL_LOG_SINK.load(Ordering::Relaxed) => {
            let sink = TERMINAL_LOG_SINK.lock().ok().and_then(|slot| slot.clone());
            if let Some(sink) = sink {
                sink(DevLogEntry::new(message(), source));
            }
        }
        LogContext::Terminal => {}
    }
}

#[doc(hidden)]
pub fn __emit_debug_log(args: fmt::Arguments<'_>) {
    log(args, LogSource::App);
}

#[doc(hidden)]
pub fn __emit_internal_log(args: fmt::Arguments<'_>) {
    log(args, LogSource::Framework);
}

/// Emit a debug log line if enabled.
pub(crate) fn log(args: fmt::Arguments<'_>, source: LogSource) {
    let debug = enabled();
    #[cfg(not(feature = "devtools"))]
    let _ = source;
    #[cfg(feature = "devtools")]
    let mut formatted = None;
    #[cfg(feature = "devtools")]
    log_to_devtools(source, || {
        let message = args.to_string();
        if debug {
            formatted = Some(message.clone());
        }
        message
    });

    if debug && let Ok(mut logger) = DEBUG_LOGGER.lock() {
        #[cfg(feature = "devtools")]
        if let Some(message) = formatted {
            logger.log(format_args!("{message}"));
            return;
        }
        logger.log(args);
    }
}

/// Debug logging macro (enabled by TUI_LIPAN_DEBUG=1).
#[macro_export]
macro_rules! debug_log {
    ($($arg:tt)*) => {
        $crate::debug::__emit_debug_log(::std::format_args!($($arg)*))
    };
}

/// Framework-internal logging macro.
///
/// Identical to [`debug_log!`] but tags the line as [`LogSource::Framework`] so
/// the devtools log view can filter it out from host-application logs. Use this
/// (not `debug_log!`) for all logging inside tui-lipan itself.
macro_rules! internal_log {
    ($($arg:tt)*) => {
        $crate::debug::__emit_internal_log(::std::format_args!($($arg)*))
    };
}

pub(crate) use internal_log;

/// Increment the mouse events processed counter.
pub(crate) fn increment_mouse_events() {
    MOUSE_EVENTS_PROCESSED.fetch_add(1, Ordering::Relaxed);
}

/// Get the total number of mouse events processed.
///
/// This includes all mouse events (move, click, drag, scroll) that the framework
/// has received and processed, even if they didn't trigger a render.
pub fn mouse_events_processed() -> usize {
    MOUSE_EVENTS_PROCESSED.load(Ordering::Relaxed)
}

/// Reset the mouse events counter to zero.
///
/// This is useful when starting a new measurement period.
pub fn reset_mouse_events() {
    MOUSE_EVENTS_PROCESSED.store(0, Ordering::Relaxed);
}

#[cfg(all(test, feature = "devtools", not(target_arch = "wasm32")))]
mod devtools_tests {
    use super::*;

    #[test]
    fn terminal_logs_include_background_threads_until_unsubscribed() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let subscription = subscribe_terminal_logs({
            let seen = seen.clone();
            move |entry| seen.lock().unwrap().push(entry)
        });

        std::thread::spawn(|| log(format_args!("terminal worker"), LogSource::App))
            .join()
            .unwrap();
        drop(subscription);
        log(format_args!("after unsubscribe"), LogSource::App);

        let seen = seen.lock().unwrap();
        assert!(seen.iter().any(|entry| entry.message == "terminal worker"));
        assert!(
            !seen
                .iter()
                .any(|entry| entry.message == "after unsubscribe")
        );
    }
}
