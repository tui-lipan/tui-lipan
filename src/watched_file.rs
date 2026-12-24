//! Typed values parsed from a file that can change while the app runs.

use std::cell::Cell;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;

use crate::callback::Link;
use crate::core::component::Command;

#[cfg(any(feature = "file-tree-watch", feature = "theme-reload"))]
pub(crate) mod path_watcher;
#[cfg(not(target_arch = "wasm32"))]
mod watch;

const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(15);
const DEFAULT_RETRY_FOR: Duration = Duration::from_millis(150);

type Parser<T> = Arc<dyn Fn(&str) -> Result<T, Arc<dyn Error + Send + Sync>> + Send + Sync>;
type Loaded<T> = Result<Box<(T, LoadTiming)>, WatchedFileError>;

/// A value parsed from a file, updated in place while the app keeps running.
///
/// Keep one in component state for view data such as layout, labels, colors or control order.
/// Drafts, focus and selections live elsewhere in the component, so a new value leaves them alone.
/// A file that cannot be read or parsed sets [`error`](Self::error) and keeps the last good
/// [`value`](Self::value).
///
/// Creating one performs no I/O. [`load`](Self::load) reads the file on the calling thread.
/// [`watch`](Self::watch) reads and parses later saves on its own thread, which stops when this
/// value is dropped. An app that calls neither keeps the initial value, so a release build can
/// embed its view data and skip both.
///
/// # Example
///
/// ```no_run
/// use tui_lipan::prelude::*;
/// use tui_lipan::{FileChange, WatchedFile};
///
/// const TITLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/title.txt");
///
/// fn parse(text: &str) -> std::result::Result<String, &'static str> {
///     match text.trim() {
///         "" => Err("the title is empty"),
///         title => Ok(title.to_owned()),
///     }
/// }
///
/// struct App;
///
/// #[derive(Clone, Debug)]
/// enum Msg {
///     Title(FileChange<String>),
/// }
///
/// impl Component for App {
///     type Properties = ();
///     type State = WatchedFile<String>;
///     type Message = Msg;
///
///     fn create_state(&self, _props: &()) -> Self::State {
///         WatchedFile::new(TITLE, "Untitled".to_owned(), parse)
///     }
///
///     fn init(&mut self, ctx: &mut Context<Self>) -> Update {
///         if !cfg!(debug_assertions) {
///             return Update::none();
///         }
///         ctx.state.load();
///         Update::full_with_command(ctx.state.watch(ctx.link(), Msg::Title))
///     }
///
///     fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
///         match msg {
///             Msg::Title(change) => {
///                 if ctx.state.apply(change) {
///                     Update::full()
///                 } else {
///                     Update::none()
///                 }
///             }
///         }
///     }
///
///     fn view(&self, ctx: &Context<Self>) -> Element {
///         let footer = ctx.state.error().map(ToString::to_string).unwrap_or_default();
///         Frame::new()
///             .title(ctx.state.value().clone())
///             .footer_left(footer)
///             .into()
///     }
/// }
/// ```
///
/// # Platforms
///
/// Watching polls the file by default, reading it about every 15 ms. With the `file-tree-watch`
/// or `theme-reload` feature it waits for operating system notifications instead. It
/// switches to polling for good when a directory on the path is missing or cannot be watched, or
/// the system reports an error. Notifications can miss edits made by another computer on a shared
/// drive. Leave both features off to poll there.
///
/// Browsers have no file system. On `wasm32`, `load` and `watch` do nothing and report no error,
/// so shared code shows the initial value.
pub struct WatchedFile<T> {
    path: PathBuf,
    value: T,
    error: Option<WatchedFileError>,
    timing: Option<LoadTiming>,
    parse: Parser<T>,
    debounce: Duration,
    retry_for: Duration,
    latest: Arc<Mutex<Latest>>,
    applied: u64,
    watch: Cell<Option<StopOnDrop>>,
}

impl<T> WatchedFile<T> {
    /// Describe a file and the value to use until it loads.
    ///
    /// `parse` also validates: return an error for any value the view cannot show. It runs on the
    /// UI thread for [`load`](Self::load) and on the watching thread for later saves. An empty
    /// file is an error and never reaches it.
    pub fn new<E>(
        path: impl Into<PathBuf>,
        initial: T,
        parse: impl Fn(&str) -> Result<T, E> + Send + Sync + 'static,
    ) -> Self
    where
        E: Into<Box<dyn Error + Send + Sync>>,
    {
        Self {
            path: path.into(),
            value: initial,
            error: None,
            timing: None,
            parse: Arc::new(move |text| parse(text).map_err(|err| Arc::from(err.into()))),
            debounce: DEFAULT_DEBOUNCE,
            retry_for: DEFAULT_RETRY_FOR,
            latest: Arc::default(),
            applied: 0,
            watch: Cell::new(None),
        }
    }

    /// Wait for this long without another write before reading a changed file. Defaults to 15 ms.
    ///
    /// When polling, this is instead the time between reads, with a 15 ms minimum.
    /// Set it before [`watch`](Self::watch).
    pub fn debounce(mut self, debounce: Duration) -> Self {
        self.debounce = debounce;
        self
    }

    /// Keep retrying a failed load for this long before reporting it. Defaults to 150 ms.
    ///
    /// This hides the moment when an editor has truncated, removed or half written the file.
    /// It applies to saves seen by [`watch`](Self::watch). [`load`](Self::load) reports at once.
    pub fn retry_for(mut self, retry_for: Duration) -> Self {
        self.retry_for = retry_for;
        self
    }

    /// The watched path, as given to [`new`](Self::new).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The last value that loaded, or the initial value.
    pub fn value(&self) -> &T {
        &self.value
    }

    /// Why the newest contents are not in use. Cleared by the next successful load.
    pub fn error(&self) -> Option<&WatchedFileError> {
        self.error.as_ref()
    }

    /// How long the current value took to read and parse. `None` for the initial value.
    pub fn timing(&self) -> Option<LoadTiming> {
        self.timing
    }

    /// Read the file now, on this thread.
    ///
    /// Call it from `init` so the first frame shows the file, or to reload on request. Changes
    /// the watcher queued before this call are then out of date and [`apply`](Self::apply)
    /// ignores them.
    pub fn load(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (read, sequence) = {
                // Held across the read so the watcher cannot publish newer contents in between.
                let mut latest = lock(&self.latest);
                let read = FileRead::new(&self.path);
                let sequence = latest.publish(read.state);
                (read, sequence)
            };
            let loaded = read.parse(&self.path, &self.parse);
            self.set(sequence, loaded);
        }
    }

    /// Create a command that sends a message for every later change to the file.
    ///
    /// The command starts a thread and returns at once, so watching holds no command worker and
    /// automation still sees the app as idle. The first check catches edits made since
    /// [`load`](Self::load). Calling this again replaces the previous watch.
    #[must_use = "return the command in an `Update` to start watching"]
    pub fn watch<Msg: Send + 'static>(
        &self,
        link: &Link<Msg>,
        message: impl Fn(FileChange<T>) -> Msg + Send + Sync + 'static,
    ) -> Command
    where
        T: Send + 'static,
    {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (signals, inbox) = mpsc::channel();
            self.watch.set(Some(StopOnDrop(signals.clone())));
            let watch = watch::Watch {
                path: self.path.clone(),
                parse: Arc::clone(&self.parse),
                debounce: self.debounce,
                retry_for: self.retry_for,
                latest: Arc::clone(&self.latest),
            };
            link.command(move |link| {
                watch.spawn(signals, inbox, move |change| {
                    link.send_if_not_cancelled(message(change))
                });
            })
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = message;
            link.command(|_| {})
        }
    }

    /// Take a change delivered by [`watch`](Self::watch).
    ///
    /// Returns whether the value or the error changed. A change from another `WatchedFile`, or
    /// one older than the last [`load`](Self::load), is ignored.
    pub fn apply(&mut self, change: FileChange<T>) -> bool {
        if !Arc::ptr_eq(&self.latest, &change.latest) || change.sequence <= self.applied {
            return false;
        }
        self.set(change.sequence, change.loaded);
        true
    }

    fn set(&mut self, sequence: u64, loaded: Loaded<T>) {
        self.applied = sequence;
        match loaded {
            Ok(loaded) => {
                let (value, timing) = *loaded;
                self.value = value;
                self.timing = Some(timing);
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

impl<T: fmt::Debug> fmt::Debug for WatchedFile<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WatchedFile")
            .field("path", &self.path)
            .field("value", &self.value)
            .field("error", &self.error)
            .finish_non_exhaustive()
    }
}

/// A new value or error for a [`WatchedFile`], to pass to [`WatchedFile::apply`].
#[derive(Clone)]
pub struct FileChange<T> {
    latest: Arc<Mutex<Latest>>,
    sequence: u64,
    loaded: Loaded<T>,
}

impl<T> fmt::Debug for FileChange<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileChange")
            .field("error", &self.loaded.as_ref().err())
            .finish_non_exhaustive()
    }
}

/// Why a [`WatchedFile`] could not use the file's contents.
///
/// The message names the file without its directory, so the reason fits in a narrow banner.
/// [`source`](Error::source) is the [`std::io::Error`] from reading or the parser's own error.
#[derive(Clone, Debug, thiserror::Error)]
#[error("`{}`: {source}", .path.file_name().unwrap_or(.path.as_os_str()).display())]
pub struct WatchedFileError {
    path: PathBuf,
    source: Arc<dyn Error + Send + Sync>,
    retries: u32,
}

impl WatchedFileError {
    /// How many times the watcher tried again before reporting this.
    pub fn retries(&self) -> u32 {
        self.retries
    }
}

/// Where the time went when a [`WatchedFile`] loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LoadTiming {
    /// Reading the file.
    pub read: Duration,
    /// Running the parser.
    pub parse: Duration,
    /// Size of the file.
    pub bytes: usize,
}

/// What the file held when it was last loaded or reported, shared with the watching thread.
#[derive(Default)]
struct Latest {
    sequence: u64,
    state: Option<FileState>,
}

impl Latest {
    fn publish(&mut self, state: FileState) -> u64 {
        self.sequence += 1;
        self.state = Some(state);
        self.sequence
    }
}

fn lock(latest: &Mutex<Latest>) -> MutexGuard<'_, Latest> {
    latest.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileState {
    Contents(u64),
    Unreadable(std::io::ErrorKind),
}

/// Stops the watching thread, which waits on the other end of this channel.
struct StopOnDrop(mpsc::Sender<Signal>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let _ = self.0.send(Signal::Stop);
    }
}

enum Signal {
    Stop,
    #[cfg(any(feature = "file-tree-watch", feature = "theme-reload"))]
    File(notify::Result<notify::Event>),
}

#[cfg(not(target_arch = "wasm32"))]
struct FileRead {
    state: FileState,
    contents: std::io::Result<Vec<u8>>,
    duration: Duration,
}

#[cfg(not(target_arch = "wasm32"))]
impl FileRead {
    fn new(path: &Path) -> Self {
        use std::hash::{DefaultHasher, Hasher};

        let start = std::time::Instant::now();
        let contents = std::fs::read(path);
        let duration = start.elapsed();
        let state = match &contents {
            Ok(bytes) => {
                let mut hasher = DefaultHasher::new();
                hasher.write(bytes);
                FileState::Contents(hasher.finish())
            }
            Err(err) => FileState::Unreadable(err.kind()),
        };
        Self {
            state,
            contents,
            duration,
        }
    }

    fn parse<T>(self, path: &Path, parse: &Parser<T>) -> Loaded<T> {
        let error = |source| WatchedFileError {
            path: path.to_path_buf(),
            source,
            retries: 0,
        };
        let bytes = self.contents.map_err(|err| error(Arc::new(err)))?;
        let text = std::str::from_utf8(&bytes).map_err(|err| error(Arc::new(err)))?;
        if text.trim().is_empty() {
            return Err(error(Arc::from(Box::<dyn Error + Send + Sync>::from(
                "the file is empty",
            ))));
        }
        let start = std::time::Instant::now();
        let value = parse(text).map_err(error)?;
        Ok(Box::new((
            value,
            LoadTiming {
                read: self.duration,
                parse: start.elapsed(),
                bytes: bytes.len(),
            },
        )))
    }
}
