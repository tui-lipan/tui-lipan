//! What an app asks of its host.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use super::{Reply, WindowFont, WindowZoom};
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

    /// Notify the user, and answer `clicked` if they click the notification. A host brings the
    /// window forward when it is clicked. One that cannot tell of clicks notifies as
    /// [`notify`](Self::notify) does and leaves `clicked` unanswered.
    fn notify_clickable(&mut self, notification: &Notification, reply: Reply, clicked: Reply) {
        drop(clicked);
        self.notify(notification, reply);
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

    /// Set the effective rendering palette the host uses for symbolic colors, native overlays,
    /// and drag previews without overwriting its observed host palette. Passing `None` reverts to
    /// the host's observed palette. Terminal hosts leave this unsupported.
    fn set_render_palette(&mut self, _palette: Option<HostTerminalColors>) -> ServiceResult {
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

    /// Whether this window's font and zoom can be changed.
    fn supports_window_font(&self) -> bool {
        false
    }

    /// Set the base font, answering with the names of unavailable families after applying fallback.
    fn set_window_font(&mut self, _font: WindowFont, reply: Reply<Vec<String>>) {
        reply.answer(Err(ServiceError::Unsupported));
    }

    /// Change the current window's zoom without changing its base font.
    fn zoom_window(&mut self, _zoom: WindowZoom) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Change this window's background opacity, in `0.0..=1.0`.
    fn set_background_opacity(&mut self, _opacity: f32) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Change this window's padding around the cell grid, in logical pixels.
    fn set_window_padding(&mut self, _horizontal: u16, _vertical: u16) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Change this window's fullscreen state.
    fn set_fullscreen(&mut self, _fullscreen: WindowFullscreen) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Whether the host can open and manage additional OS windows.
    fn supports_windows(&self) -> bool {
        false
    }

    /// The [`HostWindowId`] of the window these services belong to, on hosts that manage windows.
    fn window_id(&self) -> Option<HostWindowId> {
        None
    }

    /// Open a new OS window described by `request`, answering with its [`HostWindowId`].
    fn open_window(&mut self, _request: WindowRequest, reply: Reply<HostWindowId>) {
        reply.answer(Err(ServiceError::Unsupported));
    }

    /// Bring window `id` to the front and give it input focus.
    fn focus_window(&mut self, _id: HostWindowId) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }

    /// Close window `id`.
    fn close_window(&mut self, _id: HostWindowId) -> ServiceResult {
        Err(ServiceError::Unsupported)
    }
}

/// A host that can do nothing but show frames.
impl HostServices for () {}

impl HostServices for Box<dyn HostServices> {
    fn has_primary_selection(&self) -> bool {
        (**self).has_primary_selection()
    }

    fn read_clipboard(
        &mut self,
        selection: ClipboardSelection,
        format: ClipboardFormat,
        reply: Reply<Option<ClipboardContent>>,
    ) {
        (**self).read_clipboard(selection, format, reply);
    }

    fn write_clipboard(
        &mut self,
        selection: ClipboardSelection,
        content: ClipboardContent,
        reply: Reply,
    ) {
        (**self).write_clipboard(selection, content, reply);
    }

    fn set_title(&mut self, title: &str) -> ServiceResult {
        (**self).set_title(title)
    }

    fn activate(&mut self, token: Option<ActivationToken>, reply: Reply<ActivationOutcome>) {
        (**self).activate(token, reply);
    }

    fn set_pointer(&mut self, shape: Option<PointerShape>) -> ServiceResult {
        (**self).set_pointer(shape)
    }

    fn set_caret_area(&mut self, area: Option<Rect>) -> ServiceResult {
        (**self).set_caret_area(area)
    }

    fn notify(&mut self, notification: &Notification, reply: Reply) {
        (**self).notify(notification, reply);
    }

    fn notify_clickable(&mut self, notification: &Notification, reply: Reply, clicked: Reply) {
        (**self).notify_clickable(notification, reply, clicked);
    }

    fn open_url(&mut self, url: &str, reply: Reply) {
        (**self).open_url(url, reply);
    }

    fn ring_bell(&mut self) -> ServiceResult {
        (**self).ring_bell()
    }

    fn color_scheme(&mut self) -> ServiceResult<ColorScheme> {
        (**self).color_scheme()
    }

    fn palette(&mut self) -> ServiceResult<HostTerminalColors> {
        (**self).palette()
    }

    fn set_render_palette(&mut self, palette: Option<HostTerminalColors>) -> ServiceResult {
        (**self).set_render_palette(palette)
    }

    fn supports_drag_and_drop(&self) -> bool {
        (**self).supports_drag_and_drop()
    }

    fn drag_and_drop(&mut self, command: &TaggedCommand) -> ServiceResult {
        (**self).drag_and_drop(command)
    }

    fn supports_window_font(&self) -> bool {
        (**self).supports_window_font()
    }

    fn set_window_font(&mut self, font: WindowFont, reply: Reply<Vec<String>>) {
        (**self).set_window_font(font, reply);
    }

    fn zoom_window(&mut self, zoom: WindowZoom) -> ServiceResult {
        (**self).zoom_window(zoom)
    }

    fn set_background_opacity(&mut self, opacity: f32) -> ServiceResult {
        (**self).set_background_opacity(opacity)
    }

    fn set_window_padding(&mut self, horizontal: u16, vertical: u16) -> ServiceResult {
        (**self).set_window_padding(horizontal, vertical)
    }

    fn set_fullscreen(&mut self, fullscreen: WindowFullscreen) -> ServiceResult {
        (**self).set_fullscreen(fullscreen)
    }

    fn supports_windows(&self) -> bool {
        (**self).supports_windows()
    }

    fn window_id(&self) -> Option<HostWindowId> {
        (**self).window_id()
    }

    fn open_window(&mut self, request: WindowRequest, reply: Reply<HostWindowId>) {
        (**self).open_window(request, reply);
    }

    fn focus_window(&mut self, id: HostWindowId) -> ServiceResult {
        (**self).focus_window(id)
    }

    fn close_window(&mut self, id: HostWindowId) -> ServiceResult {
        (**self).close_window(id)
    }
}

/// A requested change to the current window's fullscreen state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowFullscreen {
    /// Enter fullscreen mode.
    Enter,
    /// Exit fullscreen mode.
    Exit,
    /// Toggle between windowed and fullscreen mode.
    Toggle,
}

/// Identifies an OS window managed by a multi-window host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostWindowId(pub u64);

/// Initial size requested for a new host window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowSizeHint {
    /// Size the window to fit `(columns, rows)` at the host's cell metrics.
    Cells {
        /// Requested width in columns.
        columns: u16,
        /// Requested height in rows.
        rows: u16,
    },
    /// Size the window to explicit logical pixels.
    Logical {
        /// Requested width in logical pixels.
        width: f64,
        /// Requested height in logical pixels.
        height: f64,
    },
}

#[cfg(not(target_arch = "wasm32"))]
type WindowComponentFactory = Box<
    dyn FnOnce(super::HostProfile, Box<dyn HostServices>) -> crate::Result<super::BoxedHostedApp>,
>;

/// What a newly opened host window mounts.
///
/// Applications either supply a component builder ([`Self::Component`]) that any multi-window host
/// can mount directly, or an opaque application payload ([`Self::Opaque`]) interpreted by a custom
/// embedder.
pub enum WindowContent {
    /// Opaque application-defined value interpreted by the host.
    Opaque(Box<dyn Any>),
    /// Type-erased [`HostedApp`](super::HostedApp) factory built with the host's profile and
    /// services.
    #[cfg(not(target_arch = "wasm32"))]
    Component(WindowComponentFactory),
}

impl fmt::Debug for WindowContent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opaque(_) => f.write_str("WindowContent::Opaque(..)"),
            #[cfg(not(target_arch = "wasm32"))]
            Self::Component(_) => f.write_str("WindowContent::Component(..)"),
        }
    }
}

/// Description of a new OS window requested through [`HostHandle::open_window`](super::HostHandle::open_window).
#[derive(Debug)]
pub struct WindowRequest {
    /// Optional initial window title.
    pub title: Option<String>,
    /// Optional initial size hint.
    pub size: Option<WindowSizeHint>,
    /// Open with the window's top-left corner at the pointer, where the platform allows placing
    /// windows.
    pub at_pointer: bool,
    /// What the new window mounts.
    pub content: WindowContent,
}

impl WindowRequest {
    /// Request a new window mounting `component` with `props` under `app`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn component<C: crate::core::component::Component + 'static>(
        app: impl Into<crate::App>,
        component: C,
        props: C::Properties,
    ) -> Self {
        let app = app.into();
        Self {
            title: None,
            size: None,
            at_pointer: false,
            content: WindowContent::Component(Box::new(move |profile, services| {
                super::HostedApp::new(app, component, props, profile, services)
                    .map(super::BoxedHostedApp::new)
            })),
        }
    }

    /// Request a new window carrying an opaque application-defined payload.
    pub fn opaque(payload: impl Any + 'static) -> Self {
        Self {
            title: None,
            size: None,
            at_pointer: false,
            content: WindowContent::Opaque(Box::new(payload)),
        }
    }

    /// Set the requested initial window title.
    #[must_use]
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Request an initial size in cell columns and rows.
    #[must_use]
    pub fn cells(mut self, columns: u16, rows: u16) -> Self {
        self.size = Some(WindowSizeHint::Cells { columns, rows });
        self
    }

    /// Open the window with its top-left corner at the pointer, where the platform allows placing
    /// windows.
    #[must_use]
    pub fn at_pointer(mut self) -> Self {
        self.at_pointer = true;
        self
    }

    /// Request an initial size in logical pixels.
    #[must_use]
    pub fn logical_size(mut self, width: f64, height: f64) -> Self {
        self.size = Some(WindowSizeHint::Logical { width, height });
        self
    }

    /// Mount a [`WindowContent::Component`] request into a [`BoxedHostedApp`](super::BoxedHostedApp).
    /// Returns `None` if this request carries an [`WindowContent::Opaque`] payload instead.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn mount(
        self,
        profile: super::HostProfile,
        services: Box<dyn HostServices>,
    ) -> Option<crate::Result<super::BoxedHostedApp>> {
        match self.content {
            WindowContent::Component(factory) => Some(factory(profile, services)),
            WindowContent::Opaque(_) => None,
        }
    }

    /// Extract the opaque payload if this request was built with [`Self::opaque`] for `T`.
    pub fn into_opaque<T: 'static>(self) -> Result<Box<T>, Self> {
        let Self {
            title,
            size,
            at_pointer,
            content,
        } = self;
        match content {
            WindowContent::Opaque(value) => match value.downcast::<T>() {
                Ok(typed) => Ok(typed),
                Err(original) => Err(Self {
                    title,
                    size,
                    at_pointer,
                    content: WindowContent::Opaque(original),
                }),
            },
            #[cfg(not(target_arch = "wasm32"))]
            other => Err(Self {
                title,
                size,
                at_pointer,
                content: other,
            }),
        }
    }
}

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
    /// [`HostServices::open_window`].
    OpenWindow {
        /// Requested initial window title, if any.
        title: Option<String>,
        /// Requested initial window size, if any.
        size: Option<WindowSizeHint>,
    },
    /// [`HostServices::focus_window`].
    FocusWindow(HostWindowId),
    /// [`HostServices::close_window`].
    CloseWindow(HostWindowId),
    /// [`HostServices::set_background_opacity`].
    BackgroundOpacity(f32),
    /// [`HostServices::set_window_padding`].
    WindowPadding {
        /// Horizontal padding in logical pixels.
        horizontal: u16,
        /// Vertical padding in logical pixels.
        vertical: u16,
    },
    /// [`HostServices::set_fullscreen`].
    Fullscreen(WindowFullscreen),
}

/// A host for tests, which does all it is asked by writing it down, and keeps what is copied to
/// paste and the notifications that can be clicked. Clones share them.
#[derive(Clone, Debug, Default)]
pub struct RecordingHost {
    calls: Rc<RefCell<Vec<HostCall>>>,
    clickable: Rc<RefCell<Vec<Option<Reply>>>>,
    copied: Rc<RefCell<Vec<(ClipboardSelection, ClipboardContent)>>>,
    next_window_id: Rc<Cell<u64>>,
    render_palette: Rc<Cell<Option<HostTerminalColors>>>,
    render_palette_updates: Rc<Cell<usize>>,
}

impl RecordingHost {
    /// What the host was asked for since the last call, in order.
    pub fn take(&self) -> Vec<HostCall> {
        self.calls.take()
    }

    /// The latest effective rendering palette sent via [`HostServices::set_render_palette`].
    pub fn render_palette(&self) -> Option<HostTerminalColors> {
        self.render_palette.get()
    }

    /// How many times [`HostServices::set_render_palette`] was called.
    pub fn render_palette_updates(&self) -> usize {
        self.render_palette_updates.get()
    }

    /// Click the `nth` clickable notification, counting from 0 in the order they came. Whether
    /// there was one not clicked yet.
    pub fn click_notification(&self, nth: usize) -> bool {
        let clicked = self
            .clickable
            .borrow_mut()
            .get_mut(nth)
            .and_then(Option::take);
        clicked.map(|reply| reply.answer(Ok(()))).is_some()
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

    fn notify_clickable(&mut self, notification: &Notification, reply: Reply, clicked: Reply) {
        self.clickable.borrow_mut().push(Some(clicked));
        self.notify(notification, reply);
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

    fn supports_windows(&self) -> bool {
        true
    }

    /// The recording host is window 0; the windows it opens count up from 1.
    fn window_id(&self) -> Option<HostWindowId> {
        Some(HostWindowId(0))
    }

    fn open_window(&mut self, request: WindowRequest, reply: Reply<HostWindowId>) {
        let next = self.next_window_id.get().saturating_add(1);
        self.next_window_id.set(next);
        let id = HostWindowId(next);
        reply.answer(
            self.record(HostCall::OpenWindow {
                title: request.title,
                size: request.size,
            })
            .map(|()| id),
        );
    }

    fn focus_window(&mut self, id: HostWindowId) -> ServiceResult {
        self.record(HostCall::FocusWindow(id))
    }

    fn close_window(&mut self, id: HostWindowId) -> ServiceResult {
        self.record(HostCall::CloseWindow(id))
    }

    fn set_background_opacity(&mut self, opacity: f32) -> ServiceResult {
        self.record(HostCall::BackgroundOpacity(opacity))
    }

    fn set_window_padding(&mut self, horizontal: u16, vertical: u16) -> ServiceResult {
        self.record(HostCall::WindowPadding {
            horizontal,
            vertical,
        })
    }

    fn set_fullscreen(&mut self, fullscreen: WindowFullscreen) -> ServiceResult {
        self.record(HostCall::Fullscreen(fullscreen))
    }

    fn set_render_palette(&mut self, palette: Option<HostTerminalColors>) -> ServiceResult {
        self.render_palette.set(palette);
        self.render_palette_updates
            .set(self.render_palette_updates.get().saturating_add(1));
        Ok(())
    }
}
