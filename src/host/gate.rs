//! What stands between an app and its host.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc;

use super::{
    ActivationOutcome, ActivationToken, ClipboardFormat, ClipboardSelection, HostServices,
    HostWindowId, Notification, Reply, ServiceError, ServiceResult, WindowFont, WindowFullscreen,
    WindowRequest, WindowZoom,
};
use crate::callback::{Callback, CommandWake};
use crate::clipboard::{ClipboardContent, ClipboardHandle};
use crate::utils::open_url::{is_allowed_scheme, parse_scheme};

/// What programs in panes may ask of the host, through the app. They are not trusted: what they
/// print may come from anywhere.
///
/// Whether they may set the clipboard is
/// [`ClipboardConfig::enable_osc52`](crate::ClipboardConfig::enable_osc52).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanePolicy {
    /// Open URLs, such as a link the user clicked. On unless turned off.
    pub urls: bool,
    /// Set the host's title. On unless turned off.
    pub title: bool,
    /// Notify the user. Off unless turned on.
    pub notifications: bool,
    /// Ring the bell. Off unless turned on.
    pub bell: bool,
}

impl Default for PanePolicy {
    fn default() -> Self {
        Self {
            urls: true,
            title: true,
            notifications: false,
            bell: false,
        }
    }
}

/// Who a request comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Origin {
    App,
    Pane,
}

/// An answer on its way to the app's thread.
type Arrived = Box<dyn std::any::Any + Send>;

/// What an answer is for. It runs on the app's thread.
type Then = Box<dyn FnOnce(Arrived)>;

/// The host's services, and what may reach them.
pub(crate) struct HostGate {
    services: RefCell<Box<dyn HostServices>>,
    panes: Cell<PanePolicy>,
    wake: RefCell<Option<CommandWake>>,
    next: Cell<u64>,
    asked: RefCell<HashMap<u64, Then>>,
    answer: mpsc::Sender<(u64, Arrived)>,
    answered: mpsc::Receiver<(u64, Arrived)>,
    report: RefCell<Option<crate::clipboard::ClipboardReporter>>,
}

impl Default for HostGate {
    fn default() -> Self {
        let (answer, answered) = mpsc::channel();
        Self {
            services: RefCell::new(Box::new(())),
            panes: Cell::default(),
            wake: RefCell::default(),
            next: Cell::default(),
            asked: RefCell::default(),
            answer,
            answered,
            report: RefCell::default(),
        }
    }
}

impl HostGate {
    pub(crate) fn set_services(&self, services: Box<dyn HostServices>) {
        self.services.replace(services);
    }

    pub(crate) fn set_pane_policy(&self, policy: PanePolicy) {
        self.panes.set(policy);
    }

    /// Have an answer wake the app.
    pub(crate) fn set_wake(&self, wake: CommandWake) {
        self.wake.replace(Some(wake));
    }

    /// Where a clipboard write that failed later is reported.
    pub(crate) fn set_clipboard_reporter(&self, report: crate::clipboard::ClipboardReporter) {
        self.report.replace(Some(report));
    }

    /// A reply whose answer goes to `then`, on this thread, when [`Self::deliver`] is next called.
    fn reply<T: Send + 'static>(&self, then: impl FnOnce(ServiceResult<T>) + 'static) -> Reply<T> {
        let id = self.next.get();
        self.next.set(id + 1);
        self.asked.borrow_mut().insert(
            id,
            Box::new(move |arrived| {
                if let Ok(result) = arrived.downcast() {
                    then(*result);
                }
            }),
        );
        let (answer, wake) = (self.answer.clone(), self.wake.borrow().clone());
        Reply::new(move |result: ServiceResult<T>| {
            if answer.send((id, Box::new(result))).is_ok()
                && let Some(wake) = wake
            {
                wake.notify();
            }
        })
    }

    /// Hand out the answers that have come.
    pub(crate) fn deliver(&self) {
        // Each reply owns an entry until this thread consumes it.
        if self.asked.borrow().is_empty() {
            return;
        }
        while let Ok((id, arrived)) = self.answered.try_recv() {
            let then = self.asked.borrow_mut().remove(&id);
            if let Some(then) = then {
                then(arrived);
            }
        }
    }

    /// Ask the host for something of the runtime's own. A host that cannot is left at that.
    pub(crate) fn ask<T>(
        &self,
        what: &str,
        ask: impl FnOnce(&mut dyn HostServices) -> ServiceResult<T>,
    ) -> Option<T> {
        match ask(&mut **self.services.borrow_mut()) {
            Ok(answer) => Some(answer),
            Err(error) => {
                crate::debug::internal_log!("[tui-lipan] host: {what}: {error}");
                None
            }
        }
    }

    pub(crate) fn has_primary_selection(&self) -> bool {
        self.services.borrow().has_primary_selection()
    }

    pub(crate) fn read_clipboard(
        &self,
        selection: ClipboardSelection,
        format: ClipboardFormat,
        then: impl FnOnce(ServiceResult<Option<ClipboardContent>>) + 'static,
    ) {
        let reply = self.reply(then);
        self.services
            .borrow_mut()
            .read_clipboard(selection, format, reply);
    }

    pub(crate) fn write_clipboard(
        &self,
        selection: ClipboardSelection,
        content: ClipboardContent,
        done: Option<Callback<ServiceResult<ClipboardSelection>>>,
    ) {
        use crate::clipboard::ClipboardOperation;

        let operation = match (selection, ClipboardFormat::of(&content)) {
            (ClipboardSelection::Primary, _) => ClipboardOperation::WritePrimarySelection,
            (_, ClipboardFormat::Text) => ClipboardOperation::WriteClipboard,
            (_, ClipboardFormat::Image) => ClipboardOperation::WriteImageClipboard,
            (_, ClipboardFormat::Files) => ClipboardOperation::WriteFileClipboard,
        };
        // Only regular clipboard errors go to the general clipboard reporter.
        let report = self.report.borrow().clone();
        let report = report.filter(|_| selection == ClipboardSelection::Clipboard);
        let reply = self.reply(move |result: ServiceResult| {
            if let Some(done) = done {
                done.emit(result.clone().map(|()| selection));
            }
            if let (Err(error), Some(report)) = (result, report) {
                report(match error {
                    ServiceError::Unsupported => crate::ClipboardError::unsupported(operation),
                    error => crate::ClipboardError::provider(operation, error.to_string()),
                });
            }
        });
        self.services
            .borrow_mut()
            .write_clipboard(selection, content, reply);
    }
}

/// Asks the host for things, from [`Context::host`](crate::Context::host).
///
/// A method says whether the request was let through. What came of it may be known only later:
/// [`Self::on_done`].
#[derive(Clone)]
pub struct HostHandle {
    gate: Rc<HostGate>,
    clipboard: ClipboardHandle,
    title: Rc<RefCell<Option<String>>>,
    origin: Origin,
    done: Option<Callback<ServiceResult>>,
}

impl HostHandle {
    pub(crate) fn new(
        gate: Rc<HostGate>,
        clipboard: ClipboardHandle,
        title: Rc<RefCell<Option<String>>>,
    ) -> Self {
        Self {
            gate,
            clipboard,
            title,
            origin: Origin::App,
            done: None,
        }
    }

    /// Ask for what a program in a pane wants, or the user wants of what it printed. The
    /// [`PanePolicy`] decides whether the host hears of it.
    #[must_use]
    pub fn for_pane(&self) -> Self {
        Self {
            origin: Origin::Pane,
            ..self.clone()
        }
    }

    /// Call `done` with what came of [`Self::open_url`] or [`Self::notify`]. Not called for a
    /// request that was refused.
    #[must_use]
    pub fn on_done(&self, done: Callback<ServiceResult>) -> Self {
        Self {
            done: Some(done),
            ..self.clone()
        }
    }

    /// Open `url` in what the user opens such with. Only `http`, `https` and `mailto` are opened.
    pub fn open_url(&self, url: &str) -> ServiceResult {
        if url.chars().any(char::is_control) {
            return Err(ServiceError::Refused("the URL has control characters"));
        }
        if !parse_scheme(url).is_some_and(is_allowed_scheme) {
            return Err(ServiceError::Refused("not a kind of URL that is opened"));
        }
        self.require(|panes| panes.urls)?;
        let reply = self.reply();
        self.gate.services.borrow_mut().open_url(url, reply);
        Ok(())
    }

    /// Notify the user. Control characters are dropped, and a long text is cut.
    pub fn notify(&self, notification: &Notification) -> ServiceResult {
        self.require(|panes| panes.notifications)?;
        let reply = self.reply();
        self.gate
            .services
            .borrow_mut()
            .notify(&clean_notification(notification), reply);
        Ok(())
    }

    /// Notify the user as [`notify`](Self::notify) does, and emit `clicked` if they click the
    /// notification. The host brings the window forward first. Hosts that cannot tell of clicks
    /// never emit it, as in a terminal.
    pub fn notify_clickable(
        &self,
        notification: &Notification,
        clicked: Callback<()>,
    ) -> ServiceResult {
        self.require(|panes| panes.notifications)?;
        let reply = self.reply();
        let clicked = self.gate.reply(move |result: ServiceResult| {
            if result.is_ok() {
                clicked.emit(());
            }
        });
        self.gate.services.borrow_mut().notify_clickable(
            &clean_notification(notification),
            reply,
            clicked,
        );
        Ok(())
    }

    /// Ring the bell.
    pub fn ring_bell(&self) -> ServiceResult {
        self.require(|panes| panes.bell)?;
        self.gate.services.borrow_mut().ring_bell()
    }

    /// Show `title` as the host's with the next frame, as
    /// [`Context::set_title`](crate::Context::set_title) does.
    pub fn set_title(&self, title: &str) -> ServiceResult {
        self.require(|panes| panes.title)?;
        *self.title.borrow_mut() = Some(plain(title, usize::MAX));
        Ok(())
    }

    /// Ask the host to activate this window. A launch token can authorize focus on hosts that
    /// require one. The result arrives through `then` on the app thread. Panes may not activate
    /// the window, and terminal hosts answer [`ServiceError::Unsupported`].
    pub fn activate(
        &self,
        token: Option<ActivationToken>,
        then: Callback<ServiceResult<ActivationOutcome>>,
    ) -> ServiceResult {
        self.require(|_| false)?;
        let reply = self.gate.reply(move |result| then.emit(result));
        self.gate.services.borrow_mut().activate(token, reply);
        Ok(())
    }

    /// Whether this window's font can be changed. Panes cannot change it.
    pub fn supports_window_font(&self) -> bool {
        self.origin == Origin::App && self.gate.services.borrow().supports_window_font()
    }

    /// Set this window's base font. The reply lists any unavailable families.
    pub fn set_window_font(
        &self,
        font: WindowFont,
        then: Callback<ServiceResult<Vec<String>>>,
    ) -> ServiceResult {
        self.require(|_| false)?;
        let reply = self.gate.reply(move |result| then.emit(result));
        self.gate.services.borrow_mut().set_window_font(font, reply);
        Ok(())
    }

    /// Change this window's zoom without changing its configured font size.
    pub fn zoom_window(&self, zoom: WindowZoom) -> ServiceResult {
        self.require(|_| false)?;
        self.gate.services.borrow_mut().zoom_window(zoom)
    }

    /// Change this window's background opacity (`0.0` transparent to `1.0` opaque).
    ///
    /// Out-of-range finite values are clamped to `0.0..=1.0`; non-finite values and pane callers
    /// are refused. Terminal hosts answer [`ServiceError::Unsupported`].
    pub fn set_background_opacity(&self, opacity: f32) -> ServiceResult {
        self.require(|_| false)?;
        if !opacity.is_finite() {
            return Err(ServiceError::Refused("background opacity must be finite"));
        }
        let opacity = opacity.clamp(0.0, 1.0) + 0.0;
        self.gate
            .services
            .borrow_mut()
            .set_background_opacity(opacity)
    }

    /// Change this window's padding around the cell grid, in logical pixels.
    ///
    /// Pane callers are refused and terminal hosts answer [`ServiceError::Unsupported`].
    pub fn set_window_padding(&self, horizontal: u16, vertical: u16) -> ServiceResult {
        self.require(|_| false)?;
        self.gate
            .services
            .borrow_mut()
            .set_window_padding(horizontal, vertical)
    }

    /// Change this window's fullscreen state.
    ///
    /// Pane callers are refused and terminal hosts answer [`ServiceError::Unsupported`].
    pub fn set_fullscreen(&self, fullscreen: WindowFullscreen) -> ServiceResult {
        self.require(|_| false)?;
        self.gate.services.borrow_mut().set_fullscreen(fullscreen)
    }

    /// Whether the host can open additional OS windows. Always `false` for pane callers and
    /// terminal hosts.
    pub fn supports_windows(&self) -> bool {
        self.origin == Origin::App && self.gate.services.borrow().supports_windows()
    }

    /// The [`HostWindowId`] of the window this app runs in, so another window can
    /// [focus](Self::focus_window) it. `None` for pane callers and hosts without windows.
    pub fn window_id(&self) -> Option<HostWindowId> {
        if self.origin != Origin::App {
            return None;
        }
        self.gate.services.borrow().window_id()
    }

    /// Ask the host to open a new OS window described by `request`.
    ///
    /// The assigned [`HostWindowId`] (or [`ServiceError::Unsupported`] on terminal hosts) arrives
    /// through `then` on the app thread. Panes may not open windows.
    pub fn open_window(
        &self,
        mut request: WindowRequest,
        then: Callback<ServiceResult<HostWindowId>>,
    ) -> ServiceResult {
        self.require(|_| false)?;
        if let Some(title) = request.title.as_deref() {
            request.title = Some(plain(title, MAX_TITLE));
        }
        let reply = self.gate.reply(move |result| then.emit(result));
        self.gate.services.borrow_mut().open_window(request, reply);
        Ok(())
    }

    /// Ask the host to focus an open OS window by [`HostWindowId`]. Panes may not manage windows.
    pub fn focus_window(&self, id: HostWindowId) -> ServiceResult {
        self.require(|_| false)?;
        self.gate.services.borrow_mut().focus_window(id)
    }

    /// Ask the host to close an open OS window by [`HostWindowId`]. Panes may not manage windows.
    pub fn close_window(&self, id: HostWindowId) -> ServiceResult {
        self.require(|_| false)?;
        self.gate.services.borrow_mut().close_window(id)
    }

    /// Copy `text` to the host's clipboard. A host that cannot is reported as a failed
    /// [copy](crate::Context::clipboard) is.
    pub fn copy(&self, text: &str) -> ServiceResult {
        let copied = match self.origin {
            Origin::App => self.clipboard.copy(text).map(|()| true),
            Origin::Pane => self.clipboard.accept_osc52_store(text),
        };
        match copied {
            Ok(true) => Ok(()),
            Ok(false) => Err(ServiceError::Refused("panes may not")),
            Err(crate::ClipboardError::Unsupported { .. }) => Err(ServiceError::Unsupported),
            Err(error) => Err(ServiceError::Failed(error.to_string())),
        }
    }

    /// Relay an OSC 52 store to the outer terminal or, on a hosted surface, its clipboard.
    /// This respects the app's OSC 52 policy and does not also update the terminal's local
    /// clipboard provider when the outer terminal accepted the request.
    pub fn relay_clipboard(&self, text: &str) -> ServiceResult {
        if !self.clipboard.osc52_enabled() {
            return Err(ServiceError::Refused("OSC 52 is disabled"));
        }
        self.clipboard.relay_osc52(text);
        Ok(())
    }

    /// Read the host's clipboard, preferring files, then an image, then plain text.
    /// This is the asynchronous counterpart to [`Context::clipboard`](crate::Context::clipboard)'s
    /// rich read. Panes may not read.
    pub fn read_clipboard_content(
        &self,
        then: Callback<ServiceResult<Option<ClipboardContent>>>,
    ) -> ServiceResult {
        self.require(|_| false)?;
        #[cfg(feature = "terminal-core")]
        if let Some(result) = self.clipboard.read_content_at_once() {
            then.emit(result.map_err(|error| match error {
                crate::ClipboardError::Unsupported { .. } => ServiceError::Unsupported,
                error => ServiceError::Failed(error.to_string()),
            }));
            return Ok(());
        }
        read_rich_clipboard(
            &self.gate,
            &[
                ClipboardFormat::Files,
                ClipboardFormat::Image,
                ClipboardFormat::Text,
            ],
            self.clipboard.paste_max_image_bytes(),
            then,
        );
        Ok(())
    }

    /// Read the host's clipboard, and call `then` with what is on it. Panes may not.
    ///
    /// [`Context::clipboard`](crate::Context::clipboard) reads at once, which only a terminal can.
    pub fn read_clipboard(
        &self,
        selection: ClipboardSelection,
        format: ClipboardFormat,
        then: Callback<ServiceResult<Option<ClipboardContent>>>,
    ) -> ServiceResult {
        self.require(|_| false)?;
        if let Some(read) = self.clipboard.read_at_once(selection, format) {
            then.emit(read);
        } else {
            self.gate
                .read_clipboard(selection, format, move |read| then.emit(read));
        }
        Ok(())
    }

    fn require(&self, allowed: impl FnOnce(PanePolicy) -> bool) -> ServiceResult {
        if self.origin == Origin::Pane && !allowed(self.gate.panes.get()) {
            return Err(ServiceError::Refused("panes may not"));
        }
        Ok(())
    }

    fn reply(&self) -> Reply {
        let done = self.done.clone();
        self.gate.reply(move |result| {
            if let Some(done) = done {
                done.emit(result);
            }
        })
    }
}

fn clean_notification(notification: &Notification) -> Notification {
    Notification {
        title: plain(&notification.title, MAX_TITLE),
        body: plain(&notification.body, MAX_BODY),
    }
}

fn read_rich_clipboard(
    gate: &Rc<HostGate>,
    formats: &'static [ClipboardFormat],
    image_limit: usize,
    then: Callback<ServiceResult<Option<ClipboardContent>>>,
) {
    let Some((&format, rest)) = formats.split_first() else {
        then.emit(Ok(None));
        return;
    };
    let next = Rc::downgrade(gate);
    gate.read_clipboard(ClipboardSelection::Clipboard, format, move |result| {
        let missing = matches!(&result, Ok(None) | Err(ServiceError::Unsupported))
            || matches!(&result, Ok(Some(ClipboardContent::Files(files))) if files.is_empty());
        if missing
            && !rest.is_empty()
            && let Some(gate) = next.upgrade()
        {
            read_rich_clipboard(&gate, rest, image_limit, then);
            return;
        }
        let result = result.and_then(|content| {
            if let Some(ClipboardContent::Image(image)) = &content {
                crate::clipboard::validate_image_size(image, image_limit)
                    .map_err(|error| ServiceError::Failed(error.to_string()))?;
            }
            Ok(content)
        });
        then.emit(result);
    });
}

const MAX_TITLE: usize = 256;
const MAX_BODY: usize = 1024;

/// `text` without control characters, at most `max` bytes of it.
fn plain(text: &str, max: usize) -> String {
    let mut plain = String::new();
    for ch in text.chars() {
        let ch = if matches!(ch, '\n' | '\t') { ' ' } else { ch };
        if ch.is_control() {
            continue;
        }
        if plain.len() + ch.len_utf8() > max {
            break;
        }
        plain.push(ch);
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::HostCall;
    use crate::prelude::*;
    use crate::{ClipboardConfig, ClipboardProvider};

    /// Asks the host for everything, for itself or for a pane.
    struct Asking;

    type Answers = Vec<ServiceResult>;

    impl Component for Asking {
        type Message = bool;
        type Properties = ();
        type State = Answers;

        fn create_state(&self, _: &()) -> Answers {
            Vec::new()
        }

        fn update(&mut self, for_pane: bool, ctx: &mut Context<Self>) -> Update {
            let host = ctx.host();
            let host = if for_pane { host.for_pane() } else { host };
            ctx.state = vec![
                host.open_url("https://example.com"),
                host.set_title("ti\x1btle"),
                host.notify(&Notification::new("a\nb", "c\x07d")),
                host.ring_bell(),
                host.copy("text"),
            ];
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(format!("{:?}", ctx.state)).into()
        }
    }

    #[derive(Default)]
    struct Clipboard(Rc<RefCell<Vec<String>>>);

    impl ClipboardProvider for Clipboard {
        fn read_clipboard_text(&mut self) -> std::result::Result<String, crate::ClipboardError> {
            Ok(String::new())
        }

        fn write_clipboard_text(
            &mut self,
            text: &str,
        ) -> std::result::Result<(), crate::ClipboardError> {
            self.0.borrow_mut().push(text.to_owned());
            Ok(())
        }
    }

    /// What the host was asked for and what the clipboard holds after `for_pane` asked.
    fn ask(app: App, for_pane: bool) -> (Vec<HostCall>, Vec<String>, Option<String>) {
        let copied = Rc::new(RefCell::new(Vec::new()));
        let app = app.clipboard_provider(Clipboard(copied.clone()));
        let mut backend = crate::TestBackend::new_with_app(app, Asking, ());
        backend.dispatch(for_pane).unwrap();
        backend.render();
        let title = backend.host_title().map(str::to_owned);
        (backend.take_host_calls(), copied.take(), title)
    }

    #[test]
    fn the_host_hears_of_a_pane_s_wishes_only_where_panes_may_have_them() {
        let url = HostCall::OpenUrl("https://example.com".into());
        let notification = HostCall::Notify(Notification::new("a b", "cd"));
        let all = vec![url.clone(), notification, HostCall::RingBell];
        let text = vec!["text".to_owned()];
        let title = Some("title".to_owned());
        assert_eq!(
            ask(App::new(), false),
            (all.clone(), text.clone(), title.clone())
        );
        assert_eq!(
            ask(App::new(), true),
            (vec![url], text.clone(), title.clone())
        );

        let everything = PanePolicy {
            notifications: true,
            bell: true,
            ..PanePolicy::default()
        };
        assert_eq!(
            ask(App::new().pane_policy(everything), true),
            (all, text, title)
        );

        let nothing = PanePolicy {
            urls: false,
            title: false,
            notifications: false,
            bell: false,
        };
        let sealed = App::new()
            .pane_policy(nothing)
            .clipboard_config(ClipboardConfig {
                enable_osc52: false,
                ..ClipboardConfig::default()
            });
        assert_eq!(ask(sealed, true), (Vec::new(), Vec::new(), None));
    }

    #[test]
    fn a_rich_read_checks_formats_until_one_is_available() {
        struct TextClipboard(Rc<RefCell<Vec<ClipboardFormat>>>);
        impl HostServices for TextClipboard {
            fn read_clipboard(
                &mut self,
                _selection: ClipboardSelection,
                format: ClipboardFormat,
                reply: Reply<Option<ClipboardContent>>,
            ) {
                self.0.borrow_mut().push(format);
                reply.answer(Ok((format == ClipboardFormat::Text)
                    .then(|| ClipboardContent::Text("pasted".into()))));
            }
        }

        let gate = Rc::new(HostGate::default());
        let provider = crate::clipboard::test_clipboard();
        provider.set_reads(Rc::new(Default::default()));
        let clipboard =
            ClipboardHandle::new(provider, Rc::new(RefCell::new(ClipboardConfig::default())));
        let host = HostHandle::new(gate.clone(), clipboard, Rc::default());
        let reads = Rc::new(RefCell::new(Vec::new()));
        gate.set_services(Box::new(TextClipboard(reads.clone())));
        let pasted = Rc::new(RefCell::new(None));
        let answer = pasted.clone();
        let reply = Callback::new(move |result| *answer.borrow_mut() = Some(result));
        host.read_clipboard_content(reply).unwrap();
        assert!(pasted.borrow().is_none());
        gate.deliver();
        assert_eq!(
            *reads.borrow(),
            [
                ClipboardFormat::Files,
                ClipboardFormat::Image,
                ClipboardFormat::Text
            ]
        );
        assert_eq!(
            *pasted.borrow(),
            Some(Ok(Some(ClipboardContent::Text("pasted".into()))))
        );
    }

    #[test]
    fn a_mouse_copy_waits_for_the_requested_clipboard_and_reports_only_once() {
        use crate::CopyOnSelect;
        use crate::clipboard::asking::AskingClipboard;

        type PendingWrites = Vec<(ClipboardSelection, Reply)>;
        #[derive(Default, Clone)]
        struct Delayed(Rc<RefCell<PendingWrites>>);
        impl HostServices for Delayed {
            fn write_clipboard(
                &mut self,
                selection: ClipboardSelection,
                _: ClipboardContent,
                reply: Reply,
            ) {
                self.0.borrow_mut().push((selection, reply));
            }
        }

        let host = Delayed::default();
        let gate = Rc::new(HostGate::default());
        gate.set_services(Box::new(host.clone()));
        let service = crate::clipboard::test_clipboard();
        let reads = Rc::default();
        service.set_reads(Rc::clone(&reads));
        service.replace_provider(Box::new(AskingClipboard::new(gate.clone(), reads, true)));
        service.leave_terminal();
        let config = ClipboardConfig {
            enable_primary_selection: true,
            ..Default::default()
        };
        let handle = ClipboardHandle::new(service.clone(), Rc::new(RefCell::new(config.clone())));
        let results = Rc::new(RefCell::new(Vec::new()));
        let answers = results.clone();
        handle.on_mouse_copy(Some(Callback::new(move |result| {
            answers.borrow_mut().push(result)
        })));
        let copy =
            |target| crate::ui::router::write_mouse_selection("text", target, &service, &config);
        assert!(!copy(CopyOnSelect::Disabled));
        assert!(copy(CopyOnSelect::Both));
        let mut writes = host.0.take();
        assert_eq!(writes.len(), 2);
        let (target, primary) = writes.pop().unwrap();
        assert_eq!(target, ClipboardSelection::Primary);
        primary.answer(Ok(()));
        gate.deliver();
        assert!(results.borrow().is_empty());
        writes
            .pop()
            .unwrap()
            .1
            .answer(Err(ServiceError::Unsupported));
        gate.deliver();
        assert_eq!(results.take(), [Err(ServiceError::Unsupported)]);

        assert!(copy(CopyOnSelect::PrimarySelection));
        host.0.take().pop().unwrap().1.answer(Ok(()));
        gate.deliver();
        assert_eq!(results.take(), [Ok(ClipboardSelection::Primary)]);
    }

    #[test]
    fn a_host_says_what_it_cannot_do_and_is_not_asked_for_what_nobody_may() {
        let gate = Rc::new(HostGate::default());
        let handle = HostHandle::new(
            gate,
            ClipboardHandle::new(
                crate::clipboard::test_clipboard(),
                Rc::new(RefCell::new(ClipboardConfig::default())),
            ),
            Rc::default(),
        );
        assert_eq!(handle.ring_bell(), Err(ServiceError::Unsupported));
        let outcome = Rc::new(RefCell::new(Vec::new()));
        let outcomes = outcome.clone();
        let done = Callback::new(move |result| outcomes.borrow_mut().push(result));
        assert_eq!(handle.on_done(done).open_url("https://example.com"), Ok(()));
        assert!(outcome.borrow().is_empty());
        handle.gate.deliver();
        assert_eq!(*outcome.borrow(), [Err(ServiceError::Unsupported)]);
        for url in [
            "file:///etc/passwd",
            "javascript:x",
            "https://a\x1b]0;",
            "no",
        ] {
            assert!(
                matches!(handle.open_url(url), Err(ServiceError::Refused(_))),
                "{url}"
            );
        }
    }

    #[test]
    fn only_the_app_can_request_host_activation() {
        let gate = Rc::new(HostGate::default());
        let provider = crate::clipboard::test_clipboard();
        let clipboard =
            ClipboardHandle::new(provider, Rc::new(RefCell::new(ClipboardConfig::default())));
        let host = HostHandle::new(gate.clone(), clipboard, Rc::default());
        let outcome = Rc::new(RefCell::new(Vec::new()));
        let outcomes = outcome.clone();
        let done = Callback::new(move |result| outcomes.borrow_mut().push(result));
        host.activate(None, done.clone()).unwrap();
        gate.deliver();
        assert_eq!(*outcome.borrow(), [Err(ServiceError::Unsupported)]);

        let record = super::super::RecordingHost::default();
        gate.set_services(Box::new(record.clone()));
        let token = ActivationToken::new("launched".into());
        assert!(matches!(
            host.for_pane().activate(Some(token.clone()), done.clone()),
            Err(ServiceError::Refused(_))
        ));
        assert!(record.take().is_empty());
        host.activate(Some(token.clone()), done).unwrap();
        gate.deliver();
        assert_eq!(
            record.take(),
            [super::super::HostCall::Activate(Some(token))]
        );
        assert_eq!(
            outcome.borrow().last(),
            Some(&Ok(ActivationOutcome::Activated))
        );
    }

    #[test]
    fn a_click_on_a_notification_reaches_the_app_only_when_it_comes() {
        let gate = Rc::new(HostGate::default());
        let provider = crate::clipboard::test_clipboard();
        let clipboard =
            ClipboardHandle::new(provider, Rc::new(RefCell::new(ClipboardConfig::default())));
        let host = HostHandle::new(gate.clone(), clipboard, Rc::default());
        let clicks = Rc::new(Cell::new(0));
        let counted = clicks.clone();
        let clicked = Callback::new(move |()| counted.set(counted.get() + 1));
        let notification = Notification::new("Build", "Finished");

        // A host that cannot tell of clicks still notifies and never reports one.
        host.notify_clickable(&notification, clicked.clone())
            .unwrap();
        gate.deliver();
        assert_eq!(clicks.get(), 0);

        let record = super::super::RecordingHost::default();
        gate.set_services(Box::new(record.clone()));
        host.notify_clickable(&notification, clicked).unwrap();
        gate.deliver();
        assert_eq!(record.take(), [HostCall::Notify(notification)]);
        assert_eq!(clicks.get(), 0, "sending is not a click");
        assert!(record.click_notification(0));
        gate.deliver();
        assert_eq!(clicks.get(), 1);
        assert!(
            !record.click_notification(0),
            "a notification is clicked once"
        );
    }

    #[test]
    fn a_long_text_is_cut_at_a_character() {
        assert_eq!(plain("aé\u{1b}é", 4), "aé");
        assert_eq!(plain("a\tb\u{85}c", 9), "a bc");
    }

    #[test]
    fn live_window_controls_forward_through_context_clamp_opacity_and_refuse_panes() {
        struct WindowControlApp;

        enum Msg {
            Valid,
            Clamped,
            NonFinite,
            FromPane,
        }

        impl Component for WindowControlApp {
            type Message = Msg;
            type Properties = ();
            type State = Vec<ServiceResult>;

            fn create_state(&self, _: &()) -> Self::State {
                Vec::new()
            }

            fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
                let host = ctx.host();
                ctx.state = match msg {
                    Msg::Valid => vec![
                        host.set_background_opacity(0.75),
                        host.set_window_padding(12, 8),
                        host.set_fullscreen(WindowFullscreen::Enter),
                        host.set_fullscreen(WindowFullscreen::Toggle),
                        host.set_fullscreen(WindowFullscreen::Exit),
                    ],
                    Msg::Clamped => vec![
                        host.set_background_opacity(-0.5),
                        host.set_background_opacity(-0.0),
                        host.set_background_opacity(1.5),
                    ],
                    Msg::NonFinite => vec![
                        host.set_background_opacity(f32::NAN),
                        host.set_background_opacity(f32::INFINITY),
                        host.set_background_opacity(f32::NEG_INFINITY),
                    ],
                    Msg::FromPane => {
                        let pane = host.for_pane();
                        vec![
                            pane.set_background_opacity(0.5),
                            pane.set_window_padding(4, 4),
                            pane.set_fullscreen(WindowFullscreen::Toggle),
                        ]
                    }
                };
                Update::none()
            }

            fn view(&self, _: &Context<Self>) -> Element {
                Text::new("window-controls").into()
            }
        }

        // Default `()` host services return Unsupported for all live window controls.
        let gate = Rc::new(HostGate::default());
        let unsupported = HostHandle::new(
            gate,
            ClipboardHandle::new(
                crate::clipboard::test_clipboard(),
                Rc::new(RefCell::new(ClipboardConfig::default())),
            ),
            Rc::default(),
        );
        assert_eq!(
            unsupported.set_background_opacity(0.8),
            Err(ServiceError::Unsupported)
        );
        assert_eq!(
            unsupported.set_window_padding(10, 6),
            Err(ServiceError::Unsupported)
        );
        assert_eq!(
            unsupported.set_fullscreen(WindowFullscreen::Toggle),
            Err(ServiceError::Unsupported)
        );

        // Box<dyn HostServices> forwarding + Context::host() routing via TestBackend's RecordingHost.
        let mut backend = crate::TestBackend::new(WindowControlApp);
        backend.dispatch(Msg::Valid).unwrap();
        assert_eq!(
            backend.runner.core.ctx.state,
            vec![Ok(()), Ok(()), Ok(()), Ok(()), Ok(())]
        );
        assert_eq!(
            backend.take_host_calls(),
            vec![
                HostCall::BackgroundOpacity(0.75),
                HostCall::WindowPadding {
                    horizontal: 12,
                    vertical: 8,
                },
                HostCall::Fullscreen(WindowFullscreen::Enter),
                HostCall::Fullscreen(WindowFullscreen::Toggle),
                HostCall::Fullscreen(WindowFullscreen::Exit),
            ]
        );

        backend.dispatch(Msg::Clamped).unwrap();
        assert_eq!(backend.runner.core.ctx.state, vec![Ok(()), Ok(()), Ok(())]);
        let clamped_calls = backend.take_host_calls();
        assert_eq!(
            clamped_calls,
            vec![
                HostCall::BackgroundOpacity(0.0),
                HostCall::BackgroundOpacity(0.0),
                HostCall::BackgroundOpacity(1.0),
            ]
        );
        if let HostCall::BackgroundOpacity(zero) = clamped_calls[1] {
            assert!(zero.is_sign_positive(), "-0.0 should normalize to +0.0");
        }

        backend.dispatch(Msg::NonFinite).unwrap();
        assert!(
            backend
                .runner
                .core
                .ctx
                .state
                .iter()
                .all(|res| matches!(res, Err(ServiceError::Refused(_))))
        );
        assert!(backend.take_host_calls().is_empty());

        backend.dispatch(Msg::FromPane).unwrap();
        assert!(
            backend
                .runner
                .core
                .ctx
                .state
                .iter()
                .all(|res| matches!(res, Err(ServiceError::Refused(_))))
        );
        assert!(backend.take_host_calls().is_empty());
    }
}
