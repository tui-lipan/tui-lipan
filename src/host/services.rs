//! What an app asks of its host.

use std::cell::RefCell;
use std::rc::Rc;

use super::Reply;
use crate::clipboard::ClipboardContent;
use crate::dnd::TaggedCommand;
use crate::style::{ColorScheme, HostTerminalColors, PointerShape, Rect};

/// The result of asking a host for something.
pub type ServiceResult<T = ()> = Result<T, ServiceError>;

/// Why a host did not do what it was asked.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ServiceError {
    /// The host has no such thing.
    #[error("the host does not support this")]
    Unsupported,
    /// It is not allowed, and the host was not asked.
    #[error("refused: {0}")]
    Refused(&'static str),
    /// The host tried and could not.
    #[error("the host failed: {0}")]
    Failed(String),
}

/// A launch token issued by a desktop compositor or window manager.
#[derive(Clone, PartialEq, Eq)]
pub struct ActivationToken(String);

impl ActivationToken {
    /// Wrap the token delivered by the windowing system. Its contents are opaque to the app.
    pub fn new(token: String) -> Self {
        Self(token)
    }

    /// The original token, for transfer to the host or an existing instance.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume the wrapper when handing the token to the windowing system.
    pub fn into_string(self) -> String {
        self.0
    }
}

impl std::fmt::Debug for ActivationToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActivationToken").finish_non_exhaustive()
    }
}

/// How the window host answered an activation request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ActivationOutcome {
    /// The window has keyboard focus.
    Activated,
    /// The host asked the window system to draw attention to the window.
    AttentionRequested,
}

/// What a host can do besides showing frames.
///
/// Every method says [`ServiceError::Unsupported`] unless a host implements it. What an app may ask
/// for, and what a program in a pane may, is decided before any of them is called.
pub trait HostServices {
    /// Whether there is a primary selection besides the clipboard. Asked for once, when the app
    /// starts.
    fn has_primary_selection(&self) -> bool {
        false
    }

    /// Read a selection in one format, `None` when it has nothing in it. Another program may have to
    /// be asked, so the answer need not come at once; the host decides how long it is waited for.
    fn read_clipboard(
        &mut self,
        _selection: ClipboardSelection,
        _format: ClipboardFormat,
        reply: Reply<Option<ClipboardContent>>,
    ) {
        reply.answer(Err(ServiceError::Unsupported));
    }

    /// Put something on a selection.
    fn write_clipboard(
        &mut self,
        _selection: ClipboardSelection,
        _content: ClipboardContent,
        reply: Reply,
    ) {
        reply.answer(Err(ServiceError::Unsupported));
    }

    /// Show `title` as the host's.
    fn set_title(&mut self, _title: &str) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Bring the app's window forward using the launch token when the host needs one.
    fn activate(&mut self, _token: Option<ActivationToken>, reply: Reply<ActivationOutcome>) {
        reply.answer(Err(ServiceError::Unsupported));
    }

    /// Show the pointer as `shape`, or as the host's own.
    fn set_pointer(&mut self, _shape: Option<PointerShape>) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Text is entered at `area`, in cells, or nowhere. An input method opens beside it. Unlike the
    /// cursor of a frame, it stays while that blinks.
    fn set_caret_area(&mut self, _area: Option<Rect>) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Notify the user.
    fn notify(&mut self, _notification: &Notification, reply: Reply) {
        reply.answer(Err(ServiceError::Unsupported));
    }

    /// Open `url` in what the user opens such with.
    fn open_url(&mut self, _url: &str, reply: Reply) {
        reply.answer(Err(ServiceError::Unsupported));
    }

    /// Ring the bell.
    fn ring_bell(&mut self) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Whether the host is light or dark. A host that can tell when that changes sends
    /// [`HostEvent::ColorScheme`](super::HostEvent::ColorScheme).
    fn color_scheme(&mut self) -> ServiceResult<ColorScheme> {
        Err(ServiceError::Unsupported)
    }

    /// The colors the host draws symbolic ones with. A host that can tell when they change sends
    /// [`HostEvent::Palette`](super::HostEvent::Palette).
    fn palette(&mut self) -> ServiceResult<HostTerminalColors> {
        Err(ServiceError::Unsupported)
    }

    /// Whether drags and drops can reach the app. Asked for once, when it starts.
    fn supports_drag_and_drop(&self) -> bool {
        false
    }

    /// Follow a drag-and-drop command. What comes of it is told with
    /// [`HostEvent::DragAndDrop`](super::HostEvent::DragAndDrop).
    fn drag_and_drop(&mut self, _command: &TaggedCommand) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }
}

/// A host that can do nothing but show frames.
impl HostServices for () {}

/// What a program copies to and pastes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClipboardSelection {
    /// What is copied and pasted on request.
    #[default]
    Clipboard,
    /// What was selected last, on hosts that have it.
    Primary,
}

/// What kind of thing is read from a [`ClipboardSelection`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ClipboardFormat {
    /// [`ClipboardContent::Text`].
    Text,
    /// [`ClipboardContent::Image`].
    Image,
    /// [`ClipboardContent::Files`].
    Files,
}

impl ClipboardFormat {
    pub(crate) fn of(content: &ClipboardContent) -> Self {
        match content {
            ClipboardContent::Text(_) => Self::Text,
            ClipboardContent::Image(_) => Self::Image,
            ClipboardContent::Files(_) => Self::Files,
        }
    }
}

/// Something to tell the user outside the app.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Notification {
    /// What it is about.
    pub title: String,
    /// What it says.
    pub body: String,
}

impl Notification {
    /// A notification.
    pub fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
        }
    }
}

/// Something a host was asked for.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostCall {
    /// [`HostServices::set_title`].
    Title(String),
    /// [`HostServices::activate`].
    Activate(Option<ActivationToken>),
    /// [`HostServices::set_pointer`].
    Pointer(Option<PointerShape>),
    /// [`HostServices::set_caret_area`].
    CaretArea(Option<Rect>),
    /// [`HostServices::notify`].
    Notify(Notification),
    /// [`HostServices::open_url`].
    OpenUrl(String),
    /// [`HostServices::ring_bell`].
    RingBell,
    /// [`HostServices::drag_and_drop`].
    DragAndDrop(TaggedCommand),
}

/// A host for tests, which does all it is asked by writing it down, and keeps what is copied to
/// paste. Clones share both.
#[derive(Clone, Debug, Default)]
pub struct RecordingHost {
    calls: Rc<RefCell<Vec<HostCall>>>,
    copied: Rc<RefCell<Vec<(ClipboardSelection, ClipboardContent)>>>,
}

impl RecordingHost {
    /// What the host was asked for since the last call, in order.
    pub fn take(&self) -> Vec<HostCall> {
        self.calls.take()
    }

    fn record(&self, call: HostCall) -> ServiceResult {
        self.calls.borrow_mut().push(call);
        Ok(())
    }
}

impl HostServices for RecordingHost {
    fn set_title(&mut self, title: &str) -> ServiceResult {
        self.record(HostCall::Title(title.to_owned()))
    }

    fn activate(&mut self, token: Option<ActivationToken>, reply: Reply<ActivationOutcome>) {
        reply.answer(
            self.record(HostCall::Activate(token))
                .map(|()| ActivationOutcome::Activated),
        );
    }

    fn set_pointer(&mut self, shape: Option<PointerShape>) -> ServiceResult {
        self.record(HostCall::Pointer(shape))
    }

    fn set_caret_area(&mut self, area: Option<Rect>) -> ServiceResult {
        self.record(HostCall::CaretArea(area))
    }

    fn notify(&mut self, notification: &Notification, reply: Reply) {
        reply.answer(self.record(HostCall::Notify(notification.clone())));
    }

    fn open_url(&mut self, url: &str, reply: Reply) {
        reply.answer(self.record(HostCall::OpenUrl(url.to_owned())));
    }

    fn has_primary_selection(&self) -> bool {
        true
    }

    fn read_clipboard(
        &mut self,
        selection: ClipboardSelection,
        format: ClipboardFormat,
        reply: Reply<Option<ClipboardContent>>,
    ) {
        let copied = self.copied.borrow();
        let content = copied
            .iter()
            .rev()
            .find(|(of, content)| *of == selection && ClipboardFormat::of(content) == format);
        reply.answer(Ok(content.map(|(_, content)| content.clone())));
    }

    fn write_clipboard(
        &mut self,
        selection: ClipboardSelection,
        content: ClipboardContent,
        reply: Reply,
    ) {
        self.copied.borrow_mut().push((selection, content));
        reply.answer(Ok(()));
    }

    fn ring_bell(&mut self) -> ServiceResult {
        self.record(HostCall::RingBell)
    }

    fn supports_drag_and_drop(&self) -> bool {
        true
    }

    fn drag_and_drop(&mut self, command: &TaggedCommand) -> ServiceResult {
        self.record(HostCall::DragAndDrop(command.clone()))
    }
}
