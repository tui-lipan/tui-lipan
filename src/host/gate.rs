//! What stands between an app and its host.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::{HostServices, Notification, ServiceError, ServiceResult};
use crate::clipboard::ClipboardHandle;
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

/// The host's services, and what may reach them.
pub(crate) struct HostGate {
    services: RefCell<Box<dyn HostServices>>,
    panes: Cell<PanePolicy>,
}

impl Default for HostGate {
    fn default() -> Self {
        Self {
            services: RefCell::new(Box::new(())),
            panes: Cell::default(),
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

    /// Ask the host on someone's behalf, who may according to `allowed`.
    fn request(
        &self,
        origin: Origin,
        allowed: impl FnOnce(PanePolicy) -> bool,
        ask: impl FnOnce(&mut dyn HostServices) -> ServiceResult,
    ) -> ServiceResult {
        if origin == Origin::Pane && !allowed(self.panes.get()) {
            return Err(ServiceError::Refused("panes may not"));
        }
        ask(&mut **self.services.borrow_mut())
    }
}

/// Asks the host for things, from [`Context::host`](crate::Context::host).
#[derive(Clone)]
pub struct HostHandle {
    gate: Rc<HostGate>,
    clipboard: ClipboardHandle,
    title: Rc<RefCell<Option<String>>>,
    origin: Origin,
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

    /// Open `url` in what the user opens such with. Only `http`, `https` and `mailto` are opened.
    pub fn open_url(&self, url: &str) -> ServiceResult {
        if url.chars().any(char::is_control) {
            return Err(ServiceError::Refused("the URL has control characters"));
        }
        if !parse_scheme(url).is_some_and(is_allowed_scheme) {
            return Err(ServiceError::Refused("not a kind of URL that is opened"));
        }
        self.gate
            .request(self.origin, |panes| panes.urls, |host| host.open_url(url))
    }

    /// Notify the user. Control characters are dropped, and a long text is cut.
    pub fn notify(&self, notification: &Notification) -> ServiceResult {
        let notification = Notification {
            title: plain(&notification.title, MAX_TITLE),
            body: plain(&notification.body, MAX_BODY),
        };
        self.gate.request(
            self.origin,
            |panes| panes.notifications,
            |host| host.notify(&notification),
        )
    }

    /// Ring the bell.
    pub fn ring_bell(&self) -> ServiceResult {
        self.gate
            .request(self.origin, |panes| panes.bell, |host| host.ring_bell())
    }

    /// Show `title` as the host's with the next frame, as
    /// [`Context::set_title`](crate::Context::set_title) does.
    pub fn set_title(&self, title: &str) -> ServiceResult {
        let title = plain(title, usize::MAX);
        self.gate.request(
            self.origin,
            |panes| panes.title,
            |_| {
                *self.title.borrow_mut() = Some(title);
                Ok(())
            },
        )
    }

    /// Copy `text` to the host's clipboard.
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
        assert_eq!(
            handle.open_url("https://example.com"),
            Err(ServiceError::Unsupported)
        );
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
    fn a_long_text_is_cut_at_a_character() {
        assert_eq!(plain("aé\u{1b}é", 4), "aé");
        assert_eq!(plain("a\tb\u{85}c", 9), "a bc");
    }
}
